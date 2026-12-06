use std::io::Write;
use std::path::Path;
use tempfile::NamedTempFile;

use crate::error::CoreError;

/// Atomically write `bytes` to `path` by writing to a temporary file in the
/// same directory, flushing and fsyncing it, and atomically replacing `path`.
/// If any step fails, the existing file at `path` remains completely untouched.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;

    tmp.persist(path).map_err(|e| CoreError::AtomicPersist {
        path: path.to_path_buf(),
        source: e.error,
    })?;

    Ok(())
}
