//! Which copy of a duplicate group is kept and which are ticked (spec §A3).
//!
//! - The **keeper**: a protected (or iCloud Drive) copy always, since it
//!   can't be removed; else the copy the user picked for this group, while
//!   the group's members are unchanged; else the one the [`Strategy`] picks.
//!   "Recommended" is the most "home" place ([`place_rank`]), then the
//!   oldest, then the shortest path. The index has no birth time, so
//!   "oldest" is by `mtime`.
//! - The **ticks**: every removable copy but the keeper, unless the group is
//!   clone-like (removing a clone frees little) or a copy is personal,
//!   unreadable or not read yet (3b): such a group shows all unticked.
//! - A group is keyed by its sorted member list of (path, inode)
//!   ([`group_key`]), so a new copy or a changed member is a new group that
//!   shows again, with no remembered keeper.
//!
//! Groups the user kept, or put off for less than 30 days, are left out, and
//! so are groups with no copy that may be removed (every copy protected, or
//! one copy left).

use super::find::FileGroup;
use super::folders::FolderGroup;
use super::scope::{place_rank, DupeScope};
use crate::index::{Index, NodeId};
use crate::overrides::Overrides;
use serde::{Deserialize, Serialize};

/// How the keeper is picked (spec §A3's strategy menu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Strategy {
    /// The most "home" place, then the oldest, then the shortest path.
    #[default]
    Recommended,
    /// The most recently modified copy.
    Newest,
    /// The least recently modified copy.
    Oldest,
    /// The copy with the shortest path.
    ShortestPath,
}

/// What 3b knows about one copy's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyPersonal {
    /// Read, and not personal.
    No,
    /// Sensitive or maybe personal.
    Personal,
    /// Not read yet.
    Unread,
    /// Couldn't be read.
    Unreadable,
}

/// A duplicate group's identity: hex BLAKE3 over its sorted member list of
/// (path, inode).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GroupKey(pub String);

/// What a group holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    /// Identical files.
    File,
    /// Identical folders (or whole packages).
    Folder,
    /// Identical files that share their space as APFS clones.
    Clone,
}

/// Whether the group's copies may be ticked by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonalState {
    /// Every copy read and none personal.
    Clear,
    /// Some copy not read yet: "Checking whether these are personal…".
    Checking,
    /// Some copy personal or unreadable: "Holds personal files — tick the
    /// copies you want to remove".
    Personal,
}

/// One duplicate group, arranged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub key: GroupKey,
    pub kind: GroupKind,
    /// Every copy, keeper-only ones included, in id order.
    pub members: Vec<NodeId>,
    /// The copies that may only ever be kept (protected, iCloud Drive), in
    /// id order. Never ticked, never a target.
    pub keeper_only: Vec<NodeId>,
    /// The copy kept. Never ticked, never a target.
    pub keeper: NodeId,
    /// The copies ticked by default, in id order.
    pub ticked: Vec<NodeId>,
    pub personal: PersonalState,
}

impl Group {
    /// The copies that may be removed: every member but the keeper and the
    /// keeper-only ones, in id order.
    pub fn removable(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.members
            .iter()
            .copied()
            .filter(|&m| m != self.keeper && !self.keeper_only.contains(&m))
    }
}

/// The key of the group whose members are `members`: hex BLAKE3 over the
/// sorted (display path, inode) list.
pub fn group_key(index: &Index, members: &[NodeId]) -> GroupKey {
    let mut list: Vec<(String, u64)> = members
        .iter()
        .map(|&id| (index.display_path(id), index.node(id).inode))
        .collect();
    list.sort();
    list.dedup();
    let mut h = blake3::Hasher::new();
    for (path, inode) in &list {
        h.update(&(path.len() as u64).to_le_bytes());
        h.update(path.as_bytes());
        h.update(&inode.to_le_bytes());
    }
    GroupKey(h.finalize().to_hex().to_string())
}

