//! Similar projects (spec §A4): sibling project folders that look like
//! versions of one another. A group kind, not a duplicate: never ticked,
//! and removal is always the whole folder.
//!
//! Two project roots (classify's: category Projects, no part) in the user's
//! areas are similar when
//!
//! - they share a parent folder,
//! - one name is the other plus a suffix that starts with `-`, `_`, ` ` or
//!   `.` (`blog` / `blog-project`, never `blog` / `myblog`), **and**
//! - they share a git root commit ([`git::root_commit`]), or their `origin`
//!   remote ([`git::remote_url`]), or at least 80 % of the shorter
//!   project's source files (by count) match: they are in a duplicate file
//!   group with a file of the other project, or the other project has a
//!   file at the same relative path with the same size and partial hash.
//!
//! Git is read from `.git` files as in 3a, never through a git process. A
//! pair that is already a duplicate folder group is not repeated.

use super::find::FileGroup;
use super::folders::FolderGroup;
use super::hash::partial_hash;
use super::scope::{in_user_area, DupeScope};
use crate::classify::{Category, ProjectPart};
use crate::index::{flags, Index, NodeId};
use crate::scan::CancelToken;
use crate::usage::git;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// The share of the shorter project's source files that must match.
pub const SOURCE_OVERLAP_PERCENT: u64 = 80;

/// Why two sibling projects look alike, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimilarReason {
    /// The same first commit.
    RootCommit,
    /// The same `origin` remote.
    Remote,
    /// This share (percent, rounded down) of the shorter project's source
    /// files is identical.
    SourceOverlap(u8),
}

/// Two sibling projects that look like versions of one another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimilarProjects {
    /// The two project roots, in id order.
    pub folders: Vec<NodeId>,
    /// The one with the latest last commit, else the latest modified source
    /// file.
    pub newest: NodeId,
    pub reason: SimilarReason,
}

/// One project root and what is compared about it.
struct Project {
    path: PathBuf,
    /// Source files: path relative to the root, and id.
    sources: Vec<(Vec<u8>, NodeId)>,
    /// The newest source file's modification time.
    newest_mtime: i64,
    git: Option<Git>,
}

/// What the `.git` folder says, read once per project when first needed.
struct Git {
    root: Option<String>,
    remote: Option<String>,
    last_commit: Option<i64>,
}

impl Project {
    fn git(&mut self) -> &Git {
        let path = &self.path;
        self.git.get_or_insert_with(|| Git {
            root: git::root_commit(path),
            remote: git::remote_url(path),
            last_commit: git::last_commit(path),
        })
    }
}

