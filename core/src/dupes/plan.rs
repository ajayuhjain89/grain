//! The Duplicates total and the checks before a duplicates action (spec
//! §A3, §A5).
//!
//! - [`duplicates_total`]: what removing every extra copy would free:
//!   [`totals::of`] over every removable copy of every group, ticked or not.
//!   A clone counts only its private bytes and a hard link nothing, as
//!   everywhere else, and a file counts once.
//! - [`check_plan`]: per group, the keeper is not a target, still exists and
//!   is unchanged (inode, size, mtime) on disk; a group whose every copy is
//!   targeted is refused; every target is unchanged since the scan. A
//!   folder copy (the keeper and every target) is also walked on disk again
//!   all the way down (`tree`, [`super::folders::tree_unchanged`]): a file
//!   added, removed or edited at any depth, or a new `.git` object, fails
//!   it. Any failure skips all of that group's targets (spec §A5), so the
//!   last copy of anything is never removed.

use super::keep::{group_key, Group, GroupKey, GroupKind};
use crate::index::{Index, NodeId};
use crate::totals::{self, Totals};
use std::collections::{HashMap, HashSet};

/// Why a group's targets (or one target) were left out of a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The keeper (or a copy that may only be kept) was among the targets,
    /// or inside one.
    KeeperTargeted,
    /// The keeper's inode, size or mtime is not what the check saw: "The
    /// copy Grain was keeping changed — checked again".
    KeeperChanged,
    /// The keeper is no longer on disk.
    KeeperGone,
    /// This target changed or vanished since the check.
    TargetChanged,
    /// Every copy of the group was targeted.
    WholeGroup,
    /// The target is in no duplicate group.
    NotAMember,
}

/// What may go to the Trash, and what was left out and why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DupePlanCheck {
    /// Targets that passed, in the order given (each once).
    pub allowed: Vec<NodeId>,
    /// One entry per skipped group (its key), or per target for
    /// [`SkipReason::NotAMember`] (keyed by the target alone: [`group_key`]
    /// of it).
    pub skipped: Vec<(GroupKey, SkipReason)>,
}

/// Every removable copy of every group, ticked or not: the members that are
/// neither the keeper nor keeper-only.
pub fn removable(groups: &[Group]) -> Vec<NodeId> {
    groups.iter().flat_map(Group::removable).collect()
}

/// The Duplicates total (spec §A3): [`totals::of`] over [`removable`].
pub fn duplicates_total(index: &Index, groups: &[Group]) -> Totals {
    totals::of(index, &removable(groups))
}

/// The on-disk state `(inode, size, mtime)` of `id` matches the index.
/// A folder's size on disk is not its contents', so a folder is checked by
/// inode and mtime (entries added, removed or renamed change it).
fn unchanged(index: &Index, id: NodeId, kind: GroupKind, now: Option<(u64, u64, i64)>) -> bool {
    let n = index.node(id);
    let Some((inode, size, mtime)) = now else {
        return false;
    };
    let size_ok = kind == GroupKind::Folder || n.is_dir() || size == n.logical;
    inode == n.inode && mtime == n.mtime && size_ok
}

/// Whether `id` is `of` or inside it.
fn at_or_under(index: &Index, id: NodeId, of: &HashSet<NodeId>) -> bool {
    let mut cur = id.0;
    while cur != u32::MAX {
        if of.contains(&NodeId(cur)) {
            return true;
        }
        cur = index.node(NodeId(cur)).parent;
    }
    false
}

