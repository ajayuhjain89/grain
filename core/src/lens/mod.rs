//! Lenses: what each level of the map contains.
//!
//! A level is a [`View`]; [`children`] lists what is inside it as
//! [`Entry`]s, largest first. Three lenses start at [`View::Root`]:
//!
//! - **Type:** categories ([`View::Category`]), their groups
//!   ([`View::Group`]), then real folders ([`View::Folder`]). The Apps
//!   category lists its apps instead of groups ([`apps`]): each opens as
//!   [`Owner::App`], its bundles and its data ([`View::AppData`]). The root also
//!   holds the space the scan can't see: the macOS volumes ([`View::MacOs`])
//!   and what nothing accounts for ([`Synthetic::Unattributed`]), so it sums
//!   to the used space of the disk.
//! - **App:** who the space belongs to ([`View::Owner`], see [`owners`]);
//!   the same total as the Type root.
//! - **Age:** five age buckets of file bytes ([`View::AgeBucket`]), each
//!   split by category ([`View::AgeCategory`]).
//!
//! A virtual level (a group, an owner, an age) has no folder of its own. It
//! is a [`Scope`], a set of (category, group) pairs and optionally an age,
//! and its children are its **frontier**: starting at the scan root, while
//! the current folder has exactly one child holding bytes of the scope and
//! that child is a folder, go down; then list that folder's children. Below
//! the frontier, [`View::Folder`] keeps the scope, and every size is the
//! scope's bytes ([`projected`]).
//!
//! "Size" is allocated bytes; a "file" is any live node that isn't a folder
//! and isn't a second sighting of a hard link, exactly what the index rolls
//! up into its folders.

pub mod apps;
pub mod filter;
pub mod inspect;
pub mod owners;
pub mod pages;
pub mod projection;

pub use filter::{matches, safety_known, safety_of, Filter};
pub use owners::{owner_scope, Owner};
pub use projection::{
    contained_categories, counted, file_table, projected, warm, FileCounts, FileTable, Projection,
    ProjectionCache,
};

use crate::accounting::Accounting;
use crate::classify::{group_name, normalize_home, Category};
use crate::index::derived::Derived;
use crate::index::{flags, Index, Node, NodeId};
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::sync::Arc;

/// Seconds in a month, for ages: the mean Gregorian month (365.2425 / 12 days).
pub const MONTH_SECS: i64 = 2_629_746;

/// A [`Scope`] group mask: bit `g` for group id `g`. 128 bits hold every
/// built-in group and every user sub-group (ids up to
/// `groups::COUNT + user_rules::MAX_SUBGROUPS - 1` = 91).
pub type GroupMask = u128;

/// A [`Scope`] group mask with every group.
pub const ALL_GROUPS: GroupMask = GroupMask::MAX;

/// Group-id slots per category in the internal sums (a [`GroupMask`]'s bits).
const GROUP_SLOTS: usize = GroupMask::BITS as usize;

/// Per category (by [`Category::index`]), per group id: file bytes.
pub(crate) type GroupSums = [[u64; GROUP_SLOTS]; 17];

/// Per age bucket, per category (by [`Category::index`]): file bytes.
pub(crate) type AgeSums = [[u64; 17]; AGE_BUCKETS];

/// Number of age buckets ([`age_bucket`]).
pub const AGE_BUCKETS: usize = 5;

/// The names of the age buckets, by bucket.
const AGE_LABELS: [&str; AGE_BUCKETS] = [
    "Modified this month",
    "1–6 months ago",
    "6–12 months ago",
    "1–2 years ago",
    "Over 2 years ago",
];

/// The name of age bucket `b` ("" for one that doesn't exist).
pub fn age_label(b: u8) -> &'static str {
    AGE_LABELS.get(usize::from(b)).copied().unwrap_or_default()
}

/// How the map is organised at its top level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lens {
    Type,
    App,
    Age,
}

impl Lens {
    /// The name the UI shows (design §29: "Type · App · Age").
    pub fn label(self) -> &'static str {
        match self {
            Lens::Type => "Type",
            Lens::App => "App",
            Lens::Age => "Age",
        }
    }
}

/// Which files a virtual level holds: per category (by [`Category::index`]),
/// a mask of allowed `Node.group` ids (bit `g` for group `g`; bit 0 is
/// "ungrouped"), and optionally one age bucket ([`age_bucket`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Scope {
    pub groups: [GroupMask; 17],
    pub age: Option<u8>,
}

impl Scope {
    /// Every file.
    pub const fn all() -> Scope {
        Scope {
            groups: [ALL_GROUPS; 17],
            age: None,
        }
    }

    /// No file; the start for building a scope by hand.
    pub const fn none() -> Scope {
        Scope {
            groups: [0; 17],
            age: None,
        }
    }

    /// Every file of category `c`.
    pub fn category(c: Category) -> Scope {
        let mut s = Scope::none();
        s.groups[c.index()] = ALL_GROUPS;
        s
    }

    /// The files of category `c` in group `g` (0: those without a group).
    pub fn group(c: Category, g: u8) -> Scope {
        let mut s = Scope::none();
        s.groups[c.index()] = group_bit(g);
        s
    }

    /// Whether this is [`Scope::all`].
    pub fn is_all(&self) -> bool {
        *self == Scope::all()
    }

    /// Whether `node`, a live file that isn't a [`flags::HARDLINK_DUP`], is in
    /// the scope; `age_bucket` is its [`age_bucket`] (ignored when the scope
    /// has no age). An unclassified node (category 0) is in no scope.
    pub fn matches(&self, node: &Node, age_bucket: u8) -> bool {
        let Some(c) = Category::from_u8(node.category) else {
            return false;
        };
        self.groups[c.index()] & group_bit(node.group) != 0
            && self.age.is_none_or(|b| b == age_bucket)
    }

    /// The categories with at least one allowed group.
    pub fn categories(&self) -> impl Iterator<Item = Category> + '_ {
        Category::ALL
            .into_iter()
            .filter(|c| self.groups[c.index()] != 0)
    }

    /// [`Scope::categories`] as a mask, bit [`Category::index`] each.
    pub fn category_mask(&self) -> u32 {
        self.categories().fold(0, |m, c| m | category_bit(c))
    }
}

/// The mask bit of category `c`: bit [`Category::index`].
pub fn category_bit(c: Category) -> u32 {
    1 << c.index()
}

/// The mask bit of group id `g`; 0 for an id no mask can hold.
pub(crate) fn group_bit(g: u8) -> GroupMask {
    GroupMask::from(1u8).checked_shl(u32::from(g)).unwrap_or(0)
}

/// The age bucket of a file modified at `mtime`, seen at `now`: 0 under one
/// month, 1 under 6, 2 under 12, 3 under 24, else 4 (months of
/// [`MONTH_SECS`]). A future mtime is bucket 0.
pub fn age_bucket(now: i64, mtime: i64) -> u8 {
    let age = now.saturating_sub(mtime).max(0);
    match age / MONTH_SECS {
        0 => 0,
        1..=5 => 1,
        6..=11 => 2,
        12..=23 => 3,
        _ => 4,
    }
}

