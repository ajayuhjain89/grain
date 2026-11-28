//! `grain-ffi`: the Grain engine as one UniFFI object for the Swift app.
//!
//! Every exported function returns `Result<_, FfiError>` and runs its body
//! inside [`guard_ffi`], so a panic in the engine comes back to Swift as an
//! error instead of crossing the FFI. Nodes travel as [`NodeRef`]s, which
//! carry the generation of the index they came from; a ref from an older
//! generation is refused ([`FfiError::Changed`]), never misread. Map levels
//! travel as plain `u64` view ids from the engine's view registry.
//!
//! Only [`checked`] touches index nodes, through the checked (`try_`)
//! accessors; `scripts/ffi-lint.sh` enforces that.

#![deny(unsafe_code)]

uniffi::setup_scaffolding!();

mod categories;
mod checked;
mod demo;
mod dupes;
mod engine;
mod live;
mod map;
mod over_time;
mod reclaim;
mod relevance;
mod scan;
mod search;
mod trash;
mod types;

pub use engine::Engine;
pub use scan::{ScanListener, ScanTask};
pub use types::*;

use grain_core::GrainError;
use std::any::Any;
use std::os::unix::ffi::OsStrExt;
use std::panic::{catch_unwind, UnwindSafe};
use std::path::Path;

/// The one error type Swift sees: [`GrainError`] with its paths as strings,
/// plus internal errors (a caught panic) as `Io` with an empty path.
///
/// Paths are shown as Finder shows them (a leading `/System/Volumes/Data`
/// removed), for the user-facing message; an empty path means "no path".
#[derive(uniffi::Error, Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FfiError {
    #[error("permission denied: {path}")]
    PermissionDenied { path: String },
    #[error("not found: {path}")]
    NotFound { path: String },
    #[error("changed since the scan: {path}")]
    Changed { path: String },
    #[error("protected: {path}")]
    Protected { path: String },
    #[error("cancelled")]
    Cancelled,
    /// `refresh_folder` can't read the folder into this index (it has grown
    /// too much since the scan): start a full rescan instead.
    #[error("a full rescan is needed: {path}")]
    RescanNeeded { path: String },
    #[error("I/O error on {path}: {message}")]
    Io { path: String, message: String },
    /// A request that can't be carried out as asked ("nothing ticked").
    #[error("{message}")]
    Invalid { message: String },
}

impl FfiError {
    /// An error that has no path and a message of its own.
    pub(crate) fn other(message: impl Into<String>) -> FfiError {
        FfiError::Io {
            path: String::new(),
            message: message.into(),
        }
    }

    /// A ref or view from an earlier generation.
    pub(crate) fn stale() -> FfiError {
        FfiError::Changed {
            path: String::new(),
        }
    }

    /// A request that can't be carried out as asked.
    pub(crate) fn invalid(message: impl Into<String>) -> FfiError {
        FfiError::Invalid {
            message: message.into(),
        }
    }

    /// Something that is not (or no longer) there, without a path.
    pub(crate) fn gone() -> FfiError {
        FfiError::NotFound {
            path: String::new(),
        }
    }
}

impl From<GrainError> for FfiError {
    fn from(e: GrainError) -> FfiError {
        match e {
            GrainError::PermissionDenied(p) => FfiError::PermissionDenied { path: shown(&p) },
            GrainError::NotFound(p) => FfiError::NotFound { path: shown(&p) },
            GrainError::Changed(p) => FfiError::Changed { path: shown(&p) },
            GrainError::Protected(p) => FfiError::Protected { path: shown(&p) },
            GrainError::Cancelled => FfiError::Cancelled,
            // Only a new index (a full rescan) has room again.
            GrainError::IndexFull(p) => FfiError::RescanNeeded { path: shown(&p) },
            GrainError::Io { path, source } => FfiError::Io {
                path: shown(&path),
                message: source.to_string(),
            },
        }
    }
}

/// The prefix macOS puts in front of the user-visible tree.
const DATA_VOLUME: &str = "/System/Volumes/Data";

/// `p` as Finder shows it: without a leading `/System/Volumes/Data` (the
/// Data volume root itself becomes `/`), invalid UTF-8 replaced.
pub(crate) fn shown(p: &Path) -> String {
    let bytes = p.as_os_str().as_bytes();
    let rest: &[u8] = match bytes.strip_prefix(DATA_VOLUME.as_bytes()) {
        Some([]) => b"/",
        Some(rest) if rest[0] == b'/' => rest,
        _ => bytes,
    };
    String::from_utf8_lossy(rest).into_owned()
}

/// Run `f`, turning a panic into `FfiError::Io { path: "", message:
/// "internal error: …" }`. Every exported function's body runs in here.
///
/// The engine's locks recover from poisoning (see `engine::read`), so the
/// engine keeps answering after a caught panic.
pub fn guard_ffi<T>(f: impl FnOnce() -> Result<T, FfiError> + UnwindSafe) -> Result<T, FfiError> {
    catch_unwind(f).unwrap_or_else(|payload| {
        Err(FfiError::other(format!(
            "internal error: {}",
            panic_message(payload.as_ref())
        )))
    })
}

/// The text a panic was raised with.
fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("panic")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn grain_errors_keep_their_kind_and_shown_path() {
        let p = PathBuf::from("/System/Volumes/Data/Users/me/a.mov");
        assert_eq!(
            FfiError::from(GrainError::Changed(p.clone())),
            FfiError::Changed {
                path: "/Users/me/a.mov".into()
            }
        );
        assert_eq!(
            FfiError::from(GrainError::NotFound(PathBuf::from("/System/Volumes/Data"))),
            FfiError::NotFound { path: "/".into() }
        );
        assert_eq!(
            FfiError::from(GrainError::Protected(PathBuf::from(
                "/System/Volumes/DataX"
            ))),
            FfiError::Protected {
                path: "/System/Volumes/DataX".into()
            }
        );
        assert_eq!(FfiError::from(GrainError::Cancelled), FfiError::Cancelled);
        // A full index is its own kind: the app rescans (no text matching).
        assert_eq!(
            FfiError::from(GrainError::IndexFull(PathBuf::from(
                "/System/Volumes/Data/Users/me"
            ))),
            FfiError::RescanNeeded {
                path: "/Users/me".into()
            }
        );
        let io = GrainError::Io {
            path: p,
            source: std::io::Error::other("disk on fire"),
        };
        assert_eq!(
            FfiError::from(io),
            FfiError::Io {
                path: "/Users/me/a.mov".into(),
                message: "disk on fire".into()
            }
        );
    }

    #[test]
    fn guard_passes_results_through_and_catches_both_payloads() {
        assert_eq!(guard_ffi(|| Ok(3)), Ok(3));
        assert_eq!(
            guard_ffi(|| Err::<(), _>(FfiError::Cancelled)),
            Err(FfiError::Cancelled)
        );
        let n = 4;
        let caught = guard_ffi(move || -> Result<(), FfiError> { panic!("boom {n}") });
        assert_eq!(caught, Err(FfiError::other("internal error: boom 4")));
        let caught = guard_ffi(|| -> Result<(), FfiError> { std::panic::panic_any(7u8) });
        assert_eq!(caught, Err(FfiError::other("internal error: panic")));
    }
}
