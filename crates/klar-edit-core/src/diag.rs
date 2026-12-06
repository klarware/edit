use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 1_048_576; // 1 MiB

static LOG_FILE: OnceLock<Mutex<File>> = OnceLock::new();

/// Standard OS-specific local log path (never synced/roamed).
pub fn default_log_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(|d| {
            PathBuf::from(d)
                .join("klarware")
                .join("klar-edit")
                .join("klar-edit.log")
        })
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Logs")
                .join("klar-edit")
                .join("klar-edit.log")
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(state) = std::env::var_os("XDG_STATE_HOME").filter(|s| !s.is_empty()) {
            Some(PathBuf::from(state).join("klar-edit").join("klar-edit.log"))
        } else {
            std::env::var_os("HOME").map(|h| {
                PathBuf::from(h)
                    .join(".local")
                    .join("state")
                    .join("klar-edit")
                    .join("klar-edit.log")
            })
        }
    }
}

/// Rotate `path` to `<path>.prev` if it exceeds `max_bytes`.
fn rotate_if_large(path: &Path, max_bytes: u64) -> io::Result<()> {
    if let Ok(meta) = fs::metadata(path)
        && meta.len() >= max_bytes
    {
        let mut prev = path.as_os_str().to_os_string();
        prev.push(".prev");
        let prev_path = PathBuf::from(prev);
        let _ = fs::remove_file(&prev_path);
        fs::rename(path, &prev_path)?;
    }
    Ok(())
}

/// Initialize file logging at `path` (rotating if >= 1 MiB) and install a panic hook.
pub fn init(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    rotate_if_large(path, MAX_LOG_BYTES)?;

    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let _ = LOG_FILE.set(Mutex::new(file));

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_owned());
        let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_owned()
        };
        write_entry("PANIC", &format!("{payload} at {location}"));
        prev_hook(panic_info);
    }));

    Ok(())
}

pub fn info(msg: &str) {
    write_entry("INFO", msg);
}

pub fn error(msg: &str) {
    write_entry("ERROR", msg);
}

fn write_entry(level: &str, msg: &str) {
    let Some(lock) = LOG_FILE.get() else {
        return;
    };
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = lock.lock() {
        let _ = writeln!(file, "[{secs}] [{level}] {msg}");
        let _ = file.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn rotate_if_large_moves_oversized_log_to_prev() {
        let dir = TempDir::new().unwrap();
        let log_path = dir.path().join("klar-edit.log");
        fs::write(&log_path, vec![b'x'; 128]).unwrap();

        rotate_if_large(&log_path, 64).unwrap();

        assert!(!log_path.exists());
        let prev = dir.path().join("klar-edit.log.prev");
        assert!(prev.exists());
        assert_eq!(fs::metadata(&prev).unwrap().len(), 128);
    }
}
