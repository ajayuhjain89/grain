//! Duplicate folders (spec §A4): two folders whose full contents are
//! identical, counting **everything** inside: hidden files, `.git`,
//! dependencies, build output and files below the minimum size. Nothing the
//! file pass leaves out is skipped here, so a copy with one more (unpushed)
//! commit object never matches.
//!
//! 1. **Shapes**, in one pass from the leaves up: for every folder, a
//!    BLAKE3 over its sorted children (name, kind, size; a sub-folder's own
//!    shape), with its file count, entry count and logical bytes. Two
//!    folders with equal shapes have the same relative paths, kinds and
//!    sizes all the way down (stricter than the spec's (total bytes, file
//!    count, sorted names) pre-match, and still cheap). A folder with
//!    anything unscanned or not downloaded inside can't be checked and
//!    takes no part.
//! 2. **Candidates**: folders in the user's areas (as for files: below home
//!    or `/Users/Shared`, outside `~/Library`, no hidden component, not a
//!    dependency, build or git part, not managed, not excluded) with at
//!    least 2 files and `allocated >= min_size`; whole packages there too
//!    (never anything inside one), and whole `.app` copies in
//!    `/Applications`. A folder in iCloud Drive, a protected one, or one
//!    holding anything protected or managed is only ever a keeper.
//! 3. **Content**: only folders whose shapes collide are read. Every file
//!    inside is hashed in full (hash cache first, keys from `lstat` as in
//!    the file pass); a symlink counts by its target. The fingerprint is a
//!    BLAKE3 over the sorted (relative path, kind, size, content hash) list.
//!    A folder with a file that changed, vanished or can't be read drops
//!    out of this run.
//!    Before any file is read, each colliding folder is walked **on disk**
//!    (`lstat` only, never following a symlink, see [`tree_unchanged`]):
//!    a copy whose tree on disk differs from the index in any entry (name,
//!    kind, size, mtime, inode, at any depth) drops out of this run, so a
//!    stale index never makes two folders that differ on disk a match. The
//!    same walk runs again before a trash (`plan::check_plan`).
//! 4. **Outermost only**: shape buckets are checked biggest first, and a
//!    folder inside a folder already in a group is left out, so only the
//!    outermost pair is reported; [`subtract_folder_members`] then drops
//!    the file groups that lie wholly inside reported copies.

use super::cache::{CacheKey, HashCache};
use super::find::{run_jobs, FileGroup, Job, Kind, Reads};
use super::hash::Digest;
use super::scope::{
    in_icloud_drive, in_user_area, is_build_output, is_protected, DupeScope, Role, OUT_FLAGS,
};
use crate::classify::ProjectPart;
use crate::index::{flags, Index, NodeId};
use crate::safety::{Protection, Safety};
use crate::scan::attrs::ObjType;
use crate::scan::CancelToken;
use std::collections::{HashMap, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Where whole `.app` copies are compared.
const APPLICATIONS: &str = "/Applications/";

/// The most entries a folder copy's tree may hold to be walked on disk. A
/// bigger copy is never matched (and never trashed): it can't be checked
/// again quickly before a move.
pub const TREE_MAX: usize = 100_000;

/// Folders (or whole packages) whose full contents are identical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderGroup {
    /// BLAKE3 over the sorted (relative path, kind, size, content hash) list.
    pub fingerprint: Digest,
    /// Logical bytes of one copy.
    pub bytes: u64,
    /// The copies that may be kept or removed, in id order.
    pub copies: Vec<NodeId>,
    /// Copies that hold something protected or managed, are protected
    /// themselves or sit in iCloud Drive: only ever kept, in id order.
    pub keeper_only: Vec<NodeId>,
}

/// What a folder holds, from the leaves up.
#[derive(Debug, Clone, Copy)]
struct Shape {
    digest: Digest,
    /// Regular files at any depth.
    files: u64,
    /// Entries of any kind at any depth.
    entries: u64,
    /// Logical bytes at any depth.
    bytes: u64,
    /// Something inside wasn't scanned or isn't on disk: can't be checked.
    unknown: bool,
    /// Something inside is protected or managed.
    locked: bool,
}

/// The kind byte hashed for an entry.
fn kind_byte(index: &Index, id: NodeId) -> u8 {
    match index.node(id).obj_type() {
        ObjType::File => b'f',
        ObjType::Dir => b'd',
        ObjType::Symlink => b'l',
        ObjType::Other => b'o',
    }
}

