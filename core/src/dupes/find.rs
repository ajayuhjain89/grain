//! The file pipeline (spec §A2): size, then partial hash, then full hash.
//!
//! 1. Candidates are bucketed by their indexed `logical` size; a bucket
//!    with one file, or with no removable ([`Role::Candidate`]) file, is
//!    dropped unread.
//! 2. Each remaining file is `lstat`ed. Its cache key comes from what is on
//!    disk now (size and mtime at hashing time), never from the index, so a
//!    file changed since the scan is never hashed under a stale key. A file
//!    whose size, mtime or inode no longer matches the index (edited or
//!    replaced since the scan), or that went dataless (an iCloud placeholder:
//!    reading it would download it), is dropped from this run: it is a candidate
//!    again after the next scan, and is not counted as unreadable. So a
//!    group never holds a copy the plan check would refuse every time. Hard links (one `(dev, inode)` under several names) are
//!    one file.
//! 3. Partial hashes (first and last 16 KiB) for every file, cache first,
//!    then regroup: most same-size clusters split here.
//! 4. Full hashes for what still collides, cache first.
//!
//! A group needs at least two distinct files and at least one removable
//! copy. Reads run on [`READERS`] threads at [`Qos::background`] (macOS
//! throttles their disk I/O too); the cancel token is checked before every
//! file and inside the full hash, so a cancel stops within one read. A file
//! that can't be read (permission, vanished, I/O error) is counted once and
//! dropped.
//!
//! The cache is only touched on the calling thread, which also reports
//! progress; the readers just hash.

use super::cache::{CacheKey, HashCache};
use super::hash::{full_hash, is_dataless, partial_hash, Digest};
use super::scope::Role;
use crate::index::{Index, NodeId};
use crate::qos::Qos;
use crate::scan::CancelToken;
use std::collections::HashMap;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;

/// At most this many files are read at once (spec §A2).
pub const READERS: usize = 4;

/// Removable copies whose private bytes are under this share of their
/// allocated bytes are clone-like: APFS clones sharing their blocks.
const CLONE_PRIVATE_PERCENT: u64 = 50;

/// Files with the same content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileGroup {
    /// BLAKE3 of the whole content.
    pub digest: Digest,
    /// Logical size of each copy, in bytes.
    pub size: u64,
    /// The copies that may be kept or removed, in id order.
    pub copies: Vec<NodeId>,
    /// Protected copies (or ones in iCloud Drive): only ever kept, in id
    /// order.
    pub keeper_only: Vec<NodeId>,
    /// The removable copies' summed `private` bytes are under half their
    /// summed `allocated` bytes: they share space as APFS clones (the index
    /// keeps the `CLONE` flag and `private`, not clone ids).
    pub clone_like: bool,
}

/// How far a check has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FindProgress {
    /// Bytes of files that are settled: grouped, ruled out or unreadable.
    pub done_bytes: u64,
    /// Bytes of every file that shares its size with another one (the files
    /// that need hashing).
    pub total_bytes: u64,
    /// Groups confirmed so far.
    pub groups: u32,
    /// Files that couldn't be read so far.
    pub unreadable: u32,
}

/// A finished (or cancelled) check.
#[derive(Debug, Default)]
pub struct FindResult {
    /// Largest size first, then by digest.
    pub groups: Vec<FileGroup>,
    /// Files that couldn't be read.
    pub unreadable: u32,
    /// The cancel token fired; `groups` holds what was confirmed before.
    pub cancelled: bool,
}

/// Counts of files read, for tests.
#[derive(Debug, Default)]
pub(super) struct Reads {
    pub(super) partial: AtomicU64,
    pub(super) full: AtomicU64,
}

/// One file to hash: one per `(dev, inode)`.
struct File {
    id: NodeId,
    role: Role,
    path: PathBuf,
    size: u64,
    /// Where the hash cache keeps this file's digests.
    key: CacheKey,
    partial: Option<Digest>,
    full: Option<Digest>,
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Partial(u64),
    Full,
}

pub(super) struct Job {
    pub(super) file: usize,
    pub(super) path: PathBuf,
    pub(super) kind: Kind,
}

