# Grain — macOS Storage Manager: Design Spec

- **Date:** 2026-10-30 (revised after the UI design rounds; amended 2026-11-08 after product feedback: explainable suggestions, evidence-based safety, accounting rules, Storage Health)
- **Status:** Pending written-spec review
- **Owner:** Ayush Jain
- **Companion documents:**
  - UI design plan: [`docs/design/2026-10-30-grain-ui-design-plan.md`](../../design/2026-10-30-grain-ui-design-plan.md) (sections 1–31)
  - Interactive mockup: [`docs/mockups/grain-disk-map.html`](../../mockups/grain-disk-map.html)

This spec defines what Grain does and how it's built. The UI design plan defines exactly how each screen looks and moves. Where the two overlap, the design plan wins on visuals and this spec wins on behaviour and engineering.

## 1. Purpose

macOS's Storage settings show a few coloured bars and two black boxes, "macOS" and "System Data", with no way inside. Grain is a fast, native storage manager that:
- accounts for every byte on the disk, including macOS itself and System Data
- shows it as a calm, zoomable map grouped into useful categories
- helps get space back safely: by cleaning what's rebuildable, by finding what no longer matters to *you*, and by shrinking, moving or excluding files without deleting them

**Audience:** the author first, then an open-source release on GitHub as a direct download (not the Mac App Store).

**Success means:**
- A full scan of the whole disk in seconds.
- A clear answer to "what's using my disk and what can I safely remove".
- No accidental data loss, ever.

### Decisions already made