/// Whether `id` is protected or managed, so a folder holding it may only be
/// kept. Inside a package every node is stored as Protected just for being
/// there (safety's "never act inside a package"), which says nothing about
/// removing the package whole, so only the `PROTECTED` flag counts there.
fn is_locked(index: &Index, id: NodeId) -> bool {
    let n = index.node(id);
    n.has(flags::PROTECTED)
        || (!n.has(flags::IN_PACKAGE)
            && matches!(
                Safety::from_u8(n.safety),
                Some(Safety::Protected | Safety::Managed)
            ))
}

/// Every live folder's [`Shape`] that may be a candidate, keyed by id. Each
/// folder is worked out once from its children's shapes (children have
/// higher ids than their parent), and a child's shape is dropped once its
/// parent has used it, unless the child is kept as a candidate.
fn shapes(
    index: &Index,
    cancel: &CancelToken,
    mut keep: impl FnMut(NodeId, &Shape) -> bool,
) -> HashMap<NodeId, Shape> {
    let mut work: HashMap<NodeId, Shape> = HashMap::new();
    let mut kept: HashMap<NodeId, Shape> = HashMap::new();
    let mut entries: Vec<(&[u8], u8, u64, Digest)> = Vec::new();
    for id in index.ids().collect::<Vec<_>>().into_iter().rev() {
        if super::stop_at(id, cancel) {
            return HashMap::new();
        }
        let n = index.node(id);
        if !n.is_dir() || !index.is_live(id) {
            continue;
        }
        let mut shape = Shape {
            digest: [0; 32],
            files: 0,
            entries: 0,
            bytes: 0,
            unknown: n.has(flags::SKIPPED) || n.has(flags::DATALESS),
            locked: is_locked(index, id),
        };
        entries.clear();
        for c in index.children(id) {
            let cn = index.node(c);
            shape.entries += 1;
            shape.locked |= is_locked(index, c);
            if cn.is_dir() {
                match work.remove(&c) {
                    Some(sub) => {
                        shape.files += sub.files;
                        shape.entries += sub.entries;
                        shape.bytes += sub.bytes;
                        shape.unknown |= sub.unknown;
                        shape.locked |= sub.locked;
                        entries.push((index.name(c), b'd', sub.bytes, sub.digest));
                    }
                    None => shape.unknown = true,
                }
            } else {
                if cn.is_file() {
                    shape.files += 1;
                }
                shape.unknown |= cn.has(flags::SKIPPED) || cn.has(flags::DATALESS);
                shape.bytes += cn.logical;
                entries.push((index.name(c), kind_byte(index, c), cn.logical, [0; 32]));
            }
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
        let mut h = blake3::Hasher::new();
        for (name, kind, size, sub) in &entries {
            h.update(&(name.len() as u64).to_le_bytes());
            h.update(name);
            h.update(&[*kind]);
            h.update(&size.to_le_bytes());
            h.update(sub);
        }
        shape.digest = *h.finalize().as_bytes();
        if keep(id, &shape) {
            kept.insert(id, shape);
        }
        work.insert(id, shape);
    }
    kept
}

/// Whether the folder `id` at `path` may be compared, and how: see the
/// module docs. Folders inside packages never; a package only whole.
fn folder_role(
    index: &Index,
    id: NodeId,
    path: &str,
    scope: &DupeScope,
    protection: &Protection,
    excluded: &HashSet<NodeId>,
    shape: &Shape,
) -> Option<Role> {
    let n = index.node(id);
    let home = scope.home();
    let icloud = in_icloud_drive(path, home);
    let app = n.has(flags::PACKAGE)
        && path.starts_with(APPLICATIONS)
        && path.to_ascii_lowercase().ends_with(".app");
    if !icloud && !app && !in_user_area(path, home) {
        return None;
    }
    if !excluded.is_empty() && index.lineage(id).iter().any(|a| excluded.contains(a)) {
        return None;
    }
    let keeper = icloud || shape.locked || is_protected(index, id, path, protection);
    Some(if keeper {
        Role::KeeperOnly
    } else {
        Role::Candidate
    })
}

/// One entry of a folder's listing, for its fingerprint.
struct Entry {
    rel: Vec<u8>,
    kind: u8,
    size: u64,
    /// Index into the bucket's files, for a regular file.
    file: Option<usize>,
    /// The link target's hash, for a symlink.
    link: Digest,
}

/// One file to hash, shared by every name for it (`(dev, inode)`).
struct Hashed {
    path: PathBuf,
    size: u64,
    key: CacheKey,
    partial: bool,
    full: Option<Digest>,
}

/// Find groups of identical folders (see the module docs). `path_of` gives
/// a node's path on disk; `dev` is the device used in cache keys (the same
/// one the file pass uses).
pub fn find_folders(
    index: &Index,
    scope: &DupeScope,
    path_of: &dyn Fn(NodeId) -> PathBuf,
    dev: u64,
    cache: &mut HashCache,
    cancel: &CancelToken,
) -> Vec<FolderGroup> {
    let protection = Protection::for_home(Some(scope.home()));
    let excluded: HashSet<NodeId> = scope
        .excluded
        .iter()
        .filter_map(|p| index.find(p))
        .collect();
    let mut roles: HashMap<NodeId, Role> = HashMap::new();
    let shapes = shapes(index, cancel, |id, shape| {
        let n = index.node(id);
        if shape.unknown
            || shape.files < 2
            || n.allocated < scope.min_size
            || n.flags & OUT_FLAGS != 0
            || Safety::from_u8(n.safety) == Some(Safety::Managed)
            || !matches!(
                ProjectPart::from_u8(n.part),
                None | Some(ProjectPart::Source)
            )
            || id == index.root()
        {
            return false;
        }
        if is_build_output(index, id) {
            return false;
        }
        let path = index.display_path(id);
        match folder_role(index, id, &path, scope, &protection, &excluded, shape) {
            Some(role) => {
                roles.insert(id, role);
                true
            }
            None => false,
        }
    });

    // Folders with the same shape, biggest first: an outer folder always
    // comes before the folders inside it (more bytes, or as many bytes and
    // more entries).
    let mut buckets: HashMap<(u64, u64, Digest), Vec<NodeId>> = HashMap::new();
    for (&id, s) in &shapes {
        buckets
            .entry((s.bytes, s.files, s.digest))
            .or_default()
            .push(id);
    }
    let mut buckets: Vec<(u64, u64, Vec<NodeId>)> = buckets
        .into_iter()
        .filter(|(_, v)| v.len() >= 2)
        .map(|((bytes, _, _), mut v)| {
            v.sort_unstable();
            (bytes, shapes[&v[0]].entries, v)
        })
        .collect();
    buckets.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));

    let mut groups = Vec::new();
    let mut taken: HashSet<NodeId> = HashSet::new();
    for (bytes, _, members) in buckets {
        if cancel.is_cancelled() {
            break;
        }
        let members: Vec<NodeId> = members
            .into_iter()
            .filter(|&id| !index.lineage(id).iter().any(|a| taken.contains(a)))
            .collect();
        if !viable(&members, &roles) {
            continue;
        }
        let prints = fingerprints(index, &members, path_of, dev, cache, cancel);
        let mut by: HashMap<Digest, Vec<NodeId>> = HashMap::new();
        for (id, print) in members.iter().zip(prints) {
            if let Some(p) = print {
                by.entry(p).or_default().push(*id);
            }
        }
        let mut found: Vec<(Digest, Vec<NodeId>)> = by.into_iter().collect();
        found.sort_unstable();
        for (fingerprint, ids) in found {
            if !viable(&ids, &roles) {
                continue;
            }
            taken.extend(ids.iter().copied());
            let (copies, keeper_only) =
                ids.into_iter().partition(|id| roles[id] == Role::Candidate);
            groups.push(FolderGroup {
                fingerprint,
                bytes,
                copies,
                keeper_only,
            });
        }
    }
    groups.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then(a.fingerprint.cmp(&b.fingerprint))
    });
    groups
}

