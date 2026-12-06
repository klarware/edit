use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;
use tempfile::NamedTempFile;

use crate::error::CoreError;

/// Atomically write to `path` via a streaming `BufWriter` over a temporary file
/// in the same directory, preserving existing permissions and symlink targets
/// (including dangling symlinks), flushing/fsyncing, and atomically replacing the target.
pub fn atomic_write_with<F>(path: &Path, write_fn: F) -> Result<usize, CoreError>
where
    F: FnOnce(&mut BufWriter<&mut fs::File>) -> std::io::Result<usize>,
{
    // If `path` is a symlink, write through to its resolved target (even if dangling)
    // so we don't replace the symlink itself with a regular file.
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(path).unwrap_or_else(|_| {
            fs::read_link(path)
                .map(|link_target| {
                    if link_target.is_absolute() {
                        link_target
                    } else {
                        path.parent()
                            .unwrap_or_else(|| Path::new("."))
                            .join(link_target)
                    }
                })
                .unwrap_or_else(|_| path.to_path_buf())
        }),
        _ => path.to_path_buf(),
    };

    let existing_perms = fs::metadata(&target).ok().map(|m| m.permissions());

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut tmp = NamedTempFile::new_in(parent)?;
    let written = {
        let mut writer = BufWriter::with_capacity(64 * 1024, tmp.as_file_mut());
        let n = write_fn(&mut writer)?;
        writer.flush()?;
        n
    };
    tmp.as_file().sync_all()?;

    if let Some(perms) = existing_perms {
        let _ = fs::set_permissions(tmp.path(), perms);
    }

    tmp.persist(&target).map_err(|e| CoreError::AtomicPersist {
        path: target,
        source: e.error,
    })?;

    Ok(written)
}

/// Atomically write `bytes` to `path` by writing to a temporary file in the
/// same directory, preserving existing permissions and symlink targets,
/// flushing/fsyncing it, and atomically replacing the target.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    atomic_write_with(path, |w| {
        w.write_all(bytes)?;
        Ok(bytes.len())
    })?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::TempDir;

    #[test]
    fn atomic_write_preserves_unix_permissions_and_symlinks() {
        let dir = TempDir::new().unwrap();
        let real_file = dir.path().join("script.sh");
        fs::write(&real_file, "#!/bin/sh\necho hi\n").unwrap();
        fs::set_permissions(&real_file, fs::Permissions::from_mode(0o755)).unwrap();

        let link = dir.path().join("link.sh");
        symlink(&real_file, &link).unwrap();

        atomic_write(&link, b"#!/bin/sh\necho updated\n").unwrap();

        // Symlink must still be a symlink, target updated, and 0755 mode preserved
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(&real_file).unwrap(),
            "#!/bin/sh\necho updated\n"
        );
        let mode = fs::metadata(&real_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
    }
}
