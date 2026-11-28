//! [`read_batch`] and [`apply_listings`]: reading a planned batch from disk
//! and applying it to the index.

use super::{flags_for, Batch, Fences};
use crate::index::{flags, Index, NodeId};
use crate::scan::attrs::{read_dir, ObjType, RawEntry};
use crate::scan::{self, CancelToken, NoProgress, ScanOptions};
use crate::{classify, safety, GrainError, Result};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// What [`read_batch`] read, for [`apply_listings`]. Holds no reference to
/// the index: it can be read under a read lock (or none) and applied under
/// the write lock later.
#[derive(Debug, Default)]
pub struct Listings {
    /// Shallow folders' entries, ascending by id.
    folders: Vec<Folder>,
    /// Deep folders' fresh scans, ascending by id.
    rescans: Vec<Rescan>,
    /// The batch's excluded paths, for a scan [`apply_listings`] has to
    /// redo.
    excluded: Vec<PathBuf>,
}

impl Listings {
    /// Whether nothing was read (an empty batch, or every folder gone or
    /// unreadable with no folder above it to read instead).
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.rescans.is_empty()
    }

    /// Whether [`apply_listings`] would change `index` (read-only): a
    /// folder rescanned, or a folder still at its path whose entries differ
    /// from its children ([`Index::sync_would_change`]). False means the
    /// apply can be skipped altogether.
    pub fn would_change(&self, index: &Index) -> bool {
        !self.rescans.is_empty()
            || self.folders.iter().any(|f| {
                index.try_path(f.id).as_deref() == Some(f.path.as_path())
                    && index.sync_would_change(f.id, &f.entries)
            })
    }
}

/// One shallow folder as read.
#[derive(Debug)]
struct Folder {
    id: NodeId,
    /// Its path when read; it is applied only if the index still has it
    /// there.
    path: PathBuf,
    /// Its entries, the excluded ones left out.
    entries: Vec<RawEntry>,
    /// A scan of each listed folder the index doesn't have (by name), for
    /// [`Index::attach_children`] once the sync adds it.
    subtrees: HashMap<Vec<u8>, Index>,
}

/// One deep folder as rescanned.
#[derive(Debug)]
struct Rescan {
    id: NodeId,
    path: PathBuf,
    fresh: Index,
}

/// What [`apply_listings`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// Every synced or rescanned folder with the change of its allocated
    /// bytes (with everything below it), in the order applied: shallow
    /// folders ascending, then deep ones ascending. A folder that vanished
    /// shows as its parent's (negative) growth.
    pub growth: Vec<(NodeId, i64)>,
    /// [`Applied::growth`] split by where it happened, for attributing it:
    /// a subfolder a sync added counts on its own (its whole size), and its
    /// folder keeps the rest; a rescanned folder counts as in `growth`.
    /// Folders with no change are left out.
    pub places: Vec<(NodeId, i64)>,
    /// The nodes whose subtrees are new or were classified again, plus the
    /// synced folders and the children changed in place: what a user-rules
    /// overlay has to see again. Removed nodes are not in it.
    pub touched: Vec<NodeId>,
    /// The deep folders whose children were replaced.
    pub rescanned: Vec<NodeId>,
    /// How many children the syncs took out of the tree.
    pub removed: usize,
}

impl Applied {
    /// Whether anything changed: a child added, removed or changed in
    /// place, bytes grown or shrunk, or a folder rescanned. A batch whose
    /// folders listed exactly as the index has them changed nothing.
    pub fn changed_anything(&self) -> bool {
        // Each synced or rescanned folder is in `touched` once; anything
        // more is a child added or changed.
        self.removed > 0
            || !self.rescanned.is_empty()
            || self.touched.len() > self.growth.len()
            || self.growth.iter().any(|&(_, g)| g != 0)
    }
}

/// A folder's whole subtree, as a full scan would read it.
fn scan_folder(path: &Path, excluded: &[PathBuf]) -> Result<Index> {
    let mut opts = ScanOptions::new(path);
    opts.excluded = excluded.to_vec();
    Ok(scan::scan(&opts, &NoProgress, &CancelToken::new())?.index)
}

/// Whether a read failed because the folder is gone (or is no folder now).
fn vanished(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ENOTDIR)
}

/// The folder above `id`, `None` for the root.
fn parent(index: &Index, id: NodeId) -> Option<NodeId> {
    let p = index.node(id).parent;
    (p != u32::MAX).then_some(NodeId(p))
}

