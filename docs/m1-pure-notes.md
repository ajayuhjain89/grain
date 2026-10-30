# m1-pure: notes and ledger (Tasks 7, 8, 10, 11)

Branch `m1-pure`, started from `origin/m1-engine-cli` at `c4da031` (Tasks 1–5
done). This file is the working ledger for the cloud session that implements
the pure-logic tasks of `docs/superpowers/plans/2026-10-30-m1-engine-cli.md`.
After compaction or a restart, trust this file and `git log` over memory.

Format of ruling lines: `Ruling: <what> — <why> — <cost if wrong>`.

## Status

Done: all four tasks reviewed, final whole-branch review + one fix wave (0293d22, edec768) re-reviewed clean, pushed. Open for the user: R11.12 (memory budget).

| Task | Status | Commits | Review |
|---|---|---|---|
| 7 classify | complete | 0793634, 1e32562 | review 1 + fix round 1, clean |
| 8 safety | complete | f6401fd, b898465 | review 1 + fix round 1, clean |
| 10 layout | complete | d57d64f, a846906 | review 1 + fix round 1, clean |
| 11 search | complete | 53a78d6, a9c8026 | review 1 + fix round 1 (Opus); separate re-review skipped by user decision, covered by the final review |

## Model choice

- The user asked (mid-session, during Task 11 fix round 1) that this work use Opus 5.5. From then on every implementer, re-reviewer and the final review run on Opus. Earlier work: Tasks 7, 8, 10 and the first Task 11 build had Sonnet implementers and re-reviewers and Opus task reviewers. The Sonnet Task 11 fix-round implementer was stopped before it changed anything (clean tree at 495c0b1) and replaced by a fresh Opus implementer.

## Environment

- Linux container, Rust 1.99.1, 4 cores, 15 GB RAM. `scan` uses the portable
  std::fs reader; testkit `clone_file` falls back to a copy.
- The container runs as **root**, so the three pre-existing permission tests
  (`testkit::unreadable_dir_is_unreadable_and_cleaned_up`,
  `scan_integration::permission_denied_is_skipped_not_fatal`,
  `scan_integration::unreadable_root_is_permission_denied`) fail under a
  plain `cargo test` (root ignores mode bits). They pass when the test
  binaries run as uid 1000. Every test run on this branch is therefore done
  twice: `cargo test --workspace --all-features` as root (expect exactly those
  3 failures), and the same binaries run as uid 1000 via a helper script
  (`setpriv --reuid=1000`), which must pass completely. Baseline at c4da031
  as uid 1000: 31 lib + 15 integration tests pass.
- Ruling: the 3 root-only failures are environmental, not regressions — they
  pass as uid 1000 with identical binaries — cost if wrong: none, they are
  unchanged Task 2/5 tests.

## Rulings given by the user (binding)

- Task 7: `Node.group: u8` indexes one static group table in
  `core/src/classify/rules.rs` (0 = none). `pub fn group_name(g: u8) ->
  Option<&'static str>`; `pub fn group_totals(index: &Index) ->
  Vec<(Category, &'static str, u64)>` sums file nodes excluding HARDLINK_DUP.
  Every group label in the plan's rule tables is reachable by exact name
  (Task 9 builds "System Data" from System internals, Caches and temp minus
  "Trash", Docker, AI models, Package managers, Toolchains, Simulators,
  Editors and tools, Other accounts).
- Task 7: `Node.part: u8` stores `ProjectPart` (0 = none).
- Task 7: `category_totals` and `totals_sum_to_root` exclude HARDLINK_DUP.
- Task 7: `~` rules match `$HOME` and any `/Users/<name>/...`; "Other
  accounts" is decided in `apply` from the current user's home; an app's
  owner name comes from a small helper; rules match byte prefixes of
  `display_path` at component boundaries.
- Task 8: Final Cut render/proxy/optimized media are Safe, but `plan_cleanup`
  refuses anything `IN_PACKAGE` with `Protected`. Clone test builds its index
  in memory. `apply` writes `Node.safety`. `recheck` uses
  `std::fs::symlink_metadata` and compares inode, logical size and mtime.
- Task 10: the 17 mockup categories come from `docs/mockups/grain-disk-map.html`;
  layout is std-only and deterministic.
- Task 11: `search_5m_names_under_16ms` builds its 5M-name index in memory.
- No `unsafe` in these four tasks. No edits under `core/src/index/` or
  `core/src/scan/`, no new dependencies, and outside the four modules only the
  `pub mod` lines in `core/src/lib.rs`.

## Pre-flight scan

Cross-task rows (shared files or interfaces):