/// At least two folders and one that may be removed.
fn viable(ids: &[NodeId], roles: &HashMap<NodeId, Role>) -> bool {
    ids.len() >= 2 && ids.iter().any(|id| roles.get(id) == Some(&Role::Candidate))
}

/// One entry of a folder copy's tree, as compared on disk and in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TreeEntry {
    rel: Vec<u8>,
    kind: u8,
    /// Logical bytes of a file or a symlink; 0 for anything else.
    size: u64,
    mtime: i64,
    inode: u64,
}

/// The tree below `root` on disk, sorted by relative path: `lstat` only, no
/// symlink followed, no other volume entered. `None` when anything can't be
/// read, the tree holds more than `max` entries, or `cancel` fires.
fn disk_tree(root: &Path, max: usize, cancel: &CancelToken) -> Option<Vec<TreeEntry>> {
    let dev = std::fs::symlink_metadata(root).ok()?.dev();
    let mut out: Vec<TreeEntry> = Vec::new();
    let mut stack: Vec<(PathBuf, Vec<u8>)> = vec![(root.to_path_buf(), Vec::new())];
    while let Some((dir, rel)) = stack.pop() {
        if cancel.is_cancelled() {
            return None;
        }
        for e in std::fs::read_dir(&dir).ok()? {
            let e = e.ok()?;
            // `DirEntry::metadata` doesn't follow a symlink.
            let m = e.metadata().ok()?;
            if m.dev() != dev {
                return None;
            }
            let ft = m.file_type();
            let kind = if ft.is_file() {
                b'f'
            } else if ft.is_dir() {
                b'd'
            } else if ft.is_symlink() {
                b'l'
            } else {
                b'o'
            };
            let mut sub = rel.clone();
            if !sub.is_empty() {
                sub.push(b'/');
            }
            sub.extend_from_slice(e.file_name().as_bytes());
            if kind == b'd' {
                stack.push((e.path(), sub.clone()));
            }
            out.push(TreeEntry {
                rel: sub,
                kind,
                size: if matches!(kind, b'f' | b'l') {
                    m.size()
                } else {
                    0
                },
                mtime: m.mtime(),
                inode: m.ino(),
            });
            if out.len() > max || (out.len().is_multiple_of(1024) && cancel.is_cancelled()) {
                return None;
            }
        }
    }
    out.sort_unstable_by(|a, b| a.rel.cmp(&b.rel));
    Some(out)
}