/// Read what `batch` asks for from disk, without changing the index: list
/// each shallow folder (its `excluded` entries left out) and scan each
/// folder in it the index doesn't have; scan each deep folder whole. A
/// folder that is gone is replaced by its parent, listed shallow, so the
/// sync detaches it. A folder that can't be read for another reason
/// (permission denied) is left as it is.
pub fn read_batch(index: &Index, batch: &Batch, excluded: &[PathBuf]) -> Listings {
    let fences = Fences::new(excluded);
    let mut out = Listings {
        excluded: excluded.to_vec(),
        ..Listings::default()
    };
    let live_dir = |id: NodeId| index.is_live(id) && index.node(id).is_dir();
    let mut queue: Vec<NodeId> = batch.shallow.clone();
    let mut queued: HashSet<NodeId> = queue.iter().copied().collect();
    for &d in &batch.deep {
        if !live_dir(d) {
            continue;
        }
        let path = index.path(d);
        match scan_folder(&path, excluded) {
            Ok(fresh) => out.rescans.push(Rescan { id: d, path, fresh }),
            Err(GrainError::NotFound(_)) => {
                if let Some(p) = parent(index, d) {
                    if queued.insert(p) {
                        queue.push(p);
                    }
                }
            }
            Err(_) => {}
        }
    }
    while let Some(id) = queue.pop() {
        if !live_dir(id) {
            continue;
        }
        let path = index.path(id);
        match read_dir(&path) {
            Ok(mut entries) => {
                entries.retain(|e| !fences.holds(&path.join(OsStr::from_bytes(&e.name))));
                let subtrees = new_subtrees(index, id, &path, &entries, excluded);
                out.folders.push(Folder {
                    id,
                    path,
                    entries,
                    subtrees,
                });
            }
            Err(e) if vanished(&e) => {
                if let Some(p) = parent(index, id) {
                    if queued.insert(p) {
                        queue.push(p);
                    }
                }
            }
            Err(_) => {}
        }
    }
    out.folders.sort_by_key(|f| f.id);
    out.rescans.sort_by_key(|r| r.id);
    out
}

/// A scan of each folder among `entries` (the listing of `folder`, at
/// `path`) that [`Index::sync_children`] will add: no live child folder of
/// that name and inode. Folders the scan wouldn't read (another volume,
/// dataless) are left out.
fn new_subtrees(
    index: &Index,
    folder: NodeId,
    path: &Path,
    entries: &[RawEntry],
    excluded: &[PathBuf],
) -> HashMap<Vec<u8>, Index> {
    let mut have: HashMap<&[u8], NodeId> = HashMap::new();
    for c in index.children(folder) {
        have.entry(index.name(c)).or_insert(c);
    }
    let own = flags_for(index.root_dev());
    let mut out = HashMap::new();
    for e in entries {
        if e.kind != ObjType::Dir || own(e) & (flags::SKIPPED | flags::DATALESS) != 0 {
            continue;
        }
        let kept = have.get(e.name.as_slice()).is_some_and(|&c| {
            let n = index.node(c);
            n.is_dir() && n.inode == e.inode
        });
        if kept || out.contains_key(&e.name) {
            continue;
        }
        if let Ok(fresh) = scan_folder(&path.join(OsStr::from_bytes(&e.name)), excluded) {
            out.insert(e.name.clone(), fresh);
        }
    }
    out
}

/// Classify `id`'s subtree again: categories, then safety levels.
fn classify_subtree(index: &mut Index, id: NodeId) {
    classify::apply_subtree(index, id);
    safety::apply_subtree(index, id);
}

