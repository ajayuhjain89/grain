use std::path::PathBuf;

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
    #[error("I/O error on {}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, GrainError>;