/// Find groups of identical files among `cands` (see the module docs).
/// `path_of` gives a node's path on disk; `dev` is the indexed volume's
/// device, used in cache keys; `progress` is called on this thread.
pub fn find_files(
    index: &Index,
    cands: &[(NodeId, Role)],
    path_of: &dyn Fn(NodeId) -> PathBuf,
    dev: u64,
    cache: &mut HashCache,
    cancel: &CancelToken,
    progress: &dyn Fn(FindProgress),
) -> FindResult {
    find_counted(
        index,
        cands,
        path_of,
        dev,
        cache,
        cancel,
        progress,
        &Reads::default(),
    )
}

/// Whether `members` of `files` can form a group: two distinct files and
/// at least one removable copy.
fn viable(files: &[File], members: &[usize]) -> bool {
    members.len() >= 2 && members.iter().any(|&i| files[i].role == Role::Candidate)
}

#[allow(clippy::too_many_arguments)]
fn find_counted(
    index: &Index,
    cands: &[(NodeId, Role)],
    path_of: &dyn Fn(NodeId) -> PathBuf,
    dev: u64,
    cache: &mut HashCache,
    cancel: &CancelToken,
    progress: &dyn Fn(FindProgress),
    reads: &Reads,
) -> FindResult {
    let mut result = FindResult::default();
    let mut prog = FindProgress::default();

    // 1. Same size (as indexed).
    let mut by_size: HashMap<u64, Vec<(NodeId, Role)>> = HashMap::new();
    for &(id, role) in cands {
        let size = index.node(id).logical;
        if size > 0 {
            by_size.entry(size).or_default().push((id, role));
        }
    }
    let mut sizes: Vec<u64> = by_size
        .iter()
        .filter(|(_, v)| v.len() >= 2 && v.iter().any(|c| c.1 == Role::Candidate))
        .map(|(&s, _)| s)
        .collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));

    // 2. What is on disk now: one file per (dev, inode).
    let mut files: Vec<File> = Vec::new();
    let mut buckets: Vec<Vec<usize>> = Vec::new();
    for size in sizes {
        if cancel.is_cancelled() {
            result.cancelled = true;
            return result;
        }
        let mut members: Vec<usize> = Vec::new();
        let mut seen: HashMap<(u64, u64), usize> = HashMap::new();
        let mut unreadable = 0;
        let mut entries = by_size.remove(&size).unwrap_or_default();
        entries.sort_unstable_by_key(|e| e.0);
        for (id, role) in entries {
            if cancel.is_cancelled() {
                result.cancelled = true;
                return result;
            }
            let path = path_of(id);
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(_) => {
                    unreadable += 1;
                    continue;
                }
            };
            // Changed since the scan (or no longer a plain file): not a
            // candidate until the next scan, and not unreadable.
            let n = index.node(id);
            if !meta.file_type().is_file()
                || is_dataless(&meta)
                || meta.size() != size
                || meta.mtime() != n.mtime
                || meta.ino() != n.inode
            {
                continue;
            }
            match seen.get(&(meta.dev(), meta.ino())) {
                Some(&i) => {
                    // Another name for a file already here; a protected name
                    // makes the file a keeper only.
                    if role == Role::KeeperOnly {
                        files[i].role = Role::KeeperOnly;
                    }
                }
                None => {
                    seen.insert((meta.dev(), meta.ino()), files.len());
                    members.push(files.len());
                    files.push(File {
                        id,
                        role,
                        path,
                        size,
                        key: CacheKey::of(dev, &meta),
                        partial: None,
                        full: None,
                    });
                }
            }
        }
        result.unreadable += unreadable;
        if viable(&files, &members) {
            prog.total_bytes += size * members.len() as u64;
            buckets.push(members);
        }
    }
    prog.unreadable = result.unreadable;
    progress(prog);

    // 3. Same start and end.
    let mut jobs = Vec::new();
    for &i in buckets.iter().flatten() {
        let f = &mut files[i];
        match cache.get(&f.key) {
            Some((partial, full)) => {
                f.partial = Some(partial);
                f.full = full;
            }
            None => jobs.push(Job {
                file: i,
                path: f.path.clone(),
                kind: Kind::Partial(f.size),
            }),
        }
    }
    run_jobs(&jobs, cancel, reads, |job, r| {
        let f = &mut files[jobs[job].file];
        match r {
            Ok(Some(d)) => {
                f.partial = Some(d);
                cache.put_partial(f.key, d);
            }
            Ok(None) => {}
            Err(_) => {
                result.unreadable += 1;
                prog.unreadable += 1;
                prog.done_bytes += f.size;
            }
        }
        // Reported after every file, so a caller can cancel between files.
        progress(prog);
    });
    if cancel.is_cancelled() {
        result.cancelled = true;
        return result;
    }
    let mut collisions: Vec<Vec<usize>> = Vec::new();
    for members in buckets {
        for sub in split(&members, |i| files[i].partial) {
            if viable(&files, &sub) {
                collisions.push(sub);
            } else {
                prog.done_bytes += sub.iter().map(|&i| files[i].size).sum::<u64>();
            }
        }
    }
    progress(prog);

    // 4. Same content, confirmed group by group.
    let mut jobs = Vec::new();
    let mut owner: Vec<usize> = Vec::new();
    let mut left: Vec<usize> = Vec::new();
    for (g, members) in collisions.iter().enumerate() {
        let mut waiting = 0;
        for &i in members {
            let f = &mut files[i];
            if f.full.is_none() {
                if let Some((_, Some(full))) = cache.get(&f.key) {
                    f.full = Some(full);
                }
            }
            if f.full.is_none() {
                jobs.push(Job {
                    file: i,
                    path: f.path.clone(),
                    kind: Kind::Full,
                });
                owner.push(g);
                waiting += 1;
            }
        }
        left.push(waiting);
    }
    let confirm = |g: usize, files: &[File], result: &mut FindResult, prog: &mut FindProgress| {
        let members = &collisions[g];
        for sub in split(members, |i| files[i].full) {
            if viable(files, &sub) {
                result.groups.push(group(index, files, &sub));
                prog.groups += 1;
            }
        }
        prog.done_bytes += members.iter().map(|&i| files[i].size).sum::<u64>();
    };
    for (g, &n) in left.iter().enumerate() {
        if n == 0 {
            confirm(g, &files, &mut result, &mut prog);
        }
    }
    progress(prog);
    run_jobs(&jobs, cancel, reads, |job, r| {
        let i = jobs[job].file;
        match r {
            Ok(Some(d)) => {
                files[i].full = Some(d);
                cache.put_full(files[i].key, d);
            }
            Ok(None) => return,
            Err(_) => {
                result.unreadable += 1;
                prog.unreadable += 1;
            }
        }
        let g = owner[job];
        left[g] -= 1;
        if left[g] == 0 {
            confirm(g, &files, &mut result, &mut prog);
        }
        progress(prog);
    });
    if cancel.is_cancelled() {
        result.cancelled = true;
    }
    result
        .groups
        .sort_by(|a, b| b.size.cmp(&a.size).then(a.digest.cmp(&b.digest)));
    result
}