| Tasks | Producer → consumer | Finding |
|---|---|---|
| 7 → 8 | `Classification`, `Category`, `ProjectPart`, `group_name` → `safety_for` / `safety::apply` | `safety::apply` must rebuild a `Classification` from the u8 fields of a `Node`; Task 7 must expose u8 → enum conversions. Ruling R7.1. |
| 7 → 11 | `Category::label`, `Node.category` → `parse_query` `kind:` and the category filter | Needs `Category::ALL` and `Category::from_u8`. Ruling R7.1. |
| 7 → 9 (Mac) | `group_totals`, group names | Group names exact; "Other accounts" also reachable as a group. Ruling R7.6. |
| 4 → 7, 8, 11 | `Index::display_path` per node | Building a display path per node is O(depth) and allocates; a 5M-node pass must build paths incrementally in its own pre-order walk. Ruling R7.9. |
| 8 ↔ 4 | `Node.safety` default 0 | With `Safe` = 0 an unclassified node would read as Safe. Ruling R8.1. |
| 7, 8, 10, 11 | `core/src/lib.rs` | Each adds one `pub mod` line; no conflict when done in order. |
| 10 | none | Independent pure function. |

Per-task self-consistency rows:

| Task | Check | Finding |
|---|---|---|
| 7 | tests vs code | `path_rules` uses `/Users/me/...` with no home: needs the `/Users/<name>` matching (user ruling). `folder_rule_wins_over_extension` needs a Docker path, impossible in a temp-dir fixture: build the index in memory with `IndexBuilder` (R7.10). `project_parts` uses a scanned fixture: on macOS the temp dir is under `/private/var/folders` ("Temporary files"), so project markers must still work below an inherited Caches-and-temp rule (R7.4). |
| 7 | commit command | `git commit -am` does not add new files; `git add` the new files first. |
| 7 | "file nodes" in totals | Symlinks have allocated bytes and are counted in the root rollup, so "files only" would break `totals_sum_to_root` on real trees. Ruling R7.7. |
| 8 | tests vs code | `symlink_target_is_never_planned` says "bytes 0": on APFS a symlink may have allocated bytes. Ruling R8.6. `recheck_detects_replacement`: delete-then-create may reuse the inode number on ext4. Ruling R8.7. |
| 8 | protected list vs safety table | "anything IN_PACKAGE" is protected, but Final Cut media inside `.fcpbundle` is Safe: user ruling (Safe level, plan still refuses). |
| 10 | tests vs algorithm | `no_block_below_readable_minimum` data: from the mockup TREE the 17 categories sum to 890.1 GB, disk TOTAL = 994, FREE ≈ 103.9. Ruling R10.1. With W = 704 − 112 = 592, 7000 pt² ≈ 15.0 GB, so Messages, Cloud, Other, Other accounts, Unattributed (5 items) merge into More. |
| 11 | interface vs ranking | "ranked categories, then folders, then files" but `search` returns `Vec<NodeId>`; categories are not nodes. Ruling R11.2. |
| 11 | "matches name or display path" | Trigram index is over names. Ruling R11.3. |

## Rulings (controller)

