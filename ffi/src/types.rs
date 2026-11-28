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
    /// Where command rules look for their tools (`docker`, `xcrun`), as a
    /// `PATH` value; `None` for the process's own `PATH`. Tests put a fake
    /// tool here.
    #[uniffi(default = None)]
    pub tool_path: Option<String>,
    /// Demo mode (the DEBUG app's `-GrainDemo`): a made-up 494 GB Mac built
    /// in memory as the snapshot, never the real disk. Like fixture mode it
    /// never saves a snapshot; it never scans, and its rules find no tools.
    #[uniffi(default = false)]
    pub demo: bool,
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
    /// Allocated bytes of the distinct files (a hard-linked file once).
    pub on_disk: u64,
    /// `on_disk − reclaimable`: blocks shared with clones or other links.
    pub shared: u64,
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

/// One trash or command run in Cleanup history.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// A command run has the rule id as `source`, empty paths, dev and
    /// inode 0, and what it freed (measured) as `bytes` and `reclaimable`;
    /// Put back refuses it.
    pub kind: HistoryKind,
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
    /// A command run's command line, tool first; empty for a trash.
    pub command: Vec<String>,
    /// A command run's exit status; `None` for a trash.
    pub exit: Option<i32>,
    /// A command run the user stopped (Stop: SIGTERM, then SIGKILL after
    /// 5 s); `bytes` is still what was measured.
    pub stopped: bool,
}

// ---- Suggestions, Junk files, rules and overrides (M3a) -------------------

/// Whether a suggestion can be removed without looking: two levels
/// everywhere outside the map (spec §5.3).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SafetyLevel {
    Safe,
    Review,
}

/// How sure Grain is (spec §3.5): high with 2+ reliable signals agreeing,
/// medium with one, low when a needed signal is missing or unreliable.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfidenceLevel {
    Low,
    Medium,
    High,
}

/// One piece of evidence: "Last opened 12 April" from "Spotlight".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct EvidenceRec {
    pub claim: String,
    pub source: String,
    /// False for a signal that is missing or can't be trusted ("Last used:
    /// unknown"): the inspector shows "?" instead of "✓".
    pub reliable: bool,
}

/// The three numbers (spec §3.7) over distinct files: hard links and clones
/// count once in `reclaimable`; `shared = on_disk − reclaimable`.
#[derive(uniffi::Record, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TotalsRec {
    pub on_disk: u64,
    pub reclaimable: u64,
    pub shared: u64,
}

/// One row of Suggestions.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SuggestionRow {
    /// Stable across rebuilds (`<rule id>:<root>`), for
    /// [`crate::Engine::suggestion_detail`].
    pub id: String,
    pub title: String,
    pub reason: String,
    pub top_evidence: EvidenceRec,
    pub safety: SafetyLevel,
    pub confidence: ConfidenceLevel,
    /// What removing every item that doesn't need an administrator frees.
    pub reclaimable: u64,
    pub on_disk: u64,
    pub item_count: u32,
    /// An app Spotlight has no date for: Grain couldn't tell whether it is
    /// used. Shown on its own "Couldn't tell" line, below the other rows;
    /// never ticked, never in `totals`, `safe_totals` or Junk files.
    pub couldnt_tell: bool,
}

/// Suggestions, ranked, with the header's numbers.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SuggestionsPage {
    pub rows: Vec<SuggestionRow>,
    /// Over every row's items, distinct files, leaving out items that need
    /// an administrator and the "Couldn't tell" rows: "You could free".
    pub totals: TotalsRec,
    /// The same over the safe rows: "Clean N safe items · X".
    pub safe_totals: TotalsRec,
    /// Items in the safe rows that don't need an administrator.
    pub safe_count: u32,
    /// What macOS can free by itself; never in a total.
    pub purgeable: u64,
    /// The size of `~/.Trash`; never in a total.
    pub in_trash: u64,
    /// What the items that need an administrator hold (reclaimable);
    /// never in a total.
    pub needs_admin: u64,
    /// What Junk files' header counts when it opens: every Junk item ticked
    /// by default (`DetailItem::ticked_by_default`), distinct files, items
    /// that need an administrator left out, command items included. The
    /// sidebar's Junk value (user decision D6).
    pub junk_ticked: TotalsRec,
    /// Files smart suggestions (and the rule packs) kept out because they
    /// look personal: the "N files kept out because they look personal ›"
    /// line ("Probably important to you", `Engine::protected_files`). Kept
    /// and Not now files, and files marked "Not sensitive", left out.
    pub protected_count: u32,
    /// Images in smart groups Grain hasn't judged yet (no Vision result):
    /// "Still reading N images".
    pub pending_images: u32,
    /// Built over an out-of-date smart layer: the engine is building a
    /// newer page in the background and `suggestions_stamp` moves once it
    /// is in. Swift reads Suggestions again then, so a row never lags the
    /// detail it opens (hand check 2026-11-15).
    pub refreshing: bool,
    /// `suggestions_stamp` as it was before this page was read: while
    /// `refreshing`, Swift waits for the stamp to move past it.
    pub stamp: u64,
    /// The Duplicates total (`DupesPage::totals`): the sidebar's value.
    pub duplicates: TotalsRec,
    /// The Free up space total: Suggestions (with Junk files' items) and
    /// Duplicates together, each file once.
    pub combined: TotalsRec,
}