/// A level of the map, or one entry of a level.
///
/// `Folder` carries its [`Scope`] inline (17 × 128-bit group masks, so a
/// `View` is about 300 bytes): views live per listed entry and in small
/// caches, never per node, and boxing would allocate once per folder entry.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum View {
    /// The top of a lens.
    Root(Lens),
    /// A category, in the Type lens.
    Category(Category),
    /// A group of a category (0: its ungrouped bytes).
    Group(Category, u8),
    /// Who the space belongs to, in the App lens; an app ([`Owner::App`])
    /// in either lens.
    Owner(Owner),
    /// The data of the app known by this node ([`apps`]), beside its bundle.
    AppData(NodeId),
    /// One age bucket ([`age_bucket`]), in the Age lens.
    AgeBucket(u8),
    /// One category's files in one age bucket.
    AgeCategory(u8, Category),
    /// The macOS volumes, one [`Synthetic::Volume`] each.
    MacOs,
    /// Space that is not a file of the scan; nothing inside.
    SyntheticLeaf(Synthetic),
    /// A real folder, showing only `scope`'s bytes.
    Folder { node: NodeId, scope: Scope },
    /// Several entries merged into one block (the layout's "N more").
    More(Vec<View>),
}

/// Space the scan doesn't see as files.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Synthetic {
    /// A macOS volume, by name.
    Volume(String),
    /// The swap volume.
    Vm,
    /// What nothing else accounts for: APFS metadata, local snapshots,
    /// container overhead, other volumes.
    Unattributed,
}

/// The whole disk, in allocated bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskTotals {
    pub capacity: u64,
    pub free: u64,
    pub purgeable: Option<u64>,
    /// The macOS volumes (System, Preboot, Recovery, Update), by name.
    pub macos_volumes: Vec<(String, u64)>,
    /// The swap volume(s).
    pub vm: u64,
    /// What the scan saw: the index root's allocated bytes.
    pub scanned: u64,
}

impl DiskTotals {
    /// The container's numbers from `acc`, and what `index` holds now (after
    /// a trash it holds less than when `acc` was made).
    pub fn from_accounting(acc: &Accounting, index: &Index) -> DiskTotals {
        let c = &acc.container;
        DiskTotals {
            capacity: c.capacity,
            free: c.free,
            purgeable: acc.purgeable,
            macos_volumes: c
                .macos_volumes()
                .map(|v| (volume_name(v), v.in_use))
                .collect(),
            vm: c
                .vm_volumes()
                .fold(0u64, |sum, v| sum.saturating_add(v.in_use)),
            scanned: index.try_node(index.root()).map_or(0, |n| n.allocated),
        }
    }

    /// `capacity − free − Σ macos_volumes − vm − scanned`, never below 0. It
    /// includes container overhead, so the Type root always sums to the used
    /// space.
    pub fn unattributed(&self) -> u64 {
        self.capacity
            .saturating_sub(self.free)
            .saturating_sub(self.macos_bytes())
            .saturating_sub(self.vm)
            .saturating_sub(self.scanned)
    }

    /// These totals with `freed` bytes (moved to the Trash since the
    /// container was read) counted as free: Free grows by them and
    /// [`DiskTotals::unattributed`] (where bytes that left the index land)
    /// shrinks by the same, never below 0, so the root still sums to the
    /// capacity.
    pub fn with_freed(mut self, freed: u64) -> DiskTotals {
        let moved = freed.min(self.unattributed());
        self.free = self.free.saturating_add(moved);
        self
    }

    /// Σ [`DiskTotals::macos_volumes`].
    pub fn macos_bytes(&self) -> u64 {
        self.macos_volumes
            .iter()
            .fold(0u64, |sum, (_, b)| sum.saturating_add(*b))
    }
}

/// A volume's name; its first role (or "Volume") when `diskutil` gives none.
fn volume_name(v: &crate::accounting::Volume) -> String {
    if !v.name.is_empty() {
        return v.name.clone();
    }
    v.roles.first().cloned().unwrap_or_else(|| "Volume".into())
}

/// One item of a level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What zooming into it shows; `None` for a file, which doesn't zoom.
    pub view: Option<View>,
    /// The index node, for folders and files.
    pub node: Option<NodeId>,
    /// Allocated bytes; for a folder in a scope, the scope's bytes.
    pub bytes: u64,
    pub name: String,
    /// Where it is, for entries of a virtual level: the frontier folder's
    /// path, `$HOME` shown as `~`.
    pub context: Option<String>,
}

/// What a level holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Children {
    /// Every entry with bytes, largest first, ties by name.
    pub entries: Vec<Entry>,
    /// No entry is a folder: the level opens as a file gallery.
    pub opens_files: bool,
}

/// What every lens call reads.
#[derive(Debug, Clone, Copy)]
pub struct LensCtx<'a> {
    pub index: &'a Index,
    /// Built from `index` as it is now.
    pub derived: &'a Derived,
    pub disk: &'a DiskTotals,
    /// The user's home, for `~` in paths and `~/Applications`.
    pub home: Option<&'a str>,
    /// Seconds since the Unix epoch, for ages.
    pub now: i64,
    /// Projections of `index`; cleared whenever `index` changes.
    pub cache: &'a ProjectionCache,
}

/// `view` as one level has it now: an app level opened by a unit the app
/// is no longer known by (a trash changed its largest folder) becomes the
/// app's current level, so the same app never gets two view ids. Other
/// views are returned as they are.
pub fn canonical(ctx: &LensCtx, view: &View) -> View {
    apps::canonical(&Sums::new(ctx), view)
}

/// What `view` holds; see the module docs. A view whose node is gone (removed
/// or out of range) holds nothing.
pub fn children(ctx: &LensCtx, view: &View) -> Children {
    list(ctx, view, Names::Resolve)
}

/// Whether [`list`] fills in node names and frontier contexts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Names {
    Resolve,
    /// Node entries get an empty name, frontier entries `Some("")` as their
    /// context; virtual entries are still named (there are few of them).
    Defer,
    /// [`Names::Defer`], and lists of nodes are left unsorted, for a caller
    /// that sorts them itself ([`pages::sorted`]).
    Unsorted,
}

