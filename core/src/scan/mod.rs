//! Whole-volume scan: walks a directory tree in parallel and fills an
//! [`Index`].
//!
//! The scan is read-only. It never follows symlinks, never descends into
//! iCloud dataless placeholders, and by default never crosses onto another
//! device. Unreadable folders are recorded in [`ScanResult::skipped`] instead
//! of failing the scan; only an unreadable or missing root is an error.

pub mod attrs;
pub mod bundles;
mod walk;

pub(crate) use walk::entry_flags;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::index::Index;
use crate::Result;

/// Directory extensions treated as packages (bundles Finder shows as one
/// item). Matched case-insensitively.
pub const PACKAGE_EXTS: &[&str] = &[
    "app",
    "photoslibrary",
    "fcpbundle",
    "logicx",
    "band",
    "bundle",
    "framework",
    "plugin",
    "kext",
    "xcarchive",
    "rtfd",
    "pages",
    "numbers",
    "key",
    "musiclibrary",
    "tvlibrary",
    "imovielibrary",
    "photoboothlibrary",
    "sparsebundle",
    "playground",
    "xcodeproj",
    "xcworkspace",
];

/// The user-visible Data volume: what a whole-disk scan walks.
pub fn default_root() -> PathBuf {
    PathBuf::from("/System/Volumes/Data")
}

/// What to scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// The directory to walk. Canonicalized before the scan.
    pub root: PathBuf,
    /// Stay on the root's file system: a directory that is a mount point
    /// (`/Volumes/*` drives, disk images, network shares, the
    /// `/System/Volumes/*` volumes) or reports another device gets a node
    /// (flagged [`crate::index::flags::SKIPPED`], size 0, no children) but
    /// is not read. It is not listed in [`ScanResult::skipped`].
    pub one_device: bool,
    /// Paths to leave out. Each is canonicalized and matched against entry
    /// paths; an excluded entry gets no node at all, so it contributes
    /// nothing to any total. Because `realpath` does not resolve firmlinks,
    /// when the root is on the Data volume an excluded path such as
    /// `/Users/me/Library` also matches `/System/Volumes/Data/Users/me/Library`.
    pub excluded: Vec<PathBuf>,
    /// Read only the root's entry with this name (and everything below it),
    /// not the root's other entries: the root's node then totals that one
    /// entry. A Put back reads the item that came back this way, not its
    /// whole folder (see [`crate::index::Index::attach_children`]). `None`
    /// reads every entry.
    pub only: Option<std::ffi::OsString>,
}

impl ScanOptions {
    /// Scan `root`, staying on its device, excluding nothing.
    pub fn new(root: impl AsRef<Path>) -> Self {
        ScanOptions {
            root: root.as_ref().to_path_buf(),
            one_device: true,
            excluded: Vec::new(),
            only: None,
        }
    }
}

/// A progress snapshot.
#[derive(Debug, Clone, Default)]
pub struct ScanProgress {
    /// Non-directory entries indexed so far.
    pub files: u64,
    /// Allocated bytes indexed so far (hard-link duplicates counted once).
    pub bytes: u64,
    /// Display path of the directory most recently indexed.
    pub current: String,
    /// Top-level folders (direct child directories of the root) whose whole
    /// subtree has been read.
    pub top_level_done: u32,
    /// Number of top-level folders; 0 until the root has been read.
    pub top_level_total: u32,
    /// [`ScanProgress::bytes`] by category, indexed by
    /// [`crate::classify::Category::index`]. Approximate: each folder's path
    /// rule ([`crate::classify::classify_path`]) is applied to the files it
    /// lists, else the file's extension ([`crate::classify::classify_ext`]);
    /// projects, packages and other accounts are not recognised.
    /// [`crate::classify::apply`] after the scan is authoritative.
    pub category_bytes: [u64; 17],
}

/// Receives progress while a scan runs, at most every 100 ms, from a thread
/// other than the caller's. A scan that walks the tree and isn't cancelled
/// ends with one more call carrying the final totals.
pub trait ProgressSink: Send + Sync {
    fn progress(&self, p: &ScanProgress);
}

/// A [`ProgressSink`] that ignores every update.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProgress;

impl ProgressSink for NoProgress {
    fn progress(&self, _p: &ScanProgress) {}
}

/// Cooperative cancellation, shared between the caller and the scan. The
/// scan checks it at every directory.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the scan to stop; it then returns [`crate::GrainError::Cancelled`].
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// A finished scan.
#[derive(Debug)]
pub struct ScanResult {
    /// With the Info.plist of each top-level `.app` bundle read
    /// ([`bundles`]).
    pub index: Index,
    /// Folders and entries that could not be read (permission denied or any
    /// other error except "vanished"), sorted. Their nodes, when they have
    /// one, carry [`crate::index::flags::SKIPPED`].
    pub skipped: Vec<PathBuf>,
    /// Dataless (cloud-only) directories that were not descended.
    pub dataless_dirs: u64,
    pub elapsed: Duration,
}

/// Scan `opts.root`.
///
/// Errors: [`crate::GrainError::NotFound`] or
/// [`crate::GrainError::PermissionDenied`] when the root itself cannot be
/// read, [`crate::GrainError::Cancelled`] when `cancel` fires. Everything
/// below the root that cannot be read is reported in
/// [`ScanResult::skipped`] instead.
pub fn scan(
    opts: &ScanOptions,
    sink: &dyn ProgressSink,
    cancel: &CancelToken,
) -> Result<ScanResult> {
    walk::run(opts, sink, cancel, walk::NO_HOOKS)
}

/// Test hooks that simulate conditions a test cannot create without root:
/// dataless placeholders, other devices and entries vanishing mid-scan.
/// Paths are canonicalized before matching.
#[cfg(feature = "testkit")]
#[derive(Debug, Default)]
pub struct ScanHooks {
    /// Report this entry with this device id.
    pub fake_dev: Option<(PathBuf, i32)>,
    /// Report these entries with `SF_DATALESS` set.
    pub fake_dataless: Vec<PathBuf>,
    /// Delete this directory just before it is read.
    pub remove_before_descend: Option<PathBuf>,
    /// Fire the scan's cancel token just before this directory is read.
    pub cancel_before_descend: Option<PathBuf>,
    /// Report these entries as per-entry errors with this errno, as
    /// `getattrlistbulk` does for an entry it cannot read.
    pub fake_errored: Vec<(PathBuf, i32)>,
    /// Number of directory reads at or below any `fake_dataless` path. Stays
    /// 0 when the dataless guard works.
    pub read_dir_calls: std::sync::atomic::AtomicU64,
}

/// [`scan`] with test hooks.
#[cfg(feature = "testkit")]
pub fn scan_with_hooks(
    opts: &ScanOptions,
    sink: &dyn ProgressSink,
    cancel: &CancelToken,
    hooks: &ScanHooks,
) -> Result<ScanResult> {
    walk::run(opts, sink, cancel, Some(hooks))
}
