//! Live updates: FSEvents change records turned into index updates, keeping
//! every [`crate::index::NodeId`] valid.
//!
//! Three steps, so the caller can hold the right lock for each:
//!
//! 1. [`plan_batch`] (read access): each changed path goes to its nearest
//!    live folder; paths in excluded or ignored folders are dropped; a
//!    must-scan-subdirs or dropped-events record, or a burst of changes in
//!    one folder, asks for that folder's whole subtree ([`Batch::deep`]),
//!    else for its own entries only ([`Batch::shallow`]); a deep folder
//!    covers everything below it.
//! 2. [`read_batch`] (read access, or none): lists every shallow folder
//!    (one `getattrlistbulk` pass, as the scanner does), scans the new
//!    subfolders it finds and rescans every deep folder.
//! 3. [`apply_listings`] (write access): syncs each shallow folder
//!    ([`crate::index::Index::sync_children`]) and attaches its new
//!    subfolders, replaces each deep folder's children, then classifies the
//!    touched subtrees only.
//!
//! [`apply_batch`] is the last two in a row.

mod apply;
mod batch;

pub use apply::{apply_batch, apply_listings, read_batch, Applied, Listings};
pub use batch::{plan_batch, Batch, BURST_DEEP, DEEP_MAX_FILES};

use crate::scan::attrs::{ObjType, RawEntry};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// One FSEvents record as the app collects it: the folder (or item) path,
/// the `FSEventStreamEventFlags` and the event id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsChange {
    pub path: PathBuf,
    pub flags: u32,
    pub id: u64,
}

impl FsChange {
    /// A record for `path` with `flags`, id 0.
    pub fn new(path: impl Into<PathBuf>, flags: u32) -> Self {
        FsChange {
            path: path.into(),
            flags,
            id: 0,
        }
    }
}

/// The `kFSEventStreamEventFlag*` bits Grain reads.
pub mod fsflags {
    /// The folder's subtree must be read again (events below it were
    /// coalesced away).
    pub const MUST_SCAN_SUB_DIRS: u32 = 0x1;
    /// Events were dropped in user space.
    pub const USER_DROPPED: u32 = 0x2;
    /// Events were dropped in the kernel.
    pub const KERNEL_DROPPED: u32 = 0x4;
    /// Event ids wrapped around: ids before and after can't be compared.
    pub const EVENT_IDS_WRAPPED: u32 = 0x8;
    /// The replay of history (`sinceWhen`) is done; the record names no
    /// change.
    pub const HISTORY_DONE: u32 = 0x10;
    /// The watched root itself was moved, renamed or deleted.
    pub const ROOT_CHANGED: u32 = 0x20;
    /// A volume was mounted below the root.
    pub const MOUNT: u32 = 0x40;
    /// A volume was unmounted below the root.
    pub const UNMOUNT: u32 = 0x80;
}

/// The prefix macOS puts in front of the user-visible tree on the Data
/// volume.
const DATA_VOLUME: &[u8] = b"/System/Volumes/Data";

/// `path` without a leading `/System/Volumes/Data`, as raw bytes: the form
/// both spellings of a Data-volume path share.
fn shown(path: &Path) -> &[u8] {
    let bytes = path.as_os_str().as_bytes();
    match bytes.strip_prefix(DATA_VOLUME) {
        Some([]) => b"/",
        Some(rest) if rest[0] == b'/' => rest,
        _ => bytes,
    }
}

/// Folders a change or an entry is ignored in: each given path, its
/// canonical form (`/var` is `/private/var`), both compared in their
/// Data-volume-less form.
#[derive(Debug, Clone, Default)]
struct Fences(Vec<Vec<u8>>);

impl Fences {
    fn new<'a>(paths: impl IntoIterator<Item = &'a PathBuf>) -> Fences {
        let mut out = Vec::new();
        for p in paths {
            out.push(shown(p).to_vec());
            if let Ok(c) = std::fs::canonicalize(p) {
                out.push(shown(&c).to_vec());
            }
        }
        out.sort();
        out.dedup();
        Fences(out)
    }

    /// Whether `path` is one of the folders or below one.
    fn holds(&self, path: &Path) -> bool {
        let p = shown(path);
        self.0.iter().any(|f| {
            p.starts_with(f) && (p.len() == f.len() || f.ends_with(b"/") || p[f.len()] == b'/')
        })
    }
}

/// The [`crate::index::flags`] a new entry of a synced folder gets, as the
/// scan would give it ([`crate::scan::entry_flags`], one device), plus
/// [`crate::index::flags::HARDLINKED`] for a file with more than one link.
/// [`crate::index::flags::HARDLINK_DUP`] needs the whole tree, so a new
/// second link counts in full until the next scan.
/// `dev` is the index's [`crate::index::Index::root_dev`].
fn flags_for(dev: i32) -> impl Fn(&RawEntry) -> u16 {
    move |e| {
        let mut f = crate::scan::entry_flags(e, dev, true);
        if e.kind == ObjType::File && e.link_count > 1 {
            f |= crate::index::flags::HARDLINKED;
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_match_whole_components_in_both_spellings() {
        let f = Fences::new(&[PathBuf::from("/Users/me/Library/Caches")]);
        assert!(f.holds(Path::new("/Users/me/Library/Caches")));
        assert!(f.holds(Path::new("/Users/me/Library/Caches/x/y")));
        assert!(f.holds(Path::new("/System/Volumes/Data/Users/me/Library/Caches/x")));
        assert!(!f.holds(Path::new("/Users/me/Library/CachesOld")));
        assert!(!f.holds(Path::new("/Users/me/Library")));
    }
}
