//! The inspector's detail for a level or an item, and the chain of levels
//! down to an item (fly-to).
//!
//! A view's **chain** is the levels the map passes through to show it, in
//! the Type lens: `Root(Type)`, the category, its group (unless the category
//! skips that level), then one [`View::Folder`] per folder between the
//! scope's frontier and the item. In Apps, the app ([`Owner::App`]) and its
//! data level ([`View::AppData`]) stand where the group and the frontier
//! would ([`super::apps::chain_below`]). [`path_to`] returns it; the inspector's
//! path is the same chain's names (design mockup: the ancestors, or
//! "Category" at the top).

use super::filter::view_safety;
use super::{
    age_bucket, age_label, age_scope, all_bytes, counts_as_file, entry_with, frontier_folder, list,
    node_name, owner_scope, projected, reclaimable, shown_path, single_group, Children, Entry,
    LensCtx, Names, Owner, Scope, Sums, Synthetic, View, AGE_BUCKETS, GROUP_SLOTS,
};
use crate::classify::Category;
use crate::index::{flags, NodeId};
use crate::safety::Safety;

/// How many children [`Detail::inside`] holds (the mini bar).
pub const INSIDE_LIMIT: usize = 12;
/// How many files [`Detail::biggest`] holds.
pub const BIGGEST_LIMIT: usize = 4;

/// What the inspector shows for a level or an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    pub title: String,
    /// The names of the levels above it, joined by " › "; "Category" for a
    /// top-level view, [`APP_PATH`] for an app, [`UNATTRIBUTED_PATH`] for
    /// the Unattributed space.
    pub path: String,
    pub node: Option<NodeId>,
    /// Allocated bytes; in a scope, the scope's.
    pub bytes: u64,
    /// For an item: what removing it frees (its rolled-up private bytes); 0
    /// for a virtual level.
    pub reclaimable: u64,
    /// For an item: the files at or below it ([`crate::index::derived::Derived`]);
    /// for a virtual level, the files it holds.
    pub items: u64,
    pub category: Option<Category>,
    /// An item's level; the fixed level of the space macOS owns; `None` for
    /// virtual levels (design §26: locks only on protected items).
    pub safety: Option<Safety>,
    /// The largest [`INSIDE_LIMIT`] children, for the bar.
    pub inside: Vec<Entry>,
    /// The [`BIGGEST_LIMIT`] largest files it holds, each with its folder as
    /// context.
    pub biggest: Vec<Entry>,
    /// Bytes per age bucket ([`age_bucket`]) of the files it holds.
    pub age_histogram: [u64; AGE_BUCKETS],
    /// False for Protected and Managed: their ages mean nothing to the user.
    pub show_age: bool,
    /// A live folder or file, Safe or Review, not the scan root, and on disk
    /// (a cloud-only item can't be checked without downloading it).
    pub can_trash: bool,
    /// Why an item can't be trashed: "Protected", "Managed by macOS" or
    /// "Not downloaded".
    pub trash_block: Option<&'static str>,
}

/// What the path reads for a top-level view.
const TOP: &str = "Category";
/// What the path reads for a "N more" block (as the mockup).
const MORE_PATH: &str = "Grouped because each is small";
/// What the path reads for an app ([`Owner::App`]), at the Type lens's Apps
/// level and at the App lens's root alike: what it is, not "Category".
pub const APP_PATH: &str = "App";
/// What the path reads for the Unattributed space: it is no category.
pub const UNATTRIBUTED_PATH: &str = "Not attributed";

/// The inspector path of a view whose path doesn't depend on where it is
/// listed: a "N more" block, an app, the Unattributed space. The app shows
/// it before the engine's detail arrives, so the subtitle is right from
/// the first frame.
pub fn fixed_path(view: &View) -> Option<&'static str> {
    match view {
        View::More(_) => Some(MORE_PATH),
        View::Owner(Owner::App(_)) => Some(APP_PATH),
        View::SyntheticLeaf(Synthetic::Unattributed) => Some(UNATTRIBUTED_PATH),
        _ => None,
    }
}

/// Which files a view holds: whole-index scopes and subtrees in a scope.
enum Part {
    All(Scope),
    Under(NodeId, Scope),
}

/// The files `view` holds, as disjoint parts.
fn parts(sums: &Sums, view: &View, out: &mut Vec<Part>) {
    match view {
        View::Root(_) => out.push(Part::All(Scope::all())),
        View::Category(c) => out.push(Part::All(Scope::category(*c))),
        View::Group(c, g) => out.push(Part::All(Scope::group(*c, *g))),
        View::Owner(Owner::App(id)) => out.extend(
            super::owners::app_members(sums, *id)
                .into_iter()
                .map(|(m, scope)| Part::Under(m, scope)),
        ),
        View::Owner(Owner::OtherApps) => {
            let scope = Scope::category(Category::Apps);
            out.extend(
                super::owners::other_apps_members(sums)
                    .into_iter()
                    .map(|id| Part::Under(id, scope)),
            );
        }
        View::AppData(id) => {
            let scope = Scope::category(Category::Apps);
            let set = super::apps::app_set(sums);
            if let Some(g) = set.group(*id) {
                out.extend(g.data.iter().map(|&(m, _)| Part::Under(m, scope)));
            }
        }
        View::Owner(o) => out.extend(owner_scope(o).map(Part::All)),
        View::AgeBucket(b) => out.push(Part::All(Scope {
            age: Some(*b),
            ..Scope::all()
        })),
        View::AgeCategory(b, c) => out.push(Part::All(age_scope(*b, *c))),
        View::MacOs | View::SyntheticLeaf(_) => {}
        View::Folder { node, scope } => out.push(Part::Under(*node, *scope)),
        View::More(views) => views.iter().for_each(|v| parts(sums, v, out)),
    }
}