/// `members` split by `digest`; files without one (unreadable) drop out.
fn split(members: &[usize], digest: impl Fn(usize) -> Option<Digest>) -> Vec<Vec<usize>> {
    let mut by: HashMap<Digest, Vec<usize>> = HashMap::new();
    for &i in members {
        if let Some(d) = digest(i) {
            by.entry(d).or_default().push(i);
        }
    }
    let mut out: Vec<Vec<usize>> = by.into_values().collect();
    out.sort_unstable();
    out
}

/// The group of the confirmed files `members`.
fn group(index: &Index, files: &[File], members: &[usize]) -> FileGroup {
    let first = &files[members[0]];
    let mut copies = Vec::new();
    let mut keeper_only = Vec::new();
    for &i in members {
        match files[i].role {
            Role::Candidate => copies.push(files[i].id),
            Role::KeeperOnly => keeper_only.push(files[i].id),
        }
    }
    copies.sort_unstable();
    keeper_only.sort_unstable();
    let (private, allocated) = copies.iter().fold((0u64, 0u64), |(p, a), &id| {
        let n = index.node(id);
        (p + n.private, a + n.allocated)
    });
    FileGroup {
        digest: first.full.unwrap_or_default(),
        size: first.size,
        clone_like: allocated > 0 && private * 100 < allocated * CLONE_PRIVATE_PERCENT,
        copies,
        keeper_only,
    }
}