/// The plan check for trashing `targets` (spec §A5). `stat` is the on-disk
/// state of a node now (`lstat`): `None` when it is gone. `tree` says
/// whether a folder copy's whole tree on disk is still what the index
/// lists ([`super::folders::tree_unchanged`]). See the module docs.
pub fn check_plan(
    index: &Index,
    groups: &[Group],
    targets: &[NodeId],
    stat: &dyn Fn(NodeId) -> Option<(u64, u64, i64)>,
    tree: &dyn Fn(NodeId) -> bool,
) -> DupePlanCheck {
    let mut out = DupePlanCheck::default();
    let mut member_of: HashMap<NodeId, usize> = HashMap::new();
    for (gi, g) in groups.iter().enumerate() {
        for &m in &g.members {
            member_of.entry(m).or_insert(gi);
        }
    }
    // Targets per group, in the order given, each once.
    let mut seen = HashSet::new();
    let mut per_group: Vec<Vec<NodeId>> = vec![Vec::new(); groups.len()];
    let mut order: Vec<usize> = Vec::new();
    for &t in targets {
        if !seen.insert(t) {
            continue;
        }
        match member_of.get(&t) {
            Some(&gi) => {
                if per_group[gi].is_empty() {
                    order.push(gi);
                }
                per_group[gi].push(t);
            }
            None => out
                .skipped
                .push((group_key(index, &[t]), SkipReason::NotAMember)),
        }
    }
    // Each group on its own.
    let mut passed: Vec<(usize, Vec<NodeId>)> = Vec::new();
    for gi in order {
        let g = &groups[gi];
        let ts = &per_group[gi];
        let reason = if g.members.iter().all(|m| ts.contains(m)) {
            Some(SkipReason::WholeGroup)
        } else if ts
            .iter()
            .any(|t| *t == g.keeper || g.keeper_only.contains(t))
        {
            Some(SkipReason::KeeperTargeted)
        } else {
            let folder = g.kind == GroupKind::Folder;
            match stat(g.keeper) {
                None => Some(SkipReason::KeeperGone),
                now if !unchanged(index, g.keeper, g.kind, now) => Some(SkipReason::KeeperChanged),
                _ if folder && !tree(g.keeper) => Some(SkipReason::KeeperChanged),
                _ => None,
            }
        };
        if let Some(r) = reason {
            out.skipped.push((g.key.clone(), r));
            continue;
        }
        // Any target changed or gone: none of the group's targets go
        // (spec §A5: any failure skips that group's targets).
        if ts.iter().any(|&t| {
            !unchanged(index, t, g.kind, stat(t)) || (g.kind == GroupKind::Folder && !tree(t))
        }) {
            out.skipped.push((g.key.clone(), SkipReason::TargetChanged));
            continue;
        }
        passed.push((gi, ts.clone()));
    }
    // A keeper inside another group's target (a file group's keeper inside
    // a folder copy being trashed) would go too: skip that group, until no
    // remaining target holds a keeper of a group still acting.
    loop {
        let all: HashSet<NodeId> = passed
            .iter()
            .flat_map(|(_, ts)| ts.iter().copied())
            .collect();
        let hit = passed
            .iter()
            .position(|(gi, _)| at_or_under(index, groups[*gi].keeper, &all));
        let Some(pos) = hit else {
            break;
        };
        let (gi, _) = passed.remove(pos);
        out.skipped
            .push((groups[gi].key.clone(), SkipReason::KeeperTargeted));
    }
    let mut keep: HashSet<NodeId> = passed.into_iter().flat_map(|(_, ts)| ts).collect();
    out.allowed = targets.iter().copied().filter(|t| keep.remove(t)).collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dupes::folders::FolderGroup;
    use crate::dupes::keep::tests::{clear, fg, id, ov, scope, MB, NOW};
    use crate::dupes::keep::{arrange, CopyPersonal, Strategy};
    use crate::index::flags;
    use crate::testkit::VirtualTree;

    fn stat_of(index: &Index) -> impl Fn(NodeId) -> Option<(u64, u64, i64)> + '_ {
        |n| {
            let node = index.node(n);
            Some((node.inode, node.logical, node.mtime))
        }
    }

    /// Documents (kept), Downloads and Desktop copies of one file.
    fn three() -> (crate::index::Index, Vec<Group>, [NodeId; 3]) {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Desktop/a.bin", 2 * MB, 1);
        let index = t.finish();
        let ids = [
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
            id(&index, "~/Desktop/a.bin"),
        ];
        let (_c, o) = ov();
        let groups = arrange(
            &index,
            &scope(),
            vec![fg(ids.to_vec(), vec![])],
            Vec::new(),
            Strategy::Recommended,
            &o,
            &clear,
        );
        assert_eq!(groups[0].keeper, ids[0]);
        (index, groups, ids)
    }

    #[test]
    fn plan_refuses_the_keeper_and_whole_groups() {
        let (index, groups, [docs, dl, desk]) = three();
        let key = groups[0].key.clone();
        let st = stat_of(&index);
        let c = check_plan(&index, &groups, &[dl, docs], &st, &|_| true);
        assert!(c.allowed.is_empty());
        assert_eq!(c.skipped, vec![(key.clone(), SkipReason::KeeperTargeted)]);
        let c = check_plan(&index, &groups, &[dl, desk, docs], &st, &|_| true);
        assert!(c.allowed.is_empty());
        assert_eq!(c.skipped, vec![(key.clone(), SkipReason::WholeGroup)]);
        // The extras alone pass, each once.
        let c = check_plan(&index, &groups, &[desk, dl, desk], &st, &|_| true);
        assert_eq!(c.allowed, vec![desk, dl]);
        assert!(c.skipped.is_empty());
        // Something in no group (the folder holding the keeper) never
        // passes.
        let c = check_plan(&index, &groups, &[id(&index, "~/Documents")], &st, &|_| {
            true
        });
        assert!(c.allowed.is_empty());
        assert_eq!(c.skipped[0].1, SkipReason::NotAMember);
    }

    #[test]
    fn plan_refuses_a_keeper_only_copy() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Pictures/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1);
        let index = t.finish();
        let (p1, p2, dl) = (
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Pictures/a.bin"),
            id(&index, "~/Downloads/a.bin"),
        );
        let (_c, o) = ov();
        let groups = arrange(
            &index,
            &scope(),
            vec![fg(vec![dl], vec![p1, p2])],
            Vec::new(),
            Strategy::Recommended,
            &o,
            &clear,
        );
        let other = if groups[0].keeper == p1 { p2 } else { p1 };
        let c = check_plan(&index, &groups, &[dl, other], &stat_of(&index), &|_| true);
        assert!(c.allowed.is_empty());
        assert_eq!(c.skipped[0].1, SkipReason::KeeperTargeted);
    }

    #[test]
    fn plan_skips_a_group_whose_keeper_changed() {
        let (index, groups, [docs, dl, desk]) = three();
        let key = groups[0].key.clone();
        let base = stat_of(&index);
        for change in 0..3 {
            let st = |n: NodeId| {
                let (i, s, m) = base(n)?;
                if n != docs {
                    return Some((i, s, m));
                }
                Some(match change {
                    0 => (i + 1, s, m),
                    1 => (i, s + 1, m),
                    _ => (i, s, m + 1),
                })
            };
            let c = check_plan(&index, &groups, &[dl, desk], &st, &|_| true);
            assert!(c.allowed.is_empty(), "change {change}");
            assert_eq!(c.skipped, vec![(key.clone(), SkipReason::KeeperChanged)]);
        }
    }

    #[test]
    fn plan_skips_a_group_whose_keeper_vanished() {
        let (index, groups, [docs, dl, desk]) = three();
        let base = stat_of(&index);
        let st = |n: NodeId| if n == docs { None } else { base(n) };
        let c = check_plan(&index, &groups, &[dl, desk], &st, &|_| true);
        assert!(c.allowed.is_empty());
        assert_eq!(
            c.skipped,
            vec![(groups[0].key.clone(), SkipReason::KeeperGone)]
        );
    }

    #[test]
    fn plan_skips_the_group_of_a_changed_target() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Desktop/a.bin", 2 * MB, 1)
            .file("~/Documents/b.bin", 3 * MB, 1)
            .file("~/Downloads/b.bin", 3 * MB, 1);
        let index = t.finish();
        let a = [
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
            id(&index, "~/Desktop/a.bin"),
        ];
        let b = [
            id(&index, "~/Documents/b.bin"),
            id(&index, "~/Downloads/b.bin"),
        ];
        let (_c, o) = ov();
        let groups = arrange(
            &index,
            &scope(),
            vec![fg(a.to_vec(), vec![]), fg(b.to_vec(), vec![])],
            Vec::new(),
            Strategy::Recommended,
            &o,
            &clear,
        );
        assert_eq!((groups[0].keeper, groups[1].keeper), (a[0], b[0]));
        let base = stat_of(&index);
        let targets = [a[1], a[2], b[1]];
        // One target touched: its whole group is skipped, the other group
        // still goes.
        let st = |n: NodeId| {
            let (i, s, m) = base(n)?;
            Some(if n == a[1] { (i, s, m + 60) } else { (i, s, m) })
        };
        let c = check_plan(&index, &groups, &targets, &st, &|_| true);
        assert_eq!(c.allowed, vec![b[1]]);
        assert_eq!(
            c.skipped,
            vec![(groups[0].key.clone(), SkipReason::TargetChanged)]
        );
        // A vanished target skips its group the same way.
        let st = |n: NodeId| if n == a[2] { None } else { base(n) };
        let c = check_plan(&index, &groups, &targets, &st, &|_| true);
        assert_eq!(c.allowed, vec![b[1]]);
        assert_eq!(
            c.skipped,
            vec![(groups[0].key.clone(), SkipReason::TargetChanged)]
        );
    }

    #[test]
    fn plan_never_trashes_a_keeper_inside_another_target() {
        // Folder copies A and B; a file group whose keeper is B/f.
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/A/f.bin", 2 * MB, 1)
            .file("~/Documents/A/g.bin", 2 * MB, 1)
            .file("~/Documents/B/f.bin", 2 * MB, 1)
            .file("~/Documents/B/g.bin", 2 * MB, 1)
            .file("~/Downloads/f.bin", 2 * MB, 1);
        let index = t.finish();
        let (a, b) = (id(&index, "~/Documents/A"), id(&index, "~/Documents/B"));
        let (af, bf, dlf) = (
            id(&index, "~/Documents/A/f.bin"),
            id(&index, "~/Documents/B/f.bin"),
            id(&index, "~/Downloads/f.bin"),
        );
        let (_c, mut o) = ov();
        let fkey = group_key(&index, &[af, bf, dlf]);
        o.set_keeper(&fkey, "/Users/me/Documents/B/f.bin", index.node(bf).inode);
        let groups = arrange(
            &index,
            &scope(),
            vec![fg(vec![af, bf, dlf], vec![])],
            vec![FolderGroup {
                fingerprint: [1; 32],
                bytes: 4 * MB,
                copies: vec![a, b],
                keeper_only: vec![],
            }],
            Strategy::Recommended,
            &o,
            &clear,
        );
        assert_eq!(groups[0].keeper, bf);
        assert_eq!(groups[1].keeper, a);
        // Trashing B takes the file group's keeper with it: that group's
        // targets are skipped, A/f stays with A.
        let c = check_plan(&index, &groups, &[b, af, dlf], &stat_of(&index), &|_| true);
        // A/f is a target of the file group, skipped with it.
        assert_eq!(c.allowed, vec![b]);
        assert_eq!(c.skipped, vec![(fkey, SkipReason::KeeperTargeted)]);
    }

    /// Two identical project folders on disk (`blog`, `blog-copy`), scanned,
    /// as one arranged folder group: (index, groups, keeper, target, fixture).
    fn two_projects() -> (crate::testkit::Fixture, Index, Vec<Group>, NodeId, NodeId) {
        use crate::dupes::folders::tests::{bytes, folders, world, write};
        let fx = crate::testkit::Fixture::new();
        for root in ["blog", "blog-copy"] {
            write(
                &fx,
                &format!("{root}/src/deep/er/main.rs"),
                &bytes(1, 200_000),
            );
            write(&fx, &format!("{root}/Cargo.toml"), b"[package]\n");
            write(&fx, &format!("{root}/.git/HEAD"), b"ref: refs/heads/main\n");
            write(
                &fx,
                &format!("{root}/.git/objects/ab/cdef01"),
                b"commit one",
            );
        }
        let (index, scope) = world(&fx);
        let found = folders(&fx, &index, &scope);
        assert_eq!(found.len(), 1, "{found:?}");
        let (_c, o) = ov();
        let groups = arrange(
            &index,
            &scope,
            Vec::new(),
            found,
            Strategy::Recommended,
            &o,
            &clear,
        );
        let keeper = groups[0].keeper;
        let target = groups[0].removable().next().unwrap();
        (fx, index, groups, keeper, target)
    }

    /// `lstat` and the on-disk tree walk, as the engine runs them.
    fn on_disk(
        index: &Index,
    ) -> (
        impl Fn(NodeId) -> Option<Stat> + '_,
        impl Fn(NodeId) -> bool + '_,
    ) {
        (
            move |id| disk_stat(index, id),
            move |id| disk_tree(index, id),
        )
    }

    type Stat = (u64, u64, i64);

    fn disk_stat(index: &Index, id: NodeId) -> Option<Stat> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(index.path(id)).ok()?;
        Some((m.ino(), m.len(), m.mtime()))
    }

    fn disk_tree(index: &Index, id: NodeId) -> bool {
        crate::dupes::folders::tree_unchanged(
            index,
            id,
            &index.path(id),
            &crate::scan::CancelToken::new(),
        )
    }

    fn rel_of(index: &Index, id: NodeId) -> String {
        let root = index.display_path(index.root());
        index.display_path(id)[root.len() + 1..].to_string()
    }

    #[test]
    fn plan_allows_an_unchanged_folder_group() {
        let (_fx, index, groups, _keeper, target) = two_projects();
        let (st, tree) = on_disk(&index);
        let c = check_plan(&index, &groups, &[target], &st, &tree);
        assert_eq!(c.allowed, vec![target]);
        assert!(c.skipped.is_empty());
    }

    #[test]
    fn plan_skips_a_folder_target_with_a_file_added_deep_after_the_scan() {
        let (fx, index, groups, _keeper, target) = two_projects();
        let at = rel_of(&index, target);
        crate::dupes::folders::tests::write(&fx, &format!("{at}/src/deep/er/new.rs"), b"new work");
        let (st, tree) = on_disk(&index);
        let c = check_plan(&index, &groups, &[target], &st, &tree);
        assert!(c.allowed.is_empty());
        assert_eq!(
            c.skipped,
            vec![(groups[0].key.clone(), SkipReason::TargetChanged)]
        );
    }

    #[test]
    fn plan_skips_a_folder_target_with_a_new_commit_object() {
        let (fx, index, groups, _keeper, target) = two_projects();
        let at = rel_of(&index, target);
        crate::dupes::folders::tests::write(&fx, &format!("{at}/.git/objects/12/345678"), b"two");
        let (st, tree) = on_disk(&index);
        let c = check_plan(&index, &groups, &[target], &st, &tree);
        assert!(c.allowed.is_empty());
        assert_eq!(
            c.skipped,
            vec![(groups[0].key.clone(), SkipReason::TargetChanged)]
        );
    }

    #[test]
    fn plan_skips_a_folder_group_whose_keeper_lost_a_deep_file() {
        let (fx, index, groups, keeper, target) = two_projects();
        let at = rel_of(&index, keeper);
        std::fs::remove_file(fx.root().join(format!("{at}/src/deep/er/main.rs"))).unwrap();
        let (st, tree) = on_disk(&index);
        let c = check_plan(&index, &groups, &[target], &st, &tree);
        assert!(c.allowed.is_empty());
        assert_eq!(
            c.skipped,
            vec![(groups[0].key.clone(), SkipReason::KeeperChanged)]
        );
        // A new object in the keeper's .git fails it the same way.
        let (fx, index, groups, keeper, target) = two_projects();
        let at = rel_of(&index, keeper);
        crate::dupes::folders::tests::write(&fx, &format!("{at}/.git/objects/12/345678"), b"two");
        let (st, tree) = on_disk(&index);
        let c = check_plan(&index, &groups, &[target], &st, &tree);
        assert!(c.allowed.is_empty());
        assert_eq!(c.skipped[0].1, SkipReason::KeeperChanged);
    }

    #[test]
    fn duplicates_total_counts_unticked_extras_and_clone_private_bytes_only() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Documents/p.bin", 3 * MB, 1)
            .file("~/Downloads/p.bin", 3 * MB, 1)
            .file("~/Documents/c.bin", 5 * MB, 1)
            .file("~/Downloads/c.bin", 5 * MB, 1)
            .file("~/Documents/k.bin", 7 * MB, 1)
            .file("~/Pictures/k.bin", 7 * MB, 1)
            .file("~/Downloads/k.bin", 7 * MB, 1);
        let mut index = t.finish();
        let a = [
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
        ];
        let p = [
            id(&index, "~/Documents/p.bin"),
            id(&index, "~/Downloads/p.bin"),
        ];
        let c = [
            id(&index, "~/Documents/c.bin"),
            id(&index, "~/Downloads/c.bin"),
        ];
        let k = [
            id(&index, "~/Documents/k.bin"),
            id(&index, "~/Pictures/k.bin"),
            id(&index, "~/Downloads/k.bin"),
        ];
        // The clones share all but 100 kB.
        for &n in &c {
            let node = index.node_mut(n);
            node.private = 100_000;
            node.flags |= flags::CLONE;
        }
        let (_cl, o) = ov();
        let personal = |n: NodeId| {
            if n == p[1] {
                CopyPersonal::Personal
            } else {
                CopyPersonal::No
            }
        };
        let mut clones = fg(c.to_vec(), vec![]);
        clones.clone_like = true;
        let groups = arrange(
            &index,
            &scope(),
            vec![
                fg(a.to_vec(), vec![]),
                fg(p.to_vec(), vec![]),
                clones,
                // Two protected copies: only the Downloads one is an extra.
                fg(vec![k[2]], vec![k[0], k[1]]),
            ],
            Vec::new(),
            Strategy::Recommended,
            &o,
            &personal,
        );
        assert_eq!(groups.len(), 4);
        assert!(groups[1].ticked.is_empty(), "personal: unticked");
        assert!(groups[2].ticked.is_empty(), "clones: unticked");
        let total = duplicates_total(&index, &groups);
        assert_eq!(total.reclaimable, 2 * MB + 3 * MB + 100_000 + 7 * MB);
        assert_eq!(total.on_disk, 2 * MB + 3 * MB + 5 * MB + 7 * MB);
        assert_eq!(
            removable(&groups),
            vec![a[1], p[1], c[1], k[2]],
            "keepers and keeper-only copies never count"
        );
        assert_eq!(duplicates_total(&index, &[]), Totals::default());
    }
}