/// [`children`], optionally without the per-node strings.
pub(crate) fn list(ctx: &LensCtx, view: &View, names: Names) -> Children {
    let sums = Sums::new(ctx);
    let entries = match view {
        View::Root(Lens::Type) => type_root(&sums),
        View::Root(Lens::App) => owners::app_root(&sums),
        View::Root(Lens::Age) => (0..AGE_BUCKETS as u8)
            .map(|b| entry_with(&sums, &View::AgeBucket(b)))
            .collect(),
        View::Category(Category::Apps) => return apps::category_children(&sums, names),
        View::Category(c) => return category_children(&sums, *c, names),
        View::AppData(id) => return apps::data_children(&sums, *id, names),
        View::Group(c, g) => return frontier(ctx, &Scope::group(*c, *g), names),
        View::Owner(o) => return owners::owner_children(&sums, o, names),
        View::AgeBucket(b) => Category::ALL
            .iter()
            .map(|&c| entry_with(&sums, &View::AgeCategory(*b, c)))
            .collect(),
        View::AgeCategory(b, c) => return frontier(ctx, &age_scope(*b, *c), names),
        View::MacOs => ctx
            .disk
            .macos_volumes
            .iter()
            .map(|(name, bytes)| {
                virtual_entry(
                    View::SyntheticLeaf(Synthetic::Volume(name.clone())),
                    *bytes,
                    name.clone(),
                )
            })
            .collect(),
        View::SyntheticLeaf(_) => Vec::new(),
        View::Folder { node, scope } => return folder(ctx, *node, scope, names),
        View::More(views) => views.iter().map(|v| entry_with(&sums, v)).collect(),
    };
    finish(ctx, entries)
}

/// Sort `entries` (bytes descending, ties by name) and drop empty ones.
pub(crate) fn finish(ctx: &LensCtx, entries: Vec<Entry>) -> Children {
    finish_as(ctx, entries, Names::Resolve)
}

/// [`finish`], without the sort for [`Names::Unsorted`].
pub(crate) fn finish_as(ctx: &LensCtx, mut entries: Vec<Entry>, names: Names) -> Children {
    entries.retain(|e| e.bytes > 0);
    if names != Names::Unsorted {
        entries.sort_by(|a, b| {
            Reverse(a.bytes)
                .cmp(&Reverse(b.bytes))
                .then_with(|| name_key(ctx, a).cmp(name_key(ctx, b)))
        });
    }
    let opens_files = !entries.is_empty() && entries.iter().all(|e| e.view.is_none());
    Children {
        entries,
        opens_files,
    }
}

/// The bytes an entry sorts by name: a node's raw name (the same with or
/// without [`Names::Defer`]), else the entry's name.
pub(crate) fn name_key<'e>(ctx: &'e LensCtx, e: &'e Entry) -> &'e [u8] {
    match e.node {
        Some(id) => ctx.index.try_name(id).unwrap_or_default(),
        None => e.name.as_bytes(),
    }
}

pub(crate) fn virtual_entry(view: View, bytes: u64, name: String) -> Entry {
    Entry {
        view: Some(view),
        node: None,
        bytes,
        name,
        context: None,
    }
}

/// Whether `node` counts as a file: live, not a folder and not a second
/// sighting of a hard link. Exactly the nodes the index rolls up.
pub(crate) fn counts_as_file(node: &Node) -> bool {
    !node.is_dir() && node.flags & (flags::HARDLINK_DUP | flags::REMOVED) == 0
}

/// A node's bytes with no scope: its allocated bytes, 0 for a second
/// sighting of a hard link (never counted) or a removed node.
pub(crate) fn all_bytes(node: &Node) -> u64 {
    if node.flags & flags::REMOVED != 0 || (!node.is_dir() && node.has(flags::HARDLINK_DUP)) {
        0
    } else {
        node.allocated
    }
}

/// What removing `node` frees: its rolled-up private bytes; 0 for a file
/// with another hard link, which frees nothing while that link remains (as
/// folders roll it up, Task 8).
pub fn reclaimable(node: &Node) -> u64 {
    if !node.is_dir() && node.has(flags::HARDLINKED) {
        0
    } else {
        node.private
    }
}

/// The name a node shows: its raw name, invalid UTF-8 replaced.
pub(crate) fn node_name(index: &Index, id: NodeId) -> String {
    String::from_utf8_lossy(index.try_name(id).unwrap_or_default()).into_owned()
}