/// The tree below `folder` as the index has it, sorted like [`disk_tree`].
/// `None` past `max` entries, or when something inside wasn't scanned or
/// isn't on disk.
fn index_tree(index: &Index, folder: NodeId, max: usize) -> Option<Vec<TreeEntry>> {
    let mut out = Vec::new();
    for (rel, id) in listing(index, folder) {
        let n = index.node(id);
        if n.has(flags::SKIPPED) || n.has(flags::DATALESS) {
            return None;
        }
        let kind = kind_byte(index, id);
        out.push(TreeEntry {
            rel,
            kind,
            size: if matches!(kind, b'f' | b'l') {
                n.logical
            } else {
                0
            },
            mtime: n.mtime,
            inode: n.inode,
        });
        if out.len() > max {
            return None;
        }
    }
    Some(out)
}

/// Whether the folder `folder`, at `path` on disk, is still exactly what the
/// index says, all the way down: the folder itself (inode, mtime) and every
/// entry inside (relative path, kind, size, mtime, inode), walked on disk
/// with `lstat` and never through a symlink. False when it differs, can't be
/// read, holds more than [`TREE_MAX`] entries, or `cancel` fires: such a
/// copy is never matched or trashed. A file's content is not read: an edit
/// moves its mtime.
pub fn tree_unchanged(index: &Index, folder: NodeId, path: &Path, cancel: &CancelToken) -> bool {
    let n = index.node(folder);
    let Ok(top) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !top.is_dir() || top.ino() != n.inode || top.mtime() != n.mtime {
        return false;
    }
    let Some(known) = index_tree(index, folder, TREE_MAX) else {
        return false;
    };
    disk_tree(path, TREE_MAX, cancel).is_some_and(|now| now == known)
}