/// Apply `listings` to `index`: sync each shallow folder
/// ([`Index::sync_children`]) and attach a scan of each folder it adds
/// ([`Index::attach_children`]), then replace each deep folder's children
/// ([`Index::replace_children`]). New subtrees are classified, a synced
/// folder whose project markers came or went is classified again whole,
/// and a rescanned folder is classified again whole; nothing else is.
///
/// A folder no longer live, or no longer at the path it was read at, is
/// skipped (a sync before it replaced it, or another change moved it): its
/// new self was read with its parent. A folder [`apply_listings`] adds but
/// [`read_batch`] didn't scan (or scanned as another folder) is scanned
/// here.
///
/// Errors: [`GrainError::IndexFull`] when the index would exceed its node
/// limit; what was applied before stays applied.
pub fn apply_listings(index: &mut Index, listings: Listings) -> Result<Applied> {
    let mut applied = Applied::default();
    let own = flags_for(index.root_dev());
    let at = |index: &Index, id: NodeId, path: &Path| index.try_path(id).as_deref() == Some(path);
    for mut f in listings.folders {
        if !at(index, f.id, &f.path) {
            continue;
        }
        let before = index.node(f.id).allocated;
        let mut added_dirs: Vec<NodeId> = Vec::new();
        let out = match index.sync_children(f.id, &f.entries, &own) {
            Ok(out) => out,
            Err(e @ GrainError::IndexFull(_)) => return Err(e),
            Err(_) => continue,
        };
        for &d in &out.new_dirs {
            if index.node(d).flags & (flags::SKIPPED | flags::DATALESS) != 0 {
                continue;
            }
            let name = index.name(d).to_vec();
            let path = index.path(d);
            added_dirs.push(d);
            let fresh = match f.subtrees.remove(&name) {
                Some(fresh) => fresh,
                None => match scan_folder(&path, &listings.excluded) {
                    Ok(fresh) => fresh,
                    Err(_) => continue,
                },
            };
            match index.attach_children(d, fresh) {
                Ok(_) => {}
                Err(e @ GrainError::IndexFull(_)) => return Err(e),
                // Read as another folder of that name: read it again.
                Err(_) => {
                    if let Ok(fresh) = scan_folder(&path, &listings.excluded) {
                        if let Err(e @ GrainError::IndexFull(_)) = index.attach_children(d, fresh) {
                            return Err(e);
                        }
                    }
                }
            }
        }
        let markers = out
            .added
            .iter()
            .chain(&out.removed)
            .any(|&c| index.try_name(c).is_some_and(classify::is_marker));
        if markers {
            classify_subtree(index, f.id);
        } else {
            for &a in &out.added {
                classify_subtree(index, a);
            }
        }
        let after = index.node(f.id).allocated;
        let grew = delta(before, after);
        applied.growth.push((f.id, grew));
        let mut rest = grew;
        for d in added_dirs {
            let Some(n) = index.try_node(d) else { continue };
            let size = i64::try_from(n.allocated).unwrap_or(i64::MAX);
            if size != 0 {
                applied.places.push((d, size));
                rest = rest.saturating_sub(size);
            }
        }
        if rest != 0 {
            applied.places.push((f.id, rest));
        }
        applied.touched.push(f.id);
        applied.touched.extend(&out.added);
        applied.touched.extend(&out.changed);
        applied.removed += out.removed.len();
    }
    for r in listings.rescans {
        if !at(index, r.id, &r.path) {
            continue;
        }
        let before = index.node(r.id).allocated;
        match index.replace_children(r.id, r.fresh) {
            Ok(()) => {}
            Err(e @ GrainError::IndexFull(_)) => return Err(e),
            Err(_) => continue,
        }
        classify_subtree(index, r.id);
        let after = index.node(r.id).allocated;
        let grew = delta(before, after);
        applied.growth.push((r.id, grew));
        if grew != 0 {
            applied.places.push((r.id, grew));
        }
        applied.touched.push(r.id);
        applied.rescanned.push(r.id);
    }
    Ok(applied)
}

/// `after - before` as a signed byte count.
fn delta(before: u64, after: u64) -> i64 {
    let signed = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
    signed(after) - signed(before)
}