/// What Keep and Not now are set on: an item's path and inode (a command
/// item: `<rule id>:<item id>` and 0).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ItemKeyRec {
    pub path: String,
    pub inode: u64,
}

/// One item of a suggestion or a Junk files rule.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct DetailItem {
    /// For Keep / Not now.
    pub key: ItemKeyRec,
    /// The node, for a trash (`plan_trash`) and to fly to it in the map;
    /// `None` for a command item.
    pub node: Option<NodeRef>,
    /// A command item's id (an image id), for `plan_command`.
    pub command_item: Option<String>,
    pub name: String,
    /// As Finder shows it; "" for a command item.
    pub path: String,
    /// Seconds since 1970, when Spotlight, git or the tool says; `None` is
    /// "unknown".
    pub last_used: Option<i64>,
    pub reclaimable: u64,
    pub on_disk: u64,
    /// The installed app it belongs to, when the App lens knows.
    pub owner_bundle_id: Option<String>,
    pub owner_name: Option<String>,
    /// Its folder isn't writable by the user: it can't be moved to the
    /// Trash without an administrator, isn't tickable and is left out of
    /// every total.
    pub needs_admin: bool,
    /// Ticked when the detail view or Junk files opens: false for Low
    /// confidence, "Couldn't tell" apps and review rules whose content
    /// doesn't come back (leftovers, unused apps, old installers, videos),
    /// and for an item that needs an administrator (user decision D4).
    pub ticked_by_default: bool,
    /// Keep and Not now are offered: false for an all-or-nothing command's
    /// items (the command removes them anyway).
    pub can_keep: bool,
    /// How many times it was opened, for a smart suggestion's item: `Some(0)`
    /// is "never opened"; `None` for the rule packs' items (not known).
    pub times_opened: Option<u32>,
    /// A smart item's own reason ("You usually stop opening screenshots
    /// after 20 days. You last opened it 4 months ago."), for the detail or
    /// inspector; `None` for the rule packs' items. The row's reason
    /// describes the whole group (final review I4).
    pub reason: Option<String>,
}

/// Whether removed content comes back.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum ComesBackRec {
    Automatically,
    ByCommand { command: String },
    No,
}

/// What removing a suggestion does.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum ActionRec {
    /// Move the ticked items to the Trash (Undo offered).
    Trash,
    /// Run `tool` with `args` (never through a shell); can't be undone.
    Command { tool: String, args: Vec<String> },
}

/// A suggestion's detail view.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SuggestionDetail {
    pub row: SuggestionRow,
    pub items: Vec<DetailItem>,
    pub evidence: Vec<EvidenceRec>,
    pub consequence: String,
    pub comes_back: ComesBackRec,
    /// What the rule never touches ("Homebrew and your packages").
    pub stays: Option<String>,
    pub action: ActionRec,
    pub rule_id: String,
    pub rule_title: String,
    /// The command can't remove single items (`docker builder prune`,
    /// `xcrun simctl delete unavailable`): its items show without tick
    /// boxes and `plan_command` takes them all.
    pub all_or_nothing: bool,
}

/// The three groups of Junk files (spec §5.3).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JunkTier {
    /// Safe rules.
    NothingBreaks,
    /// Review rules whose content comes back automatically or by command.
    ComesBack,
    /// Review rules whose content is gone for good.
    GoneForGood,
}

/// One rule of Junk files with what it found. The unused-apps rule gives one
/// per app (its suggestion's id and the app's name), so one tick never
/// removes every app; "Couldn't tell" apps aren't in Junk files.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct JunkRule {
    /// The rule's id; for an unused app, its suggestion's id.
    pub id: String,
    /// The rule's id (Settings › Cleanup, `set_rule_enabled`).
    pub rule_id: String,
    pub title: String,
    pub explanation: String,
    pub stays: Option<String>,
    /// Over its items, leaving out those that need an administrator.
    pub totals: TotalsRec,
    pub items: Vec<DetailItem>,
    /// Move to the Trash, or the command it runs (`plan_command`).
    pub action: ActionRec,
    /// The command removes every item or none: no tick boxes per item.
    pub all_or_nothing: bool,
    /// The rule's box starts ticked: some item is `ticked_by_default`.
    pub ticked_by_default: bool,
}

/// A tier and its rules, largest first.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct JunkGroup {
    pub tier: JunkTier,
    pub rules: Vec<JunkRule>,
}

/// A rule in Settings › Cleanup.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct RuleInfo {
    pub id: String,
    pub title: String,
    pub pack: String,
    pub on: bool,
    /// Items it finds now (for a rule turned off: what it would find).
    pub item_count: u32,
    /// Why it finds nothing: its tool is missing, failed or timed out.
    pub problem: Option<String>,
}

/// An item the user kept.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct KeptItem {
    pub key: ItemKeyRec,
    /// Its last path component (a command item: its key).
    pub name: String,
    /// Seconds since 1970.
    pub kept_at: i64,
}

