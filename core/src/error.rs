use std::path::{Path, PathBuf};

/// The single error type for the Grain engine.
#[derive(Debug, thiserror::Error)]
pub enum GrainError {
    #[error("permission denied: {}", .0.display())]
    PermissionDenied(PathBuf),
    #[error("not found: {}", .0.display())]
    NotFound(PathBuf),
    #[error("changed since scan: {}", .0.display())]
    Changed(PathBuf),
    #[error("protected path: {}", .0.display())]
    Protected(PathBuf),
    #[error("cancelled")]
    Cancelled,
    /// The index can't take more nodes (see [`crate::index::Index::replace_children`]):
    /// only a full rescan, which builds a new index, can go on.
    #[error("the index is full: {}", .0.display())]
    IndexFull(PathBuf),
    #[error("I/O error on {}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, GrainError>;

/// Map an I/O failure on `path` to the matching [`GrainError`]: `NotFound`,
/// `PermissionDenied`, else `Io`.
pub(crate) fn io_error(path: &Path, source: std::io::Error) -> GrainError {
    match source.kind() {
        std::io::ErrorKind::NotFound => GrainError::NotFound(path.to_path_buf()),
        std::io::ErrorKind::PermissionDenied => GrainError::PermissionDenied(path.to_path_buf()),
        _ => GrainError::Io {
            path: path.to_path_buf(),
            source,
        },
    }
}