/// Every live entry below `folder`, with its path relative to it.
fn listing(index: &Index, folder: NodeId) -> Vec<(Vec<u8>, NodeId)> {
    let mut out = Vec::new();
    let mut stack: Vec<(Vec<u8>, NodeId)> = index
        .children(folder)
        .filter(|&c| index.is_live(c))
        .map(|c| (index.name(c).to_vec(), c))
        .collect();
    while let Some((rel, id)) = stack.pop() {
        if index.node(id).is_dir() {
            for c in index.children(id).filter(|&c| index.is_live(c)) {
                let mut sub = rel.clone();
                sub.push(b'/');
                sub.extend_from_slice(index.name(c));
                stack.push((sub, c));
            }
        }
        out.push((rel, id));
    }
    out.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The content fingerprint of each of `folders`, `None` for one that
/// changed, couldn't be read or was cancelled.
fn fingerprints(
    index: &Index,
    folders: &[NodeId],
    path_of: &dyn Fn(NodeId) -> PathBuf,
    dev: u64,
    cache: &mut HashCache,
    cancel: &CancelToken,
) -> Vec<Option<Digest>> {
    let mut files: Vec<Hashed> = Vec::new();
    let mut by_inode: HashMap<(u64, u64), usize> = HashMap::new();
    let mut lists: Vec<Option<Vec<Entry>>> = Vec::new();
    // The folder that first named each file, and the folders that share a
    // file with another one (hard links: one file, never a duplicate pair).
    let mut owner: Vec<usize> = Vec::new();
    let mut shared = vec![false; folders.len()];
    for (fi, &folder) in folders.iter().enumerate() {
        // The tree on disk must be the one the index lists (see the module
        // docs): a stale index never makes a match.
        if !tree_unchanged(index, folder, &path_of(folder), cancel) {
            lists.push(None);
            continue;
        }
        let mut list = Some(Vec::new());
        for (rel, id) in listing(index, folder) {
            let n = index.node(id);
            let kind = kind_byte(index, id);
            let mut entry = Entry {
                rel,
                kind,
                size: if n.is_dir() { 0 } else { n.logical },
                file: None,
                link: [0; 32],
            };
            match n.obj_type() {
                ObjType::Dir => {}
                ObjType::File => {
                    let path = path_of(id);
                    let ok = std::fs::symlink_metadata(&path).ok().filter(|m| {
                        m.file_type().is_file()
                            && !super::hash::is_dataless(m)
                            && m.size() == n.logical
                            && m.mtime() == n.mtime
                            && m.ino() == n.inode
                    });
                    let Some(meta) = ok else {
                        list = None;
                        break;
                    };
                    let slot = *by_inode.entry((meta.dev(), meta.ino())).or_insert_with(|| {
                        files.push(Hashed {
                            path,
                            size: n.logical,
                            key: CacheKey::of(dev, &meta),
                            partial: false,
                            full: None,
                        });
                        owner.push(fi);
                        files.len() - 1
                    });
                    if owner[slot] != fi {
                        shared[fi] = true;
                        shared[owner[slot]] = true;
                    }
                    entry.file = Some(slot);
                }
                ObjType::Symlink => match std::fs::read_link(path_of(id)) {
                    Ok(target) => {
                        entry.link = *blake3::hash(target.as_os_str().as_bytes()).as_bytes();
                    }
                    Err(_) => {
                        list = None;
                        break;
                    }
                },
                // Sockets, pipes, devices: compared by name and kind only.
                ObjType::Other => {}
            }
            if let Some(l) = list.as_mut() {
                l.push(entry);
            }
        }
        lists.push(list);
    }

    // Cache first, then the partial digests the cache needs before it takes
    // a full one, then the full digests.
    for f in files.iter_mut() {
        if let Some((_, full)) = cache.get(&f.key) {
            f.partial = true;
            f.full = full;
        }
    }
    let reads = Reads::default();
    let jobs: Vec<Job> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.partial)
        .map(|(i, f)| Job {
            file: i,
            path: f.path.clone(),
            kind: Kind::Partial(f.size),
        })
        .collect();
    let mut failed: HashSet<usize> = HashSet::new();
    run_jobs(&jobs, cancel, &reads, |j, r| {
        let i = jobs[j].file;
        match r {
            Ok(Some(d)) => {
                cache.put_partial(files[i].key, d);
                files[i].partial = true;
            }
            _ => {
                failed.insert(i);
            }
        }
    });
    let jobs: Vec<Job> = files
        .iter()
        .enumerate()
        .filter(|(i, f)| f.partial && f.full.is_none() && !failed.contains(i))
        .map(|(i, f)| Job {
            file: i,
            path: f.path.clone(),
            kind: Kind::Full,
        })
        .collect();
    run_jobs(&jobs, cancel, &reads, |j, r| {
        let i = jobs[j].file;
        if let Ok(Some(d)) = r {
            files[i].full = Some(d);
            cache.put_full(files[i].key, d);
        }
    });
    if cancel.is_cancelled() {
        return vec![None; folders.len()];
    }

    lists
        .into_iter()
        .zip(shared)
        .map(|(list, shared)| {
            let list = list.filter(|_| !shared)?;
            let mut h = blake3::Hasher::new();
            for e in &list {
                let content = match e.file {
                    Some(i) => files[i].full?,
                    None => e.link,
                };
                h.update(&(e.rel.len() as u64).to_le_bytes());
                h.update(&e.rel);
                h.update(&[e.kind]);
                h.update(&e.size.to_le_bytes());
                h.update(&content);
            }
            Some(*h.finalize().as_bytes())
        })
        .collect()
}