/// `id`'s display path with `ctx.home` shown as `~`; "" when `id` is not
/// live.
pub fn shown_path(ctx: &LensCtx, id: NodeId) -> String {
    let path = ctx.index.try_display_path(id).unwrap_or_default();
    let Some(home) = normalize_home(ctx.home) else {
        return path;
    };
    match path.strip_prefix(home) {
        Some("") => "~".into(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path,
    }
}

/// Totals computed at most once per index: one pass over the index each,
/// kept in `ctx.cache` until it is cleared.
pub(crate) struct Sums<'c, 'a> {
    pub(crate) ctx: &'c LensCtx<'a>,
    groups: OnceCell<Arc<GroupSums>>,
    ages: OnceCell<Arc<AgeSums>>,
}

impl<'c, 'a> Sums<'c, 'a> {
    pub(crate) fn new(ctx: &'c LensCtx<'a>) -> Self {
        Sums {
            ctx,
            groups: OnceCell::new(),
            ages: OnceCell::new(),
        }
    }

    /// File bytes per age bucket and category.
    pub(crate) fn ages(&self) -> &AgeSums {
        self.ages
            .get_or_init(|| self.ctx.cache.ages_or(|| file_table(self.ctx).ages))
    }

    /// What [`FileTable`] counts per age: the reference for its tests.
    #[cfg(test)]
    pub(crate) fn count_ages(&self) -> AgeSums {
        let mut sums = [[0u64; 17]; AGE_BUCKETS];
        let (index, now) = (self.ctx.index, self.ctx.now);
        for id in index.ids() {
            let node = index.node(id);
            if !counts_as_file(node) {
                continue;
            }
            if let Some(c) = Category::from_u8(node.category) {
                let slot = &mut sums[usize::from(age_bucket(now, node.mtime))][c.index()];
                *slot = slot.saturating_add(node.allocated);
            }
        }
        sums
    }

    /// The file bytes of `scope`'s (category, group) pairs; its age is not
    /// looked at.
    pub(crate) fn scope_bytes(&self, scope: &Scope) -> u64 {
        let sums = self.groups();
        let mut total = 0u64;
        for c in scope.categories() {
            let mask = scope.groups[c.index()];
            for (g, bytes) in sums[c.index()].iter().enumerate() {
                if mask & group_bit(g as u8) != 0 {
                    total = total.saturating_add(*bytes);
                }
            }
        }
        total
    }

    /// File bytes per category and group.
    pub(crate) fn groups(&self) -> &GroupSums {
        self.groups
            .get_or_init(|| self.ctx.cache.groups_or(|| file_table(self.ctx).groups))
    }

    /// What [`FileTable`] counts per group: the reference for its tests.
    #[cfg(test)]
    pub(crate) fn count_groups(&self) -> GroupSums {
        let mut sums = [[0u64; GROUP_SLOTS]; 17];
        let index = self.ctx.index;
        for id in index.ids() {
            let node = index.node(id);
            if !counts_as_file(node) {
                continue;
            }
            let Some(c) = Category::from_u8(node.category) else {
                continue;
            };
            if let Some(slot) = sums[c.index()].get_mut(usize::from(node.group)) {
                *slot = slot.saturating_add(node.allocated);
            }
        }
        sums
    }

    /// [`crate::classify::category_totals`] of the index, from its [`FileTable`]:
    /// the categories with file bytes, largest first, ties by category.
    pub(crate) fn category_totals(&self) -> Vec<(Category, u64)> {
        let table = file_table(self.ctx);
        let mut totals: Vec<(Category, u64)> = Category::ALL
            .iter()
            .map(|&c| (c, table.categories[c.index()]))
            .filter(|&(_, bytes)| bytes > 0)
            .collect();
        totals.sort_by_key(|&(c, bytes)| (Reverse(bytes), c));
        totals
    }

    /// A category's file bytes, plus the swap volume for System internals.
    pub(crate) fn category(&self, c: Category) -> u64 {
        let files = self.groups()[c.index()]
            .iter()
            .fold(0u64, |s, b| s.saturating_add(*b));
        if c == Category::SystemInternals {
            files.saturating_add(self.ctx.disk.vm)
        } else {
            files
        }
    }
}

/// The name of group `g` of category `c`; "Other <category>" for 0.
pub(crate) fn group_label(c: Category, g: u8) -> String {
    match group_name(g) {
        Some(name) => name.to_string(),
        None => format!("Other {}", c.label().to_lowercase()),
    }
}

/// The name of the swap volume's entry.
const VM_LABEL: &str = "Swap (VM volume)";

/// Category `c`'s files in age bucket `b`.
pub(crate) fn age_scope(b: u8, c: Category) -> Scope {
    Scope {
        age: Some(b),
        ..Scope::category(c)
    }
}

fn type_root(sums: &Sums) -> Vec<Entry> {
    let ctx = sums.ctx;
    let mut entries: Vec<Entry> = Vec::new();
    let mut has_si = false;
    for (c, bytes) in sums.category_totals() {
        let bytes = if c == Category::SystemInternals {
            has_si = true;
            bytes.saturating_add(ctx.disk.vm)
        } else {
            bytes
        };
        entries.push(virtual_entry(View::Category(c), bytes, c.label().into()));
    }
    if !has_si {
        let c = Category::SystemInternals;
        entries.push(virtual_entry(
            View::Category(c),
            ctx.disk.vm,
            c.label().into(),
        ));
    }
    entries.push(virtual_entry(
        View::MacOs,
        ctx.disk.macos_bytes(),
        Category::MacOS.label().into(),
    ));
    entries.push(virtual_entry(
        View::SyntheticLeaf(Synthetic::Unattributed),
        ctx.disk.unattributed(),
        Category::Unattributed.label().into(),
    ));
    entries
}

/// The only group of category `c` holding bytes, when it has exactly one
/// and nothing else (System internals also holds the swap volume): its level
/// is skipped.
pub(crate) fn single_group(sums: &Sums, c: Category) -> Option<u8> {
    let row = &sums.groups()[c.index()];
    let mut filled = (0..GROUP_SLOTS as u8).filter(|&g| row[usize::from(g)] > 0);
    let vm = c == Category::SystemInternals && sums.ctx.disk.vm > 0;
    match (filled.next(), filled.next(), vm) {
        (Some(g), None, false) => Some(g),
        _ => None,
    }
}

fn category_children(sums: &Sums, c: Category, names: Names) -> Children {
    let ctx = sums.ctx;
    if let Some(g) = single_group(sums, c) {
        return frontier(ctx, &Scope::group(c, g), names);
    }
    let row = &sums.groups()[c.index()];
    let filled: Vec<u8> = (0..GROUP_SLOTS as u8)
        .filter(|&g| row[usize::from(g)] > 0)
        .collect();
    let vm = if c == Category::SystemInternals {
        ctx.disk.vm
    } else {
        0
    };
    let mut entries: Vec<Entry> = filled
        .iter()
        .map(|&g| virtual_entry(View::Group(c, g), row[usize::from(g)], group_label(c, g)))
        .collect();
    entries.push(virtual_entry(
        View::SyntheticLeaf(Synthetic::Vm),
        vm,
        VM_LABEL.into(),
    ));
    finish(ctx, entries)
}

/// The frontier of `scope`: see the module docs.
pub(crate) fn frontier(ctx: &LensCtx, scope: &Scope, names: Names) -> Children {
    let proj = projected(ctx, scope);
    let bytes = |id: NodeId| proj.get(ctx.index, id);
    let at = frontier_folder(ctx, &bytes);
    let context = match names {
        Names::Resolve => shown_path(ctx, at),
        Names::Defer | Names::Unsorted => String::new(),
    };
    node_entries(ctx, at, scope, bytes, Some(context), names)
}

/// The folder a frontier lists, given each node's bytes in the scope.
pub(crate) fn frontier_folder(ctx: &LensCtx, bytes: &impl Fn(NodeId) -> u64) -> NodeId {
    let index = ctx.index;
    let mut at = index.root();
    // Each step goes one level down; the bound only guards a corrupt index.
    for _ in 0..index.len() {
        let mut filled = index.children(at).filter(|&c| bytes(c) > 0);
        let (Some(only), None) = (filled.next(), filled.next()) else {
            break;
        };
        if !index.node(only).is_dir() {
            break;
        }
        at = only;
    }
    at
}

/// The live children of `parent` with bytes, folders keeping `scope`.
fn node_entries(
    ctx: &LensCtx,
    parent: NodeId,
    scope: &Scope,
    bytes: impl Fn(NodeId) -> u64,
    context: Option<String>,
    names: Names,
) -> Children {
    let index = ctx.index;
    if !index.is_live(parent) {
        return Children::default();
    }
    let entries = index
        .children(parent)
        .filter_map(|c| {
            let b = bytes(c);
            (b > 0).then(|| Entry {
                view: index.node(c).is_dir().then_some(View::Folder {
                    node: c,
                    scope: *scope,
                }),
                node: Some(c),
                bytes: b,
                name: match names {
                    Names::Resolve => node_name(index, c),
                    Names::Defer | Names::Unsorted => String::new(),
                },
                context: context.clone(),
            })
        })
        .collect();
    finish_as(ctx, entries, names)
}

fn folder(ctx: &LensCtx, node: NodeId, scope: &Scope, names: Names) -> Children {
    let index = ctx.index;
    if !index.try_node(node).is_some_and(|n| n.is_dir()) || !index.is_live(node) {
        return Children::default();
    }
    if scope.is_all() {
        let bytes = |id: NodeId| index.try_node(id).map_or(0, all_bytes);
        return node_entries(ctx, node, scope, bytes, None, names);
    }
    let proj = projected(ctx, scope);
    let bytes = |id: NodeId| proj.get(ctx.index, id);
    node_entries(ctx, node, scope, bytes, None, names)
}

/// The entry `view` would have in the level that lists it.
pub(crate) fn entry_with(sums: &Sums, view: &View) -> Entry {
    let ctx = sums.ctx;
    let named = |bytes: u64, name: String| virtual_entry(view.clone(), bytes, name);
    match view {
        View::Root(lens) => {
            let bytes = list(ctx, view, Names::Defer)
                .entries
                .iter()
                .fold(0u64, |s, e| s.saturating_add(e.bytes));
            named(bytes, lens.label().into())
        }
        View::Category(c) => named(sums.category(*c), c.label().into()),
        View::Group(c, g) => {
            let bytes = sums.groups()[c.index()]
                .get(usize::from(*g))
                .copied()
                .unwrap_or(0);
            named(bytes, group_label(*c, *g))
        }
        View::Owner(o) => owners::owner_entry(sums, o),
        View::AppData(id) => apps::data_entry(sums, *id),
        View::AgeBucket(b) => {
            let bytes = sums
                .ages()
                .get(usize::from(*b))
                .map_or(0, |row| row.iter().fold(0u64, |s, x| s.saturating_add(*x)));
            named(bytes, age_label(*b).into())
        }
        View::AgeCategory(b, c) => {
            let bytes = sums
                .ages()
                .get(usize::from(*b))
                .map_or(0, |row| row[c.index()]);
            named(bytes, c.label().into())
        }
        View::MacOs => named(ctx.disk.macos_bytes(), Category::MacOS.label().into()),
        View::SyntheticLeaf(Synthetic::Volume(name)) => {
            let bytes = ctx
                .disk
                .macos_volumes
                .iter()
                .find(|(n, _)| n == name)
                .map_or(0, |(_, b)| *b);
            named(bytes, name.clone())
        }
        View::SyntheticLeaf(Synthetic::Vm) => named(ctx.disk.vm, VM_LABEL.into()),
        View::SyntheticLeaf(Synthetic::Unattributed) => named(
            ctx.disk.unattributed(),
            Category::Unattributed.label().into(),
        ),
        View::Folder { node, scope } => {
            let bytes = match ctx.index.try_node(*node) {
                None => 0,
                Some(_) if !ctx.index.is_live(*node) => 0,
                Some(n) if scope.is_all() => all_bytes(n),
                Some(_) => projected(ctx, scope).get(ctx.index, *node),
            };
            Entry {
                view: Some(view.clone()),
                node: Some(*node),
                bytes,
                name: node_name(ctx.index, *node),
                context: None,
            }
        }
        View::More(views) => {
            let bytes = views
                .iter()
                .fold(0u64, |s, v| s.saturating_add(entry_with(sums, v).bytes));
            named(bytes, format!("{} more", views.len()))
        }
    }
}

/// The entry `view` would have in the level that lists it: its bytes and
/// name. A folder's context is not known here and is `None`.
pub fn entry_for(ctx: &LensCtx, view: &View) -> Entry {
    entry_with(&Sums::new(ctx), view)
}

/// The folders a search within a level covers ([`search_within`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchWithin {
    /// The subtrees searched.
    pub roots: Vec<NodeId>,
    /// The roots are hits themselves: the level lists them (an app's units),
    /// rather than being them (a folder's own level).
    pub roots_are_hits: bool,
}