### Task 7
- R7.1 Ruling: add `Category::ALL: [Category; 17]` (plan order), `Category::from_u8(u8) -> Option<Category>`, `ProjectPart::from_u8`, and `#[repr(u8)]` on `ProjectPart` with `Source = 1 … GitHistory = 4` so `Node.part` stores the discriminant directly (0 = none) — Tasks 8 and 11 need to read the u8 fields back — cost if wrong: small API surface beyond the plan's list.
- R7.2 Ruling: rule precedence in `apply`, highest first: (1) below another account's home (`/Users/<x>` with `x` ≠ the current user and ≠ `Shared`) everything is Other accounts, group "Other accounts", and nothing overrides it; (2) a path-table rule matching the node's own display path (longest prefix wins, so `~/Library/Caches/Homebrew` beats `~/Library/Caches`); (3) a project marker (R7.4); (4) a package-type rule (R7.5); (5) the parent's folder classification, inherited; (6) `classify_ext`. — The spec's order is "package type → project markers → path rules → extension" for one node; but package and marker rules must not override an inherited folder rule (simulator devices contain `.app` bundles, `~/.cargo/registry` is full of `Cargo.toml`, Electron apps contain `package.json`), while explicit path-table rules are absolute and more specific than any inheritance — cost if wrong: some nodes land in a different category; contained to classify.
- R7.3 Ruling: `/Users/Shared` is neither another account nor a home: `~` rules do not match below it — it is a shared folder, not a user — cost if wrong: Shared files counted by extension instead of Other accounts.
- R7.4 Ruling: a directory is a project root when one of its direct children is a marker and (a) it is not `/`, `/Users`, `/Users/<name>` or `$HOME` (dotfile repos in `~`), (b) it is not `IN_PACKAGE`, and (c) it inherits nothing, or inherits from Caches and temp or Cloud (projects in temp dirs and in iCloud Drive). Inside a project no new project starts (workspace members and `node_modules` packages stay parts of the outer project). Direct children of a project root named in the plan's lists get the matching part; every other descendant inherits its top-level part, and files directly in the root are Source. The root itself is Projects with part none. Owner "Your projects", group none — the plan's marker list and the spec's "first match wins" — cost if wrong: projects nested in other folder rules are not detected.
- R7.5 Ruling: package-type rules (only where nothing is inherited): a `PACKAGE` directory named `*.app` is Apps, `*.fcpbundle` is Videos with group "Final Cut libraries", `*.photoslibrary` is Photos / "Photos Library" (also a path-table rule, any depth), and any other package whose `classify_ext` is not Other (`.logicx`, `.band`, `.pages`, `.key`, `.numbers`) passes that category to its contents as a folder rule — spec: packages are single units and "package type" is the first rule; otherwise a Logic project's contents count as Other — cost if wrong: one extra group name and a few more Apps/Audio bytes.
- R7.6 Ruling: the static group table holds every parenthesised group in the plan (Docker, Xcode, Simulators, AI models, Package managers, Toolchains, Editors and tools, Swap and sleep image, Spotlight index, FSEvents history, Apple Intelligence and speech, Logs and diagnostics, App caches, System caches, Temporary files, Trash, iPhone and iPad backups, iOS software updates, iCloud Drive, Photos Library) plus "Other accounts", "Final Cut libraries", and for Messages "Messages attachments", "Mail", "WhatsApp" (the mockup's group names; the plan gives none). `~/Library/CloudStorage` and the Apps rules have no group — Task 9 needs "Other accounts" by name; the Messages groups make the category's breakdown non-empty — cost if wrong: renaming a label later.
- R7.7 Ruling: "file nodes" in `category_totals`/`group_totals` means every non-directory node (files, symlinks, other), excluding HARDLINK_DUP — exactly what the Index rollup adds to the root, so the totals always add up — cost if wrong: symlink bytes (a few KB) counted in a category.
- R7.8 Ruling: the app owner helper is `pub fn app_name(display_path: &str) -> Option<&str>`: the `<Name>` of the first `/Applications/<Name>.app` or `/Users/<u>/Applications/<Name>.app` (or `$HOME/Applications`) component; `Classification.owner` stays `&'static str` (Docker, Xcode, "Your projects") and is None for apps — owner strings are not stored in `Node`, and a `&'static str` cannot hold a scanned name — cost if wrong: App lens code calls one more function.
- R7.9 Ruling: `apply` walks the tree pre-order once with an explicit stack and builds each display path incrementally from the parent's (no per-node `Index::display_path`), and keeps per-node "inherited folder classification" state in a side vector — 5M nodes must classify in seconds — cost if wrong: none functionally.
- R7.10 Ruling: tests that need absolute macOS paths (`folder_rule_wins_over_extension`, Other accounts, totals) build an in-memory index with `IndexBuilder::new("/System/Volumes/Data")` + `RawEntry`; `apply` delegates to an internal `apply_with_home(index, home: Option<&str>)` so tests inject the home; `classify_path` delegates to an internal function taking the home likewise, reading `$HOME` once in the public wrapper — pure-function testability — cost if wrong: none.
- R7.11 Ruling: `classify_ext` lowercases the last extension (`tar.gz` → `gz`), and a name without a dot (or a leading-dot-only name like `.zip`) is Other — Finder semantics — cost if wrong: dotfiles named like extensions.

- R7.12 Ruling (implementer concern 1): R7.4(c) narrowed — projects may start below the group "Temporary files" or category Cloud, not below all of Caches and temp (App caches, System caches, Trash) — `~/Library/Caches/<app>` is full of `package.json` that are not user projects — cost if wrong: a project kept in the Trash counts as Trash, not Projects (arguably right).
- R7.13 Ruling (implementer concern 2): `category_totals` omits categories with 0 bytes; `group_totals` omits nodes without a group — callers look up by name and treat a missing entry as 0 — cost if wrong: Task 9 must default missing groups to 0.
- R7.14 Ruling (implementer concern 3): `Category` keeps plan discriminants (Videos = 0); categories are read only after `classify::apply` — the plan fixes the enum order and Task 9/12 run apply in the pipeline — cost if wrong: an unclassified index reads as Videos.
- R7.15 Ruling (implementer concern 4): with `$HOME` unset no account is "Other"; with `$HOME` outside `/Users` every `/Users/<name>` is Other accounts — Grain runs as a logged-in user whose home is `/Users/<name>` — cost if wrong: a root/daemon context misreports homes.
- R7.16 Ruling (implementer concern 5/6): plain directories without a rule are Other and `classify_ext` runs only on non-directories (packages handled by R7.5); no `Classification::from_node` — Task 8 combines `Category::from_u8`, `group_name`, `ProjectPart::from_u8` — cost if wrong: none.

- R7.17 Ruling (Task 7 review, Important 1 — defect in R7.4): project roots may start only in user space: below a home (`$HOME` or `/Users/<name>`), except inside `~/Library` (unless the inherited rule is Cloud) and inside a hidden top-level folder of a home (`~/.oh-my-zsh`, `~/.config`, `~/.nvm` …); below `/Users/Shared`; below `/tmp` or `/private/tmp`; and below the "Temporary files" group (R7.12). Everything else (`/opt/homebrew` with its `.git`, `/usr/local/lib/node_modules/<pkg>`, `/Library/...`) is never a project — otherwise tens of GB of Homebrew Cellar become "Your projects" and global npm packages' `node_modules` become Safe in Task 8 — cost if wrong: a project kept outside these zones (e.g. `/opt/src/foo`) counts as Other.

### Task 8
- R8.1 Ruling: `Safety` keeps the plan's variant order but with explicit discriminants `Safe = 1, Review = 2, Managed = 3, Protected = 4`, plus `Safety::from_u8`; `Node.safety == 0` means "not computed" — a default-zero node must never read as Safe — cost if wrong: consumers must use `from_u8`, not raw numbers.
- R8.2 Ruling (amended by R8.12: the four Managed groups are now decided after Other accounts/macOS and before path protection, outside packages): `safety_for` decides in this order: (1) `is_protected(display_path)` → Protected; (2) category Other accounts or macOS → Protected; (3) Final Cut media → Safe: a path below a `*.fcpbundle` component that contains a component named `Render Files`, `Proxy Media`, `High Quality Media` or `Optimized Media` (case-insensitive; FCP stores optimized media under `Transcoded Media/High Quality Media`); (4) `IN_PACKAGE` → Protected; (5) group Swap and sleep image, Spotlight index, FSEvents history or Apple Intelligence and speech → Managed; (6) Safe list: below `~/Library/Developer/Xcode/DerivedData` (group Xcode, the DerivedData folder itself included), group Package managers, project part Dependencies or BuildOutput, group App caches, Logs and diagnostics, iOS software updates → Safe; (7) everything else → Review — protected beats everything (spec), the user ruled FCP media Safe despite being in a package — cost if wrong: an item shows a different badge; `plan_cleanup` still refuses in-package items.
- R8.3 Ruling: `is_protected` matches prefixes at component boundaries (`/usr/local` and below are not protected, `/usrx` is not `/usr`), the exact paths `/`, `$HOME`, `$HOME/Library`, `$HOME/Library/Mobile Documents`, Grain's data dir `$HOME/Library/Application Support/Grain` and everything below it, and a `*.photoslibrary` component with anything (including nothing) after it — the library is "one protected unit" (design §14). `IN_PACKAGE` is a flag, not a path, so it is checked by `safety_for`/`plan_cleanup`, not `is_protected`. An unset `$HOME` disables only the home-relative entries. Public wrappers read `$HOME`; internal `_in(…, home)` variants take it for tests — cost if wrong: none.
- R8.4 Ruling: `plan_cleanup` re-derives protection itself instead of trusting `Node.safety`: a target is refused with `GrainError::Protected(real path)` when `is_protected(display path)`, or it is `IN_PACKAGE`, or its stored safety is Protected, or its category is Other accounts / macOS. Out-of-range ids are refused with `NotFound(PathBuf::new())` (no panics). Duplicate ids and targets inside another accepted target are dropped silently (their bytes are already counted by the ancestor). `bytes` sums `allocated`, `reclaimable` sums `private`; a HARDLINK_DUP target adds 0 to both, like the rollup — spec "Plan first … actual reclaimable bytes counting clones" — cost if wrong: Plan numbers for odd target sets.
- R8.5 Ruling: `recheck` stats the real path (`Index::path`, not the display path) with `std::fs::symlink_metadata`; `NotFound` → `Err(NotFound(path))`, `PermissionDenied` → `Err(PermissionDenied(path))`, other I/O → `Err(Io)`; it returns `Err(Changed(path))` if the inode differs, the entry type differs, the mtime (whole seconds) differs, or — for non-directories only — `len()` differs from `Node.logical` (a folder's `logical` is a rollup, not its `st_size`); out-of-range id → `Err(NotFound(PathBuf::new()))` — cost if wrong: a folder whose size changed but mtime did not passes recheck (its children are rechecked individually by any real action).
- R8.6 Ruling: `symlink_target_is_never_planned` scans a fixture with a symlink to a 1 MB file and asserts the plan contains the link's own id, `bytes == node(link).allocated` and `bytes < 1_000_000` (0 on Linux) — on APFS a symlink may own an allocation block, so a literal "0" could fail on the Mac — cost if wrong: none.
- R8.7 Ruling: `recheck_detects_replacement` writes the new file beside the old one, sets its mtime to the old one's with `File::set_modified`, and renames it over the original, so name, size and mtime are identical and only the inode differs (a plain delete-then-create can reuse the same inode number on ext4/APFS and make the test flaky) — cost if wrong: none.

- R8.8 Ruling (implementer concern 1): `plan_cleanup` also refuses, with `Protected`, a target that contains protected things: (a) it is an ancestor of a fixed protected path (`/System`, `/bin`, `/sbin`, `/usr` except `/usr/local`, `/private/etc`, `/private/var/db`, `/Library/Apple`, `$HOME`, `$HOME/Library`, `$HOME/Library/Mobile Documents`, Grain's data dir), or (b) any descendant in the index is `is_protected` by path (e.g. a `.photoslibrary`) or has category Other accounts or macOS. Descendants that are only `IN_PACKAGE` do not block (trashing a whole `Foo.app` or a folder holding one is fine; the package itself is not `IN_PACKAGE`) — trashing `/Users`, `~/Pictures` (with the Photos library) or `~/Library/Application Support` (with Grain's data) would otherwise move protected items — cost if wrong: one descendant walk per directory target in planning.
- R8.9 Ruling (implementer concern 2): accept `plan_cleanup` refusing `flags::PROTECTED` nodes — defence in depth, nothing sets it yet — cost if wrong: none.

- R8.10 Ruling (Task 8 review, Minor 2): a refused target that lies inside an accepted target is dropped from `refused` too (its bytes are already in the accepted ancestor), so a Plan never lists as refused something it will remove — consistent UI — cost if wrong: the caller is not told that one of its picks was folded into a parent.
- R8.11 Ruling (Task 8 review ⚠️, spec §2.1 "the running app"): `is_protected` also protects the running executable: the outermost `*.app` bundle containing `std::env::current_exe()` (or the executable itself when not in a bundle), read once; the `_in` test variants take it as a parameter — the spec wins over the plan's "Protected exactly" list — cost if wrong: one extra protected path.

- R8.12 Ruling (final review I1, plan defect): the four Managed groups are decided before path protection for the safety level (so `/System/Library/AssetsV2` reads Managed, not Protected); `plan_cleanup` still refuses them — the plan's Protected list (`/System`) contradicted its own Managed table; design §26 shows locks only on protected items — cost if wrong: an AssetsV2 node shows "macOS manages" instead of a lock (still never planned).
- R8.13 Ruling (final review I2): `plan_cleanup` refuses Managed targets with `GrainError::Protected` (the only fitting variant) — spec: managed space is freed by macOS itself, so Grain never plans it — cost if wrong: a caller wanting to "plan" swap gets a refusal.

### Task 10
- R10.1 Ruling: the readable-minimum test uses the mockup's 17 category totals in GB (×1e9) exactly as computed from its TREE: Videos 151, Developer 217.4, Photos 106.7, System internals 82.9, Projects 54.2, Apps 50.9, Backups 40.8, Caches and temp 40.1, Archives 39.2, macOS 22.6, Documents 20.6, Audio 19.9, Messages 14, Cloud 13.3, Other 9, Other accounts 6.3, Unattributed 1.2 (sum 890.1), with `total` = 994 GB (mockup TOTAL) and `free` = 103 GB — the user's "about 994 GB, 103 GB free" is the disk, not the category sum — cost if wrong: a slightly different free-strip width (it is 112 either way).
- R10.2 Ruling: `W×H` in steps 3–4 is the item area left after the free strip; `Σ` is the sum of item values; `free`/`total` only size the strip. Free strip width is clamped to `w` and is skipped when `total == 0`. Empty items, zero values, or non-positive/non-finite `w`/`h` return the Free block (if any) or nothing, never NaN rects or a panic. Ties in the value sort break by key ascending, so output is deterministic — cost if wrong: none.
- R10.3 Ruling: the `More` block's `real_value` is the sum of its keys' values, `Free`'s is `free`; scoring and fitting (steps 6–7) run on pre-gutter rects, so "≥ 92 × 50 after the gutter" is "≥ 100 × 58 before" — cost if wrong: none.
- R10.4 Ruling: `layout_2000_blocks_under_4ms` uses 2,000 items with deterministic pseudo-random values in [1, 2]×1e9 on a 5000 × 4000 canvas, so no item merges and all 2,000 are laid out with fitting passes (a small canvas would merge almost everything and time nothing) — cost if wrong: none.

- R10.5 Ruling (implementer concern 1): R10.4 amended — the [1,2]e9 / 5000×4000 case merges ~3% (1,934 blocks); keep it (asserting ≥ 1,900 blocks) plus a 5000×4400 case where all 2,000 stay separate; both must be < 4 ms — the target is "2,000 blocks" — cost if wrong: none.
- R10.6 Ruling (implementer concern 2): the Free rect is inset by the gutter like every rect (step 8 says "every rect"); the exact `x == w − 112` check runs with gutter 0 — cost if wrong: the free strip sits 4 pt further in.
- R10.7 Ruling (implementer concern 3): zero-valued items get no block (an empty folder takes no area; the floor in step 4 applies to non-zero items) — cost if wrong: a caller looking up a zero-size key finds no rect.

- R10.8 Ruling (Task 10 review, Important 1): fitting returns the best-scoring layout over passes 0..=8 (earlier pass on ties), still stopping early when every block passes — spec "scores each, and keeps the better"; the reviewer reproduced a final pass scoring 43 vs 23 at pass 0 — cost if wrong: none (never worse than the literal reading's first pass).
- R10.9 Ruling (Task 10 review, Minor 3): the `More` block is inserted at its value-sorted position (ties: kept items first) before laying out, so the input stays descending and "blocks come back largest first" holds — squarify assumes descending input — cost if wrong: none.

### Task 11
- R11.1 Ruling: `parse_query` splits on whitespace; `>Ngb`/`>Nmb` (case-insensitive, N may be fractional, decimal units) set `min_bytes`; `older:Ny` → 12·N months, `older:Nm` → N months; `kind:<p>` → the first `Category::ALL` entry whose label starts with `p` case-insensitively (no match → token ignored, category None); `ext:<e>` → lowercased, a leading `.` stripped; a malformed token (e.g. `>xgb`, `older:abc`) and anything else stays in `text`, joined by single spaces. `min_bytes` filters `allocated >= min_bytes` (0 = no filter); `older_than_months` filters `mtime < now − N × 2_629_746 s` (average month; 0 = no filter); `search` delegates to an internal `search_at(…, now)` for tests — cost if wrong: boundary cases of `>` vs `>=`.
- R11.2 Ruling: `search` returns nodes only, ranked directories first, then everything else, then `allocated` descending, then id; category-label matches are not nodes and are left to the caller (`Category::ALL` + `label`) — the interface returns `Vec<NodeId>` — cost if wrong: the UI adds its own Categories rows.
- R11.3 Ruling: text without `/` matches node names (lowercased ASCII-and-Unicode `to_lowercase` on the lossy UTF-8 name) as a substring; text containing `/` matches the display path as a substring, with candidates taken from the trigram postings of its longest `/`-free segment (≥ 3 bytes; otherwise a full scan). Text of 1–2 bytes (after lowercasing, no `/`) is a prefix match on names via a prefix index keyed by the first 1 and 2 lowercased bytes. Empty text with filters scans every node. The root and HARDLINK_DUP nodes are never results — cost if wrong: path queries slower than name queries.
- R11.4 Ruling: the trigram index stores `HashMap<[u8; 3], Vec<u32>>` (or an equivalent sorted structure) over lowercased name bytes, each list sorted and deduplicated; queries intersect lists smallest first, then verify the substring on candidates — the plan's step 3 — cost if wrong: none.

- R11.5 Ruling (implementer concern 1): posting lists hold rank positions (directories first, then allocated descending, then id, as computed at `build`) instead of NodeIds, so a query stops after `limit` hits; ranking uses the sizes seen at build time — NodeId lists measured p95 187 ms, over budget; the Index is immutable after scan apart from classification, and a rescan rebuilds the SearchIndex — cost if wrong: stale ranking if sizes changed without a rebuild.
- R11.6 Ruling (implementer concern 2, supersedes R11.3's candidate rule): R11.3's "candidates from the longest segment" misses matches that end in a descendant (`caches/home` → `~/Library/Caches/Homebrew`); a path query instead tests candidates by walking parents (no display paths built) and returns every node whose display path contains the text — each match plus its subtree, the literal reading — ranked best-first with pruning — cost if wrong: path queries return whole subtrees (limit caps them).
- R11.7 Ruling (implementer concern 4): a query with no text and no filter returns nothing (design: an empty query shows recents, a UI concern); repeated `>N` / `older:` tokens keep the stricter value; `ext:` compares with the part after the last dot — cost if wrong: none.
- R11.8 Ruling (Task 11 review, Important 2): the SearchIndex must fit ≤ 160 MB heap at 5M names (≤ 32 B/node), via block-compressed (delta-varint, skip-headed) posting lists and serving 1-byte prefixes from the 2-byte prefix lists; the 5M perf test asserts the bound — spec §2.1 places the search index inside the index whose budget is "5M nodes < 400 MB"; 367 MB (≈ 690 MB with the arena) blows it — cost if wrong: extra code complexity if the user rules the budget covers only `Vec<Node>`.
- R11.9 Ruling (Task 11 review ⚠️, Minor 8): the SearchIndex is not persisted in M1; it is built from the Index after a scan or snapshot load and is available when the build finishes (the app searches once it is ready; snapshot load itself stays < 3 s). The build is parallelised across cores, target ≤ 3 s at 5M names on this 4-core container, reported but not gated — cost if wrong: search unavailable for a few seconds after launch.
- R11.10 Ruling (Task 11 review, Important 1/3/4): every query class must be < 16 ms at 5M names, not just the p95: the perf gate asserts the max per class, includes path queries with 1–2-byte segments (`go/`, `a/`, `ab/x`), filter-only queries on a rare category and 1-byte `ext:`, zero-hit common-trigram queries, and a path query into a 500k-file flat folder, with a realistic generator (directories are Other; categories skewed, some rare) — design §16 "every keystroke" — cost if wrong: more engineering in fix round 1.

- R11.11 Ruling (final review M4, amends R11.1): a non-empty `kind:xyz` that matches no category stays in `text` (so a typo gives zero results instead of misleading broad ones), like a malformed `ext:`; an empty `kind:` is dropped (still typing) — cost if wrong: none.
- R11.12 Ruling (final review I3, amends R11.8's premise): R11.8's reason was wrong — `Vec<Node>` alone is 320 MB at 5M (64 B/node), names ≈ 3 MB more, so Index + SearchIndex ≈ 470–480 MB, over spec §5's "5M nodes < 400 MB" if that target covers the search index. The 160 MB ceiling stays as a guard. Escalated to the user to decide before Task 13 acceptance: (a) the 400 MB target covers only the Index arena, or (b) shrink further (e.g. smaller `Node`, or ≈ 15 B/node search postings) — cost if wrong: Task 13 fails or reinterprets the memory target.

## Findings and deferred minors

- Task 7 review 1 (c93dd7c..0793634): spec ❌ only for the reported R7.4(c) narrowing (accepted as R7.12); Important 1 → R7.17; Important 2 = R7.12. Minors 3 (IN_PACKAGE test), 4 (per-node Vec alloc), 5 (`.git` file → Git history), 6 (`/Users/.xxx` dot-entries not accounts), 8a (hard-coded 26) sent with fix round 1.
- Task 7: fix round 1/5 (6 addressed, 0 open — R7.17 user-space project zones, IN_PACKAGE test, no per-node Vec, `.git` file → Git history, `/Users/.x` not accounts, group-table length; commits 0237cc6..1e32562)
- Task 7: complete (commits c93dd7c..1e32562, review clean). Tests: classify 30; lib 61 + integration 15 pass as uid 1000; as root only the 3 known permission tests fail. apply on 5M nodes ≈ 0.9 s release (implementer's throwaway measurement, not committed).
- Task 7 re-review out-of-scope (deferred): `~/Library` user-space check and path rules are case-sensitive (`~/library` on case-insensitive APFS); any future Cloud folder rule inside `~/Library` also opens the project zone.
- Task 7: minor (deferred): `classify_path` alone says Temporary files for a project root in a temp dir while `apply` stores Projects (documented in its doc comment).
- Task 7: minor (deferred): Category 0 is Videos, so an unclassified node reads as Videos (R7.14).
- Task 7: minor (deferred): under `sudo` (`HOME=/var/root`) every `/Users/<name>` is Other accounts (R7.15) — the CLI (Task 12) should know.
- Task 7: minor (deferred): `apply_is_idempotent` repeats its snapshot closure; RED run showed 25 tests, final 26.
- Task 8 review 1 (e0fab51..f6401fd): spec ✅, quality Approved, no Critical/Important. Load-bearing controller ruling R8.8 (refuse targets containing protected things) + R8.10 + R8.11 and Minors 1 (decision-order assertions), 3 (isolate size check), 4 (isolate type check), 6 (document canonical-path precondition) sent as fix round 1.
- Task 8: minor (deferred): `recheck` follows symlinks in parent folders and does not compare `dev`; the action layer should recheck ancestors or use `openat(O_NOFOLLOW)`.
- Task 8: minor (deferred): `safety::apply` pre-order walk nearly duplicates `classify::apply_with_home`'s walk; a shared helper later (file boundaries prevented it here). The in-memory `Tree` test helper could move to testkit if Tasks 9/12 need it.
- Task 8: fix round 1/5 (7 addressed, 0 open — R8.8 containment refusal, R8.10, R8.11 running app, decision-order pins, isolated size/type rechecks, canonical-path doc; commits 105e35c..b898465)
- Task 8: complete (commits e0fab51..b898465, review clean). Tests: safety 36; lib 97 + integration 15 pass as uid 1000; root run fails only the 3 known permission tests.
- Task 8: minor (deferred): `plan_cleanup` walks descendants once per distinct target before dropping nested ones (O(nodes × nesting) for a folder plus many of its subfolders); skip walks under an accepted ancestor or process shallowest first. Not timed at 5M nodes.
- Task 8: minor (deferred): `contains_protected` calls `is_protected_in` per descendant, whose photoslibrary scan is O(path length).
- Task 8: minor (deferred): a non-bundled running executable (CLI, `target/debug/grain`) makes all its ancestor folders unplannable via R8.8(a)+R8.11 — broad for dev runs; consider protecting only the exe for non-bundles in the ancestor rule.
- Task 8: minor (deferred): the descendant walk ignores descendants' `flags::PROTECTED`/stored `Safety::Protected` (per R8.8 text); nothing sets the flag yet.
- Task 10 review 1 (eb75b64..d57d64f): spec ❌ only for fitting keeping the last pass (ambiguous; ruled R10.8); Important 1 → R10.8; Minors 2 (direct squarify/binary-split tests, a case where split wins), 3 (→ R10.9), 4a (assert aspect ≤ 3.6), 5 (document strip-takes-all-width) sent as fix round 1.
- Task 10: minor (deferred, plan gap): the pinned thresholds (100×58 before an 8 pt gutter) guarantee only 92×50 after it, below design §26's 90×56 label minimum height; the mockup clears it (min h 68.3). Raise h threshold to 64 if the UI needs the guarantee.
- Task 10: fix round 1/5 (6 addressed, 0 open — R10.8 best pass, direct squarify/split tests + split-wins case, R10.9 More placement, aspect assert, strip doc, report count; commits d9755b7..a846906)
- Task 10: complete (commits eb75b64..a846906, review clean). Tests: layout 30 + 1 ignored. Perf (release, best of 20, controller re-run): 5000×4000 → 1,934 blocks 1.04 ms; 5000×4400 → 2,000 blocks 0.95 ms (limit 4 ms). Mockup 17 categories: 13 blocks, min 97.7 × 100.5 after gutter, 2 fitting passes.
- Task 10: minor (deferred): `best_layout_keeps_squarified_on_a_tie` uses one item, where both layouts are identical (weak test).
- Task 11 review 1 (a73d085..53a78d6): spec ❌ (short-segment path queries ≈ 400 ms at 5M; memory; empty `ext:` dropped). Important 1–4 → R11.8–R11.10; Minors 5 (root `/` path bug), 6 (path + filter oracle cases), 7 (empty `ext:` stays text; document `tar.gz`), 8 (→ R11.9), 9 (`heap_bytes` `#[doc(hidden)]`), 10 (offset overflow) sent as fix round 1.
- Task 11: fix round 1/5 by a fresh Opus implementer (commit b15704d..a9c8026, a near-rewrite of search.rs: block-compressed postings, merged 2-byte prefix lists, directory-only scans for short path segments, cheap filter-only paths, realistic 5M gate, root `/` fix, path+filter oracle cases, empty `ext:` stays text, parallel build).
- Ruling: the scoped Opus re-review of Task 11 fix round 1 was skipped at the user's request — the final whole-branch Opus review reads search.rs and is told to give the rewrite extra attention; the controller re-ran every check itself — cost if wrong: a fix-round defect is found one step later, in the final review.
- Task 11: complete (commits a73d085..a9c8026). Controller verification: search 32 + 1 ignored; lib 159 + integration 15 pass as uid 1000; root run fails only the 3 known permission tests; clippy/fmt clean. 5M gate (release, 4 cores): SearchIndex 146.1 MB (29.2 B/node), build 2.45 s; per-class max: prefix-1 0.07 ms, prefix-2 0.02 ms, substring 0.15 ms, zero-hit common trigrams 1.0 ms, filter-only 1.4 ms, text+filter 7.5 ms, path short segments 9.6 ms, path long 6.7 ms, path flat folder 7.3 ms, path+filter 10.5 ms, root path 7.9 ms, adversarial 11.1 ms; all 342 runs p50 0.87 ms, p95 6.7 ms, max 11.1 ms (< 16 ms).
- Task 11 implementer concerns (deferred, for the final review): path speed depends on node-id layout (the scanner adds a folder's children in one run; results do not); memory depends on the name mix (long hashed names could exceed 32 B/node); `kind:` uses the categories present at build, so build after classify; every path query passes over all folders (1–3 ms at 360k folders); a 1-byte extension code can collide with a common one (slower, still correct); cost constants tuned on this generator and box.
- Final review (c4da031..b339e10, Opus): ready "with fixes"; no Critical. I1 → R8.12, I2 → R8.13, I3 → R11.12 (escalated to the user); M1–M4 (multi-chunk oracle, dead `dir_rank` fallback, byte-count doc + `\0`, R11.11) sent as the one fix wave; M5 (unverified entries for Tasks 10/11) done by the controller in docs; M6 (`safety::apply` per-node photoslibrary scan, untimed) deferred to Task 13 timing. The reviewer's probe (300k nodes, 5 build chunks, both id layouts, 1 vs 4 threads, 96 queries × 3 limits) matched the oracle exactly. All other deferred minors triaged "keep deferred"; for Task 12: pipeline order scan → classify::apply → safety::apply → SearchIndex::build, and detect `sudo` (`SUDO_USER`) so the user's home is not Other accounts. For M2 actions: recheck must not follow parent symlinks; a non-bundled exe must not block its ancestors. Before the UI milestone: decide the 92×50 vs 90×56 label minimum.
- Final fix wave (30a87c5..edec768, Opus): 6/6 addressed, re-review (Opus) clean, no new breakage. Implementer concerns judged Minor/none: a folder holding only a Managed item is not refused for that reason (its parents `/`, `/System/Library`, `/private/var` already are); a path query naming an unranked hard-link folder finds nothing (scans never flag folders HARDLINK_DUP); Other accounts/macOS precede Managed (correct).
- Final controller verification at edec768: lib 164 + 2 ignored and integration 15 pass as uid 1000; root run fails only the 3 known permission tests; clippy/fmt clean; module tests classify 31, safety 38, layout 30 + 1 ignored, search 35 + 1 ignored. Release: layout 2,000 blocks 0.88 ms (1,934 blocks 0.83 ms); search 5M names: SearchIndex 146.1 MB, build 2.08 s, all 342 runs p50 0.82 ms, p95 5.3 ms, max 11.8 ms.
- Task 7: spec gap (not in brief): spec §2.1 "magic bytes" rule step and owner attribution by container/bundle id are not implemented in M1 classify.
