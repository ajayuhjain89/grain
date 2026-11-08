//! Every record and enum the FFI exports.
//!
//! Conventions:
//! - `category: u8` is the `Category` discriminant as the core stores it
//!   (Videos = 1 … Unattributed = 17), 0 for none.
//! - `safety: u8` is the `Safety` discriminant (Safe = 1, Review = 2,
//!   Managed = 3, Protected = 4), 0 for none.
//! - A `category_bytes` list has 17 entries indexed by `Category::index`,
//!   that is the discriminant minus one.
//! - Sizes are allocated bytes.

#![deny(unsafe_code)]

/// A node of one generation of the index. A ref from another generation is
/// refused with `FfiError::Changed`, a ref to a node that is gone with
/// `FfiError::NotFound`.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeRef {
    pub generation: u64,
    pub id: u32,
}

/// How the engine starts.
#[derive(uniffi::Record, Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineConfig {
    /// Grain's folder; `None` for `~/Library/Application Support/Grain`.
    /// Snapshots go in `<data_dir>/snapshots/`, the action log in
    /// `<data_dir>/history.jsonl`.
    pub data_dir: Option<String>,
    /// Fixture mode: scan this folder instead of the Data volume, with a
    /// synthetic disk (twice the scan, half of it free), and never save a
    /// snapshot. The snapshot it loads is `<data_dir>/snapshots/fixture.bin`
    /// (none without a `data_dir`).
    pub fixture_root: Option<String>,
}

/// The whole disk.
#[derive(uniffi::Record, Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskInfo {
    /// The startup disk's name, as Finder shows it.
    pub name: String,
    pub capacity: u64,
    pub free: u64,
    pub purgeable: Option<u64>,
    /// `capacity − free`.
    pub used: u64,
    /// What nothing accounts for, container overhead included (the Type
    /// root's Unattributed block).
    pub unattributed: u64,
    /// System Settings' "macOS".
    pub macos: u64,
    /// System Settings' "System Data".
    pub system_data: u64,
    /// The rest of the used space, as System Settings shows it.
    pub everything_else: u64,
    /// 17 entries (see the module docs): the Type root's blocks, so macOS
    /// holds the macOS volumes, System internals the swap volume and
    /// Unattributed [`DiskInfo::unattributed`]. They sum to `used`.
    pub category_bytes: Vec<u64>,
    /// Files in the index (hard links counted once).
    pub files: u64,
}

/// What [`crate::Engine::load_snapshot`] loaded.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct LoadInfo {
    pub generation: u64,
    /// Nodes in the index, the root included.
    pub nodes: u64,
    /// How old the snapshot file is; 0 when unknown.
    pub age_secs: u64,
    pub disk: DiskInfo,
}

/// How the map is organised at its top level.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lens {
    Type,
    App,
    Age,
}

/// What [`crate::Engine::start_scan`] walks.
#[derive(uniffi::Record, Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanRequest {
    /// The folder to scan; `None` for the Data volume
    /// (`/System/Volumes/Data`), or in fixture mode the fixture.
    pub root: Option<String>,
    /// Folders to leave out.
    pub excluded: Vec<String>,
}

/// A scan's progress, at most every 100 ms, plus the final totals.
#[derive(uniffi::Record, Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanProgressInfo {
    pub files: u64,
    pub bytes: u64,
    /// The folder read last, as Finder shows it.
    pub current: String,
    /// 17 entries by category (see the module docs); approximate until the
    /// scan finishes.
    pub category_bytes: Vec<u64>,
    pub top_level_done: u32,
    pub top_level_total: u32,
    pub elapsed_ms: u64,
}

/// A finished scan, as it is now loaded.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ScanSummary {
    pub generation: u64,
    pub files: u64,
    /// Folders that couldn't be read.
    pub skipped: u32,
    pub elapsed_ms: u64,
    /// Whether the scan is being saved as the snapshot (a whole-volume scan
    /// outside fixture mode, not under `sudo`). The save runs after
    /// `on_finished`; a failure only means the next launch scans again.
    pub snapshot_saved: bool,
    pub disk: DiskInfo,
}

/// What the filter popover asks for; every zero field means "any".
#[derive(uniffi::Record, Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FilterSpec {
    pub min_bytes: u64,
    pub not_modified_months: u32,
    /// Allowed safety levels: bit `1 << level`.
    pub safety_mask: u8,
    /// Allowed categories: bit `Category::index` (discriminant − 1). A
    /// folder passes when it holds bytes of an allowed category.
    pub category_mask: u32,
    /// Hide Protected and Managed.
    pub hide_protected: bool,
}