/// An item put off with Not now, for Settings › Cleanup's "Show again"
/// (`clear_override`).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct NotNowItem {
    pub key: ItemKeyRec,
    /// Its last path component (a command item: its key).
    pub name: String,
    /// Seconds since 1970 when it is suggested again.
    pub until: i64,
}

/// A file the user marked "Not sensitive", for Settings › Cleanup's
/// "Protect again" (`unmark_not_sensitive`; final review I5).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct NotSensitiveItem {
    pub key: ItemKeyRec,
    /// Its last path component.
    pub name: String,
    /// The mark still applies: the file is at its path with the inode,
    /// mtime and size it had when marked. False when it was edited, moved
    /// or deleted since (it is protected again, or gone).
    pub current: bool,
}

/// Settings › Cleanup.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct RulesPage {
    pub rules: Vec<RuleInfo>,
    /// User rule files that were skipped: "file:line: reason".
    pub load_errors: Vec<String>,
    pub kept: Vec<KeptItem>,
    /// Items put off whose 30 days aren't over, by path (user decision D3).
    pub not_now: Vec<NotNowItem>,
    /// Files marked "Not sensitive", by path (final review I5).
    pub not_sensitive: Vec<NotSensitiveItem>,
}

/// What a Cleanup history entry is.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryKind {
    /// Items moved to the Trash: Put back can undo it.
    Trash,
    /// A command run: it can't be undone.
    Command,
}

// ---- Command runs and System Data (M3a Task 12) ---------------------------

/// What running a command rule would do (spec §3.8), shown in full before
/// it runs: the tool's absolute path and the exact arguments (passed as an
/// array, never through a shell).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct CommandPlan {
    pub rule_id: String,
    /// The tool found on the engine's `PATH`, e.g. `/usr/local/bin/docker`.
    pub tool_path: String,
    /// The arguments, the ticked items' ids last (for an all-or-nothing
    /// rule, the rule's own arguments alone).
    pub args: Vec<String>,
    /// The items the command affects.
    pub items: Vec<DetailItem>,
    /// What the tool says they take; the run measures what it freed.
    pub estimated: u64,
    /// Always false: a command run can't be undone.
    pub undoable: bool,
    /// The command removes every item or none (see
    /// [`SuggestionDetail::all_or_nothing`]).
    pub all_or_nothing: bool,
}

/// A command run, for Cleanup history: `args` as in the [`CommandPlan`]
/// (the history line puts the tool's name in front), the exit status (−1
/// for a timeout) and what [`crate::Engine::measure_command`] gave before
/// and after.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct CommandRunRec {
    pub rule_id: String,
    pub args: Vec<String>,
    pub exit: i32,
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// The user pressed Stop (SIGTERM, SIGKILL after 5 s): recorded as
    /// stopped, with what before − after measured as freed.
    pub stopped: bool,
}

/// The four groups of System Data (design plan §23).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemGroup {
    /// Managed by macOS, which frees it by itself; never in a "you could
    /// free" total.
    ShrinksOnItsOwn,
    SafeToClear,
    WorthReviewing,
    /// Another account or a system folder.
    NeedsAdmin,
}

/// The one action of a System Data row.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemAction {
    /// What it is and how macOS frees it.
    Details,
    /// Move [`SystemDataItem::targets`] to the Trash (`plan_trash`).
    Trash,
    /// Fly to [`SystemDataItem::node`] in the map.
    ShowInMap,
    /// Shown disabled: "Comes with the admin helper".
    Unlock,
}

/// One row of System Data or macOS.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SystemDataItem {
    pub group: SystemGroup,
    pub name: String,
    /// One line: what it is, what removing it does.
    pub explanation: String,
    /// As Finder shows it (a volume: its mount point).
    pub path: String,
    pub bytes: u64,
    pub action: SystemAction,
    /// The folder holding all of it; `None` for a volume.
    pub node: Option<NodeRef>,
    /// For [`SystemAction::Trash`]: exactly the items Suggestions would
    /// offer inside this row (each app's own cache folder, never
    /// `~/Library/Caches` itself), without those of rules turned off, kept
    /// or put-off items, items of running apps and items that need an
    /// administrator. Empty for the other actions; a Safe-to-clear row with
    /// nothing left to offer gets `ShowInMap`.
    pub targets: Vec<NodeRef>,
    /// The suggestions those targets come from, for opening their detail
    /// (per-item ticks, the running-app guard, Stays) instead of a one-press
    /// trash.
    pub suggestion_ids: Vec<String>,
}

/// One APFS volume.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct VolumeRec {
    pub name: String,
    /// APFS roles (`System`, `Data`, `Preboot`, `VM`, …); may be empty.
    pub roles: Vec<String>,
    pub in_use: u64,
}

/// The APFS container, for System Data's inspector.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ContainerRec {
    pub capacity: u64,
    pub free: u64,
    pub purgeable: Option<u64>,
    pub volumes: Vec<VolumeRec>,
    /// Local snapshot names.
    pub snapshots: Vec<String>,
}