/// What a search within level `view` covers: a folder's subtree; an app's
/// units, every one of them (not only the bundle the app is known by), or
/// a one-unit app's unit; an app's data units. `None` for a level that is
/// no set of folders (a category, an owner): the search covers everything.
pub fn search_within(ctx: &LensCtx, view: &View) -> Option<SearchWithin> {
    let sums = Sums::new(ctx);
    let (roots, roots_are_hits) = match view {
        View::Folder { node, .. } => (vec![*node], false),
        View::Owner(Owner::App(id)) => {
            let set = apps::app_set(&sums);
            match set.group(*id) {
                Some(g) => match g.single() {
                    Some(only) => (vec![only], false),
                    None => (g.members().map(|(m, _)| m).collect(), true),
                },
                None => (vec![*id], false),
            }
        }
        View::AppData(id) => {
            let set = apps::app_set(&sums);
            let data = set
                .group(*id)
                .map(|g| g.data.iter().map(|&(m, _)| m).collect())
                .unwrap_or_default();
            (data, true)
        }
        _ => return None,
    };
    Some(SearchWithin {
        roots,
        roots_are_hits,
    })
}

#[cfg(test)]
pub(crate) mod testing {
    //! In-memory trees under `/System/Volumes/Data`, classified as the user
    //! `/Users/me`, and a [`World`] that owns what a [`LensCtx`] borrows.

    use super::*;
    use crate::index::IndexBuilder;
    use crate::scan::attrs::{ObjType, RawEntry};
    use std::collections::HashMap;
    use std::path::Path;

    pub(crate) const ME: &str = "/Users/me";
    pub(crate) const MB: u64 = 1_000_000;
    pub(crate) const GB: u64 = 1_000_000_000;
    /// A fixed "now" for age tests: 2026-10-31T00:00:00Z.
    pub(crate) const NOW: i64 = 1_793_404_800;

    pub(crate) fn entry(name: &[u8], kind: ObjType, allocated: u64, mtime: i64) -> RawEntry {
        RawEntry {
            name: name.to_vec(),
            kind,
            dev: 1,
            inode: 1,
            link_count: 1,
            logical: allocated,
            allocated,
            private_size: None,
            clone_id: None,
            mtime,
            flags: 0,
            mount_point: false,
        }
    }

    pub(crate) struct Tree {
        builder: IndexBuilder,
        ids: HashMap<String, NodeId>,
    }

    impl Tree {
        pub(crate) fn new() -> Tree {
            let builder = IndexBuilder::new(Path::new("/System/Volumes/Data"));
            let mut ids = HashMap::new();
            ids.insert(String::new(), builder.root());
            Tree { builder, ids }
        }

        /// Add `path` (relative to `/`), creating missing parent folders.
        pub(crate) fn add(
            &mut self,
            path: &str,
            kind: ObjType,
            size: u64,
            mtime: i64,
            node_flags: u16,
        ) -> NodeId {
            self.add_raw(path, entry(b"", kind, size, mtime), node_flags)
        }

        /// [`Tree::add`] with every field of the entry given; its name is
        /// taken from `path`.
        pub(crate) fn add_raw(&mut self, path: &str, e: RawEntry, node_flags: u16) -> NodeId {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            let parent_id = match self.ids.get(parent) {
                Some(&id) => id,
                None => self.add(parent, ObjType::Dir, 0, e.mtime, 0),
            };
            let e = RawEntry {
                name: name.as_bytes().to_vec(),
                ..e
            };
            let id = self.builder.add(parent_id, &e, node_flags);
            self.ids.insert(path.to_string(), id);
            id
        }

        pub(crate) fn file(&mut self, path: &str, size: u64) -> NodeId {
            self.add(path, ObjType::File, size, NOW, 0)
        }