/// A map level to lay out.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq)]
pub struct LayoutRequest {
    pub view: u64,
    pub w: f32,
    pub h: f32,
    /// Reserve the free-space strip; only at a lens root.
    pub show_free: bool,
    pub filter: FilterSpec,
}

/// What a [`MapBlock`] stands for.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapBlockKind {
    Item,
    /// Several small entries merged; [`crate::Engine::more_contains`] tells
    /// which.
    More {
        count: u32,
    },
    /// The free-space strip.
    Free,
    /// Space not read yet, during the first scan.
    Unscanned,
}

/// One rectangle of the map.
#[derive(uniffi::Record, Debug, Clone, PartialEq)]
pub struct MapBlock {
    /// Stable across layouts of one generation, for animation: `1000 +
    /// category` for the Type root's category blocks (the same before and
    /// after a rescan, and in the scan animation), 1 for Free, 2 for
    /// Unscanned, `FILE_KEY + id` for a file, otherwise the view id.
    pub key: u64,
    /// The level it zooms into (and to inspect); 0 for a file, which
    /// doesn't zoom. A level with no children (the macOS volumes, swap,
    /// Unattributed) has a view to inspect but doesn't zoom
    /// ([`MapBlock::has_children`]).
    pub view: u64,
    pub node: Option<NodeRef>,
    pub kind: MapBlockKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Its true size (a block may be drawn larger).
    pub bytes: u64,
    pub name: String,
    /// Where it is, for an entry of a virtual level: its folder, `~` for
    /// the home.
    pub context: Option<String>,
    pub category: u8,
    /// 0..=2, which of the category's three tones to fill with.
    pub tone: u8,
    /// 0..=4: modified this month, 1–6 months, 6–12 months, 1–2 years,
    /// over 2 years (the newest file below a folder). 0 for a virtual level
    /// without an age of its own.
    pub age_bucket: u8,
    pub safety: u8,
    /// Whether it passes the filter (the map dims the rest).
    pub matches: bool,
    /// Protected while its parent isn't: the lock shows here only.
    pub locked: bool,
    /// Zooming in shows only files (the gallery).
    pub opens_files: bool,
    /// Zooming in shows something: false for a file, an empty folder and
    /// the synthetic leaves (the macOS volumes, swap, Unattributed), which
    /// a click selects instead (as `ChildRow::has_children`).
    pub has_children: bool,
    /// The inspector's subtitle when it doesn't depend on where the block
    /// is listed ("App", "Grouped because each is small", "Not
    /// attributed"), as `Detail::path` will read: the app shows it before
    /// the detail arrives.
    pub fixed_path: Option<String>,
}

/// What a list is sorted by. Ties break by name, ascending.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SortBy {
    Size,
    Name,
    Modified,
    Items,
    Reclaimable,
}

/// A page of a level as a list.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChildrenRequest {
    pub view: u64,
    pub sort: SortBy,
    /// Largest, newest, last first.
    pub descending: bool,
    pub filter: FilterSpec,
    pub offset: u32,
    pub limit: u32,
}

/// Where an item sits in a level's list (a list fly-to scrolls to it).
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowIndexRequest {
    pub view: u64,
    pub sort: SortBy,
    pub descending: bool,
    pub filter: FilterSpec,
    pub node: NodeRef,
}

/// One row of the list.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ChildRow {
    /// The level it opens; 0 for a file.
    pub view: u64,
    pub node: Option<NodeRef>,
    pub name: String,
    pub context: Option<String>,
    pub bytes: u64,
    /// What removing it frees; 0 for a virtual level.
    pub reclaimable: u64,
    /// Files at or below it (a virtual level: the files it holds, as its detail).
    pub items: u64,
    /// The newest modification below it, seconds since 1970; 0 for a
    /// virtual level.
    pub modified: i64,
    pub category: u8,
    pub safety: u8,
    /// A folder or a virtual level.
    pub is_dir: bool,
    /// Opening it shows something.
    pub has_children: bool,
    pub locked: bool,
    /// Why Grain won't remove it, for anything protected or managed (not
    /// only a locked row): a Photos library or an item inside one, other
    /// protected items, what macOS manages. The list's lock tooltip and the
    /// gallery's one-line reason.
    pub lock_reason: Option<String>,
}

/// One page of a list.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ChildPage {
    /// Rows in the whole (filtered) list.
    pub total: u32,
    pub rows: Vec<ChildRow>,
    /// The level holds only files (the gallery).
    pub opens_files: bool,
}