/// Find similar sibling projects (see the module docs). `file_groups` are
/// the file pass's groups; `folder_groups` the folder pass's, whose pairs
/// are not repeated here.
pub fn find_similar_projects(
    index: &Index,
    scope: &DupeScope,
    file_groups: &[FileGroup],
    folder_groups: &[FolderGroup],
    cancel: &CancelToken,
) -> Vec<SimilarProjects> {
    let home = scope.home();
    let excluded: HashSet<NodeId> = scope
        .excluded
        .iter()
        .filter_map(|p| index.find(p))
        .collect();
    // Project roots by parent folder.
    let mut by_parent: HashMap<u32, Vec<NodeId>> = HashMap::new();
    for id in index.ids() {
        if super::stop_at(id, cancel) {
            return Vec::new();
        }
        let n = index.node(id);
        if !n.is_dir()
            || n.part != 0
            || index.builtin_category(id) != Category::Projects as u8
            || n.flags & (flags::IN_PACKAGE | flags::SKIPPED | flags::DATALESS) != 0
            || !index.is_live(id)
            || id == index.root()
        {
            continue;
        }
        by_parent.entry(n.parent).or_default().push(id);
    }
    let mut pairs: Vec<(NodeId, NodeId)> = Vec::new();
    for ids in by_parent.values() {
        for (i, &a) in ids.iter().enumerate() {
            for &b in &ids[i + 1..] {
                if suffix_pair(index.name(a), index.name(b)) {
                    pairs.push((a.min(b), a.max(b)));
                }
            }
        }
    }
    if pairs.is_empty() {
        return Vec::new();
    }
    pairs.sort_unstable();

    let in_scope = |id: NodeId| {
        in_user_area(&index.display_path(id), home)
            && (excluded.is_empty() || !index.lineage(id).iter().any(|a| excluded.contains(a)))
    };
    let same_folder_group = |a: NodeId, b: NodeId| {
        folder_groups.iter().any(|g| {
            let has = |id| g.copies.contains(&id) || g.keeper_only.contains(&id);
            has(a) && has(b)
        })
    };
    let mut group_of: HashMap<NodeId, usize> = HashMap::new();
    for (i, g) in file_groups.iter().enumerate() {
        for &id in g.copies.iter().chain(&g.keeper_only) {
            group_of.insert(id, i);
        }
    }

    let mut projects: HashMap<NodeId, Project> = HashMap::new();
    let mut out = Vec::new();
    for (a, b) in pairs {
        if cancel.is_cancelled() {
            return Vec::new();
        }
        if same_folder_group(a, b) || !in_scope(a) || !in_scope(b) {
            continue;
        }
        for id in [a, b] {
            projects.entry(id).or_insert_with(|| project(index, id));
        }
        let [pa, pb] = projects.get_disjoint_mut([&a, &b]).map(Option::unwrap);
        let (ga, gb) = (pa.git(), pb.git());
        let shared = |x: &Option<String>, y: &Option<String>| x.is_some() && x == y;
        let reason = if shared(&ga.root, &gb.root) {
            Some(SimilarReason::RootCommit)
        } else if shared(&ga.remote, &gb.remote) {
            Some(SimilarReason::Remote)
        } else {
            source_overlap(index, pa, pb, &group_of).map(SimilarReason::SourceOverlap)
        };
        let Some(reason) = reason else { continue };
        let (ca, cb) = (pa.git().last_commit, pb.git().last_commit);
        let newest = match (ca, cb) {
            (Some(x), Some(y)) if x != y => {
                if y > x {
                    b
                } else {
                    a
                }
            }
            _ if pb.newest_mtime > pa.newest_mtime => b,
            _ => a,
        };
        out.push(SimilarProjects {
            folders: vec![a, b],
            newest,
            reason,
        });
    }
    out
}

/// Whether one name is the other plus a suffix starting with `-`, `_`, ` `
/// or `.` and holding at least one more character.
fn suffix_pair(a: &[u8], b: &[u8]) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    !short.is_empty()
        && long.len() > short.len() + 1
        && long.starts_with(short)
        && matches!(long[short.len()], b'-' | b'_' | b' ' | b'.')
}

/// The project rooted at `id`: its source files and their newest mtime.
fn project(index: &Index, id: NodeId) -> Project {
    let mut sources = Vec::new();
    let mut newest_mtime = i64::MIN;
    let mut stack: Vec<(Vec<u8>, NodeId)> = index
        .children(id)
        .map(|c| (index.name(c).to_vec(), c))
        .collect();
    while let Some((rel, c)) = stack.pop() {
        let n = index.node(c);
        if ProjectPart::from_u8(n.part) != Some(ProjectPart::Source) {
            continue;
        }
        if n.is_dir() {
            for g in index.children(c) {
                let mut sub = rel.clone();
                sub.push(b'/');
                sub.extend_from_slice(index.name(g));
                stack.push((sub, g));
            }
        } else if n.is_file() {
            newest_mtime = newest_mtime.max(n.mtime);
            sources.push((rel, c));
        }
    }
    sources.sort_unstable();
    Project {
        path: index.path(id),
        sources,
        newest_mtime,
        git: None,
    }
}