/// Run `jobs` on up to [`READERS`] threads at background QoS, handing each
/// result to `on_result` on this thread. Readers check `cancel` before
/// every file and stop; the channel holds at most one waiting result per
/// reader, so readers never run far ahead of a cancel.
pub(super) fn run_jobs(
    jobs: &[Job],
    cancel: &CancelToken,
    reads: &Reads,
    mut on_result: impl FnMut(usize, io::Result<Option<Digest>>),
) {
    if jobs.is_empty() || cancel.is_cancelled() {
        return;
    }
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        let (tx, rx) = mpsc::sync_channel(READERS);
        for _ in 0..READERS.min(jobs.len()) {
            let tx = tx.clone();
            let next = &next;
            s.spawn(move || {
                Qos::background().apply();
                while !cancel.is_cancelled() {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    let r = match job.kind {
                        Kind::Partial(size) => {
                            reads.partial.fetch_add(1, Ordering::Relaxed);
                            partial_hash(&job.path, size).map(Some)
                        }
                        Kind::Full => {
                            reads.full.fetch_add(1, Ordering::Relaxed);
                            full_hash(&job.path, cancel)
                        }
                    };
                    if tx.send((i, r)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for (i, r) in rx {
            on_result(i, r);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::flags;
    use crate::scan::{scan, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::cell::{Cell, RefCell};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    fn scanned(fx: &Fixture) -> Index {
        scan(
            &ScanOptions::new(fx.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("scan")
        .index
    }

    fn dev(fx: &Fixture) -> u64 {
        std::fs::metadata(fx.root()).unwrap().dev()
    }

    fn at(index: &Index, rel: &str) -> NodeId {
        index
            .find(&index.root_path().join(rel))
            .unwrap_or_else(|| panic!("no node {rel}"))
    }

    /// Every file in the index as a candidate, hard-link second sightings
    /// included (so the pipeline's own (dev, inode) check is what's tested).
    fn every_file(index: &Index) -> Vec<(NodeId, Role)> {
        index
            .ids()
            .filter(|&id| index.node(id).is_file() && index.is_live(id))
            .map(|id| (id, Role::Candidate))
            .collect()
    }

    fn write(fx: &Fixture, rel: &str, bytes: &[u8]) {
        let p = fx.root().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    struct Run {
        result: FindResult,
        reads: (u64, u64),
    }

    fn run_with(
        index: &Index,
        cands: &[(NodeId, Role)],
        dev: u64,
        cache: &mut HashCache,
        cancel: &CancelToken,
        progress: &dyn Fn(FindProgress),
    ) -> Run {
        let reads = Reads::default();
        let path_of = |id: NodeId| index.path(id);
        let result = find_counted(index, cands, &path_of, dev, cache, cancel, progress, &reads);
        Run {
            result,
            reads: (
                reads.partial.load(Ordering::Relaxed),
                reads.full.load(Ordering::Relaxed),
            ),
        }
    }

    fn run(fx: &Fixture, index: &Index, cands: &[(NodeId, Role)]) -> Run {
        let mut cache = HashCache::default();
        run_with(
            index,
            cands,
            dev(fx),
            &mut cache,
            &CancelToken::new(),
            &|_| {},
        )
    }

    fn sorted(mut v: Vec<NodeId>) -> Vec<NodeId> {
        v.sort();
        v
    }

    #[test]
    fn identical_files_group() {
        let mut fx = Fixture::new();
        fx.file("a/x.bin", 200_000)
            .file("b/x.bin", 200_000)
            .file("c/y.bin", 200_000)
            .file("d/other.bin", 150_000);
        let index = scanned(&fx);
        let r = run(&fx, &index, &every_file(&index));
        assert_eq!(r.result.groups.len(), 1);
        assert_eq!(r.result.unreadable, 0);
        assert!(!r.result.cancelled);
        let g = &r.result.groups[0];
        assert_eq!(g.size, 200_000);
        assert_eq!(
            g.copies,
            sorted(vec![
                at(&index, "a/x.bin"),
                at(&index, "b/x.bin"),
                at(&index, "c/y.bin")
            ])
        );
        assert!(g.keeper_only.is_empty());
        assert!(!g.clone_like);
        let want = full_hash(&fx.root().join("a/x.bin"), &CancelToken::new())
            .unwrap()
            .unwrap();
        assert_eq!(g.digest, want);
        // The lone 150 KB file is never read.
        assert_eq!(r.reads, (3, 3));
    }

    #[test]
    fn same_size_different_content_never_group() {
        let fx = Fixture::new();
        let mut one = vec![9u8; 100_000];
        write(&fx, "a.bin", &one);
        one[0] = 1;
        write(&fx, "b.bin", &one);
        let index = scanned(&fx);
        let r = run(&fx, &index, &every_file(&index));
        assert!(r.result.groups.is_empty());
        assert_eq!(r.reads, (2, 0), "partials differ, so no full hash");
    }

    #[test]
    fn same_partials_different_middle_never_group() {
        let fx = Fixture::new();
        let mut one = vec![9u8; 100_000];
        write(&fx, "a.bin", &one);
        one[50_000] = 1;
        write(&fx, "b.bin", &one);
        let index = scanned(&fx);
        let r = run(&fx, &index, &every_file(&index));
        assert!(r.result.groups.is_empty());
        assert_eq!(r.reads, (2, 2), "same edges, so both are read in full");
    }

    #[test]
    fn hard_links_are_one_file() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000).hardlink("a.bin", "b.bin");
        let index = scanned(&fx);
        let r = run(&fx, &index, &every_file(&index));
        assert!(r.result.groups.is_empty(), "two names, one file");
        assert_eq!(r.reads, (0, 0));

        // A real copy beside them makes a pair of two files, not three.
        fx.file("c.bin", 100_000);
        let index = scanned(&fx);
        let r = run(&fx, &index, &every_file(&index));
        assert_eq!(r.result.groups.len(), 1);
        let copies = &r.result.groups[0].copies;
        assert_eq!(copies.len(), 2);
        assert!(copies.contains(&at(&index, "c.bin")));
        assert_eq!(r.reads, (2, 2));
    }

    #[test]
    fn keeper_only_alone_forms_no_group() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000).file("b.bin", 100_000);
        let index = scanned(&fx);
        let cands: Vec<_> = every_file(&index)
            .into_iter()
            .map(|(id, _)| (id, Role::KeeperOnly))
            .collect();
        let r = run(&fx, &index, &cands);
        assert!(r.result.groups.is_empty());
        assert_eq!(r.reads, (0, 0), "nothing removable, nothing read");

        // One keeper-only file with no other copy of its size: no group either.
        let one = vec![(at(&index, "a.bin"), Role::KeeperOnly)];
        assert!(run(&fx, &index, &one).result.groups.is_empty());
    }

    #[test]
    fn keeper_only_joins_a_group() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000).file("b.bin", 100_000);
        let index = scanned(&fx);
        let (a, b) = (at(&index, "a.bin"), at(&index, "b.bin"));
        let r = run(&fx, &index, &[(a, Role::Candidate), (b, Role::KeeperOnly)]);
        assert_eq!(r.result.groups.len(), 1);
        assert_eq!(r.result.groups[0].copies, vec![a]);
        assert_eq!(r.result.groups[0].keeper_only, vec![b]);
    }

    #[test]
    fn clones_are_clone_like() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 1_000_000).clone_file("a.bin", "b.bin");
        let mut index = scanned(&fx);
        let (a, b) = (at(&index, "a.bin"), at(&index, "b.bin"));
        let shared = |n: &crate::index::Node| n.private * 2 < n.allocated;
        if !(shared(index.node(a)) && shared(index.node(b))) {
            // No clone support on this volume: build what a clone scan records.
            for id in [a, b] {
                let n = index.node_mut(id);
                n.private = 0;
                n.flags |= flags::CLONE;
            }
        }
        let r = run(&fx, &index, &every_file(&index));
        assert_eq!(r.result.groups.len(), 1);
        assert!(r.result.groups[0].clone_like);

        // Plain copies are not clone-like.
        let mut fx = Fixture::new();
        fx.file("a.bin", 1_000_000).file("b.bin", 1_000_000);
        let index = scanned(&fx);
        let r = run(&fx, &index, &every_file(&index));
        assert!(!r.result.groups[0].clone_like);
    }

    #[test]
    fn unreadable_files_are_counted_and_dropped() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000)
            .file("b.bin", 100_000)
            .file("c.bin", 100_000);
        let index = scanned(&fx);
        let c = fx.root().join("c.bin");
        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o000)).unwrap();
        let r = run(&fx, &index, &every_file(&index));
        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(r.result.unreadable, 1, "counted once");
        assert_eq!(r.result.groups.len(), 1);
        assert_eq!(
            r.result.groups[0].copies,
            sorted(vec![at(&index, "a.bin"), at(&index, "b.bin")])
        );
    }

    #[test]
    fn a_changed_file_is_dropped_not_unreadable() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000)
            .file("b.bin", 100_000)
            .file("c.bin", 100_000);
        let index = scanned(&fx);
        // c.bin grows after the scan: not a candidate until the next scan.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(fx.root().join("c.bin"))
            .unwrap();
        std::io::Write::write_all(&mut f, b"more").unwrap();
        drop(f);
        let r = run(&fx, &index, &every_file(&index));
        assert_eq!(r.result.unreadable, 0);
        assert_eq!(r.result.groups.len(), 1);
        assert_eq!(r.result.groups[0].copies.len(), 2);
        assert_eq!(r.reads, (2, 2));
    }

    #[test]
    fn a_file_edited_since_the_scan_is_not_a_candidate() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000)
            .file("b.bin", 100_000)
            .file("c.bin", 100_000);
        let index = scanned(&fx);
        // b.bin is rewritten with the same size and bytes but a new mtime
        // (an edit the index hasn't seen), c.bin is replaced by a new file
        // (a new inode): neither forms a group until the next scan.
        let b = fx.root().join("b.bin");
        let data = std::fs::read(&b).unwrap();
        let f = std::fs::File::options().write(true).open(&b).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(120))
            .unwrap();
        drop(f);
        let c = fx.root().join("c.bin");
        std::fs::remove_file(&c).unwrap();
        std::fs::write(&c, &data).unwrap();
        let r = run(&fx, &index, &every_file(&index));
        assert_eq!(r.result.unreadable, 0);
        assert!(r.result.groups.is_empty(), "{:?}", r.result.groups);
    }

    #[test]
    fn a_rewrite_with_its_mtime_restored_is_hashed_again() {
        let fx = Fixture::new();
        write(&fx, "a.bin", &vec![7u8; 100_000]);
        write(&fx, "b.bin", &vec![7u8; 100_000]);
        let index = scanned(&fx);
        let mut cache = HashCache::default();
        let cancel = CancelToken::new();
        let r = run_with(
            &index,
            &every_file(&index),
            dev(&fx),
            &mut cache,
            &cancel,
            &|_| {},
        );
        assert_eq!(r.result.groups.len(), 1);
        // b is rewritten (same size, other bytes) and a tool puts its mtime
        // back to the very same value: only the ctime tells.
        let b = fx.root().join("b.bin");
        let was = std::fs::metadata(&b).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&b, vec![8u8; 100_000]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&b)
            .unwrap()
            .set_modified(was)
            .unwrap();
        let r = run_with(
            &index,
            &every_file(&index),
            dev(&fx),
            &mut cache,
            &cancel,
            &|_| {},
        );
        assert!(r.result.groups.is_empty(), "a stale digest decided");
    }

    #[test]
    fn cache_keys_come_from_the_disk() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000).file("b.bin", 100_000);
        let index = scanned(&fx);
        let mut cache = HashCache::default();
        let cancel = CancelToken::new();
        run_with(&index, &every_file(&index), 7, &mut cache, &cancel, &|_| {});
        let meta = std::fs::symlink_metadata(fx.root().join("a.bin")).unwrap();
        let key = CacheKey::of(7, &meta);
        let (_, full) = cache.get(&key).expect("keyed by the file on disk");
        assert!(full.is_some());
    }

    #[test]
    fn cache_hits_skip_reads() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000)
            .file("b.bin", 100_000)
            .file("c.bin", 50_000);
        let other = vec![1u8; 50_000];
        write(&fx, "d.bin", &other);
        let index = scanned(&fx);
        let cands = every_file(&index);
        let mut cache = HashCache::default();
        let cancel = CancelToken::new();
        let first = run_with(&index, &cands, dev(&fx), &mut cache, &cancel, &|_| {});
        assert_eq!(first.reads, (4, 2));
        let second = run_with(&index, &cands, dev(&fx), &mut cache, &cancel, &|_| {});
        assert_eq!(second.reads, (0, 0), "everything came from the cache");
        assert_eq!(second.result.groups, first.result.groups);
    }

    #[test]
    fn cancel_stops_between_files() {
        const FILES: usize = 200;
        let fx = Fixture::new();
        for i in 0..FILES {
            let mut bytes = vec![0u8; 100_000];
            bytes[..8].copy_from_slice(&(i as u64).to_le_bytes());
            write(&fx, &format!("f{i:04}.bin"), &bytes);
        }
        let index = scanned(&fx);
        let cancel = CancelToken::new();
        let calls = Cell::new(0u32);
        let progress = |_: FindProgress| {
            calls.set(calls.get() + 1);
            // The first call comes before any read; cancel after two results.
            if calls.get() == 3 {
                cancel.cancel();
            }
        };
        let mut cache = HashCache::default();
        let r = run_with(
            &index,
            &every_file(&index),
            dev(&fx),
            &mut cache,
            &cancel,
            &progress,
        );
        assert!(r.result.cancelled);
        assert!(r.result.groups.is_empty());
        // At most the reads already under way, one per reader, plus one queued
        // result per reader, finish after the cancel.
        let bound = 2 + 2 * READERS as u64 + 1;
        assert!(
            r.reads.0 <= bound,
            "{} of {FILES} files read after a cancel",
            r.reads.0
        );
        assert_eq!(r.reads.1, 0);

        // A cancelled token reads nothing.
        let mut cache = HashCache::default();
        let r = run_with(
            &index,
            &every_file(&index),
            dev(&fx),
            &mut cache,
            &cancel,
            &|_| {},
        );
        assert!(r.result.cancelled);
        assert_eq!(r.reads, (0, 0));
    }

    #[test]
    fn big_same_size_cluster_splits_on_partials() {
        const SIZE: u64 = 1_048_576;
        let files: usize = if cfg!(debug_assertions) {
            2_000
        } else {
            10_000
        };
        let fx = Fixture::new();
        std::fs::create_dir(fx.root().join("c")).unwrap();
        for i in 0..files {
            // Sparse: only the first bytes are written; they differ per file
            // (the file's number, so the first byte alone repeats every 256).
            let p = fx.root().join(format!("c/f{i:05}"));
            let f = std::fs::File::create(&p).unwrap();
            std::os::unix::fs::FileExt::write_all_at(&f, &(i as u32 + 1).to_le_bytes(), 0).unwrap();
            f.set_len(SIZE).unwrap();
        }
        let mut index = scanned(&fx);
        // Sparse files may report 0 allocated bytes; the pipeline only reads
        // the logical size, but keep the nodes looking like real files.
        for id in index.ids().collect::<Vec<_>>() {
            let n = index.node_mut(id);
            if n.is_file() {
                n.allocated = n.allocated.max(SIZE);
                n.private = n.allocated;
            }
        }
        let r = run(&fx, &index, &every_file(&index));
        assert!(r.result.groups.is_empty());
        assert_eq!(r.reads, (files as u64, 0), "no full hash is computed");
    }

    #[test]
    fn progress_reaches_total() {
        let mut fx = Fixture::new();
        fx.file("a.bin", 100_000)
            .file("b.bin", 100_000)
            .file("c.bin", 300_000)
            .file("d.bin", 300_000)
            .file("e.bin", 5_000);
        let other = vec![1u8; 300_000];
        write(&fx, "f.bin", &other);
        let index = scanned(&fx);
        let seen = RefCell::new(Vec::<FindProgress>::new());
        let mut cache = HashCache::default();
        let r = run_with(
            &index,
            &every_file(&index),
            dev(&fx),
            &mut cache,
            &CancelToken::new(),
            &|p| seen.borrow_mut().push(p),
        );
        let seen = seen.into_inner();
        let last = *seen.last().expect("progress was reported");
        assert_eq!(last.total_bytes, 2 * 100_000 + 3 * 300_000);
        assert_eq!(last.done_bytes, last.total_bytes);
        assert_eq!(last.groups, 2);
        assert_eq!(r.result.groups.len(), 2);
        assert!(seen
            .windows(2)
            .all(|w| w[0].done_bytes <= w[1].done_bytes && w[0].groups <= w[1].groups));
    }
}