/// [`read_batch`] then [`apply_listings`], with no lock in between: for
/// tests and the CLI.
pub fn apply_batch(index: &mut Index, batch: &Batch, excluded: &[PathBuf]) -> Result<Applied> {
    let listings = read_batch(index, batch, excluded);
    apply_listings(index, listings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{fsflags, plan_batch, FsChange};
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::fs;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::time::Instant;

    fn scan_with(f: &Fixture, excluded: &[PathBuf]) -> Index {
        let mut opts = ScanOptions::new(f.root());
        opts.excluded = excluded.to_vec();
        let mut ix = scan(&opts, &NoProgress, &CancelToken::new()).unwrap().index;
        crate::classify::apply(&mut ix);
        crate::safety::apply(&mut ix);
        ix
    }

    fn scanned(f: &Fixture) -> Index {
        scan_with(f, &[])
    }

    fn at(ix: &Index, rel: &str, flags: u32) -> FsChange {
        FsChange::new(ix.root_path().join(rel), flags)
    }

    fn find(ix: &Index, rel: &str) -> Option<NodeId> {
        ix.find(&ix.root_path().join(rel))
    }

    fn id(ix: &Index, rel: &str) -> NodeId {
        find(ix, rel).unwrap_or_else(|| panic!("no {rel}"))
    }

    fn root_bytes(ix: &Index) -> u64 {
        ix.node(ix.root()).allocated
    }

    /// Allocated bytes of the file at `p` on disk.
    fn on_disk(p: &Path) -> u64 {
        fs::symlink_metadata(p).unwrap().blocks() * 512
    }

    /// Plan and apply records for `(relative path, flags)`.
    fn run(ix: &mut Index, changes: &[(&str, u32)]) -> Applied {
        let changes: Vec<FsChange> = changes.iter().map(|&(r, fl)| at(ix, r, fl)).collect();
        let batch = plan_batch(ix, &changes, &[], &[]);
        apply_batch(ix, &batch, &[]).unwrap()
    }

    /// The index after the batch has the totals of a fresh scan.
    fn same_as_fresh_scan(ix: &Index, f: &Fixture) {
        let fresh = scanned(f);
        assert_eq!(root_bytes(ix), root_bytes(&fresh));
        assert_eq!(ix.node(ix.root()).logical, fresh.node(fresh.root()).logical);
        let live = ix.ids().filter(|&i| ix.is_live(i)).count();
        assert_eq!(live, fresh.len());
        assert!(ix.validate().is_ok());
    }

    #[test]
    fn a_new_file_appears_after_one_batch() {
        let mut f = Fixture::new();
        f.file("a/x", 100);
        let mut ix = scanned(&f);
        let before = root_bytes(&ix);
        f.file("a/new.bin", 9000);
        let applied = run(&mut ix, &[("a", 0)]);
        let new = id(&ix, "a/new.bin");
        assert_eq!(
            ix.node(new).allocated,
            on_disk(&ix.root_path().join("a/new.bin"))
        );
        assert_eq!(root_bytes(&ix), before + ix.node(new).allocated);
        assert!(applied.touched.contains(&new));
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn an_unchanged_folder_changes_nothing_and_a_removal_does() {
        let mut f = Fixture::new();
        f.file("a/x", 100).file("a/empty", 0);
        let mut ix = scanned(&f);
        let read = |ix: &Index| {
            let batch = plan_batch(ix, &[at(ix, "a", 0)], &[], &[]);
            read_batch(ix, &batch, &[])
        };
        assert!(!read(&ix).would_change(&ix));
        let applied = run(&mut ix, &[("a", 0)]);
        assert!(!applied.changed_anything(), "{applied:?}");
        // A zero-byte file going away moves no bytes, but is a change.
        fs::remove_file(ix.root_path().join("a/empty")).unwrap();
        assert!(read(&ix).would_change(&ix));
        let applied = run(&mut ix, &[("a", 0)]);
        assert_eq!(applied.removed, 1);
        assert!(applied.changed_anything());
        // Same size, new mtime: a change; a new name: a change.
        f.file("a/new", 10);
        assert!(read(&ix).would_change(&ix));
        run(&mut ix, &[("a", 0)]);
        assert!(!read(&ix).would_change(&ix));
        let x = ix.root_path().join("a/x");
        let t = fs::metadata(&x).unwrap().modified().unwrap() + std::time::Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&x)
            .unwrap()
            .set_modified(t)
            .unwrap();
        assert!(read(&ix).would_change(&ix));
    }

    #[test]
    fn a_deleted_folder_disappears_and_root_shrinks() {
        let mut f = Fixture::new();
        f.file("a/b/x", 20_000).file("a/y", 100);
        let mut ix = scanned(&f);
        let b = id(&ix, "a/b");
        let size = ix.node(b).allocated;
        let before = root_bytes(&ix);
        fs::remove_dir_all(ix.root_path().join("a/b")).unwrap();
        run(&mut ix, &[("a", 0)]);
        assert!(find(&ix, "a/b").is_none());
        assert!(!ix.is_live(b));
        assert_eq!(root_bytes(&ix), before - size);
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn a_new_subtree_is_scanned_in_full() {
        let mut f = Fixture::new();
        f.file("x", 100);
        let mut ix = scanned(&f);
        f.file("a/b/c/file", 12_000);
        let applied = run(&mut ix, &[("", 0)]);
        let file = id(&ix, "a/b/c/file");
        assert!(ix.node(file).allocated > 0);
        assert_eq!(ix.node(id(&ix, "a")).allocated, ix.node(file).allocated);
        assert!(applied.touched.contains(&id(&ix, "a")));
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn rename_within_a_folder_keeps_total() {
        let mut f = Fixture::new();
        f.file("d/old.bin", 30_000).file("d/keep", 100);
        let mut ix = scanned(&f);
        let keep = id(&ix, "d/keep");
        let before = root_bytes(&ix);
        let root = ix.root_path();
        fs::rename(root.join("d/old.bin"), root.join("d/new.bin")).unwrap();
        let applied = run(&mut ix, &[("d", 0)]);
        assert!(find(&ix, "d/old.bin").is_none());
        assert!(find(&ix, "d/new.bin").is_some());
        assert_eq!(root_bytes(&ix), before);
        assert_eq!(id(&ix, "d/keep"), keep);
        assert_eq!(applied.growth, vec![(id(&ix, "d"), 0)]);
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn must_scan_sub_dirs_rescans_deep() {
        let mut f = Fixture::new();
        f.file("a/b/x", 100).file("z", 100);
        let mut ix = scanned(&f);
        let a = id(&ix, "a");
        let z = id(&ix, "z");
        f.file("a/b/y", 5000).file("a/c/w", 7000);
        let applied = run(&mut ix, &[("a", fsflags::MUST_SCAN_SUB_DIRS)]);
        assert_eq!(applied.rescanned, vec![a]);
        assert_eq!(id(&ix, "a"), a);
        assert_eq!(id(&ix, "z"), z);
        assert!(find(&ix, "a/b/y").is_some());
        assert!(find(&ix, "a/c/w").is_some());
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn excluded_and_ignored_paths_change_nothing() {
        let mut f = Fixture::new();
        f.file("keep/x", 100)
            .file("own/z", 100)
            .file("cache/y", 100);
        let root = fs::canonicalize(f.root()).unwrap();
        let excluded = vec![root.join("own")];
        let ignored = vec![root.join("cache")];
        let mut ix = scan_with(&f, &excluded);
        assert!(find(&ix, "own").is_none());
        let before = (root_bytes(&ix), ix.len());
        f.file("own/new", 50_000).file("cache/new", 50_000);
        let batch = plan_batch(
            &ix,
            &[
                at(&ix, "own", 0),
                at(&ix, "own/new", 0),
                at(&ix, "cache", fsflags::MUST_SCAN_SUB_DIRS),
            ],
            &excluded,
            &ignored,
        );
        assert_eq!(batch, Batch::default());
        let applied = apply_batch(&mut ix, &batch, &excluded).unwrap();
        assert_eq!(applied, Applied::default());
        assert_eq!((root_bytes(&ix), ix.len()), before);

        // A sync of the root lists the excluded folder but leaves it out.
        let batch = plan_batch(&ix, &[at(&ix, "", 0)], &excluded, &ignored);
        let applied = apply_batch(&mut ix, &batch, &excluded).unwrap();
        assert!(find(&ix, "own").is_none());
        assert_eq!(applied.growth, vec![(ix.root(), 0)]);
        assert_eq!(ix.len(), before.1);
    }

    #[test]
    fn a_burst_of_50k_files_applies_as_one_deep_rescan() {
        let mut f = Fixture::new();
        f.file("other/x", 100).dir("burst");
        let mut ix = scanned(&f);
        let other = root_bytes(&ix);
        f.many_files("burst", 50_000, 10);
        let changes: Vec<FsChange> = (0..50_000)
            .map(|i| at(&ix, &format!("burst/f{i:06}"), 0))
            .collect();
        let burst = id(&ix, "burst");
        let started = Instant::now();
        let batch = plan_batch(&ix, &changes, &[], &[]);
        assert_eq!(batch.deep, vec![burst]);
        assert!(batch.shallow.is_empty());
        let applied = apply_batch(&mut ix, &batch, &[]).unwrap();
        let took = started.elapsed();
        assert!(took.as_secs_f64() < 2.0, "took {took:?}");
        assert_eq!(applied.rescanned, vec![burst]);
        assert_eq!(ix.children(burst).count(), 50_000);
        let each = on_disk(&ix.root_path().join("burst/f000000"));
        assert_eq!(root_bytes(&ix), other + 50_000 * each);
        assert_eq!(applied.growth, vec![(burst, (50_000 * each) as i64)]);
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn a_vanished_folder_is_detached() {
        let mut f = Fixture::new();
        f.file("a/b/x", 20_000).file("a/y", 100);
        let mut ix = scanned(&f);
        let (a, b) = (id(&ix, "a"), id(&ix, "a/b"));
        let size = ix.node(b).allocated;
        let before = root_bytes(&ix);
        // Planned while `a/b` was there, read after it went.
        let batch = plan_batch(&ix, &[at(&ix, "a/b", 0)], &[], &[]);
        assert_eq!(batch.shallow, vec![b]);
        fs::remove_dir_all(ix.root_path().join("a/b")).unwrap();
        let applied = apply_batch(&mut ix, &batch, &[]).unwrap();
        assert!(!ix.is_live(b));
        assert_eq!(root_bytes(&ix), before - size);
        assert_eq!(applied.growth, vec![(a, -(size as i64))]);

        // The same for a deep folder.
        f.file("a/c/z", 30_000);
        let mut ix = scanned(&f);
        let (a, c) = (id(&ix, "a"), id(&ix, "a/c"));
        let batch = plan_batch(
            &ix,
            &[at(&ix, "a/c", fsflags::MUST_SCAN_SUB_DIRS)],
            &[],
            &[],
        );
        assert_eq!(batch.deep, vec![c]);
        fs::remove_dir_all(ix.root_path().join("a/c")).unwrap();
        let applied = apply_batch(&mut ix, &batch, &[]).unwrap();
        assert!(!ix.is_live(c));
        assert!(applied.rescanned.is_empty());
        assert_eq!(applied.growth.len(), 1);
        assert_eq!(applied.growth[0].0, a);
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn growth_reports_allocated_delta_per_folder() {
        let mut f = Fixture::new();
        f.file("a/x", 100).file("b/y", 40_000).file("c/z", 100);
        let mut ix = scanned(&f);
        let (a, b) = (id(&ix, "a"), id(&ix, "b"));
        let gone = ix.node(id(&ix, "b/y")).allocated;
        f.file("a/new", 70_000);
        fs::remove_file(ix.root_path().join("b/y")).unwrap();
        let applied = run(&mut ix, &[("b", 0), ("a", 0)]);
        let grew = on_disk(&ix.root_path().join("a/new"));
        assert_eq!(applied.growth, vec![(a, grew as i64), (b, -(gone as i64))]);
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn places_give_a_new_subfolder_its_own_growth() {
        // On-screen finding F2: a new folder's bytes were the synced
        // folder's (the home), so the home took the alert.
        let mut f = Fixture::new();
        f.file("home/old/x", 100);
        let mut ix = scanned(&f);
        let home = id(&ix, "home");
        f.file("home/new-folder/big.bin", 90_000)
            .file("home/new-folder/inner/more.bin", 30_000)
            .file("home/loose.bin", 20_000);
        let applied = run(&mut ix, &[("home", 0)]);
        let new_folder = id(&ix, "home/new-folder");
        let in_new = ix.node(new_folder).allocated as i64;
        let loose = on_disk(&ix.root_path().join("home/loose.bin")) as i64;
        assert_eq!(applied.growth, vec![(home, in_new + loose)]);
        assert_eq!(applied.places, vec![(new_folder, in_new), (home, loose)]);
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn a_folder_replaced_by_a_new_one_is_scanned_again() {
        let mut f = Fixture::new();
        f.file("a/b/x", 20_000);
        let mut ix = scanned(&f);
        let b = id(&ix, "a/b");
        fs::remove_dir_all(ix.root_path().join("a/b")).unwrap();
        f.file("a/b/other", 5000).file("a/b/sub/deeper", 3000);
        // Both the parent and the folder itself changed.
        run(&mut ix, &[("a", 0), ("a/b", 0)]);
        assert!(!ix.is_live(b));
        assert!(find(&ix, "a/b/sub/deeper").is_some());
        assert!(find(&ix, "a/b/x").is_none());
        same_as_fresh_scan(&ix, &f);
    }

    #[test]
    fn a_new_project_marker_reclassifies_its_folder() {
        let mut f = Fixture::new();
        f.file("code/app/src/main.rs", 100)
            .file("code/app/target/debug/big", 50_000);
        let mut ix = scanned(&f);
        let target = id(&ix, "code/app/target");
        let before = ix.node(target).category;
        f.file("code/app/Cargo.toml", 10);
        run(&mut ix, &[("code/app", 0)]);
        let fresh = scanned(&f);
        let fresh_target = id(&fresh, "code/app/target");
        // The marker made `target` a build folder.
        assert_ne!(before, fresh.node(fresh_target).category);
        assert_eq!(ix.node(target).category, fresh.node(fresh_target).category);
        assert_eq!(ix.node(target).safety, fresh.node(fresh_target).safety);
    }
}