/// File count, age histogram and largest files over some parts.
#[derive(Default)]
struct Facts {
    files: u64,
    histogram: [u64; AGE_BUCKETS],
    /// Largest first, at most [`BIGGEST_LIMIT`].
    biggest: Vec<(u64, NodeId)>,
}

impl Facts {
    fn of(ctx: &LensCtx, parts: &[Part]) -> Facts {
        let mut facts = Facts::default();
        let index = ctx.index;
        let mut visit = |id: NodeId, scope: &Scope| {
            let node = index.node(id);
            if !counts_as_file(node) {
                return;
            }
            let bucket = age_bucket(ctx.now, node.mtime);
            if !scope.matches(node, bucket) {
                return;
            }
            facts.files += 1;
            let slot = &mut facts.histogram[usize::from(bucket)];
            *slot = slot.saturating_add(node.allocated);
            facts.offer(node.allocated, id);
        };
        for part in parts {
            match part {
                Part::All(scope) => index.ids().for_each(|id| visit(id, scope)),
                Part::Under(root, scope) => below(ctx, *root, |id| visit(id, scope)),
            }
        }
        facts
    }

    fn offer(&mut self, bytes: u64, id: NodeId) {
        if bytes == 0 {
            return;
        }
        let at = self
            .biggest
            .partition_point(|&(b, i)| (b, std::cmp::Reverse(i)) >= (bytes, std::cmp::Reverse(id)));
        if at < BIGGEST_LIMIT {
            self.biggest.insert(at, (bytes, id));
            self.biggest.truncate(BIGGEST_LIMIT);
        }
    }

    fn biggest_entries(&self, ctx: &LensCtx) -> Vec<Entry> {
        self.biggest
            .iter()
            .map(|&(bytes, id)| Entry {
                view: None,
                node: Some(id),
                bytes,
                name: node_name(ctx.index, id),
                context: ctx
                    .index
                    .try_node(id)
                    .map(|n| shown_path(ctx, NodeId(n.parent))),
            })
            .collect()
    }
}

/// A subtree holding more than this share of the arena (1 in 8) is walked by
/// one pass over the ids instead of along its child lists.
const LINEAR_SHARE: u64 = 8;

/// Call `f` on `root` and every live node below it (nothing when `root` is
/// not live), in no particular order. A big subtree is walked by one
/// sequential pass over the ids after `root` (a child's id is always above
/// its parent's), marking each node whose parent is marked: about 3× faster
/// than following child lists, which jump around the arena, once the subtree
/// is a good share of it (`~` on a whole disk: 1.2M of 2.6M nodes).
fn below(ctx: &LensCtx, root: NodeId, f: impl FnMut(NodeId)) {
    let index = ctx.index;
    if !index.is_live(root) {
        return;
    }
    let after = (index.len() - root.index()) as u64;
    if ctx.derived.files(root).saturating_mul(LINEAR_SHARE) > after {
        below_linear(index, root, f);
    } else {
        below_dfs(index, root, f);
    }
}

fn below_dfs(index: &crate::index::Index, root: NodeId, mut f: impl FnMut(NodeId)) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        f(id);
        stack.extend(index.children(id));
    }
}

fn below_linear(index: &crate::index::Index, root: NodeId, mut f: impl FnMut(NodeId)) {
    let r = root.index();
    // `inside[i - r]`: node `i` is `root` or below it, and live.
    let mut inside = vec![false; index.len() - r];
    inside[0] = true;
    f(root);
    for i in r + 1..index.len() {
        let node = index.node(NodeId(i as u32));
        let parent = node.parent as usize;
        if parent >= r && parent < i && inside[parent - r] && !node.has(flags::REMOVED) {
            inside[i - r] = true;
            f(NodeId(i as u32));
        }
    }
}

/// Whether item `id` can go to the Trash, and if not, why.
fn trashable(ctx: &LensCtx, id: NodeId) -> (bool, Option<&'static str>) {
    let Some(node) = ctx.index.try_node(id).filter(|_| ctx.index.is_live(id)) else {
        return (false, None);
    };
    match Safety::from_u8(node.safety) {
        Some(Safety::Protected) => (false, Some("Protected")),
        Some(Safety::Managed) => (false, Some("Managed by macOS")),
        _ if id == ctx.index.root() => (false, None),
        // `recheck` refuses a dataless object; don't offer what it blocks.
        _ if node.has(flags::DATALESS) => (false, Some("Not downloaded")),
        Some(Safety::Safe | Safety::Review) => (true, None),
        None => (false, None),
    }
}