        pub(crate) fn file_at(&mut self, path: &str, size: u64, mtime: i64) -> NodeId {
            self.add(path, ObjType::File, size, mtime, 0)
        }

        pub(crate) fn package(&mut self, path: &str) -> NodeId {
            self.add(path, ObjType::Dir, 0, NOW, flags::PACKAGE)
        }

        /// Classify and apply safety as the user `/Users/me`.
        pub(crate) fn finish(self) -> Index {
            let mut index = self.builder.finish();
            crate::classify::apply_with_home(&mut index, Some(ME));
            crate::safety::apply_with_home(&mut index, Some(ME));
            index
        }
    }

    /// A disk around `index`: 1 TB, 300 GB free, two macOS volumes (50 GB
    /// and 20 GB) and 10 GB of swap.
    pub(crate) fn disk_for(index: &Index) -> DiskTotals {
        DiskTotals {
            capacity: 1_000 * GB,
            free: 300 * GB,
            purgeable: None,
            macos_volumes: vec![
                ("Macintosh HD".into(), 50 * GB),
                ("Preboot".into(), 20 * GB),
            ],
            vm: 10 * GB,
            scanned: index.node(index.root()).allocated,
        }
    }

    /// Everything a [`LensCtx`] borrows.
    pub(crate) struct World {
        pub(crate) index: Index,
        pub(crate) derived: Derived,
        pub(crate) disk: DiskTotals,
        pub(crate) cache: ProjectionCache,
    }

    impl World {
        pub(crate) fn new(index: Index) -> World {
            let disk = disk_for(&index);
            World {
                derived: Derived::build(&index),
                index,
                disk,
                cache: ProjectionCache::default(),
            }
        }

        pub(crate) fn ctx(&self) -> LensCtx<'_> {
            LensCtx {
                index: &self.index,
                derived: &self.derived,
                disk: &self.disk,
                home: Some(ME),
                now: NOW,
                cache: &self.cache,
            }
        }

        /// The node at display path `path`.
        pub(crate) fn id(&self, path: &str) -> NodeId {
            self.index
                .find(Path::new(path))
                .unwrap_or_else(|| panic!("no node {path}"))
        }