/// System Data, item by item.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SystemDataPage {
    /// System Settings' "System Data": Σ items' bytes + `unattributed` (at
    /// load it equals `DiskInfo::system_data`; trashing lowers it).
    pub total: u64,
    /// What the scan couldn't see on the Data volume (APFS metadata, local
    /// snapshots): in `total`, no row of its own.
    pub unattributed: u64,
    /// By group (Shrinks on its own, Safe to clear, Worth reviewing, Needs
    /// an administrator), largest first.
    pub items: Vec<SystemDataItem>,
    pub container: ContainerRec,
}

// --------------------------------------------------------------- relevance

/// What pass 1 (the Spotlight bulk query) looks at: `paths` are the folders
/// to query (home's own visible folders, `~/Library` left out), and nothing
/// at or below an `excluded` folder (code projects, notes vaults) is a user
/// file. Every path as Finder shows it.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct RelevanceScope {
    pub home: String,
    pub paths: Vec<String>,
    pub excluded: Vec<String>,
}

/// One version of one file (`lstat`): a changed mtime or size is a new key.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileKeyRec {
    pub dev: u64,
    pub inode: u64,
    /// Modification time, Unix seconds.
    pub mtime: i64,
    /// Logical size in bytes.
    pub size: u64,
}

/// Spotlight's usage signals, as Spotlight gave them (Unix seconds). `None`
/// and empty mean "Spotlight doesn't say", never "unused".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq, Default)]
pub struct UsageRec {
    /// `kMDItemLastUsedDate`.
    pub last_used: Option<i64>,
    /// `kMDItemUseCount`.
    pub use_count: Option<u32>,
    /// `kMDItemUsedDates`.
    pub used_dates: Vec<i64>,
    /// `kMDItemDateAdded`.
    pub date_added: Option<i64>,
    /// The first of `kMDItemWhereFroms`.
    pub where_from: Option<String>,
    /// Read from the file itself because Spotlight indexing is off: the
    /// file's own last-opened date and its creation time, no use count and
    /// no used dates. Such a file's suggestion is at most Medium.
    pub fallback: bool,
}

/// Cheap metadata from pass 1.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq, Default)]
pub struct MetaRec {
    /// `kMDItemContentType` ("" when unknown).
    pub content_type: String,
    /// `kMDItemIsScreenCapture`.
    pub is_screen_capture: bool,
    /// `kMDItemUserTags`.
    pub tags: Vec<String>,
    /// The camera make, when Spotlight has one.
    pub camera_make: Option<String>,
    /// Made by an AI model (name pattern or metadata).
    pub ai_source: bool,
    /// An iCloud placeholder that isn't downloaded (`SF_DATALESS`).
    pub dataless: bool,
    /// In an iCloud-synced folder.
    pub icloud: bool,
}

/// One file of pass 1: its key, where it is (the path Spotlight gave, real
/// or as Finder shows it) and what Spotlight says.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FileUsageRec {
    pub key: FileKeyRec,
    pub path: String,
    pub name: String,
    pub usage: UsageRec,
    pub meta: MetaRec,
}

/// A file's kind group (spec §6.2).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KindRec {
    Screenshots,
    ScreenRecordings,
    AiImages,
    CameraPhotos,
    OtherImages,
    Videos,
    Documents,
    Spreadsheets,
    Presentations,
    Archives,
    Installers,
    Audio,
    Other,
}

/// A file pass 2 should read: a candidate Grain can't judge yet.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ContentRequest {
    pub key: FileKeyRec,
    pub path: String,
    pub kind: KindRec,
}

/// What can make a file sensitive or personal (spec §6.3).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CategoryRec {
    Identity,
    Financial,
    Medical,
    Legal,
    EducationWork,
    Credentials,
    Communication,
    PersonalMedia,
    /// Personal, but no one category is clear ("Looks like it holds
    /// personal details"; final review I2, I3). Its id is `other`.
    Other,
}

/// A number with the right format but no checksum, and whether a term of
/// its category was near it.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatHitRec {
    pub category: CategoryRec,
    pub near_term: bool,
}

/// Which categories a text hit, and how: categories only, never the text,
/// the words or the numbers that matched.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq, Default)]
pub struct TextHitsRec {
    pub validated: Vec<CategoryRec>,
    pub format_only: Vec<FormatHitRec>,
    pub strong_terms: Vec<CategoryRec>,
    pub weak_terms: Vec<CategoryRec>,
}

/// What Vision found in an image (or a scanned PDF's first page).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq, Default)]
pub struct VisionRec {
    /// A photo of a document or card.
    pub document: bool,
    pub faces: u32,
    /// `Engine::text_hits` over the recognised text.
    pub text_hits: TextHitsRec,
}

/// What pass 2 read from inside a file. `None` fields were not read. A PDF
/// sends the hits of its text layer as `text_hits` (`None` when no page has
/// text) and the hits of the text Vision recognised on its scanned pages as
/// `vision` (`document` is always false for a rendered page).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq, Default)]
pub struct ContentRec {
    pub text_hits: Option<TextHitsRec>,
    pub vision: Option<VisionRec>,
    /// A `.zip`'s file names (names only). The engine keeps only what they
    /// say, never the names.
    pub archive_names: Option<Vec<String>>,
    /// False when the file couldn't be read (encrypted, corrupt, a format
    /// Grain can't open): never suggested.
    pub readable: bool,
    /// Only part of what the file needs was read: a PDF with more scanned
    /// pages than Vision reads (final review C1). Unless what was read
    /// protects it, the file is unknown (never suggested) and isn't asked
    /// for again until it changes.
    pub partial: bool,
    /// The camera make ImageIO read (EXIF / QuickTime).
    pub camera_make: Option<String>,
    /// ImageIO found AI provenance (IPTC `DigitalSourceType`, C2PA).
    pub ai_source: bool,
}

