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

/// Settings › Cleanup.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct RulesPage {
    pub rules: Vec<RuleInfo>,
    /// User rule files that were skipped: "file:line: reason".
    pub load_errors: Vec<String>,
    pub kept: Vec<KeptItem>,
    /// Items put off whose 30 days aren't over, by path (user decision D3).
    pub not_now: Vec<NotNowItem>,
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