/// The detail of `view`. A view whose node is gone has no bytes and can't be
/// trashed.
pub fn inspect(ctx: &LensCtx, view: &View) -> Detail {
    let sums = Sums::new(ctx);
    let entry = entry_with(&sums, view);
    let mut ps = Vec::new();
    parts(&sums, view, &mut ps);
    let facts = Facts::of(ctx, &ps);
    let inside = take(list(ctx, view, Names::Resolve));
    let mut d = Detail {
        title: entry.name,
        path: view_path(&sums, view),
        node: entry.node,
        bytes: entry.bytes,
        inside,
        biggest: facts.biggest_entries(ctx),
        age_histogram: facts.histogram,
        items: facts.files,
        ..Detail::default()
    };
    // An app is an item only when it is one unit (its entry has a node).
    let item = match view {
        View::Folder { node, .. } => Some(*node),
        View::Owner(Owner::App(_)) => entry.node,
        _ => None,
    };
    let live = item.and_then(|id| {
        let node = ctx.index.try_node(id).filter(|_| ctx.index.is_live(id))?;
        Some((id, node))
    });
    match live {
        Some((id, node)) => {
            d.reclaimable = reclaimable(node);
            d.items = ctx.derived.files(id);
            d.category = Category::from_u8(node.category);
            d.safety = Safety::from_u8(node.safety);
            if matches!(view, View::Folder { .. }) {
                (d.can_trash, d.trash_block) = trashable(ctx, id);
            }
        }
        None if item.is_some() => d.items = 0,
        None => {
            d.category = view_category(view);
            d.safety = match view {
                // Space the scan couldn't attribute to any file: macOS
                // doesn't free it on its own, so no level (the filter
                // still counts it with what Grain never removes).
                View::SyntheticLeaf(Synthetic::Unattributed) => None,
                View::MacOs | View::SyntheticLeaf(_) => view_safety(ctx, view, 0),
                _ => None,
            };
        }
    }
    d.show_age = !matches!(d.safety, Some(Safety::Protected | Safety::Managed))
        && view != &View::SyntheticLeaf(Synthetic::Unattributed);
    d
}

/// The Items count of `view`, the same as `inspect(ctx, view).items`
/// without walking anything: an item's from the derived counts, a virtual
/// level's from the cached per-scope file counts ([`super::counted`]). The
/// list's Items column and sort call it for every virtual row (a thousand
/// apps at Type › Apps), some from the main thread.
pub fn items(ctx: &LensCtx, view: &View) -> u64 {
    let sums = Sums::new(ctx);
    let item = match view {
        View::Folder { node, .. } => Some(*node),
        View::Owner(Owner::App(_)) => entry_with(&sums, view).node,
        _ => None,
    };
    if let Some(id) = item {
        return if ctx.index.is_live(id) {
            ctx.derived.files(id)
        } else {
            0
        };
    }
    let mut ps = Vec::new();
    parts(&sums, view, &mut ps);
    let mut table = None;
    ps.iter().fold(0u64, |n, part| {
        let files = match part {
            Part::All(scope) => table
                .get_or_insert_with(|| super::file_table(ctx))
                .count(scope),
            Part::Under(root, scope) => super::counted(ctx, scope).get(ctx.index, *root, ctx.now),
        };
        n.saturating_add(files)
    })
}

/// The detail of item `id` (a file, or a folder seen whole), with its Type
/// lens chain as the path. An id that is gone gives an empty detail.
pub fn inspect_file(ctx: &LensCtx, id: NodeId) -> Detail {
    let index = ctx.index;
    let Some(node) = index.try_node(id).filter(|_| index.is_live(id)) else {
        return Detail::default();
    };
    let sums = Sums::new(ctx);
    let whole = View::Folder {
        node: id,
        scope: Scope::all(),
    };
    let facts = Facts::of(ctx, &[Part::Under(id, Scope::all())]);
    let chain = path_to(ctx, id);
    let names: Vec<String> = chain[1..]
        .iter()
        .map(|v| entry_with(&sums, v).name)
        .collect();
    let (can_trash, trash_block) = trashable(ctx, id);
    let safety = Safety::from_u8(node.safety);
    Detail {
        title: node_name(index, id),
        path: if names.is_empty() {
            TOP.into()
        } else {
            names.join(" › ")
        },
        node: Some(id),
        bytes: all_bytes(node),
        reclaimable: reclaimable(node),
        items: ctx.derived.files(id),
        category: Category::from_u8(node.category),
        safety,
        inside: if node.is_dir() {
            take(list(ctx, &whole, Names::Resolve))
        } else {
            Vec::new()
        },
        biggest: facts.biggest_entries(ctx),
        age_histogram: facts.histogram,
        show_age: !matches!(safety, Some(Safety::Protected | Safety::Managed)),
        can_trash,
        trash_block,
    }
}

/// The first [`INSIDE_LIMIT`] entries.
fn take(mut c: Children) -> Vec<Entry> {
    c.entries.truncate(INSIDE_LIMIT);
    c.entries
}

/// The category of a virtual view, when it has one.
fn view_category(view: &View) -> Option<Category> {
    match view {
        View::Category(c) | View::Group(c, _) | View::AgeCategory(_, c) => Some(*c),
        View::MacOs | View::SyntheticLeaf(Synthetic::Volume(_)) => Some(Category::MacOS),
        View::SyntheticLeaf(Synthetic::Vm) => Some(Category::SystemInternals),
        View::SyntheticLeaf(Synthetic::Unattributed) => Some(Category::Unattributed),
        View::Owner(Owner::App(_) | Owner::OtherApps) | View::AppData(_) => Some(Category::Apps),
        _ => None,
    }
}

