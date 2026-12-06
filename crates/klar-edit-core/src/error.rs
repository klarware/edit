use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("file appears to be binary (contains NUL bytes) and was refused to prevent corruption")]
    BinaryFile,

    #[error("unsupported or invalid text encoding (supported: UTF-8, UTF-8 BOM, UTF-16 LE/BE BOM)")]
    UnsupportedEncoding,

    #[error("no file path set; use Save As")]
    NoFilePath,

    #[error("failed to atomically replace {path}: {source}")]
    AtomicPersist {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}