        pub(crate) fn folder(&self, path: &str, scope: Scope) -> View {
            View::Folder {
                node: self.id(path),
                scope,
            }
        }
    }

    /// The names of `c`'s entries, in order.
    pub(crate) fn names(c: &Children) -> Vec<&str> {
        c.entries.iter().map(|e| e.name.as_str()).collect()
    }

    pub(crate) fn sum(c: &Children) -> u64 {
        c.entries.iter().map(|e| e.bytes).sum()
    }

    /// About `nodes` nodes, every category and group in every folder: see
    /// [`crate::testkit::generated_index`].
    pub(crate) fn generated(nodes: usize) -> Index {
        crate::testkit::generated_index(nodes)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::classify::groups;
    use std::sync::Arc;

    /// Videos, Documents, Developer › Xcode and › Docker, a Photos library,
    /// Caches, swap files and an app.
    fn mixed() -> World {
        let mut t = Tree::new();
        t.file("Users/me/Movies/trip.mov", 40 * MB);
        t.file("Users/me/Documents/tax.pdf", 7 * MB);
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/A/x.o",
            30 * MB,
        );
        t.file(
            "Users/me/Library/Containers/com.docker.docker/Data/Docker.raw",
            20 * MB,
        );
        t.package("Users/me/Pictures/Photos Library.photoslibrary");
        t.file(
            "Users/me/Pictures/Photos Library.photoslibrary/originals/1.heic",
            25 * MB,
        );
        t.file("Users/me/Library/Caches/com.example/blob", 5 * MB);
        t.file("private/var/vm/sleepimage", 3 * MB);
        t.package("Applications/Big.app");
        t.file("Applications/Big.app/Contents/MacOS/Big", 9 * MB);
        World::new(t.finish())
    }

    #[test]
    fn type_root_sums_to_used_space() {
        let w = mixed();
        let root = children(&w.ctx(), &View::Root(Lens::Type));
        assert_eq!(sum(&root), w.disk.capacity - w.disk.free);
        // Bytes descending, ties by name.
        assert!(root
            .entries
            .windows(2)
            .all(|p| (std::cmp::Reverse(p[0].bytes), &p[0].name)
                <= (std::cmp::Reverse(p[1].bytes), &p[1].name)));
        // System internals carries the swap volume as well as its files.
        let si = root
            .entries
            .iter()
            .find(|e| e.view == Some(View::Category(Category::SystemInternals)))
            .expect("system internals");
        assert_eq!(si.bytes, 3 * MB + w.disk.vm);
        assert_eq!(si.name, "System internals");
        let videos = root
            .entries
            .iter()
            .find(|e| e.view == Some(View::Category(Category::Videos)))
            .expect("videos");
        assert_eq!((videos.bytes, videos.name.as_str()), (40 * MB, "Videos"));
        assert!(root.entries.iter().all(|e| e.node.is_none()));
        assert!(!root.opens_files);
    }

    #[test]
    fn type_root_lists_macos_and_unattributed() {
        let w = mixed();
        let ctx = w.ctx();
        let root = children(&ctx, &View::Root(Lens::Type));
        let find = |v: &View| root.entries.iter().find(|e| e.view.as_ref() == Some(v));
        let macos = find(&View::MacOs).expect("macOS");
        assert_eq!((macos.bytes, macos.name.as_str()), (70 * GB, "macOS"));
        let un = find(&View::SyntheticLeaf(Synthetic::Unattributed)).expect("unattributed");
        assert_eq!(un.name, "Unattributed");
        assert_eq!(
            un.bytes,
            w.disk.capacity - w.disk.free - 70 * GB - w.disk.vm - w.disk.scanned
        );
        assert_eq!(un.bytes, w.disk.unattributed());

        let vols = children(&ctx, &View::MacOs);
        assert_eq!(names(&vols), ["Macintosh HD", "Preboot"]);
        assert_eq!(
            vols.entries[0].view,
            Some(View::SyntheticLeaf(Synthetic::Volume(
                "Macintosh HD".into()
            )))
        );
        assert_eq!(sum(&vols), 70 * GB);
        // Leaves have nothing inside.
        assert!(
            children(&ctx, &View::SyntheticLeaf(Synthetic::Unattributed))
                .entries
                .is_empty()
        );
    }

    #[test]
    fn unattributed_never_goes_below_zero() {
        let w = mixed();
        let disk = DiskTotals {
            capacity: 10,
            free: 5,
            ..w.disk.clone()
        };
        assert_eq!(disk.unattributed(), 0);
    }

    #[test]
    fn disk_totals_come_from_the_container_and_the_index() {
        use crate::accounting::{account, Container, Volume};
        let w = mixed();
        let vol = |name: &str, role: &str, in_use: u64| Volume {
            name: name.into(),
            uuid: format!("{name}-uuid"),
            roles: vec![role.into()],
            in_use,
        };
        let c = Container {
            capacity: 500 * GB,
            free: 100 * GB,
            volumes: vec![
                vol("Macintosh HD", "System", 12 * GB),
                vol("Preboot", "Preboot", 8 * GB),
                vol("Data", "Data", 300 * GB),
                vol("VM", "VM", 4 * GB),
            ],
            booted_data_uuid: None,
            booted_system_uuid: None,
        };
        let acc = account(&w.index, c, Some(7), Vec::new());
        let d = DiskTotals::from_accounting(&acc, &w.index);
        assert_eq!(
            (d.capacity, d.free, d.purgeable),
            (500 * GB, 100 * GB, Some(7))
        );
        assert_eq!(
            d.macos_volumes,
            [
                ("Macintosh HD".to_string(), 12 * GB),
                ("Preboot".into(), 8 * GB)
            ]
        );
        assert_eq!(d.vm, 4 * GB);
        assert_eq!(d.scanned, w.index.node(w.index.root()).allocated);
        // Everything that isn't a macOS volume, swap or a scanned byte.
        assert_eq!(
            d.unattributed(),
            500 * GB - 100 * GB - 20 * GB - 4 * GB - d.scanned
        );
    }

    #[test]
    fn freed_bytes_move_from_unattributed_to_free_never_below_zero() {
        let d = DiskTotals {
            capacity: 100 * GB,
            free: 20 * GB,
            purgeable: None,
            macos_volumes: vec![("Macintosh HD".into(), 10 * GB)],
            vm: 2 * GB,
            scanned: 60 * GB,
        };
        assert_eq!(d.unattributed(), 8 * GB);
        let sum = |d: &DiskTotals| d.free + d.macos_bytes() + d.vm + d.scanned + d.unattributed();
        let freed = d.clone().with_freed(3 * GB);
        assert_eq!(freed.free, 23 * GB);
        assert_eq!(freed.unattributed(), 5 * GB);
        assert_eq!(sum(&freed), d.capacity);
        // More than Unattributed holds: clamped at 0, the root still sums.
        let clamped = d.clone().with_freed(50 * GB);
        assert_eq!(clamped.free, 28 * GB);
        assert_eq!(clamped.unattributed(), 0);
        assert_eq!(sum(&clamped), d.capacity);
        assert_eq!(d.clone().with_freed(0), d);
    }

    #[test]
    fn category_with_one_group_skips_the_group_level() {
        let w = mixed();
        let ctx = w.ctx();
        // Videos has only ungrouped bytes: straight to the frontier.
        assert_eq!(
            children(&ctx, &View::Category(Category::Videos)),
            children(&ctx, &View::Group(Category::Videos, groups::NONE))
        );
        let videos = children(&ctx, &View::Category(Category::Videos));
        assert_eq!(names(&videos), ["trip.mov"]);
        // Photos has only its library.
        assert_eq!(
            children(&ctx, &View::Category(Category::Photos)),
            children(&ctx, &View::Group(Category::Photos, groups::PHOTOS_LIBRARY))
        );
        // Developer has two groups: one entry each.
        let dev = children(&ctx, &View::Category(Category::Developer));
        assert_eq!(names(&dev), ["Xcode", "Docker"]);
        assert_eq!(
            dev.entries[0].view,
            Some(View::Group(Category::Developer, groups::XCODE))
        );
        assert_eq!(sum(&dev), 50 * MB);
    }

    #[test]
    fn system_internals_lists_the_swap_volume() {
        let w = mixed();
        let si = children(&w.ctx(), &View::Category(Category::SystemInternals));
        assert_eq!(names(&si), ["Swap (VM volume)", "Swap and sleep image"]);
        assert_eq!(si.entries[0].view, Some(View::SyntheticLeaf(Synthetic::Vm)));
        assert_eq!(sum(&si), w.disk.vm + 3 * MB);
    }

    #[test]
    fn ungrouped_bytes_are_other_lowercased() {
        let mut t = Tree::new();
        t.file("Users/me/.npm/_cacache/a", 4 * MB);
        let odd = t.file("Users/me/.npm/_cacache/b", 2 * MB);
        t.file(
            "Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.key",
            3 * MB,
        );
        t.file("Users/me/Library/CloudStorage/Dropbox/b.key", MB);
        let mut index = t.finish();
        // No rule leaves Developer bytes ungrouped; force one.
        index.node_mut(odd).group = groups::NONE;
        let w = World::new(index);
        let ctx = w.ctx();

        let dev = children(&ctx, &View::Category(Category::Developer));
        assert_eq!(names(&dev), ["Package managers", "Other developer"]);
        assert_eq!(
            dev.entries[1].view,
            Some(View::Group(Category::Developer, groups::NONE))
        );
        assert_eq!(dev.entries[1].bytes, 2 * MB);
        let cloud = children(&ctx, &View::Category(Category::Cloud));
        assert_eq!(names(&cloud), ["iCloud Drive", "Other cloud"]);
    }

    #[test]
    fn frontier_skips_single_child_chains() {
        let mut t = Tree::new();
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/A/Build/x.o",
            30 * MB,
        );
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/B/y.o",
            20 * MB,
        );
        t.file("Users/me/Movies/trip.mov", 40 * MB);
        t.file("Users/me/Library/Caches/c/blob", 5 * MB);
        let w = World::new(t.finish());
        let ctx = w.ctx();

        let xcode = children(&ctx, &View::Group(Category::Developer, groups::XCODE));
        assert_eq!(names(&xcode), ["A", "B"]);
        let scope = Scope::group(Category::Developer, groups::XCODE);
        assert_eq!(
            xcode.entries[0].view,
            Some(w.folder("/Users/me/Library/Developer/Xcode/DerivedData/A", scope))
        );
        assert_eq!(
            xcode.entries[0].node,
            Some(w.id("/Users/me/Library/Developer/Xcode/DerivedData/A"))
        );
        assert_eq!(sum(&xcode), 50 * MB);
        for e in &xcode.entries {
            assert_eq!(
                e.context.as_deref(),
                Some("~/Library/Developer/Xcode/DerivedData")
            );
        }
        assert!(!xcode.opens_files);
        // A chain that ends in a single file stops above the file.
        let videos = children(&ctx, &View::Category(Category::Videos));
        assert_eq!(names(&videos), ["trip.mov"]);
        assert_eq!(videos.entries[0].view, None);
        assert_eq!(videos.entries[0].context.as_deref(), Some("~/Movies"));
        assert!(videos.opens_files);
    }

    #[test]
    fn folder_children_use_projected_bytes() {
        let mut t = Tree::new();
        t.file("Users/me/Stuff/Inner/a.mov", MB);
        t.file("Users/me/Stuff/Inner/b.pdf", 2 * MB);
        t.file("Users/me/Movies/c.mov", 5 * MB);
        let w = World::new(t.finish());
        let ctx = w.ctx();
        let videos = Scope::group(Category::Videos, groups::NONE);

        let top = children(&ctx, &View::Category(Category::Videos));
        assert_eq!(names(&top), ["Movies", "Stuff"]);
        assert_eq!(top.entries[1].bytes, MB);
        assert_eq!(top.entries[1].context.as_deref(), Some("~"));

        let stuff = children(&ctx, &w.folder("/Users/me/Stuff", videos));
        assert_eq!(names(&stuff), ["Inner"]);
        assert_eq!(stuff.entries[0].bytes, MB);
        assert_eq!(stuff.entries[0].context, None);
        let inner = children(&ctx, &w.folder("/Users/me/Stuff/Inner", videos));
        assert_eq!(names(&inner), ["a.mov"]);

        // Without a scope: every byte, straight from the index.
        let all = children(&ctx, &w.folder("/Users/me/Stuff", Scope::all()));
        assert_eq!(all.entries[0].bytes, 3 * MB);
        let all = children(&ctx, &w.folder("/Users/me/Stuff/Inner", Scope::all()));
        assert_eq!(names(&all), ["b.pdf", "a.mov"]);
    }

    #[test]
    fn opens_files_when_no_subfolders() {
        let mut t = Tree::new();
        t.file("Users/me/Stuff/Inner/a.mov", MB);
        t.file("Users/me/Stuff/top.mov", MB);
        t.file("Users/me/Movies/c.mov", 5 * MB);
        let w = World::new(t.finish());
        let ctx = w.ctx();
        let videos = Scope::category(Category::Videos);
        assert!(!children(&ctx, &w.folder("/Users/me/Stuff", videos)).opens_files);
        assert!(children(&ctx, &w.folder("/Users/me/Stuff/Inner", videos)).opens_files);
        assert!(children(&ctx, &w.folder("/Users/me/Movies", Scope::all())).opens_files);
    }

    #[test]
    fn projection_cache_keeps_two_scopes() {
        let w = mixed();
        let ctx = w.ctx();
        let (a, b, c) = (
            Scope::category(Category::Videos),
            Scope::category(Category::Developer),
            Scope::group(Category::Developer, groups::XCODE),
        );
        let pa = projected(&ctx, &a);
        let pb = projected(&ctx, &b);
        assert!(Arc::ptr_eq(&pa, &projected(&ctx, &a)));
        assert!(Arc::ptr_eq(&pb, &projected(&ctx, &b)));
        // A third scope pushes out the least recently used one (a).
        let pc = projected(&ctx, &c);
        assert!(Arc::ptr_eq(&pb, &projected(&ctx, &b)));
        assert!(Arc::ptr_eq(&pc, &projected(&ctx, &c)));
        let pa2 = projected(&ctx, &a);
        assert!(!Arc::ptr_eq(&pa, &pa2));
        let every = |p: &projection::Projection| {
            w.index
                .ids()
                .map(|id| p.get(&w.index, id))
                .collect::<Vec<_>>()
        };
        assert_eq!(every(&pa), every(&pa2));
        // Clearing drops both.
        w.cache.clear();
        assert!(!Arc::ptr_eq(&pa2, &projected(&ctx, &a)));
        // The values: the scope's file bytes rolled up to the root.
        let root = w.index.root();
        assert_eq!(pa.get(&w.index, root), 40 * MB);
        assert_eq!(pb.get(&w.index, root), 50 * MB);
        assert_eq!(pc.get(&w.index, root), 30 * MB);
        assert_eq!(
            projected(&ctx, &Scope::all()).get(&w.index, root),
            w.disk.scanned
        );
    }

    #[test]
    fn age_buckets_are_months_of_2_629_746_seconds() {
        const M: i64 = 2_629_746;
        assert_eq!(age_bucket(NOW, NOW), 0);
        assert_eq!(age_bucket(NOW, NOW + 100), 0);
        assert_eq!(age_bucket(NOW, NOW - M + 1), 0);
        assert_eq!(age_bucket(NOW, NOW - M), 1);
        assert_eq!(age_bucket(NOW, NOW - 6 * M + 1), 1);
        assert_eq!(age_bucket(NOW, NOW - 6 * M), 2);
        assert_eq!(age_bucket(NOW, NOW - 12 * M), 3);
        assert_eq!(age_bucket(NOW, NOW - 24 * M + 1), 3);
        assert_eq!(age_bucket(NOW, NOW - 24 * M), 4);
        assert_eq!(age_bucket(NOW, i64::MIN), 4);
    }

    /// Every view reachable from the Type root, depth first.
    fn walk_views(ctx: &LensCtx, view: &View, seen: &mut Vec<Entry>, depth: usize) {
        assert!(depth < 64, "runaway zoom chain");
        for e in children(ctx, view).entries {
            seen.push(e.clone());
            if let Some(v) = &e.view {
                walk_views(ctx, v, seen, depth + 1);
            }
        }
    }

    #[test]
    fn removed_nodes_never_appear() {
        let mut t = Tree::new();
        t.file("Users/me/Movies/keep.mov", 4 * MB);
        let gone_file = t.file("Users/me/Movies/gone.mov", 6 * MB);
        t.file("Users/me/Old/x.mov", 3 * MB);
        t.file("Users/me/Old/y.pdf", 3 * MB);
        let mut index = t.finish();
        let gone_dir = index.find(std::path::Path::new("/Users/me/Old")).unwrap();
        index.detach(gone_file).unwrap();
        index.detach(gone_dir).unwrap();
        let w = World::new(index);
        let ctx = w.ctx();

        let mut seen = Vec::new();
        walk_views(&ctx, &View::Root(Lens::Type), &mut seen, 0);
        assert!(!seen.is_empty());
        for e in &seen {
            if let Some(id) = e.node {
                assert!(w.index.is_live(id), "removed node {} listed", e.name);
            }
        }
        let videos = children(&ctx, &View::Category(Category::Videos));
        assert_eq!(names(&videos), ["keep.mov"]);
        assert_eq!(sum(&videos), 4 * MB);
        assert!(children(&ctx, &View::Category(Category::Documents))
            .entries
            .is_empty());
        // A removed folder lists nothing, whatever the scope.
        let old = View::Folder {
            node: gone_dir,
            scope: Scope::all(),
        };
        assert!(children(&ctx, &old).entries.is_empty());
    }

    #[test]
    fn more_lists_exactly_its_views() {
        let w = mixed();
        let ctx = w.ctx();
        let more = View::More(vec![
            View::Category(Category::Videos),
            View::Category(Category::Documents),
            View::MacOs,
        ]);
        let c = children(&ctx, &more);
        assert_eq!(names(&c), ["macOS", "Videos", "Documents"]);
        assert_eq!(sum(&c), 70 * GB + 47 * MB);
    }
}