/// A row of the inspector's "What's inside" or "Biggest items".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub view: u64,
    pub node: Option<NodeRef>,
    pub name: String,
    /// The folder it is in.
    pub context: Option<String>,
    pub bytes: u64,
    pub category: u8,
    pub tone: u8,
}

/// The inspector's detail of a level or an item.
#[derive(uniffi::Record, Debug, Clone, PartialEq)]
pub struct Detail {
    pub view: u64,
    pub node: Option<NodeRef>,
    pub title: String,
    /// The levels above it, " › " between them; "Category" at the top,
    /// "App" for an app, "Not attributed" for Unattributed.
    pub path: String,
    pub bytes: u64,
    pub reclaimable: u64,
    /// 0..=100.
    pub percent_of_disk: f64,
    pub items: u64,
    pub category: u8,
    pub safety: u8,
    /// "{size} safe to remove", "Grain never touches this" ("Only items
    /// inside can be removed" for a folder protected only as itself),
    /// "Frees itself when needed", "Look before removing"; "" without a
    /// level; for Unattributed (no level), what that space is.
    pub safety_line: String,
    /// The largest 12 children, for the bar.
    pub inside: Vec<Part>,
    /// The 4 largest files, each with its folder.
    pub biggest: Vec<Part>,
    /// 5 buckets of bytes (see [`MapBlock::age_bucket`]).
    pub age_histogram: Vec<u64>,
    pub show_age: bool,
    pub can_trash: bool,
    /// "Protected", "Managed by macOS" or "Not downloaded".
    pub trash_block: Option<String>,
    /// A folder protected only as itself (the home folder, `~/Library`):
    /// Grain never moves it whole, but the items inside can be removed, so
    /// it shows no lock.
    pub protects_only_itself: bool,
}

/// Which section of the search palette a hit goes in.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitGroup {
    Category,
    Folder,
    File,
}

/// One search hit.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    /// The level it opens; 0 for a file.
    pub view: u64,
    pub node: Option<NodeRef>,
    pub group: HitGroup,
    pub name: String,
    /// As Finder shows it, `~` for the home; "" for a category.
    pub path: String,
    pub bytes: u64,
    pub category: u8,
}

/// What a search found.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SearchResults {
    /// False while the name index is still being built (the first one after
    /// a scan or a load): then only categories are searched.
    pub ready: bool,
    pub hits: Vec<SearchHit>,
    pub elapsed_us: u64,
}

/// Heap bytes the engine holds.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryReport {
    pub index_bytes: u64,
    pub search_bytes: u64,
    pub derived_bytes: u64,
    /// Lens projections and the cached lists.
    pub projection_bytes: u64,
}

/// An item a trash would move, as planned.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct TrashItem {
    pub node: NodeRef,
    /// The real path, for `FileManager.trashItem`.
    pub path: String,
    /// As Finder shows it.
    pub display_path: String,
    pub name: String,
    pub bytes: u64,
    /// What moving it frees (0 for a file with another hard link).
    pub reclaimable: u64,
}

/// Why an item was left out of a trash.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalCode {
    /// Protected or managed by macOS, or cloud-only: Grain never trashes it.
    Protected,
    /// From an older scan, or different on disk now.
    Changed,
    /// No longer there.
    NotFound,
}

/// An item left out of a trash.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub node: NodeRef,
    /// Its name; "" for a ref from an older scan.
    pub name: String,
    pub code: RefusalCode,
    /// The reason, as the UI shows it.
    pub message: String,
}

/// What a trash would do. Items inside another item are left out: they go
/// with it.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct TrashPlan {
    pub items: Vec<TrashItem>,
    pub bytes: u64,
    pub reclaimable: u64,
    pub refused: Vec<Refusal>,
}

/// An item as checked on disk right before it is trashed.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct VerifiedTarget {
    pub path: String,
    pub dev: i64,
    pub inode: u64,
}

/// An item the app moved to the Trash.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct TrashedItem {
    pub node: NodeRef,
    pub original_path: String,
    pub trash_path: String,
    pub bytes: u64,
    pub reclaimable: u64,
    pub dev: i64,
    pub inode: u64,
    /// Where it was trashed from ("Map", "List", …).
    pub source: String,
}

/// One trash in Cleanup history.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: String,
    /// Seconds since 1970.
    pub time: i64,
    pub source: String,
    pub original_path: String,
    pub trash_path: String,
    pub bytes: u64,
    pub reclaimable: u64,
    /// The device and inode it had when it was trashed (Put back checks
    /// that the item in the Trash is still that one).
    pub dev: i64,
    pub inode: u64,
    /// When it was put back, if it was.
    pub put_back_at: Option<i64>,
}