/// A category of "Probably important to you" and how many files it holds.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ProtectedCategory {
    /// A stable id: `identity`, `financial`, `medical`, `legal`,
    /// `education_work`, `credentials`, `communication`, `personal_media`.
    pub category: String,
    pub count: u32,
}

/// A file kept out because it looks personal.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ProtectedItem {
    /// For `mark_not_sensitive` (and Keep / Not now).
    pub key: ItemKeyRec,
    pub name: String,
    /// As Finder shows it.
    pub path: String,
    /// The category and how Grain knows ("Looks like a financial record ·
    /// text read on the Mac"), never what matched.
    pub reason: String,
}

// ------------------------------------------------------------- duplicates

/// The duplicate check (spec §A2): "Checking for duplicates… N %" while it
/// runs, "Couldn't read N files" after.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DupesStatus {
    /// A check runs for the current index (or none has finished yet).
    pub checking: bool,
    /// How far the running check is (at most 99 while checking); 100 when
    /// done.
    pub percent: u8,
    /// Files that couldn't be read (permission, vanished, I/O error).
    pub unreadable: u32,
    /// Moves whenever the groups may have changed: new results, personal
    /// checks landing, overrides. Reload `duplicates()` when it moves.
    pub stamp: u64,
}

/// What a duplicate group holds.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DupeKindRec {
    File,
    Folder,
    /// Files that share their space as APFS clones: never ticked; removing
    /// one frees only its private bytes.
    Clone,
}

/// Whether a group's copies may be ticked by default (spec §A3).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PersonalRec {
    /// Every copy read and none personal: the extras start ticked.
    Clear,
    /// "Checking whether these are personal…": unticked until read.
    Checking,
    /// "Holds personal files — tick the copies you want to remove".
    Personal,
}

/// How the keeper is picked for every group (spec §A3's strategy menu).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DupeStrategyRec {
    Recommended,
    Newest,
    Oldest,
    ShortestPath,
}

/// One copy in a duplicate group (or a folder of similar projects).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct DupeCopy {
    pub node: NodeRef,
    /// As Finder shows it.
    pub path: String,
    /// "Keeps": the copy that stays. Never ticked, never a target.
    pub keeps: bool,
    /// Ticked by default.
    pub ticked: bool,
    /// May be ticked: not the keeper and not protected (or in iCloud Drive).
    pub can_remove: bool,
    /// Modification time, Unix seconds.
    pub modified: i64,
}

/// A duplicate group.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct DupeGroupRow {
    /// Stable while the group's members don't change: for `set_keeper`,
    /// `keep_group`, `not_now_group` and the row's identifier.
    pub key: String,
    pub kind: DupeKindRec,
    /// The keeper's name.
    pub name: String,
    /// The size of one copy (logical bytes).
    pub bytes_each: u64,
    /// Keeper first, then the others by path.
    pub copies: Vec<DupeCopy>,
    /// What removing every removable copy frees (reclaimable, distinct
    /// files; a clone's private bytes).
    pub frees: u64,
    pub personal: PersonalRec,
    /// The keeper's shown category (`Category` index; a user rule's when
    /// one applies), for the inspector's donut only.
    pub category: u8,
}

/// Sibling projects that look like versions of one another: never ticked,
/// removal is a whole folder.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SimilarProjectsRow {
    pub key: String,
    /// The folders; none keeps, none is ticked.
    pub folders: Vec<DupeCopy>,
    /// The newer folder ("newer" marker), as Finder shows it.
    pub newest_path: String,
    /// Why they look alike ("Same first commit", "Same remote", "85 % of
    /// source files identical").
    pub reason: String,
}

/// The Duplicates screen.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct DupesPage {
    /// Largest `frees` first; kinds mixed (the screen sections them).
    pub groups: Vec<DupeGroupRow>,
    /// Shown last.
    pub similar: Vec<SimilarProjectsRow>,
    /// The Duplicates total: every removable copy, ticked or not, distinct
    /// files (clones' private bytes).
    pub totals: TotalsRec,
    pub status: DupesStatus,
    /// The strategy chosen for every group.
    pub strategy: DupeStrategyRec,
}

/// A group a duplicates plan left out, and why.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct DupeSkip {
    /// The group's key.
    pub group: String,
    /// What the screen says ("The copy Grain was keeping changed — checked
    /// again").
    pub reason: String,
}

/// What trashing ticked copies would do: the trash plan over the copies
/// that passed the checks, and the groups skipped.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct DupePlan {
    pub trash: TrashPlan,
    pub skipped: Vec<DupeSkip>,
}

// ------------------------------------------------------- category rules