/// Drop from `files` every group whose copies (removable and keeper-only)
/// all lie inside copies of `folders`: the folder group already shows them.
pub fn subtract_folder_members(files: &mut Vec<FileGroup>, folders: &[FolderGroup], index: &Index) {
    let inside: HashSet<NodeId> = folders
        .iter()
        .flat_map(|g| g.copies.iter().chain(&g.keeper_only).copied())
        .collect();
    if inside.is_empty() {
        return;
    }
    let covered =
        |id: NodeId| index.is_live(id) && index.lineage(id).iter().any(|a| inside.contains(a));
    files.retain(|g| !g.copies.iter().chain(&g.keeper_only).all(|&id| covered(id)));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::dupes::find::find_files;
    use crate::dupes::scope::candidates;
    use crate::scan::{scan, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use crate::{classify, safety};
    use std::os::unix::fs::MetadataExt;

    /// A scanned fixture classified with its root as the home folder, and a
    /// scope over it with a 100 KB minimum.
    pub(crate) fn world(fx: &Fixture) -> (Index, DupeScope) {
        let mut index = scan(
            &ScanOptions::new(fx.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("scan")
        .index;
        let home = index.display_path(index.root());
        classify::apply_with_home(&mut index, Some(&home));
        safety::apply_with_home(&mut index, Some(&home));
        let scope = DupeScope {
            home,
            min_size: 100_000,
            excluded: Vec::new(),
            screenshot_dir: None,
        };
        (index, scope)
    }

    pub(crate) fn dev(fx: &Fixture) -> u64 {
        std::fs::metadata(fx.root()).unwrap().dev()
    }

    pub(crate) fn at(index: &Index, rel: &str) -> NodeId {
        index
            .find(&index.root_path().join(rel))
            .unwrap_or_else(|| panic!("no node {rel}"))
    }

    pub(crate) fn write(fx: &Fixture, rel: &str, bytes: &[u8]) {
        let p = fx.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    /// `len` bytes that differ for each `seed`.
    pub(crate) fn bytes(seed: u8, len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    pub(crate) fn folders(fx: &Fixture, index: &Index, scope: &DupeScope) -> Vec<FolderGroup> {
        let mut cache = HashCache::default();
        let path_of = |id: NodeId| index.path(id);
        find_folders(
            index,
            scope,
            &path_of,
            dev(fx),
            &mut cache,
            &CancelToken::new(),
        )
    }

    fn sorted(mut v: Vec<NodeId>) -> Vec<NodeId> {
        v.sort();
        v
    }

    /// Write the same tree under each of `roots`.
    fn tree(fx: &Fixture, roots: &[&str], files: &[(&str, Vec<u8>)]) {
        for root in roots {
            for (rel, data) in files {
                write(fx, &format!("{root}/{rel}"), data);
            }
        }
    }

    #[test]
    fn identical_trees_are_a_folder_group() {
        let fx = Fixture::new();
        tree(
            &fx,
            &["A", "B"],
            &[
                ("x.bin", bytes(1, 200_000)),
                ("sub/y.bin", bytes(2, 300_000)),
            ],
        );
        write(&fx, "C/x.bin", &bytes(1, 200_000));
        write(&fx, "C/sub/y.bin", &bytes(3, 300_000));
        let (index, scope) = world(&fx);
        let found = folders(&fx, &index, &scope);
        assert_eq!(found.len(), 1, "{found:?}");
        let g = &found[0];
        assert_eq!(g.copies, sorted(vec![at(&index, "A"), at(&index, "B")]));
        assert!(g.keeper_only.is_empty());
        assert_eq!(g.bytes, 500_000);
        assert_ne!(g.fingerprint, [0; 32]);
    }

    #[test]
    fn a_different_dot_git_breaks_the_match() {
        let fx = Fixture::new();
        let files = [
            ("src/main.rs", bytes(1, 200_000)),
            ("Cargo.toml", b"[package]\n".to_vec()),
            (".git/HEAD", b"ref: refs/heads/main\n".to_vec()),
            (".git/objects/ab/cdef01", b"commit one".to_vec()),
        ];
        tree(&fx, &["blog", "blog-copy"], &files);
        // One extra (unpushed) commit object in the copy.
        write(&fx, "blog-copy/.git/objects/12/345678", b"commit two");
        let (index, scope) = world(&fx);
        assert!(folders(&fx, &index, &scope).is_empty());

        // Same names and sizes, but a ref points elsewhere: still no group.
        let fx = Fixture::new();
        tree(&fx, &["blog", "blog-copy"], &files);
        write(&fx, "blog/.git/refs/heads/main", b"aaaa");
        write(&fx, "blog-copy/.git/refs/heads/main", b"bbbb");
        let (index, scope) = world(&fx);
        assert!(folders(&fx, &index, &scope).is_empty());

        // Everything equal: the two projects are duplicate folders.
        let fx = Fixture::new();
        tree(&fx, &["blog", "blog-copy"], &files);
        let (index, scope) = world(&fx);
        let found = folders(&fx, &index, &scope);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].copies,
            sorted(vec![at(&index, "blog"), at(&index, "blog-copy")])
        );
    }

    #[test]
    fn hidden_and_small_files_count() {
        let big = [("a.bin", bytes(1, 150_000)), ("b.bin", bytes(2, 150_000))];
        // A hidden file of the same size but other content.
        let fx = Fixture::new();
        tree(&fx, &["A", "B"], &big);
        write(&fx, "A/.env", b"KEY=1");
        write(&fx, "B/.env", b"KEY=2");
        let (index, scope) = world(&fx);
        assert!(folders(&fx, &index, &scope).is_empty());

        // A tiny file far below the minimum size, other content.
        let fx = Fixture::new();
        tree(&fx, &["A", "B"], &big);
        write(&fx, "A/notes.txt", b"a");
        write(&fx, "B/notes.txt", b"b");
        let (index, scope) = world(&fx);
        assert!(folders(&fx, &index, &scope).is_empty());

        // A hidden file only one copy has.
        let fx = Fixture::new();
        tree(&fx, &["A", "B"], &big);
        write(&fx, "B/.DS_Store", b"x");
        let (index, scope) = world(&fx);
        assert!(folders(&fx, &index, &scope).is_empty());

        // Equal hidden and small files: a group.
        let fx = Fixture::new();
        tree(&fx, &["A", "B"], &big);
        tree(
            &fx,
            &["A", "B"],
            &[(".env", b"KEY=1".to_vec()), ("n.txt", b"a".to_vec())],
        );
        let (index, scope) = world(&fx);
        assert_eq!(folders(&fx, &index, &scope).len(), 1);
    }

    #[test]
    fn a_file_added_deep_in_a_copy_after_the_scan_breaks_the_folder_group() {
        let files = [
            ("src/a/b/c/main.rs", bytes(1, 200_000)),
            ("assets/big.bin", bytes(2, 300_000)),
        ];
        // Added after the scan, deep inside one copy: the index doesn't
        // know it, the disk walk does.
        let fx = Fixture::new();
        tree(&fx, &["A", "B"], &files);
        let (index, scope) = world(&fx);
        write(&fx, "B/src/a/b/c/new.rs", b"the only copy of new work");
        assert!(folders(&fx, &index, &scope).is_empty());

        // A new object in one copy's .git after the scan.
        let fx = Fixture::new();
        tree(&fx, &["A", "B"], &files);
        tree(
            &fx,
            &["A", "B"],
            &[(".git/objects/ab/cdef", b"one".to_vec())],
        );
        let (index, scope) = world(&fx);
        write(&fx, "A/.git/objects/12/3456", b"unpushed");
        assert!(folders(&fx, &index, &scope).is_empty());

        // A file removed deep inside one copy after the scan.
        let fx = Fixture::new();
        tree(&fx, &["A", "B"], &files);
        tree(&fx, &["A", "B"], &[("notes/n.txt", b"n".to_vec())]);
        let (index, scope) = world(&fx);
        std::fs::remove_file(fx.root().join("B/notes/n.txt")).unwrap();
        assert!(folders(&fx, &index, &scope).is_empty());

        // Unchanged since the scan, a symlink inside included: a group.
        let mut fx = Fixture::new();
        tree(&fx, &["A", "B"], &files);
        fx.symlink("src/a/b/c/main.rs", "A/link")
            .symlink("src/a/b/c/main.rs", "B/link");
        let (index, scope) = world(&fx);
        assert_eq!(folders(&fx, &index, &scope).len(), 1);
        let (a, b) = (at(&index, "A"), at(&index, "B"));
        let c = CancelToken::new();
        assert!(tree_unchanged(&index, a, &index.path(a), &c));
        assert!(tree_unchanged(&index, b, &index.path(b), &c));
        // A cancelled walk never says unchanged.
        c.cancel();
        assert!(!tree_unchanged(&index, a, &index.path(a), &c));
    }

    #[test]
    fn outermost_only_and_files_not_repeated() {
        let fx = Fixture::new();
        let inner = [
            ("one.bin", bytes(1, 150_000)),
            ("two.bin", bytes(2, 150_000)),
        ];
        for root in ["top/A", "top/B"] {
            tree(&fx, &[&format!("{root}/sub")], &inner);
            write(&fx, &format!("{root}/only.bin"), &bytes(3, 150_000));
        }
        // C/sub matches the inner folders, but they sit inside a group.
        tree(&fx, &["C/sub"], &inner);
        write(&fx, "C/other.bin", &bytes(4, 150_000));
        let (index, scope) = world(&fx);
        let found = folders(&fx, &index, &scope);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].copies,
            sorted(vec![at(&index, "top/A"), at(&index, "top/B")])
        );

        let mut cache = HashCache::default();
        let path_of = |id: NodeId| index.path(id);
        let mut files = find_files(
            &index,
            &candidates(&index, &scope, &CancelToken::new()),
            &path_of,
            dev(&fx),
            &mut cache,
            &CancelToken::new(),
            &|_| {},
        )
        .groups;
        // only.bin ×2, one.bin ×3, two.bin ×3.
        assert_eq!(files.len(), 3);
        subtract_folder_members(&mut files, &found, &index);
        // only.bin lives only inside the folder copies: gone. one.bin and
        // two.bin also have a copy in C/sub: they stay.
        assert_eq!(files.len(), 2);
        for g in &files {
            assert_eq!(g.copies.len(), 3);
            assert!(g
                .copies
                .iter()
                .any(|&c| index.display_path(c).contains("/C/sub/")));
        }
    }

    #[test]
    fn app_copies_compare_whole() {
        let fx = Fixture::new();
        let app = [
            ("Contents/MacOS/foo", bytes(1, 200_000)),
            ("Contents/Resources/r.bin", bytes(2, 200_000)),
            ("Contents/Resources/s.bin", bytes(3, 200_000)),
        ];
        tree(&fx, &["Downloads/Foo.app", "Apps/Foo.app"], &app);
        // Keeps the two parents from being one bigger duplicate pair.
        write(&fx, "Downloads/movie.bin", &bytes(8, 150_000));
        // Another app shares only its Resources folder.
        write(&fx, "Other/Bar.app/Contents/MacOS/bar", &bytes(9, 200_000));
        tree(
            &fx,
            &["Other/Bar.app"],
            &[
                ("Contents/Resources/r.bin", bytes(2, 200_000)),
                ("Contents/Resources/s.bin", bytes(3, 200_000)),
            ],
        );
        let (index, scope) = world(&fx);
        let found = folders(&fx, &index, &scope);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].copies,
            sorted(vec![
                at(&index, "Downloads/Foo.app"),
                at(&index, "Apps/Foo.app")
            ])
        );
        assert_eq!(found[0].bytes, 600_000);
    }

    #[test]
    fn hard_linked_trees_are_not_a_group() {
        let mut fx = Fixture::new();
        fx.file("A/a.bin", 150_000)
            .file("A/b.bin", 120_000)
            .hardlink("A/a.bin", "B/a.bin")
            .hardlink("A/b.bin", "B/b.bin");
        let (index, mut scope) = world(&fx);
        assert!(folders(&fx, &index, &scope).is_empty());
        // B's bytes are counted in A, so B is under any minimum size; with
        // none, the shared inodes still keep the pair apart.
        scope.min_size = 0;
        assert!(folders(&fx, &index, &scope).is_empty());
    }

    #[test]
    fn a_copy_holding_something_protected_is_keeper_only() {
        let fx = Fixture::new();
        tree(
            &fx,
            &["A", "B"],
            &[("a.bin", bytes(1, 150_000)), ("b.bin", bytes(2, 150_000))],
        );
        let (mut index, scope) = world(&fx);
        let inner = at(&index, "B/b.bin");
        index.node_mut(inner).flags |= crate::index::flags::PROTECTED;
        let found = folders(&fx, &index, &scope);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].copies, vec![at(&index, "A")]);
        assert_eq!(found[0].keeper_only, vec![at(&index, "B")]);
    }
}