/// The inspector path of `view`: the names of the levels above it.
fn view_path(sums: &Sums, view: &View) -> String {
    let above: Vec<String> = match view {
        View::Root(_) => return String::new(),
        View::More(_)
        | View::Owner(Owner::App(_))
        | View::SyntheticLeaf(Synthetic::Unattributed) => {
            return fixed_path(view).unwrap_or_default().into()
        }
        View::Category(_) | View::MacOs | View::Owner(_) | View::AgeBucket(_) => Vec::new(),
        View::Group(c, _) => vec![c.label().into()],
        View::SyntheticLeaf(Synthetic::Vm) => vec![Category::SystemInternals.label().into()],
        View::SyntheticLeaf(Synthetic::Volume(_)) => vec![Category::MacOS.label().into()],
        View::AgeCategory(b, _) => vec![age_label(*b).into()],
        View::AppData(id) => vec![
            Category::Apps.label().into(),
            entry_with(sums, &View::Owner(Owner::App(*id))).name,
        ],
        View::Folder { node, scope } => {
            let (levels, folders) = chain_below(sums, scope, *node);
            levels
                .iter()
                .map(|v| entry_with(sums, v).name)
                .chain(folders.iter().map(|&f| node_name(sums.ctx.index, f)))
                .collect()
        }
    };
    if above.is_empty() {
        TOP.into()
    } else {
        above.join(" › ")
    }
}

/// The virtual levels a scope's folders sit under, top first: a category
/// (and its group, unless skipped), an age bucket and category, or an owner.
/// Empty for [`Scope::all`] and for a scope no level has.
fn scope_levels(sums: &Sums, scope: &Scope) -> Vec<View> {
    if scope.is_all() {
        return Vec::new();
    }
    let mut cats = scope.categories();
    let only = match (cats.next(), cats.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    };
    if let (Some(c), Some(b)) = (only, scope.age) {
        if *scope == age_scope(b, c) {
            return vec![View::AgeBucket(b), View::AgeCategory(b, c)];
        }
        return Vec::new();
    }
    if let Some(c) = only {
        let mask = scope.groups[c.index()];
        if mask.count_ones() == 1 {
            let g = mask.trailing_zeros() as u8;
            return match single_group(sums, c) {
                Some(_) => vec![View::Category(c)],
                None => vec![View::Category(c), View::Group(c, g)],
            };
        }
        if *scope == Scope::category(c) {
            return vec![View::Category(c)];
        }
    }
    super::owners::scoped_owners()
        .iter()
        .find(|o| owner_scope(o).as_ref() == Some(scope))
        .map(|o| vec![View::Owner(*o)])
        .unwrap_or_default()
}

/// The levels above `node` in a scope: the scope's virtual levels, and the
/// folders strictly between the scope's frontier folder and `node` (for
/// [`Scope::all`], between the scan root and `node`).
fn chain_below(sums: &Sums, scope: &Scope, node: NodeId) -> (Vec<View>, Vec<NodeId>) {
    let ctx = sums.ctx;
    let index = ctx.index;
    if !index.is_live(node) {
        return (Vec::new(), Vec::new());
    }
    if *scope == Scope::category(Category::Apps) {
        return super::apps::chain_below(sums, node);
    }
    let levels = scope_levels(sums, scope);
    let top = if scope.is_all() {
        index.root()
    } else {
        let proj = projected(ctx, scope);
        frontier_folder(ctx, &|id: NodeId| proj.get(ctx.index, id))
    };
    let lineage = index.lineage(node);
    let folders = match lineage.iter().position(|&a| a == top) {
        Some(at) if at + 1 < lineage.len() => lineage[at + 1..lineage.len() - 1].to_vec(),
        _ => Vec::new(),
    };
    (levels, folders)
}

/// The (category, group) holding most of `id`'s bytes: its own for a file,
/// the largest pair below it for a folder. `None` when it holds nothing.
fn home_of(ctx: &LensCtx, id: NodeId) -> Option<(Category, u8)> {
    let index = ctx.index;
    let node = index.node(id);
    if !node.is_dir() {
        let c = Category::from_u8(node.category)?;
        return (counts_as_file(node) && node.allocated > 0).then_some((c, node.group));
    }
    let mut sums = [[0u64; GROUP_SLOTS]; 17];
    below(ctx, id, |cur| {
        let n = index.node(cur);
        if counts_as_file(n) {
            if let Some(c) = Category::from_u8(n.category) {
                if let Some(slot) = sums[c.index()].get_mut(usize::from(n.group)) {
                    *slot = slot.saturating_add(n.allocated);
                }
            }
        }
    });
    let mut best: Option<(u64, Category, u8)> = None;
    for c in Category::ALL {
        for (g, &bytes) in sums[c.index()].iter().enumerate() {
            if bytes > 0 && best.is_none_or(|(b, _, _)| bytes > b) {
                best = Some((bytes, c, g as u8));
            }
        }
    }
    best.map(|(_, c, g)| (c, g))
}