/// What a category rule matches (spec §B2): "Folder is", "Extension is",
/// "Name contains".
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuleKindRec {
    FolderIs,
    ExtensionIs,
    NameContains,
}

/// One of your rules, in list order.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct CategoryRuleRec {
    /// Stable across saves; empty for a new rule (the engine gives one).
    pub id: String,
    pub kind: RuleKindRec,
    /// The folder's path (`~` is the home), the extensions comma-separated
    /// (a dot and case don't matter), or the text a name contains.
    pub value: String,
    /// The `Category` discriminant (1–17) the bytes show in; one of
    /// [`CategoryRulesPage::targets`].
    pub target: u8,
    /// A sub-group of `target` to show them in.
    pub subgroup: Option<String>,
    /// The bytes it currently moves (allocated, counted files); ignored on
    /// the way in.
    pub moves: u64,
}

/// Settings › Categories, "Your rules".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct CategoryRulesPage {
    pub rules: Vec<CategoryRuleRec>,
    /// A damaged or unreadable rules file set aside, or rules whose
    /// sub-group was left out (past 64 names), to show above the list.
    pub notice: Option<String>,
    /// The categories a rule may target (discriminants), in category order.
    pub targets: Vec<u8>,
}

/// Bytes shown in one category.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategoryBytes {
    /// The `Category` discriminant.
    pub category: u8,
    pub bytes: u64,
}

/// The live preview under the rule form: "Moves X · N files — A from Other,
/// B from Documents".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq, Default)]
pub struct RulePreviewRec {
    pub bytes: u64,
    pub files: u32,
    /// Where those bytes show without the rule, largest first; sums to
    /// `bytes` (the target's own bytes are listed under it).
    pub from: Vec<CategoryBytes>,
}

/// A folder in "What's still in Other".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct OtherFolder {
    pub node: NodeRef,
    /// As Finder shows it: the value of the *Folder is* rule "Put in…"
    /// makes.
    pub path: String,
    /// The Other bytes inside it.
    pub bytes: u64,
}

/// An extension in "What's still in Other".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct OtherExt {
    /// Lowercase, without the dot.
    pub ext: String,
    pub bytes: u64,
}

/// "What's still in Other": "Other: P % · X", the 20 biggest folders and
/// the top extensions.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct OtherReportRec {
    /// The allocated bytes shown in Other.
    pub other_bytes: u64,
    /// The disk's used space (`DiskInfo::used`), P's denominator.
    pub used_bytes: u64,
    pub folders: Vec<OtherFolder>,
    pub extensions: Vec<OtherExt>,
}

/// One FSEvents record as the app's stream delivered it.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FsChangeRecord {
    /// The changed folder (or item), as the stream gave it.
    pub path: String,
    /// The `FSEventStreamEventFlags`.
    pub flags: u32,
    /// The event id.
    pub id: u64,
}

/// What keeping the index up to date is doing, for the sidebar line and
/// the menu bar.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum LiveState {
    /// Changes are applied as they happen.
    Watching,
    /// The changes since the snapshot are being replayed.
    CatchingUp,
    /// The app stopped watching (Settings, or low power).
    Paused,
    /// Changes couldn't be applied: only a full scan is exact again.
    NeedsRescan { reason: String },
}

/// What one `apply_changes` did.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ChangeSummary {
    /// The content version after it (the app reloads what it shows when
    /// this moves).
    pub content_version: u64,
    /// The latest event id applied (what the snapshot is saved with).
    pub applied_event_id: u64,
    /// How many bytes the scanned tree grew (negative: shrank).
    pub grew: i64,
    pub state: LiveState,
}

/// Why a daily sample is taken (`Engine::record_sample`).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleReason {
    /// A full scan finished (the engine records this one itself).
    ScanEnd,
    /// Once a day from the live index.
    Daily,
    /// The app quits.
    Quit,
    /// The app started (after the catch-up): only when today has no
    /// sample. The first one ever is day 0, from the loaded snapshot.
    Launch,
}

/// The Growth screen's range.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowthRange {
    Week,
    Month,
    ThreeMonths,
    Year,
}

/// What Growth's "What grew" list is by.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowthBy {
    App,
    Folder,
    Category,
}

/// One day of the Growth chart.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct GrowthPoint {
    /// Days since the Unix epoch, local time.
    pub day: u32,
    pub used: u64,
    pub free: u64,
    /// Bytes Grain freed that day (a marker: "Freed 4 GB with Grain").
    pub freed_by_grain: u64,
}

/// One line of "What grew".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct GrowthRow {
    /// The owner key (a bundle id or a label), the folder's path, or the
    /// category number.
    pub key: String,
    pub name: String,
    /// What the chevron flies to, when it is in the current index.
    pub node: Option<NodeRef>,
    pub start: u64,
    pub end: u64,
    pub delta: i64,
    /// Where it is on disk: the folder, or the owner's app bundle.
    #[uniffi(default = None)]
    pub path: Option<String>,
    /// The owner's bundle id, when the owner is an app.
    #[uniffi(default = None)]
    pub bundle_id: Option<String>,
}