| Decision | Choice |
|---|---|
| Distribution | Unsandboxed direct download; open source later (MIT or Apache-2.0) |
| Stack | Rust core library + SwiftUI app, bridged with UniFFI |
| Minimum macOS | 15 (designed for macOS 26 Tahoe's Liquid Glass) |
| Architectures | Apple Silicon and Intel (universal binary) |
| Deletion model | Move to Trash only, always with Undo. Grain never empties the Trash |
| Network | None. No telemetry, no update pings, fully offline. All image and text analysis is on-device |
| Scope | Every feature below, delivered in six milestones |

## 2. Architecture

```
grain/
  core/      Rust library: scan, index, accounting, classify, layout, dupes, junk,
             relevance, shrink planner, activity, backup, safety, actions
  ffi/       UniFFI crate exposing core to Swift; builds GrainCore.xcframework
  cli/       `grain` binary on the same core (JSON output); used for tests and benchmarks
  app/       SwiftUI app (XcodeGen project.yml), menu bar extra, admin helper
  rules/     Built-in cleanup rule packs (TOML), embedded into core at build time
  docs/
  Makefile   `make` builds core for arm64 + x86_64, makes the xcframework, builds the app
```

**Division of work**
- **Rust (core):** anything that touches many files or needs speed: walking, indexing, sizing, hashing, classification, rules, relevance scoring, treemap layout, search, change tracking.
- **Swift (app):** anything that needs Apple frameworks or the UI:
  - moving to Trash, so Finder's Put Back works
  - Quick Look and thumbnails
  - Vision text recognition and image classification
  - media re-encoding (AVFoundation, ImageIO, AVAudioConverter, PDFKit)
  - Spotlight metadata queries
  - notifications, App Intents, SMAppService

### 2.1 Core modules

Each module has one job and a small public interface.

**`scan`: filesystem walker**
- Uses `getattrlistbulk(2)` to read, per directory in one call: name, type, inode, link count, logical size, allocated size, modification date, flags, and clone id / private size.
- Parallel across directories with a work-stealing pool (rayon). Counts hard links once, keyed by `(device, inode)`.
- **Firmlinks:** handles `/` ↔ `/System/Volumes/Data` so nothing is counted twice.
- **Volumes:** walks the Data volume fully, including hidden system folders (`/private/var/folders`, `/.Spotlight-V100`, `/.fseventsd`, `/System/Library/AssetsV2`). Other volumes are measured by `accounting`, not walked.
- **iCloud placeholders:** dataless (iCloud-evicted) files are detected via `SF_DATALESS` and are never opened or read.
- **Packages:** packages (`.app`, `.photoslibrary`, `.fcpbundle`, `.logicx`, and anything with the package bit set) are single units. Their contents are indexed for size only and never acted on individually.
- **Cancellation and progress:** cancellable; reports progress (files, bytes, current path, per-category completion) at most every 100 ms.
- **Unreadable folders** go in a `skipped` list, not an error.

**`index`: in-memory tree, snapshot and history**
- **Storage:** a flat arena `Vec<Node>` (parent, first child, next sibling, interned name, logical, allocated and private sizes, mtime, last-used date filled lazily, kind, category, safety, flags), with names in one string arena. The target is under ~80 bytes per node (5M nodes < 400 MB).
- **Totals:** folder totals are rolled up after the scan in one bottom-up pass.
- **Snapshot:** saved to `~/Library/Application Support/Grain/snapshots/<volume-uuid>.bin` (bincode + zstd) along with the FSEvents event id.
- **On launch:** loads the snapshot, replays FSEvents since the saved id, and rescans only the changed directories.
- **History:** a per-folder size summary (top ~5,000 folders) for every saved scan, used for Growth and "what grew".
- **Search index:** a prefix and trigram index over names, built during the scan, so queries answer in under 16 ms for 5M files.

**`accounting`: the whole disk**
- **The APFS container:** capacity, plus each volume's "capacity in use": System (sealed), Data, Preboot, Recovery, VM, Update.
- **Local snapshots:** Time Machine and software update snapshots (`tmutil` and APFS snapshot attributes).
- **Purgeable space:** "available for important usage" minus plain available capacity.
- **Unattributed:** Data volume in use minus everything the walk found, shown as its own category so totals always add up.
- **Three numbers, never mixed** (amended 2026-11-08): *size on disk* (allocated bytes), *reclaimable* (what removing it actually frees: private bytes, so APFS clones and hard links are counted once) and *purgeable* (space macOS frees by itself). Purgeable is shown on its own and never counted in "you could free". Every reclaim total says which of these it is.
- **No double counting across screens** (amended 2026-11-08): Suggestions, Junk files, Duplicates and Files to review can surface the same file; every combined total is computed over the set of distinct files (device + inode), never by adding screen totals. A test enforces it on a fixture where one file is junk, a duplicate and a review candidate.
- **Other user accounts:** measured through the admin helper if it's installed; otherwise the size macOS reports.
- **Mapping to System Settings:** produces how System Settings would label the space (macOS / System Data / everything else). It's reconciled against real Macs in milestone 1, and any difference is shown explicitly, never hidden.

**`classify`: categories**
- **Top level (17):** Videos, Developer, Photos, System internals, Projects, Apps, Backups, Caches and temp, Archives, macOS, Documents, Audio, Messages, Cloud, Other, Other accounts, Unattributed.
- **Sub-groups:** each category has several levels (e.g. Developer › Docker › Images; Xcode › DerivedData › per project; AI models › Ollama › per model). The full tree is in design plan §14.
- **Rule order** (the first match wins): package type → project markers → path rules → extension → magic bytes.
- **Projects:**
  - **Detection:** a folder is a project if it contains `.git`, `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml`, `Package.swift`, `*.xcodeproj` and similar markers.
  - **Breakdown:** each project splits into Source, Dependencies, Build output and Git history.
- **Owners** (for the App lens): an app or project is attributed from its container, bundle id and path rules.
- **Smart groups** come from metadata rather than folders (e.g. "Unavailable simulators", "Not opened in a year") and never double-count.
- **Pure function:** `classify(path, node, markers) -> (Category, Group path, Owner)`.

**`safety`: guardrails and safety levels**
- **Four levels on every node:**
  - `safe`: rebuilt or re-downloaded automatically
  - `review`: probably unused, so look first
  - `managed`: macOS frees it itself (snapshots, swap, sleep image, Spotlight, staged updates…)
  - `protected`: never touched (macOS, Photos library internals, other accounts without the admin helper)
- **Protected paths** are hard-coded and can't be overridden:
  - `/System`, `/bin`, `/sbin`, `/usr` (except `/usr/local`), `/private/etc`, `/private/var/db`, `/Library/Apple`
  - the volume root, `~` itself, `~/Library` itself, the `~/Library/Mobile Documents` root
  - the running app and Grain's own data
- **User exclusions:** paths the user lists are never scanned or suggested.
- **Before acting**, Grain re-stats each target and compares inode, size and mtime; it skips and reports any change. It never follows symlinks, never acts inside a package, and never removes the last copy in a duplicate group.
- **Plan first:** every action first returns a `Plan` (targets, bytes, the actual reclaimable bytes counting clones) that the UI shows.
- **Age alone never makes anything `safe`** (amended 2026-11-08). `safe` means it comes back by itself, with no loss (caches, DerivedData, build output that is rebuilt on the next build). Anything that costs effort, bandwidth or time to get back is at most `review`, however old: Docker images and volumes, local AI models (e.g. Ollama), project dependencies (may be needed offline), device backups, installers that are no longer downloadable.
- **Evidence and confidence** (amended 2026-11-08): every suggestion carries the evidence behind it (each with its source, e.g. "last opened 7 months ago — Spotlight", "project's git repo untouched since March", "image not used by any container — docker") and a confidence (high / medium / low) derived from how many independent signals agree and how reliable they are. Missing or unreliable signals (no Spotlight last-used date, an app that doesn't update access times) lower the confidence rather than being treated as "unused".
- **User overrides** (amended 2026-11-08): per item, *Keep* (never suggest this item again) and *Not now* (snooze); per rule, off (Settings › Cleanup). Overrides are stored with the rules' user data and win over every rule.

**`layout`: treemap layout (computed in Rust)**
- **Free space** is reserved as a strip on the right, with width ∝ free space (min 112pt); during a scan it's the unscanned area.
- **Merging:** small items beyond the largest three, under ~7,000pt², merge into one "N more" node.
- **Minimum size:** leftover small items get a minimum display size, but always report their real size.
- **Readability:** Grain computes both squarified and balanced binary-split layouts, scores each, and keeps the better. It then enlarges any block under 100 × 58pt or with an aspect ratio above 3.6:1, repeating up to 8 times.
- **Output:** `(id, rect, colour index, label tier)` for the visible level, plus a prefetch of one level deeper.

**`dupes`: duplicate finder**
- **Pipeline:** size → partial BLAKE3 (first and last 16 KiB) → full BLAKE3. Files ≥ 1 MiB by default.
- **Skipped:** dataless files, package contents and protected paths.
- **Clones:** grouped as clones, not duplicates (deleting one frees only its private size).
- **Duplicate folders** use a fingerprint of their sorted children.
- **Hash cache:** keyed by `(device, inode, size, mtime)`. Reads use a bounded pool (4 concurrent) and can be cancelled.
- **Keep strategies:** newest, oldest, shortest path, or a per-group override. One copy is always kept, enforced in code.
- **Across disks:** compares the index of each scanned disk, e.g. "18 GB is also on Archive SSD".

**`junk`: cleanup rules**
- **Format:** TOML rules (match conditions, `when` conditions, safety, explanation, and — amended 2026-11-08 — `consequence` (what happens if it's removed), `comes_back` (`automatically` / `by_command` with the command, e.g. `docker pull` / `no`) and `evidence` (which signals the rule reads)). They're embedded from `rules/`, and users can add their own.
- **Matchers:** `path_glob`, `dir_name`, `file_ext`, `inside_project`, `older_than_days`, `unused_days`, `project_untouched_days`, `app_not_installed`, `in_downloads`.
- **Built-in packs:**
  - caches and logs
  - Xcode (DerivedData, Archives, DeviceSupport)
  - unavailable simulators (command: `xcrun simctl delete unavailable`)
  - stale project build output and dependencies
  - package manager caches
  - Docker (review; command: `docker system prune`)
  - old installers
  - leftovers of deleted apps
  - iOS software updates
  - device backups (review)
- **Commands:** command-type rules show the exact command before running it.
- **Left out on purpose:** stripping languages or architectures from apps, since that breaks signatures.
- **Suggestions** (the Suggestions screen) are junk findings plus usage analysis, ranked by space × (1.6 if safe). They never include managed or protected items.
- **Explainable** (amended 2026-11-08): opening any suggestion (e.g. "Docker images and build cache") shows a detail view with the exact folders and files and each one's size, the last-used date where it is reliably known (otherwise "unknown", never a guess), why Grain suggests it (the evidence and confidence), what happens if it's removed, whether and how it comes back, and per-item Keep / Not now. Items can be unticked before acting; the plan shows the reclaimable bytes of exactly what is ticked.

**`relevance`: Files to review**
- Scores each user file by how much it likely matters to *this user*. **Age alone is never a reason.**
- **Signals that a file matters:**
  - renamed from its default name, tagged, or moved into a folder the user created
  - opened again after creation (Spotlight last-used and use count), or shared
  - document-like content (receipt, ticket, ID, contract, note, diagram)
  - the only copy
- **Signals that it may not:**
  - never opened after it was created or downloaded (`kMDItemWhereFroms`, last-used)
  - a near-duplicate of a burst (Vision feature-print distance)
  - short-lived content: one-time codes, error dialogs, loading screens, directions, delivered parcels (Vision text recognition and image classification)
  - an identical copy that exists elsewhere (Messages or Mail attachments, another disk, iCloud, an extracted archive)
  - a newer version nearby ("final v2", "copy", "(1)")
  - large and never revisited
- **Who does what:** Swift runs the Vision requests on a background queue and caches the results by `(inode, mtime)`. Rust combines the signals into a score and a reason string.
- **Learning:** keep and delete decisions adjust per-signal weights, stored locally. This can be turned off.
- **Output:** groups with a reason per file, plus a protected "Probably important to you" group.

**`shrink`: shrink planner**
- **Rust finds candidates and estimates savings** per group:

| Content | Method | Kind |
|---|---|---|
| Screen recordings and videos | HEVC (hardware encoder) | visually lossless |
| Screenshots and JPEGs | HEIC | visually lossless |
| Idle folders and projects | Transparent APFS compression | lossless |
| PDFs and scans | Lossless PDF restructuring | lossless |
| Uncompressed disk images | Compressed disk image | lossless |
| WAV and AIFF audio | Apple Lossless | lossless |
| PNG images | Lossless PNG optimization | lossless |

- **Swift executes:** AVAssetExportSession / VideoToolbox, ImageIO, AVAudioConverter, PDFKit, `hdiutil convert`. APFS compression is a compressed copy (`ditto --hfsCompression`), checked against the original by hash, then swapped in atomically (`renamex_np` with `RENAME_SWAP`).
- **Verifying results:**
  - **Lossless:** the decoded content must match the original by hash.
  - **Visually lossless:** SSIM must be at least 0.98 on sampled frames or pixels; anything below is skipped and reported.
  - The original goes to the Trash, so it's undoable.
- **Always skipped:** the Photos library, RAW files, apps, iCloud-only files, open files, and anything protected.
- **Keeps** dates, tags, extended attributes and metadata.
- **Runs** in the background only while plugged in and idle; it can be paused.

**`activity`: Live activity**
- Folds the FSEvents stream into per-folder write rates (10-minute windows, sparkline buckets).
- Flags a folder that grows over 5 GB in 10 minutes (adjustable) and raises an optional alert.
- **Who is writing** (amended 2026-11-08): each growing folder is attributed to its owner with the same owner resolution as the App lens (bundle-id matching), e.g. "Docker's data: +6 GB in the last hour". This is attribution by folder, labelled as such; per-process attribution would need Endpoint Security or `fs_usage` through the admin helper and is out of scope unless added later.
- **Timeline** (amended 2026-11-08): Live activity shows a timeline of writes by app and by folder (bytes per bucket), the folders growing fastest, and background writers (apps that aren't frontmost or have no window) that write unusually much.

**`health`: Storage Health** (amended 2026-11-08)
- Answers "is my Mac's storage behaving normally?" rather than only "what can I remove?".
- **Baselines:** from the per-folder history of saved scans and the live write rates, learns each owner's and big folder's normal growth (e.g. Docker ≈ 1 GB a week).
- **Findings**, each explained in plain words with the evidence and a suggested action: a sudden jump against the baseline ("Docker grew 15 GB since Tuesday, mostly images"), an app that keeps generating cache, build artifacts piling up in a development environment, and free space falling faster than usual (feeding the forecast).
- Runs on local data only; findings can be dismissed and the thresholds adjusted.

**`backup`: Time Machine exclusions**
- Lists rebuildable folders Time Machine would copy:
  - **On by default:** Docker, build output and dependencies, DerivedData, simulators, package caches.
  - **Off by default:** local AI models.
- Reads the existing exclusions, and adds or removes them with the standard API (`CSBackupSetItemExcluded`, the same as `tmutil addexclusion`).
- Explains what macOS already skips.

**`actions`: action log**
- Every action is appended to `history.jsonl`: time, source screen or rule, original path, Trash path, bytes, and type (trash, shrink, exclude, move).
- **Undo and Put back:** Undo works immediately; Put back works later from Cleanup history, for as long as the item is still in the Trash.
- **Trash:** moving to Trash is done in Swift with `FileManager.trashItem` so Finder's Put Back also works.

### 2.2 FFI (sketch)

```rust
#[uniffi::export] fn start_scan(volume: String, opts: ScanOptions, l: Arc<dyn ScanListener>) -> TaskHandle;
#[uniffi::export] fn disk_accounting(volume: String) -> Accounting;          // container, volumes, snapshots, purgeable, unattributed, System Settings mapping
#[uniffi::export] fn layout(node: NodeId, lens: Lens, w: f32, h: f32, filter: Filter) -> Vec<Block>;
#[uniffi::export] fn children(node: NodeId, lens: Lens, sort: SortKey, filter: Filter, page: Page) -> Vec<NodeInfo>;
#[uniffi::export] fn inspect(node: NodeId) -> NodeDetail;                    // breakdown, biggest items, age histogram, safety, explanation
#[uniffi::export] fn search(query: String, limit: u32) -> Vec<SearchHit>;   // tokens: >1gb, older:1y, kind:, ext:, in:, app:
#[uniffi::export] fn suggestions() -> Vec<Suggestion>;
#[uniffi::export] fn junk_findings() -> Vec<JunkFinding>;
#[uniffi::export] fn find_duplicates(opts: DupeOptions, l: Arc<dyn TaskListener>) -> TaskHandle;
#[uniffi::export] fn review_groups(kind: ReviewKind, signals: Vec<FileSignals>) -> Vec<ReviewGroup>;
#[uniffi::export] fn shrink_candidates(mode: ShrinkMode) -> Vec<ShrinkGroup>;
#[uniffi::export] fn backup_candidates() -> Vec<BackupCandidate>;
#[uniffi::export] fn live_activity() -> Vec<ActivityRow>;
#[uniffi::export] fn plan(targets: Vec<NodeId>, action: ActionKind) -> Result<Plan, GrainError>;
#[uniffi::export] fn record(entries: Vec<ActionRecord>);
#[uniffi::export] fn history() -> Vec<ActionRecord>;
#[uniffi::export] fn growth(range_months: u32) -> Growth;
```

- **Paging and diffs:** lists are always paged. During a scan and while live, the core pushes diffs (added, removed or resized node ids), never whole trees.
- **Threading:** callbacks are throttled in Rust and hopped to the main actor in Swift.
- **Errors:** one `GrainError` enum (`PermissionDenied`, `NotFound`, `Changed`, `Protected`, `Cancelled`, `Io`) that maps to user-facing messages. No panics cross the FFI.

### 2.3 App

SwiftUI with `NavigationSplitView`, `@Observable` view models, and one `Canvas` draw for the map. The full visual spec is in the design plan; the summary:

- **Window:** a 1280 × 800 default; a glass sidebar on the window material; one raised sheet holding the toolbar, canvas and inspector. Light, dark and system themes.
- **Sidebar:**

| Section | Items |
|---|---|
| Storage | disk cards with capacity bars, including unscanned external disks |
| Free up space | Suggestions, Duplicates, Junk files, Files to review, Organize |
| Your Mac | macOS, System Data |
| Over time | Growth, Live activity, Cleanup history |

  - The forecast card sits above the footer: "Full in about N months".
  - The footer holds Rescan and Settings.
- **Disk map:**
  - Three lenses: Type, App, Age.
  - Colour by Type, Age or Safety.
  - Zoom levels down to a file gallery or list.
  - Map or list view (⌘1 / ⌘2), with filters that dim in place.
  - Inspector with "What's inside", "Biggest items", "Last used" and safety.
  - Right-click menu, Quick Look (Space), keyboard navigation (arrow keys, Return, Esc).
- **macOS and System Data** are map screens like home, with a few differences:
  - **System Data:** coloured by safety, with a legend that filters, and the APFS container in the inspector.
  - **macOS:** monochrome, sealed and read-only.
- **Other screens:**
  - **Search (⌘K):** fly-to results.
  - **Settings (⌘,):** eight tabs.
  - **Onboarding:** Full Disk Access.
- **Motion:**
  - **Scan:** a category ring fills; blocks grow and settle; a progress line under blocks still being read. Nothing blinks.
  - **Navigation:** zoom in and out with matched geometry; fly-to; FLIP for re-layouts.
  - **Reduce Motion:** all of these become crossfades.
- **Menu bar extra, notifications, App Intents and Finder action:** design plan §20 and §30.

### 2.4 CLI

```
grain scan [<path>|--volume <name>] [--json]
grain accounting [--json]
grain categories | large | dupes | junk | review | shrink --plan | backup --plan  [--json]
grain clean --rule <id> [--yes]      # dry run unless --yes
grain bench <path>
```

## 3. Data flow

1. **Launch:** load the snapshot → show it immediately, marked with its age → replay FSEvents → update.
2. **Scan:**
   - `scan` and `accounting` run on worker threads → per-category progress and diffs stream to the UI (the scan animation).
   - When done, the index is swapped in, then the snapshot, growth summary and search index are saved.
3. **After a scan:**
   - **Fast and CPU-only:** `classify`, `junk`, suggestions, and the `backup` and `shrink` candidate lists.
   - **Run on demand or in the background:** `dupes`, plus relevance signals (Vision) for Files to review.
4. **Taking an action:** the user selects → `plan()` runs safety checks → the UI confirms → Swift performs it (Trash, shrink, exclusion) → `record()` → the index updates and the map re-lays out with motion → a toast offers Undo.

## 4. Error handling

- **Permission denied:** listed as "Couldn't read N folders", with a button to grant Full Disk Access.
- **Changed since the scan:** skipped and reported per item; the rest continues.
- **Trash unavailable** (some external or network volumes): nothing is touched; the UI explains why.
- **Shrink failures:** the original is never replaced unless verification passes. A failure leaves the original untouched and reports the reason.
- **Corrupt snapshot:** deleted, then a full rescan. If the disk is full while saving, the save is skipped and results stay in memory.
- **No panics across FFI.** Logging uses `tracing` (Rust) and `os.Logger` (Swift), local only.

## 5. Performance targets

| Measure | Target |
|---|---|
| Cold full scan, 1M files, internal SSD | < 10 s |
| Launch to usable UI with snapshot | < 3 s |
| Memory for a 5M-node index | ≈ 500 MB peak (about 100 B/node measured on a real disk), plus the search index (about 40 B/node) and < 150 MB UI. Revised from < 400 MB after milestone 1's measurements (docs/m1-results.md); a smaller `Node` is the fallback if the app ever feels heavy |
| Hover response | < 8 ms (120 Hz) |
| Zoom transition start | < 16 ms after click |
| Search, per keystroke, 5M files | < 16 ms |
| Re-layout during scan, 2,000 blocks | < 4 ms |
| Duplicate hashing | disk-bound (BLAKE3 ≥ 1 GB/s on Apple Silicon) |
| Live activity overhead | not measurable in Activity Monitor at idle |

## 6. Testing

- **Rust unit tests:**
  - classifier rules and owners
  - rule parsing and matching
  - safety levels and protected paths
  - keep strategies
  - layout (readability rules: no block below the minimum, Free strip, merging)
  - relevance scoring for each signal combination
  - shrink candidate selection and estimates
- **Rust integration tests:** a fixture builder creates a temp tree with hard links, APFS clones, symlinks, packages, unreadable folders, dataless files, projects, duplicate bursts and version clusters, then checks scan totals, accounting, categories, duplicates, junk, review groups and shrink plans.
- **Safety tests:** never touches protected paths; never empties a duplicate group; skips changed files; never acts inside packages; never follows symlinks; a shrink never replaces an original without passing verification.
- **Swift tests:** the FFI bindings against a fixture; Vision signal extraction on a small labelled screenshot set; shrink round trips (lossless means identical hash; visual means SSIM ≥ 0.98); Time Machine exclusion add and remove.
- **UI tests**, ported from the mockup's automated audit: no clipped text, block label contrast ≥ 4.5:1, the hover arrow never overlaps glyphs, no empty inspector, theme switches leave no stale colours. They run in light and dark.
- **CI** (when open-sourced): `cargo fmt --check`, `clippy -D warnings`, `cargo test`, and `xcodebuild build test` on macOS.

## 7. Milestones

Each milestone is usable on its own and gets its own implementation plan.

1. **Engine + CLI.**
   - **Scope:** workspace and Makefile; `scan`, `index` (snapshot and search index), `accounting` (APFS container, volumes, snapshots, purgeable, unattributed, System Settings mapping), `classify` (full taxonomy and owners), `layout`, `safety`; the CLI (`scan`, `accounting`, `categories`, `large`, `bench`).
   - **Done when:** the CLI accounts for the whole disk within the performance targets, its macOS and System Data totals are reconciled against System Settings on this Mac, and the tests pass.
2. **App v1: the map.**
   - **Scope:** UniFFI bridge and xcframework; the XcodeGen app; onboarding; sidebar; the disk map with the three lenses, colour modes, zoom motion and scan animation; list view and file gallery; inspector; filters; ⌘K search with fly-to; Quick Look; keyboard navigation; right-click menu; move to Trash with Undo; Cleanup history; Settings (General, Scanning, Appearance); light and dark themes.
   - **Done when:** you can scan, explore and trash a file from the app, Put back restores it, and the UI audit passes in both themes.
3. **System and reclaim.**
   - **Scope:** the macOS and System Data screens; the `junk` rule engine and packs; Suggestions with the explainable detail view, evidence, confidence and per-item Keep / Not now; Junk files; `dupes` and Duplicates on the internal disk; Settings › Cleanup and Categories; the three numbers (size on disk / reclaimable / purgeable) everywhere a reclaim total appears.
   - **Done when:** every built-in rule has a fixture test (including its `consequence`, `comes_back` and evidence); no rule marks anything `safe` on age alone (tested); combined totals never double-count a file across Suggestions, Junk, Duplicates and Review (tested); and System Data shows every item with an explanation and action.
4. **Live.**
   - **Scope:** FSEvents incremental updates; Growth; Live activity (timeline by app and folder, background writers) and alerts; Storage Health (baselines, explained findings) as the milestone's headline; the forecast; the menu bar extra; notifications; the admin helper (`SMAppService`) for snapshots, `/Library` caches and other accounts.
   - **Done when:** a new file appears within seconds without a rescan, a fast-growing folder raises an alert naming its owning app, and Storage Health explains a simulated sudden jump (e.g. a fixture app writing 15 GB) against its baseline.
5. **Relevance and organize.**
   - **Scope:** `relevance` with Vision signals and Files to review (all files and screenshots, with learning); Organize (Tidy Downloads, Offload to another disk, Make iCloud files cloud-only, Uninstall unused apps); `backup` and Time Machine exclusions; external disk scanning and duplicates across disks.
   - **Done when:** the labelled screenshot set sorts correctly into its groups, "Probably important" protects renamed and reopened files of any age, and exclusions appear in `tmutil isexcluded`.
6. **Shrink and release.**
   - **Scope:** `shrink` with verification; App Intents and Shortcuts; the Finder "Analyze with Grain" action; scheduled safe cleanups; README, license, signing, notarization, Homebrew cask.
   - **Done when:** shrink round trips pass verification on fixtures, and a fresh Mac installs from a release and runs it.

## 8. Out of scope

- Mac App Store version (sandbox restrictions).
- Cloud features, accounts, sync, telemetry, or any network use.
- Stripping language files or architectures from apps.
- Editing files inside the Photos library, or re-encoding RAW photos.
- Windows and Linux.

## 9. Open questions

- **License** (MIT vs Apache-2.0): decided at milestone 6.
- **System Settings mapping:** how closely Grain's macOS and System Data totals can match System Settings is verified in milestone 1. The design already shows any difference explicitly.
- **Relevance weights:** initial values are tuned in milestone 5 on a labelled set of the author's own screenshots and downloads, kept local and never committed.