/// The Type lens chain down to the level that lists `id` (see the module
/// docs): `[Root(Type), Category(c), Group(c, g)?, Folder{..}…]`. A file's
/// chain ends at its folder's view, where the file is selected. An item the
/// frontier lists, or one at or above the frontier, ends at the virtual
/// level; the root, an item that is gone and one that holds no bytes give
/// just `[Root(Type)]`.
pub fn path_to(ctx: &LensCtx, id: NodeId) -> Vec<View> {
    let root = vec![View::Root(super::Lens::Type)];
    if !ctx.index.is_live(id) || id == ctx.index.root() {
        return root;
    }
    let Some((c, g)) = home_of(ctx, id) else {
        return root;
    };
    let sums = Sums::new(ctx);
    // Apps opens by app, not by group.
    let scope = match c {
        Category::Apps => Scope::category(c),
        _ => Scope::group(c, g),
    };
    let (levels, folders) = chain_below(&sums, &scope, id);
    let mut chain = root;
    chain.extend(levels);
    chain.extend(folders.into_iter().map(|node| View::Folder { node, scope }));
    chain
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::groups;
    use crate::lens::testing::*;
    use crate::lens::{children, Lens, Scope, Synthetic, View};
    use crate::scan::attrs::ObjType;

    const MONTH: i64 = crate::lens::MONTH_SECS;

    fn stuff() -> World {
        let mut t = Tree::new();
        t.file_at("Users/me/Stuff/a.mov", 5 * MB, NOW);
        t.file_at("Users/me/Stuff/b.mov", 3 * MB, NOW - 8 * MONTH);
        t.file_at("Users/me/Stuff/c.pdf", 2 * MB, NOW - 36 * MONTH);
        t.file_at("Users/me/Stuff/sub/d.mov", 4 * MB, NOW - 20 * MONTH);
        t.file_at("Users/me/Stuff/sub/e.zip", MB, NOW);
        t.file_at("Users/me/Stuff/f.txt", MB / 2, NOW - 2 * MONTH);
        t.file("Users/me/Movies/m.mov", 9 * MB);
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/A/Build/x.o",
            30 * MB,
        );
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/B/y.o",
            20 * MB,
        );
        t.file(
            "Users/me/Library/Containers/com.docker.docker/Data/Docker.raw",
            20 * MB,
        );
        t.package("Users/me/Pictures/Lib.photoslibrary");
        t.file(
            "Users/me/Pictures/Lib.photoslibrary/originals/1.heic",
            2 * MB,
        );
        t.file("private/var/vm/sleepimage", 4 * MB);
        t.add(
            "Users/me/Library/Mobile Documents/com~apple~CloudDocs/evicted.key",
            ObjType::File,
            MB,
            NOW,
            crate::index::flags::DATALESS,
        );
        t.add(
            "Users/me/Stuff/linked.bin",
            ObjType::File,
            MB / 4,
            NOW,
            crate::index::flags::HARDLINKED,
        );
        World::new(t.finish())
    }

    fn names(entries: &[crate::lens::Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn both_subtree_walks_visit_the_same_nodes() {
        let mut t = Tree::new();
        for i in 0..40 {
            t.file(&format!("Users/me/A/f{i}.bin"), MB);
            t.file(&format!("Users/me/A/s{}/g{i}.bin", i % 5), MB);
            t.file(&format!("Users/me/B/h{i}.bin"), MB);
        }
        let mut w = World::new(t.finish());
        // Removed nodes are visited by neither: a detached file and folder.
        let gone = [w.id("/Users/me/A/f3.bin"), w.id("/Users/me/A/s2")];
        for id in gone {
            w.index.detach(id).unwrap();
        }
        w.derived = crate::index::derived::Derived::build(&w.index);
        for root in [
            w.index.root(),
            w.id("/Users/me"),
            w.id("/Users/me/A"),
            w.id("/Users/me/A/s1"),
            w.id("/Users/me/B/h7.bin"),
        ] {
            let mut dfs = Vec::new();
            below_dfs(&w.index, root, |id| dfs.push(id));
            let mut linear = Vec::new();
            below_linear(&w.index, root, |id| linear.push(id));
            dfs.sort();
            linear.sort();
            assert_eq!(dfs, linear, "below {root:?}");
            assert!(gone.iter().all(|g| !linear.contains(g)));
        }
        // A removed root holds nothing.
        let mut none = Vec::new();
        below(&w.ctx(), gone[1], |id| none.push(id));
        assert!(none.is_empty());
    }

    /// `items` (no walk) is the inspector's Items for every level two
    /// steps from the three roots of a generated tree ("N more" levels,
    /// age levels, groups, folder frontiers).
    #[test]
    fn items_match_the_inspector_on_a_generated_tree() {
        let w = World::new(generated(30_000));
        let ctx = w.ctx();
        let mut levels: Vec<(View, usize)> = [Lens::Type, Lens::App, Lens::Age]
            .into_iter()
            .map(|l| (View::Root(l), 0))
            .collect();
        let mut seen = 0;
        while let Some((level, depth)) = levels.pop() {
            seen += 1;
            assert_eq!(
                items(&ctx, &level),
                inspect(&ctx, &level).items,
                "{level:?}"
            );
            if depth < 2 {
                for e in children(&ctx, &level).entries {
                    if let Some(v) = e.view {
                        levels.push((v, depth + 1));
                    }
                }
            }
        }
        assert!(seen > 50, "only {seen} levels");
    }

    #[test]
    fn inspect_folder_has_inside_biggest_and_histogram() {
        let w = stuff();
        let ctx = w.ctx();
        let id = w.id("/Users/me/Stuff");
        let all = w.folder("/Users/me/Stuff", Scope::all());
        let d = inspect(&ctx, &all);
        assert_eq!(d.title, "Stuff");
        assert_eq!(d.path, "Users › me");
        assert_eq!(d.node, Some(id));
        assert_eq!(d.bytes, 15 * MB + MB / 2 + MB / 4);
        assert_eq!(d.reclaimable, w.index.node(id).private);
        assert_eq!(d.items, 7);
        assert_eq!(d.category, Some(Category::Other));
        assert_eq!(d.safety, Some(Safety::Review));
        assert_eq!(
            names(&d.inside),
            ["a.mov", "sub", "b.mov", "c.pdf", "f.txt", "linked.bin"]
        );
        assert_eq!(d.inside, children(&ctx, &all).entries);
        assert_eq!(names(&d.biggest), ["a.mov", "d.mov", "b.mov", "c.pdf"]);
        assert_eq!(d.biggest[1].view, None);
        assert_eq!(d.biggest[1].context.as_deref(), Some("~/Stuff/sub"));
        assert_eq!(
            d.age_histogram,
            [6 * MB + MB / 4, MB / 2, 3 * MB, 4 * MB, 2 * MB]
        );
        assert!(d.show_age);
        assert!(d.can_trash);
        assert_eq!(d.trash_block, None);

        // In a scope, only the scope's files count; items stay the folder's.
        let videos = Scope::group(Category::Videos, groups::NONE);
        let d = inspect(&ctx, &w.folder("/Users/me/Stuff", videos));
        assert_eq!(d.bytes, 12 * MB);
        assert_eq!(d.path, "Videos");
        assert_eq!(names(&d.inside), ["a.mov", "sub", "b.mov"]);
        assert_eq!(names(&d.biggest), ["a.mov", "d.mov", "b.mov"]);
        assert_eq!(d.age_histogram, [5 * MB, 0, 3 * MB, 4 * MB, 0]);
        assert_eq!(d.items, 7);
        let d = inspect(&ctx, &w.folder("/Users/me/Stuff/sub", videos));
        assert_eq!(d.path, "Videos › Stuff");
        assert_eq!(names(&d.inside), ["d.mov"]);

        // A file.
        let f = inspect_file(&ctx, w.id("/Users/me/Stuff/sub/d.mov"));
        assert_eq!(f.title, "d.mov");
        assert_eq!(f.path, "Videos › Stuff › sub");
        assert_eq!((f.bytes, f.items), (4 * MB, 1));
        assert_eq!(f.age_histogram, [0, 0, 0, 4 * MB, 0]);
        assert_eq!(f.category, Some(Category::Videos));
        assert!(f.inside.is_empty());
        assert_eq!(names(&f.biggest), ["d.mov"]);
        assert!(f.can_trash);
        assert_eq!(f.reclaimable, 4 * MB);

        // Removing one link of a hard-linked file frees nothing.
        let linked = inspect_file(&ctx, w.id("/Users/me/Stuff/linked.bin"));
        assert_eq!((linked.bytes, linked.reclaimable), (MB / 4, 0));
    }

    #[test]
    fn inspect_category_is_not_trashable() {
        let w = stuff();
        let ctx = w.ctx();
        let d = inspect(&ctx, &View::Category(Category::Videos));
        assert_eq!(d.title, "Videos");
        assert_eq!(d.path, "Category");
        assert_eq!((d.node, d.bytes, d.items), (None, 21 * MB, 4));
        assert_eq!(d.category, Some(Category::Videos));
        assert_eq!(d.safety, None);
        assert!(!d.can_trash);
        assert_eq!(d.trash_block, None);
        assert_eq!(d.reclaimable, 0);
        assert!(d.show_age);
        assert_eq!(names(&d.biggest), ["m.mov", "a.mov", "d.mov", "b.mov"]);
        assert_eq!(
            d.inside,
            children(&ctx, &View::Category(Category::Videos)).entries
        );
        assert_eq!(d.age_histogram.iter().sum::<u64>(), 21 * MB);

        let g = inspect(&ctx, &View::Group(Category::Developer, groups::XCODE));
        assert_eq!((g.title.as_str(), g.path.as_str()), ("Xcode", "Developer"));
        assert!(!g.can_trash);
        // Every top-level view of every lens reads "Category", except an
        // app ("App") and Unattributed ("Not attributed").
        for root in [Lens::Type, Lens::App, Lens::Age] {
            for e in children(&ctx, &View::Root(root)).entries {
                let view = e.view.as_ref().unwrap();
                let d = inspect(&ctx, view);
                let want = match view {
                    View::Owner(Owner::App(_)) => APP_PATH,
                    View::SyntheticLeaf(Synthetic::Unattributed) => UNATTRIBUTED_PATH,
                    _ => "Category",
                };
                assert_eq!(d.path, want, "{}", e.name);
                assert_eq!(d.bytes, e.bytes, "{}", e.name);
            }
        }
        let a = inspect(&ctx, &View::AgeCategory(0, Category::Videos));
        assert_eq!(a.path, "Modified this month");
        // The scan root itself is never trashable (`/` is Protected too).
        let root = inspect(
            &ctx,
            &View::Folder {
                node: w.index.root(),
                scope: Scope::all(),
            },
        );
        assert!(!root.can_trash);
        assert_eq!(root.trash_block, Some("Protected"));
    }

    /// Unattributed is no category and has no safety level (macOS doesn't
    /// free it on its own): its path says so, it shows no age, and it
    /// can't be trashed.
    #[test]
    fn inspect_unattributed_is_not_a_category_and_has_no_level() {
        let w = stuff();
        let ctx = w.ctx();
        let d = inspect(&ctx, &View::SyntheticLeaf(Synthetic::Unattributed));
        assert_eq!(d.title, "Unattributed");
        assert_eq!(d.path, UNATTRIBUTED_PATH);
        assert_eq!(d.category, Some(Category::Unattributed));
        assert_eq!(d.safety, None);
        assert!(!d.show_age);
        assert!(!d.can_trash);
        assert!(d.inside.is_empty());
    }

    /// An app's path reads "App" wherever it is listed: at Type › Apps
    /// (one block per app) and as an owner at the App root.
    #[test]
    fn inspect_app_path_reads_app() {
        let mut t = Tree::new();
        // Big enough to be its own owner at the App root.
        t.package("Applications/Big.app");
        t.file("Applications/Big.app/Contents/MacOS/Big", 1200 * MB);
        t.package("Applications/Small.app");
        t.file("Applications/Small.app/Contents/MacOS/Small", 3 * MB);
        t.file("Users/me/Movies/m.mov", 9 * MB);
        let w = World::new(t.finish());
        let ctx = w.ctx();
        let apps = children(&ctx, &View::Category(Category::Apps)).entries;
        let owners = children(&ctx, &View::Root(Lens::App)).entries;
        let mut seen = 0;
        for e in apps.iter().chain(&owners) {
            if let Some(view @ View::Owner(Owner::App(_))) = &e.view {
                assert_eq!(inspect(&ctx, view).path, APP_PATH, "{}", e.name);
                seen += 1;
            }
        }
        // Big and Small at Type › Apps, Big at the App root.
        assert_eq!(seen, 3);
    }

    #[test]
    fn inspect_protected_hides_age() {
        let w = stuff();
        let ctx = w.ctx();
        let lib = inspect(
            &ctx,
            &w.folder("/Users/me/Pictures/Lib.photoslibrary", Scope::all()),
        );
        assert_eq!(lib.safety, Some(Safety::Protected));
        assert!(!lib.show_age);
        assert!(!lib.can_trash);
        assert_eq!(lib.trash_block, Some("Protected"));

        let swap = inspect_file(&ctx, w.id("/private/var/vm/sleepimage"));
        assert_eq!(swap.safety, Some(Safety::Managed));
        assert!(!swap.show_age);
        assert!(!swap.can_trash);
        assert_eq!(swap.trash_block, Some("Managed by macOS"));

        let macos = inspect(&ctx, &View::MacOs);
        assert_eq!(macos.safety, Some(Safety::Protected));
        assert!(!macos.show_age && !macos.can_trash);
        let vm = inspect(&ctx, &View::SyntheticLeaf(Synthetic::Vm));
        assert_eq!(vm.path, "System internals");
        assert!(!vm.show_age);

        // A cloud-only file can't be checked without downloading it, so it
        // is never offered for the Trash.
        let evicted = inspect_file(
            &ctx,
            w.id("/Users/me/Library/Mobile Documents/com~apple~CloudDocs/evicted.key"),
        );
        assert_eq!(evicted.safety, Some(Safety::Review));
        assert!(!evicted.can_trash);
        assert_eq!(evicted.trash_block, Some("Not downloaded"));

        // A gone node: an empty, untrashable detail, no panic.
        let gone = inspect_file(&ctx, crate::index::NodeId(u32::MAX));
        assert_eq!((gone.bytes, gone.can_trash), (0, false));
    }

    #[test]
    fn path_to_a_file_runs_category_group_frontier_folder() {
        let w = stuff();
        let ctx = w.ctx();
        let xcode = Scope::group(Category::Developer, groups::XCODE);
        assert_eq!(
            path_to(
                &ctx,
                w.id("/Users/me/Library/Developer/Xcode/DerivedData/A/Build/x.o")
            ),
            [
                View::Root(Lens::Type),
                View::Category(Category::Developer),
                View::Group(Category::Developer, groups::XCODE),
                w.folder("/Users/me/Library/Developer/Xcode/DerivedData/A", xcode),
                w.folder(
                    "/Users/me/Library/Developer/Xcode/DerivedData/A/Build",
                    xcode
                ),
            ]
        );
        // A category with one group has no group level.
        let videos = Scope::group(Category::Videos, groups::NONE);
        assert_eq!(
            path_to(&ctx, w.id("/Users/me/Stuff/sub/d.mov")),
            [
                View::Root(Lens::Type),
                View::Category(Category::Videos),
                w.folder("/Users/me/Stuff", videos),
                w.folder("/Users/me/Stuff/sub", videos),
            ]
        );
        // An item the frontier lists ends at the virtual view.
        assert_eq!(
            path_to(&ctx, w.id("/Users/me/Movies")),
            [View::Root(Lens::Type), View::Category(Category::Videos)]
        );
        // A folder goes where most of its bytes are.
        assert_eq!(
            path_to(&ctx, w.id("/Users/me/Stuff/sub")),
            [
                View::Root(Lens::Type),
                View::Category(Category::Videos),
                w.folder("/Users/me/Stuff", videos),
            ]
        );
        // Gone, or the root: just the root.
        assert_eq!(
            path_to(&ctx, crate::index::NodeId(u32::MAX)),
            [View::Root(Lens::Type)]
        );
        assert_eq!(path_to(&ctx, w.index.root()), [View::Root(Lens::Type)]);
    }

    #[test]
    fn path_to_matches_what_children_shows() {
        let w = stuff();
        let ctx = w.ctx();
        let mut checked = 0;
        for id in w.index.ids() {
            let chain = path_to(&ctx, id);
            assert_eq!(chain[0], View::Root(Lens::Type));
            for pair in chain.windows(2) {
                let listed = children(&ctx, &pair[0]).entries;
                let inside_more = listed.iter().any(|e| match &e.view {
                    Some(View::More(vs)) => vs.contains(&pair[1]),
                    _ => false,
                });
                assert!(
                    listed.iter().any(|e| e.view.as_ref() == Some(&pair[1])) || inside_more,
                    "{:?} is not listed in {:?}",
                    pair[1],
                    pair[0]
                );
            }
            // The last view lists the item itself. A virtual last view may
            // instead show what is below it: the item is the frontier folder
            // or above it.
            if chain.len() < 2 || w.index.node(id).allocated == 0 {
                continue;
            }
            let last = chain.last().unwrap();
            let listed = children(&ctx, last).entries;
            if listed.iter().any(|e| e.node == Some(id)) {
                checked += 1;
                continue;
            }
            assert!(
                !matches!(last, View::Folder { .. }),
                "{} not listed in its parent folder view",
                w.index.display_path(id)
            );
            let below = |n: crate::index::NodeId| w.index.lineage(n).contains(&id);
            assert!(
                listed.iter().all(|e| e.node.is_some_and(below)),
                "{} is neither listed nor above the frontier",
                w.index.display_path(id)
            );
        }
        assert!(checked > 10, "only {checked} chains checked");
    }

    #[test]
    #[ignore = "release timing: cargo test --release -p grain-core inspect_2_5m -- --ignored --nocapture"]
    fn inspect_2_5m_nodes_is_interactive() {
        let w = World::new(generated(2_500_000));
        let ctx = w.ctx();
        let root = w.index.root();
        // The largest top-level folder: about 1 / 64 of the tree.
        let top = w
            .index
            .children(root)
            .filter(|&c| w.index.node(c).is_dir())
            .max_by_key(|&c| w.derived.files(c))
            .unwrap();
        // A folder walked along its child lists (under 1 / 8 of the arena
        // after it): the one nearest 250,000 files.
        let mid = w
            .index
            .ids()
            .filter(|&id| w.index.node(id).is_dir())
            .filter(|&id| {
                let after = (w.index.len() - id.index()) as u64;
                w.derived.files(id) * LINEAR_SHARE <= after
            })
            .min_by_key(|&id| w.derived.files(id).abs_diff(250_000))
            .unwrap();
        let cases = [
            ("Root(Type)", View::Root(Lens::Type)),
            ("Category(Developer)", View::Category(Category::Developer)),
            (
                "Folder(root, all)",
                View::Folder {
                    node: root,
                    scope: Scope::all(),
                },
            ),
            (
                "Folder(root, Developer)",
                View::Folder {
                    node: root,
                    scope: Scope::category(Category::Developer),
                },
            ),
            (
                "Folder(top-level, all)",
                View::Folder {
                    node: top,
                    scope: Scope::all(),
                },
            ),
            (
                "Folder(mid-size, all)",
                View::Folder {
                    node: mid,
                    scope: Scope::all(),
                },
            ),
        ];
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1e3;
        let mut worst = 0f64;
        for (what, view) in cases {
            w.cache.clear();
            let t = std::time::Instant::now();
            let d = inspect(&ctx, &view);
            let cold = ms(t);
            let mut warm = f64::MAX;
            for _ in 0..5 {
                let t = std::time::Instant::now();
                std::hint::black_box(inspect(&ctx, &view));
                warm = warm.min(ms(t));
            }
            worst = worst.max(warm);
            eprintln!(
                "inspect {what} over {} nodes: first {cold:.1} ms, then best {warm:.1} ms ({} items)",
                w.index.len(),
                d.items
            );
        }
        let t = std::time::Instant::now();
        std::hint::black_box(inspect_file(&ctx, root));
        eprintln!("inspect_file(root): {:.1} ms", ms(t));
        // The interactive budget: the list's first page (60 ms).
        assert!(worst < 60.0, "inspect took {worst:.1} ms");
    }
}