/// The share (percent, rounded down) of the shorter project's source files
/// that match the other project's, when it is at least
/// [`SOURCE_OVERLAP_PERCENT`].
fn source_overlap(
    index: &Index,
    a: &Project,
    b: &Project,
    group_of: &HashMap<NodeId, usize>,
) -> Option<u8> {
    let (short, other) = if b.sources.len() < a.sources.len() {
        (b, a)
    } else {
        (a, b)
    };
    let total = short.sources.len() as u64;
    if total == 0 {
        return None;
    }
    let other_groups: HashSet<usize> = other
        .sources
        .iter()
        .filter_map(|(_, id)| group_of.get(id).copied())
        .collect();
    let other_by_rel: HashMap<&[u8], NodeId> = other
        .sources
        .iter()
        .map(|(rel, id)| (rel.as_slice(), *id))
        .collect();
    let mut matched = 0u64;
    for (left, (rel, id)) in short.sources.iter().enumerate() {
        // Stop as soon as the threshold can't be reached any more.
        let remaining = total - left as u64;
        if (matched + remaining) * 100 < SOURCE_OVERLAP_PERCENT * total {
            return None;
        }
        if group_of.get(id).is_some_and(|g| other_groups.contains(g)) {
            matched += 1;
            continue;
        }
        let Some(&twin) = other_by_rel.get(rel.as_slice()) else {
            continue;
        };
        let size = index.node(*id).logical;
        if index.node(twin).logical != size {
            continue;
        }
        let (x, y) = (
            partial_hash(&index.path(*id), size),
            partial_hash(&index.path(twin), size),
        );
        if matches!((x, y), (Ok(x), Ok(y)) if x == y) {
            matched += 1;
        }
    }
    (matched * 100 >= SOURCE_OVERLAP_PERCENT * total).then(|| (matched * 100 / total) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dupes::cache::HashCache;
    use crate::dupes::find::find_files;
    use crate::dupes::folders::tests::{at, bytes, dev, folders, world, write};
    use crate::dupes::scope::candidates;
    use crate::scan::CancelToken;
    use crate::testkit::Fixture;
    use std::time::{Duration, SystemTime};

    const ZERO: &str = "0000000000000000000000000000000000000000";

    fn sha(c: char) -> String {
        c.to_string().repeat(40)
    }

    /// A reflog whose first line is the initial commit `root` and whose
    /// last line is at `last` seconds.
    fn reflog(fx: &Fixture, proj: &str, root: &str, last: i64) {
        write(
            fx,
            &format!("{proj}/.git/logs/HEAD"),
            format!(
                "{ZERO} {root} A <a@x> 1600000000 +0000\tcommit (initial): start\n\
                 {root} {} A <a@x> {last} +0000\tcommit: more\n",
                sha('f')
            )
            .as_bytes(),
        );
    }

    fn remote(fx: &Fixture, proj: &str, url: &str) {
        write(
            fx,
            &format!("{proj}/.git/config"),
            format!("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = {url}\n").as_bytes(),
        );
    }

    fn age(fx: &Fixture, rel: &str, days: u64) {
        std::fs::File::options()
            .write(true)
            .open(fx.root().join(rel))
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
            .unwrap();
    }

    fn similar(fx: &Fixture, with_files: bool) -> (Index, Vec<SimilarProjects>) {
        let (index, scope) = world(fx);
        let files = if with_files {
            let mut cache = HashCache::default();
            let path_of = |id: NodeId| index.path(id);
            find_files(
                &index,
                &candidates(&index, &scope, &CancelToken::new()),
                &path_of,
                dev(fx),
                &mut cache,
                &CancelToken::new(),
                &|_| {},
            )
            .groups
        } else {
            Vec::new()
        };
        let found = find_similar_projects(&index, &scope, &files, &[], &CancelToken::new());
        (index, found)
    }

    fn pair(index: &Index, a: &str, b: &str) -> Vec<NodeId> {
        let mut v = vec![at(index, a), at(index, b)];
        v.sort();
        v
    }

    #[test]
    fn similar_by_root_commit() {
        let fx = Fixture::new();
        fx.project("code/blog", ".git");
        fx.project("code/blog-v2", ".git");
        write(&fx, "code/blog/src/a.rs", b"one");
        write(&fx, "code/blog-v2/src/b.rs", b"two, longer");
        reflog(&fx, "code/blog", &sha('a'), 1_700_000_000);
        reflog(&fx, "code/blog-v2", &sha('a'), 1_750_000_000);
        let (index, found) = similar(&fx, false);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].folders, pair(&index, "code/blog", "code/blog-v2"));
        assert_eq!(found[0].reason, SimilarReason::RootCommit);
        assert_eq!(found[0].newest, at(&index, "code/blog-v2"));

        // Different first commits: not similar.
        reflog(&fx, "code/blog-v2", &sha('b'), 1_750_000_000);
        assert!(similar(&fx, false).1.is_empty());
    }

    #[test]
    fn similar_by_remote() {
        let fx = Fixture::new();
        fx.project("code/blog", ".git");
        fx.project("code/blog_old", ".git");
        write(&fx, "code/blog/src/a.rs", b"one");
        write(&fx, "code/blog_old/src/b.rs", b"two, longer");
        age(&fx, "code/blog_old/src/b.rs", 10);
        remote(&fx, "code/blog", "https://example.com/me/blog.git");
        remote(&fx, "code/blog_old", "https://example.com/me/blog/");
        let (index, found) = similar(&fx, false);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].folders, pair(&index, "code/blog", "code/blog_old"));
        assert_eq!(found[0].reason, SimilarReason::Remote);
        // No commit times: the newest source file decides.
        assert_eq!(found[0].newest, at(&index, "code/blog"));

        remote(&fx, "code/blog_old", "https://example.com/me/other");
        assert!(similar(&fx, false).1.is_empty());
    }

    /// Two `package.json` projects with `n` small source files each (plus
    /// the marker), of which the first `same` are identical.
    fn overlap(n: usize, same: usize) -> Fixture {
        let fx = Fixture::new();
        fx.project("code/site", "package.json");
        fx.project("code/site_v2", "package.json");
        for i in 0..n {
            write(&fx, &format!("code/site/src/f{i}.js"), &bytes(i as u8, 64));
            let seed = if i < same {
                i as u8
            } else {
                200u8.wrapping_add(i as u8)
            };
            write(&fx, &format!("code/site_v2/src/f{i}.js"), &bytes(seed, 64));
        }
        fx
    }

    #[test]
    fn similar_by_80_percent_source() {
        // 100 source files each: the marker and 79 more identical is 80 %.
        let (index, found) = similar(&overlap(99, 79), false);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].folders, pair(&index, "code/site", "code/site_v2"));
        assert_eq!(found[0].reason, SimilarReason::SourceOverlap(80));
        // 79 %: no.
        assert!(similar(&overlap(99, 78), false).1.is_empty());

        // A file in a shared duplicate group counts even under another name:
        // the marker, 6 of 8 small files and the big file make 8 of 10.
        let fx = overlap(8, 6);
        write(&fx, "code/site/media/big.bin", &bytes(7, 200_000));
        write(&fx, "code/site_v2/assets/clip.bin", &bytes(7, 200_000));
        assert!(similar(&fx, false).1.is_empty(), "70 % without the groups");
        let (_, found) = similar(&fx, true);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].reason, SimilarReason::SourceOverlap(80));
    }

    #[test]
    fn suffix_rule() {
        let fx = Fixture::new();
        for p in ["blog", "blog-project", "myblog", "blogx", "blog.old"] {
            let proj = format!("code/{p}");
            fx.project(&proj, ".git");
            write(&fx, &format!("{proj}/src/{p}.rs"), p.as_bytes());
            remote(&fx, &proj, "https://example.com/me/blog");
        }
        let (index, found) = similar(&fx, false);
        let mut pairs: Vec<Vec<NodeId>> = found.iter().map(|s| s.folders.clone()).collect();
        pairs.sort();
        let mut want = vec![
            pair(&index, "code/blog", "code/blog-project"),
            pair(&index, "code/blog", "code/blog.old"),
        ];
        want.sort();
        assert_eq!(pairs, want);
        // Not siblings: never.
        let fx = Fixture::new();
        for p in ["a/blog", "b/blog-project"] {
            fx.project(p, ".git");
            remote(&fx, p, "https://example.com/me/blog");
        }
        assert!(similar(&fx, false).1.is_empty());
    }

    #[test]
    fn similar_projects_never_overlap_folder_groups() {
        let fx = Fixture::new();
        for p in ["code/blog", "code/blog-copy"] {
            fx.project(p, ".git");
            write(&fx, &format!("{p}/src/main.rs"), &bytes(1, 150_000));
            remote(&fx, p, "https://example.com/me/blog");
        }
        let (index, scope) = world(&fx);
        let dupes = folders(&fx, &index, &scope);
        assert_eq!(dupes.len(), 1, "they are duplicate folders");
        assert_eq!(
            find_similar_projects(&index, &scope, &[], &[], &CancelToken::new()).len(),
            1,
            "and would look similar"
        );
        assert!(find_similar_projects(&index, &scope, &[], &dupes, &CancelToken::new()).is_empty());
    }
}