/// One slice of an inspector ring.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct RingSlice {
    pub name: String,
    pub bytes: u64,
    /// "category:<n>" (the `Category` discriminant), "owner:<key>", or
    /// "other" for "Everything else".
    pub colour_key: String,
}

/// The Growth screen.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Growth {
    /// One per recorded day in the range, oldest first. Gaps are gaps.
    pub points: Vec<GrowthPoint>,
    /// Used space at the end minus at the start ("+12 GB in 30 days").
    pub change: i64,
    /// Growth largest first, then shrinks largest first; unchanged left
    /// out. With fewer than 2 samples: the first sample (day 0, the
    /// snapshot at load) against the index now.
    pub rows: Vec<GrowthRow>,
    /// "26 Nov"; `None` before the first sample.
    pub recording_since: Option<String>,
    /// The ranges with history to show (Week always).
    pub available_ranges: Vec<GrowthRange>,
    /// Growth by category over the range, largest first.
    pub by_category_ring: Vec<RingSlice>,
    /// Daily samples recorded ("Daily samples 86").
    #[uniffi(default = 0)]
    pub daily_samples: u32,
}

/// The "Since you last opened Grain" card.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SinceLastOpen {
    /// "Since Monday: +3.2 GB, mostly Xcode (+2.1 GB)".
    pub line: String,
    pub delta: i64,
}

/// What Live activity's list is by.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityBy {
    App,
    Folder,
}

/// Live activity's timeline range.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityRange {
    /// Per minute, the last hour.
    Hour,
    /// Per 10 minutes, the last day.
    Day,
    /// Per hour, the last 7 days.
    Week,
}

/// One folder (or owner) growing now.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    /// The attribution folder's path (by folder) or the owner key (by app;
    /// a folder's path when no owner holds it). Stable across refreshes.
    pub key: String,
    pub name: String,
    pub node: Option<NodeRef>,
    pub last_10_min: i64,
    pub rate_per_min: i64,
    /// The last 30 minutes, per minute, oldest first.
    pub sparkline: Vec<i64>,
    pub growing_fast: bool,
    pub background: bool,
    /// The attribution folder's path (by app too: the owner's first
    /// folder).
    #[uniffi(default = None)]
    pub path: Option<String>,
    /// The owner's bundle id, when the owner is an app.
    #[uniffi(default = None)]
    pub bundle_id: Option<String>,
}

/// One owner's part of a timeline column.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct TimelineStack {
    /// An owner or folder name, or "Everything else".
    pub name: String,
    pub bytes: i64,
}

/// One column of the timeline.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct TimelineColumn {
    /// Unix seconds.
    pub start: i64,
    /// The top 5 owners of the range, then "Everything else"; empty parts
    /// left out.
    pub stacks: Vec<TimelineStack>,
}

/// The Live activity screen.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Activity {
    /// What grew or shrank in the last hour, fastest first. Empty: "Nothing
    /// is growing right now."
    pub rows: Vec<ActivityRow>,
    pub timeline: Vec<TimelineColumn>,
    /// Since local midnight.
    pub today_total: i64,
    pub today_ring: Vec<RingSlice>,
    /// The app paused live updates: "Live updates are off".
    pub live_off: bool,
}

/// One fast-growth alert ("Recent alerts").
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct AlertInfo {
    pub id: String,
    pub at: i64,
    /// The attribution folder's path.
    pub folder: String,
    /// The owner's name, else the folder's.
    pub name: String,
    pub owner: Option<String>,
    pub bytes: u64,
    pub window_secs: i64,
    /// "Docker's data grew 6.2 GB in the last 10 minutes."
    pub title: String,
    pub node: Option<NodeRef>,
}

/// How readily Storage Health flags a sudden jump.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensitivity {
    Low,
    Normal,
    High,
}

/// Which finding.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingKindRec {
    Jump,
    CacheComesBack,
    BuildArtifacts,
    FreeSpaceFalling,
    LowSpace,
    BackgroundWriter,
}

/// Where a piece of evidence comes from.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceSourceRec {
    DailySizes,
    LiveGrowth,
    CleanupHistory,
    FreeSpace,
}

/// One evidence row of a finding.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FindingEvidence {
    pub label: String,
    pub value: String,
    pub source: EvidenceSourceRec,
    /// "since Tuesday", "last 30 days".
    pub window: String,
}

/// What a finding's button does.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum FindingAction {
    /// Open this suggestion (`SuggestionRow::id`).
    OpenSuggestion {
        id: String,
    },
    /// Open this Junk rule.
    OpenJunkRule {
        rule_id: String,
    },
    /// Fly to it in the map; `node` when it is in the current index.
    ShowInMap {
        path: String,
        node: Option<NodeRef>,
    },
    OpenSuggestions,
    /// No button.
    Nothing,
}

/// How a finding's evidence chart is drawn.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindingChartKind {
    /// One bar a week against the usual week (dashed).
    WeeklyBars,
    /// One point a day, with markers.
    DailyLine,
}

/// One bar or point of an evidence chart.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FindingChartPoint {
    pub bytes: i64,
    /// This week's bar: drawn amber.
    pub highlight: bool,
    /// "Cleaned".
    pub marker: Option<String>,
}