/// The groups to show: keeper and ticks for each, hidden and unremovable
/// groups left out. File groups first, then folder groups, each in the
/// order given. See the module docs.
pub fn arrange(
    index: &Index,
    scope: &DupeScope,
    files: Vec<FileGroup>,
    folders: Vec<FolderGroup>,
    strategy: Strategy,
    ov: &Overrides,
    personal: &dyn Fn(NodeId) -> CopyPersonal,
) -> Vec<Group> {
    let files = files.into_iter().map(|g| {
        let kind = if g.clone_like {
            GroupKind::Clone
        } else {
            GroupKind::File
        };
        (kind, g.copies, g.keeper_only)
    });
    let folders = folders
        .into_iter()
        .map(|g| (GroupKind::Folder, g.copies, g.keeper_only));
    files
        .chain(folders)
        .filter_map(|(kind, copies, keeper_only)| {
            one(
                index,
                scope,
                kind,
                copies,
                keeper_only,
                strategy,
                ov,
                personal,
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn one(
    index: &Index,
    scope: &DupeScope,
    kind: GroupKind,
    mut copies: Vec<NodeId>,
    mut keeper_only: Vec<NodeId>,
    strategy: Strategy,
    ov: &Overrides,
    personal: &dyn Fn(NodeId) -> CopyPersonal,
) -> Option<Group> {
    copies.sort();
    copies.dedup();
    keeper_only.sort();
    keeper_only.dedup();
    copies.retain(|c| !keeper_only.contains(c));
    let mut members: Vec<NodeId> = copies.iter().chain(&keeper_only).copied().collect();
    members.sort();
    if members.len() < 2 {
        return None;
    }
    let key = group_key(index, &members);
    if ov.group_hidden(&key) {
        return None;
    }
    // A keeper-only copy always wins: pick among those when there are any.
    let pool: &[NodeId] = if keeper_only.is_empty() {
        &copies
    } else {
        &keeper_only
    };
    let picked = ov.keeper_for(&key).and_then(|(path, inode)| {
        pool.iter()
            .copied()
            .find(|&m| index.node(m).inode == inode && index.display_path(m) == path)
    });
    let keeper = picked.unwrap_or_else(|| by_strategy(index, scope, pool, strategy));
    let removable: Vec<NodeId> = copies.iter().copied().filter(|&c| c != keeper).collect();
    if removable.is_empty() {
        return None;
    }
    let states: Vec<CopyPersonal> = members.iter().map(|&m| personal(m)).collect();
    let personal = if states
        .iter()
        .any(|s| matches!(s, CopyPersonal::Personal | CopyPersonal::Unreadable))
    {
        PersonalState::Personal
    } else if states.contains(&CopyPersonal::Unread) {
        PersonalState::Checking
    } else {
        PersonalState::Clear
    };
    let ticked = if kind == GroupKind::Clone || personal != PersonalState::Clear {
        Vec::new()
    } else {
        removable
    };
    Some(Group {
        key,
        kind,
        members,
        keeper_only,
        keeper,
        ticked,
        personal,
    })
}

/// The copy `strategy` keeps among `pool` (not empty). Every order ends in
/// the node id, so the pick is stable.
fn by_strategy(index: &Index, scope: &DupeScope, pool: &[NodeId], strategy: Strategy) -> NodeId {
    struct Facts {
        id: NodeId,
        rank: u8,
        mtime: i64,
        len: usize,
        path: String,
    }
    let facts = pool.iter().map(|&id| {
        let path = index.display_path(id);
        Facts {
            id,
            rank: place_rank(index, id, scope),
            mtime: index.node(id).mtime,
            len: path.chars().count(),
            path,
        }
    });
    let best = facts.min_by(|a, b| {
        let recommended = || {
            (a.rank, a.mtime, a.len, &a.path, a.id).cmp(&(b.rank, b.mtime, b.len, &b.path, b.id))
        };
        match strategy {
            Strategy::Recommended => recommended(),
            Strategy::Newest => b.mtime.cmp(&a.mtime).then_with(recommended),
            Strategy::Oldest => a.mtime.cmp(&b.mtime).then_with(recommended),
            Strategy::ShortestPath => a.len.cmp(&b.len).then_with(recommended),
        }
    });
    best.map_or(pool[0], |f| f.id)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::dupes::find::FileGroup;
    use crate::overrides::{Clock, ItemKey};
    use crate::testkit::{VirtualTree, VIRTUAL_HOME};
    use std::path::Path;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    pub(crate) const MB: u64 = 1_000_000;
    pub(crate) const NOW: i64 = 1_800_000_000;

    pub(crate) struct FakeClock(pub AtomicI64);

    impl FakeClock {
        pub(crate) fn set(&self, t: i64) {
            self.0.store(t, Ordering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    pub(crate) fn scope() -> DupeScope {
        DupeScope {
            home: VIRTUAL_HOME.to_string(),
            min_size: MB,
            excluded: Vec::new(),
            screenshot_dir: None,
        }
    }

    pub(crate) fn id(index: &Index, path: &str) -> NodeId {
        let p = match path.strip_prefix('~') {
            Some(rest) => format!("{VIRTUAL_HOME}{rest}"),
            None => path.to_string(),
        };
        index
            .find(Path::new(&p))
            .unwrap_or_else(|| panic!("{p} not in the index"))
    }

    pub(crate) fn fg(copies: Vec<NodeId>, keeper_only: Vec<NodeId>) -> FileGroup {
        FileGroup {
            digest: [7; 32],
            size: 2 * MB,
            copies,
            keeper_only,
            clone_like: false,
        }
    }

    pub(crate) fn ov() -> (Arc<FakeClock>, Overrides) {
        let clock = Arc::new(FakeClock(AtomicI64::new(NOW)));
        (clock.clone(), Overrides::empty(clock))
    }

    pub(crate) fn clear(_: NodeId) -> CopyPersonal {
        CopyPersonal::No
    }

    fn keeper_of(index: &Index, g: &[Group]) -> String {
        assert_eq!(g.len(), 1, "{g:?}");
        index.display_path(g[0].keeper)
    }

    fn arrange1(index: &Index, files: Vec<FileGroup>, s: Strategy, o: &Overrides) -> Vec<Group> {
        arrange(index, &scope(), files, Vec::new(), s, o, &clear)
    }

    #[test]
    fn recommended_keeps_the_home_copy() {
        let mut t = VirtualTree::new(NOW);
        // The Downloads copy is older; place still wins.
        t.file("~/Downloads/a.bin", 2 * MB, 10)
            .file("~/Documents/a.bin", 2 * MB, 1);
        let index = t.finish();
        let (dl, docs) = (
            id(&index, "~/Downloads/a.bin"),
            id(&index, "~/Documents/a.bin"),
        );
        let (_c, o) = ov();
        let g = arrange1(
            &index,
            vec![fg(vec![dl, docs], vec![])],
            Strategy::Recommended,
            &o,
        );
        assert_eq!(keeper_of(&index, &g), "/Users/me/Documents/a.bin");
        assert_eq!(g[0].ticked, vec![dl]);
        assert_eq!(g[0].kind, GroupKind::File);
        assert_eq!(g[0].personal, PersonalState::Clear);
    }

    #[test]
    fn ties_go_to_oldest_then_shortest() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/new.bin", 2 * MB, 1)
            .file("~/Documents/older-copy.bin", 2 * MB, 5)
            .file("~/Pictures/longer-name.bin", 2 * MB, 9)
            .file("~/Movies/x.bin", 2 * MB, 9);
        let index = t.finish();
        let (o1, o2) = (
            id(&index, "~/Documents/new.bin"),
            id(&index, "~/Documents/older-copy.bin"),
        );
        let (_c, o) = ov();
        let g = arrange1(
            &index,
            vec![fg(vec![o1, o2], vec![])],
            Strategy::Recommended,
            &o,
        );
        assert_eq!(keeper_of(&index, &g), "/Users/me/Documents/older-copy.bin");
        // Same rank, same age: the shorter path.
        let (p, m) = (
            id(&index, "~/Pictures/longer-name.bin"),
            id(&index, "~/Movies/x.bin"),
        );
        let g = arrange1(
            &index,
            vec![fg(vec![p, m], vec![])],
            Strategy::Recommended,
            &o,
        );
        assert_eq!(keeper_of(&index, &g), "/Users/me/Movies/x.bin");
    }

    #[test]
    fn strategies_pick_newest_oldest_shortest() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/Work/Reports/a.bin", 2 * MB, 30)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Desktop/some/deeper/a.bin", 2 * MB, 10);
        let index = t.finish();
        let ids = vec![
            id(&index, "~/Documents/Work/Reports/a.bin"),
            id(&index, "~/Downloads/a.bin"),
            id(&index, "~/Desktop/some/deeper/a.bin"),
        ];
        let (_c, o) = ov();
        let pick = |s| {
            keeper_of(
                &index,
                &arrange1(&index, vec![fg(ids.clone(), vec![])], s, &o),
            )
        };
        assert_eq!(pick(Strategy::Newest), "/Users/me/Downloads/a.bin");
        assert_eq!(
            pick(Strategy::Oldest),
            "/Users/me/Documents/Work/Reports/a.bin"
        );
        assert_eq!(pick(Strategy::ShortestPath), "/Users/me/Downloads/a.bin");
        // Filed (rank 1) and oldest.
        assert_eq!(
            pick(Strategy::Recommended),
            "/Users/me/Documents/Work/Reports/a.bin"
        );
        let g = arrange1(&index, vec![fg(ids.clone(), vec![])], Strategy::Newest, &o);
        assert_eq!(g[0].ticked, vec![ids[0], ids[2]]);
    }

    #[test]
    fn keeper_only_always_keeps() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 30)
            .file("~/Downloads/locked.bin", 2 * MB, 1)
            .file("~/Desktop/a.bin", 2 * MB, 1);
        let index = t.finish();
        let (docs, locked, desk) = (
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/locked.bin"),
            id(&index, "~/Desktop/a.bin"),
        );
        let (_c, mut o) = ov();
        let files = || vec![fg(vec![docs, desk], vec![locked])];
        for s in [
            Strategy::Recommended,
            Strategy::Newest,
            Strategy::Oldest,
            Strategy::ShortestPath,
        ] {
            let g = arrange1(&index, files(), s, &o);
            assert_eq!(g[0].keeper, locked, "{s:?}");
            assert_eq!(g[0].ticked, vec![docs, desk]);
            assert!(!g[0].ticked.contains(&locked));
        }
        // Not even an override picks another copy over it.
        let key = group_key(&index, &[docs, locked, desk]);
        o.set_keeper(&key, "/Users/me/Documents/a.bin", index.node(docs).inode);
        let g = arrange1(&index, files(), Strategy::Recommended, &o);
        assert_eq!(g[0].key, key);
        assert_eq!(g[0].keeper, locked);
        assert_eq!(g[0].keeper_only, vec![locked]);
        assert_eq!(g[0].members, vec![docs, locked, desk]);
    }

    #[test]
    fn a_keeper_override_survives_until_the_group_changes() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Desktop/a.bin", 2 * MB, 1);
        let index = t.finish();
        let (docs, dl, desk) = (
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
            id(&index, "~/Desktop/a.bin"),
        );
        let (_c, mut o) = ov();
        let key = group_key(&index, &[docs, dl]);
        o.set_keeper(&key, "/Users/me/Downloads/a.bin", index.node(dl).inode);
        let g = arrange1(
            &index,
            vec![fg(vec![docs, dl], vec![])],
            Strategy::Recommended,
            &o,
        );
        assert_eq!(g[0].keeper, dl);
        assert_eq!(g[0].ticked, vec![docs]);
        // Across runs (any strategy) while the members are the same.
        let g = arrange1(
            &index,
            vec![fg(vec![dl, docs], vec![])],
            Strategy::Oldest,
            &o,
        );
        assert_eq!(g[0].keeper, dl);
        // A new copy: a new group, back to the strategy.
        let g = arrange1(
            &index,
            vec![fg(vec![docs, dl, desk], vec![])],
            Strategy::Recommended,
            &o,
        );
        assert_ne!(g[0].key, key);
        assert_eq!(g[0].keeper, docs);
        // A member changed (another inode at the path): the override names
        // no member any more.
        let mut index2 = index;
        index2.node_mut(dl).inode += 1000;
        let g = arrange1(
            &index2,
            vec![fg(vec![docs, dl], vec![])],
            Strategy::Recommended,
            &o,
        );
        assert_eq!(g[0].keeper, docs);
    }

    #[test]
    fn personal_or_unreadable_copy_unticks_the_group() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Desktop/a.bin", 2 * MB, 1);
        let index = t.finish();
        let ids = vec![
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
            id(&index, "~/Desktop/a.bin"),
        ];
        let (_c, o) = ov();
        for bad in [CopyPersonal::Personal, CopyPersonal::Unreadable] {
            // Even when the personal copy is the keeper.
            for &who in &ids {
                let f = |n: NodeId| if n == who { bad } else { CopyPersonal::No };
                let g = arrange(
                    &index,
                    &scope(),
                    vec![fg(ids.clone(), vec![])],
                    Vec::new(),
                    Strategy::Recommended,
                    &o,
                    &f,
                );
                assert_eq!(g[0].personal, PersonalState::Personal);
                assert!(g[0].ticked.is_empty());
            }
        }
        // Personal wins over unread.
        let f = |n: NodeId| {
            if n == ids[1] {
                CopyPersonal::Personal
            } else {
                CopyPersonal::Unread
            }
        };
        let g = arrange(
            &index,
            &scope(),
            vec![fg(ids.clone(), vec![])],
            Vec::new(),
            Strategy::Recommended,
            &o,
            &f,
        );
        assert_eq!(g[0].personal, PersonalState::Personal);
    }

    #[test]
    fn unread_copy_shows_checking_unticked() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1);
        let index = t.finish();
        let (docs, dl) = (
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
        );
        let (_c, o) = ov();
        let f = |n: NodeId| {
            if n == docs {
                CopyPersonal::Unread
            } else {
                CopyPersonal::No
            }
        };
        let g = arrange(
            &index,
            &scope(),
            vec![fg(vec![docs, dl], vec![])],
            Vec::new(),
            Strategy::Recommended,
            &o,
            &f,
        );
        assert_eq!(g[0].personal, PersonalState::Checking);
        assert!(g[0].ticked.is_empty());
        assert_eq!(g[0].keeper, docs);
    }

    #[test]
    fn clone_groups_are_never_ticked() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1);
        let index = t.finish();
        let (docs, dl) = (
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
        );
        let (_c, o) = ov();
        let mut g = fg(vec![docs, dl], vec![]);
        g.clone_like = true;
        let out = arrange1(&index, vec![g], Strategy::Recommended, &o);
        assert_eq!(out[0].kind, GroupKind::Clone);
        assert_eq!(out[0].personal, PersonalState::Clear);
        assert!(out[0].ticked.is_empty());
        assert_eq!(out[0].removable().collect::<Vec<_>>(), vec![dl]);
    }

    #[test]
    fn group_keep_hides_only_the_group() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Documents/b.bin", 3 * MB, 1)
            .file("~/Downloads/b.bin", 3 * MB, 1);
        let index = t.finish();
        let a = vec![
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
        ];
        let b = vec![
            id(&index, "~/Documents/b.bin"),
            id(&index, "~/Downloads/b.bin"),
        ];
        let (_c, mut o) = ov();
        let files = || vec![fg(a.clone(), vec![]), fg(b.clone(), vec![])];
        let both = arrange1(&index, files(), Strategy::Recommended, &o);
        assert_eq!(both.len(), 2);
        o.keep_group(&both[0].key);
        let left = arrange1(&index, files(), Strategy::Recommended, &o);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].members, b);
        // The files themselves are not kept: Suggestions and Junk still see
        // them.
        assert!(o.kept().is_empty());
        assert!(o.not_now_items().is_empty());
        for &m in &a {
            let k = ItemKey {
                path: index.display_path(m),
                inode: index.node(m).inode,
            };
            assert!(!o.is_hidden(&k));
        }
    }

    #[test]
    fn a_new_copy_makes_a_new_group() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1)
            .file("~/Desktop/a.bin", 2 * MB, 1);
        let index = t.finish();
        let (docs, dl, desk) = (
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
            id(&index, "~/Desktop/a.bin"),
        );
        let (_c, mut o) = ov();
        o.keep_group(&group_key(&index, &[docs, dl]));
        assert!(arrange1(
            &index,
            vec![fg(vec![docs, dl], vec![])],
            Strategy::Recommended,
            &o
        )
        .is_empty());
        let g = arrange1(
            &index,
            vec![fg(vec![docs, dl, desk], vec![])],
            Strategy::Recommended,
            &o,
        );
        assert_eq!(g.len(), 1);
        // The key is the member list, in any order; a changed inode is a
        // new key.
        assert_eq!(
            group_key(&index, &[dl, docs]),
            group_key(&index, &[docs, dl])
        );
        let mut index2 = index;
        let before = group_key(&index2, &[docs, dl]);
        index2.node_mut(dl).inode += 1000;
        assert_ne!(group_key(&index2, &[docs, dl]), before);
        assert_eq!(before.0.len(), 64);
    }

    #[test]
    fn not_now_is_30_days() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Downloads/a.bin", 2 * MB, 1);
        let index = t.finish();
        let ids = vec![
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Downloads/a.bin"),
        ];
        let (c, mut o) = ov();
        o.not_now_group(&group_key(&index, &ids));
        let shown = |o: &Overrides| {
            arrange1(
                &index,
                vec![fg(ids.clone(), vec![])],
                Strategy::Recommended,
                o,
            )
            .len()
        };
        assert_eq!(shown(&o), 0);
        c.set(NOW + 30 * 86_400 - 1);
        assert_eq!(shown(&o), 0);
        c.set(NOW + 30 * 86_400);
        assert_eq!(shown(&o), 1);
    }

    #[test]
    fn groups_without_a_removable_copy_are_dropped() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/a.bin", 2 * MB, 1)
            .file("~/Documents/b.bin", 2 * MB, 1)
            .file("~/Downloads/c.bin", 2 * MB, 1);
        let index = t.finish();
        let (a, b, c) = (
            id(&index, "~/Documents/a.bin"),
            id(&index, "~/Documents/b.bin"),
            id(&index, "~/Downloads/c.bin"),
        );
        let (_c, o) = ov();
        let folders = vec![FolderGroup {
            fingerprint: [1; 32],
            bytes: 2 * MB,
            copies: vec![],
            keeper_only: vec![a, b],
        }];
        let out = arrange(
            &index,
            &scope(),
            vec![
                // Every copy protected.
                fg(vec![], vec![a, b]),
                // One copy left (the others excluded).
                fg(vec![c], vec![]),
                // The same copy listed twice is one copy.
                fg(vec![c, c], vec![]),
                // A copy listed as both is only kept.
                fg(vec![a], vec![a]),
            ],
            folders,
            Strategy::Recommended,
            &o,
            &clear,
        );
        assert!(out.is_empty(), "{out:?}");
        // One protected copy and one removable: shown, the protected kept.
        let out = arrange1(
            &index,
            vec![fg(vec![c], vec![a])],
            Strategy::Recommended,
            &o,
        );
        assert_eq!(out[0].keeper, a);
        assert_eq!(out[0].ticked, vec![c]);
    }

    #[test]
    fn folder_groups_are_arranged_and_ticked() {
        let mut t = VirtualTree::new(NOW);
        t.file("~/Documents/Trip/a.bin", 2 * MB, 1)
            .file("~/Documents/Trip/b.bin", 2 * MB, 1)
            .file("~/Downloads/Trip/a.bin", 2 * MB, 1)
            .file("~/Downloads/Trip/b.bin", 2 * MB, 1);
        let index = t.finish();
        let (docs, dl) = (
            id(&index, "~/Documents/Trip"),
            id(&index, "~/Downloads/Trip"),
        );
        let (_c, o) = ov();
        let out = arrange(
            &index,
            &scope(),
            Vec::new(),
            vec![FolderGroup {
                fingerprint: [1; 32],
                bytes: 4 * MB,
                copies: vec![dl, docs],
                keeper_only: vec![],
            }],
            Strategy::Recommended,
            &o,
            &clear,
        );
        assert_eq!(out[0].kind, GroupKind::Folder);
        assert_eq!(out[0].keeper, docs);
        assert_eq!(out[0].ticked, vec![dl]);
    }
}