/// The small chart on a finding card.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FindingChart {
    pub kind: FindingChartKind,
    /// Oldest first.
    pub points: Vec<FindingChartPoint>,
    /// The usual week.
    pub baseline: Option<i64>,
    /// "Usual week, about 1 GB".
    pub baseline_label: Option<String>,
    /// "September", "5 Nov".
    pub start_label: String,
    /// "This week", "Today".
    pub end_label: String,
}

/// One line of "What Grain checks".
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct HealthCheck {
    pub kind: FindingKindRec,
    /// "Sudden jumps".
    pub title: String,
    /// "Checked against 4 cleanups".
    pub detail: String,
    /// "None", "Nothing unusual", "+3.1 GB", "1 unusual".
    pub result: String,
    /// A finding of this kind is listed.
    pub flagged: bool,
}

/// One Storage Health finding.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct FindingInfo {
    /// For `dismiss_finding` / `restore_finding`.
    pub id: String,
    pub kind: FindingKindRec,
    pub title: String,
    pub explanation: String,
    pub evidence: Vec<FindingEvidence>,
    pub action: FindingAction,
    /// False: "No baseline yet" applies.
    pub has_baseline: bool,
    /// The evidence chart, when there is enough recorded for one.
    #[uniffi(default = None)]
    pub chart: Option<FindingChart>,
    /// When it was dismissed (Unix seconds), for the dismissed ones.
    #[uniffi(default = None)]
    pub dismissed_at: Option<i64>,
    /// "Dismissed on Wednesday", "Dismissed on 20 November".
    #[uniffi(default = None)]
    pub dismissed_text: Option<String>,
    /// The folder or the owner's app bundle on disk.
    #[uniffi(default = None)]
    pub path: Option<String>,
    /// The owner's bundle id, when the owner is an app.
    #[uniffi(default = None)]
    pub bundle_id: Option<String>,
}

/// The forecast line.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct ForecastInfo {
    /// "Full in about 4 months", "Not filling up", "Forecast after 2 weeks
    /// of recording".
    pub text: String,
    /// Days until full, when it fills up within 2 years.
    pub days: Option<u32>,
}

/// The Storage Health screen.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct HealthInfo {
    /// "Storage is behaving normally", "2 things look unusual".
    pub status_line: String,
    pub unusual: Vec<FindingInfo>,
    /// Findings worth listing that aren't unusual (build artifacts).
    pub other: Vec<FindingInfo>,
    pub dismissed: Vec<FindingInfo>,
    /// "Recently resolved" (7 days); their explanation and evidence are
    /// empty.
    pub resolved: Vec<FindingInfo>,
    pub forecast: ForecastInfo,
    /// Where the last 30 days' growth went, by category.
    pub growth_ring_30d: Vec<RingSlice>,
    pub recording_since: Option<String>,
    /// The usual week's growth of used space; `None` before 14 days.
    #[uniffi(default = None)]
    pub weekly_growth: Option<i64>,
    /// "What Grain checks", one per kind of finding, in order.
    #[uniffi(default = [])]
    pub checks: Vec<HealthCheck>,
}

/// Which notifications are on (Settings › Notifications).
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotifyKinds {
    pub fast_growth: bool,
    pub low_space: bool,
    pub health: bool,
    pub weekly: bool,
    pub new_reclaimable: bool,
}

impl Default for NotifyKinds {
    fn default() -> Self {
        NotifyKinds {
            fast_growth: true,
            low_space: true,
            health: true,
            weekly: false,
            new_reclaimable: false,
        }
    }
}

/// Settings for alerts, Storage Health and notifications.
#[derive(uniffi::Record, Debug, Clone, Copy, PartialEq)]
pub struct OverTimeSettings {
    /// Fast-growth alert amount (default 5 GB)...
    pub alert_bytes: u64,
    /// ...within this window (default 600 s).
    pub alert_window_secs: i64,
    /// Free space below this share of capacity is low (default 0.10).
    pub low_space_ratio: f64,
    pub sensitivity: Sensitivity,
    /// Build-artifact growth in 30 days worth a finding (default 10 GB).
    pub build_bytes: u64,
    pub notify: NotifyKinds,
    /// `TimeZone.current.secondsFromGMT()`: day boundaries and day names.
    pub tz_offset_secs: i32,
}

impl Default for OverTimeSettings {
    fn default() -> Self {
        OverTimeSettings {
            alert_bytes: 5_000_000_000,
            alert_window_secs: 600,
            low_space_ratio: 0.10,
            sensitivity: Sensitivity::Normal,
            build_bytes: 10_000_000_000,
            notify: NotifyKinds::default(),
            tz_offset_secs: 0,
        }
    }
}

/// A kind of notification.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotifyKind {
    FastGrowth,
    LowSpace,
    Health,
    Weekly,
    NewReclaimable,
}

/// The screen a notification opens.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    LiveActivity,
    Health,
    Suggestions,
    Growth,
}

/// A notification for Swift to deliver.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct NotificationRequest {
    /// Stable: use it as the notification's identifier.
    pub id: String,
    pub kind: NotifyKind,
    pub title: String,
    pub body: String,
    pub route: Route,
}
