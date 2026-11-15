# Grain Stage 3c: Duplicates and your category rules — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Grain finds exact duplicate files and folders (and look-alike projects) in the user's areas in the background after each scan, shows them on a new Duplicates screen with a sensible keeper and safe Move to Trash, and lets the user add category rules in a new Settings › Categories tab that change where bytes are shown, never what is safe.

**Architecture:**
- **Core:** a new `grain-core::dupes` module, pure and testable: `hash` (BLAKE3, partial + full), `cache` (persistent hash cache), `scope` (which nodes are candidates), `find` (the size → partial → full pipeline), `folders`, `projects`, `keep` (keeper, ticks, group keys), `plan` (the pre-trash checks). Category rules live in `grain-core::classify::user_rules`; `Node.category` / `Node.group` become the **shown** values and a side array keeps the **built-in** values that every decision reads.
- **Bridge:** `grain-ffi` gains `ffi/src/dupes.rs` (the background runner per generation, the page, keeper/strategy calls, the plan) and `ffi/src/categories.rs` (rules, preview, Other report). Duplicate copies with unknown sensitivity join 3b's `needs_content` queue.
- **App:** `Reclaim/Duplicates*` (screen, model, inspector), a Duplicates sidebar row, `Settings/CategoriesSettingsView`, and the Scanning minimum-size row. The existing `RelevanceScheduler` also reads duplicate copies.

**Tech Stack:** Rust 1.99, new crate `blake3 = "1"` (the only new crate); Swift 6 / SwiftUI, Swift Testing, SwiftPM (no Xcode); UniFFI `=0.28.3`.

**Spec:** `docs/superpowers/specs/2026-11-15-m3c-duplicates-categories-design.md` (binding; § numbers below refer to it). Builds on the 3a/3b code: `totals`, `overrides`, `safety`, `classify`, `relevance`, `ffi/src/{reclaim,relevance,trash}.rs`, `ReclaimModel`, `TrashService`, `RelevanceScheduler`, the mockup's `drawDupes` / `dupInsp`.

## Global Constraints

- **Branch:** `m3c-duplicates-categories` (cut from `main` at 92101af; the spec is committed there). Commit after every task; every message ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never touch `main`.
- **Shell:** `source ~/.cargo/env` first; `ls` → `/bin/ls`; no `timeout`, wrap long runs in `perl -e 'alarm N; exec @ARGV' …`. Spotlight/mdfind need `dangerouslyDisableSandbox`.
- **Tests:** `make test`, `make lint`, `scripts/ui-audit.sh`. Swift tests never await without a deadline. No test reads or cleans the real home except tests gated by `GRAIN_REAL_DISK=1`, which only read.
- **Offline app; no unsafe outside `scripts/unsafe-lint.sh`'s four files.** Low-priority I/O comes from running the hashing threads at background QoS (macOS throttles their disk I/O); add `Qos::background()` beside `utility()` in `core/src/qos.rs`. No new unsafe.
- **Values (verbatim from the spec):**
  - Minimum size choices: 1 MB / 10 MB / 100 MB (decimal: 1,000,000 · 10,000,000 · 100,000,000 bytes); default 1 MB.
  - Partial hash: the first and last 16 KiB (16,384 bytes each; the whole file when ≤ 32 KiB).
  - At most 4 concurrent reads.
  - Keeper order: protected → filed (user-made folder) or project source → Documents, Pictures, Movies, Music, iCloud Drive → Desktop → Downloads, temporary folders, the screenshot folder; ties: oldest birth time, then shortest path.
  - Strategies: Recommended · Newest · Oldest · Shortest path.
  - Not now = 30 days. Similar projects: ≥ 80 % of source files identical (or shared git root commit / remote). At most 64 user sub-groups. Reclassify < 1 s at 2.66M nodes. Preview updates within ~200 ms.
- **Scope (§A1):** home, `/Users/Shared`, whole `.app` copies in `/Applications`. Out: everything else, managed nodes, inside packages, `~/Library`, hidden components, other users, project dependency/build/git parts, dataless, the Trash, user exclusions, zero-byte files, `HARDLINK_DUP`. Protected copies only ever as keepers.
- **Anti-goals (§2), enforced by tests:** never remove the last copy (including after a keeper changed); names/sizes never decide; never act inside packages, deps/build/`.git`, `~/Library` or protected paths; clones and hard links never counted as freed when they aren't; a sensitive, `maybe`, unread or unreadable copy's group is never ticked by default; a category rule changes no safety, junk, suggestion or System Data result.
- **Copy (verbatim):** "Duplicates" · "Checking for duplicates… N %" · "Couldn't read N files" · "Checking whether these are personal…" · "Holds personal files — tick the copies you want to remove" · "Keeps" · "Move N copies to Trash" · "Frees X" · "N of M ticked" · "The copy Grain was keeping changed — checked again" · "frees X of Y: clones share their space" · "No duplicates left" · "Grain checks again after every scan." · "How duplicates are found" · steps "Same size" / "Same start and end" / "Same content" (mockup `dupInsp` text) · sections "Files", "Folders", "Similar projects", "Clones" · "Check duplicates for files over" · "Your rules" · "Moves X · N files — A from Other, B from Documents" · "What's still in Other" · "Other: P % · X" · "Put in…" · "Built-in categories" · rule kinds "Folder is", "Extension is", "Name contains".

## Review Focus

1. **A copy changes, moves or is deleted between the check and the trash** (keeper or target): the group is skipped with its reason and nothing is lost: Task 5 (`plan_skips_a_group_whose_keeper_changed`, `..._vanished`) and Task 12 (`keeperChangedShowsTheReason`).
2. **A group with no removable copy** (every copy protected, or all but one excluded): never shown, never in a total: Task 5 (`groups_without_a_removable_copy_are_dropped`).
3. **Huge files and big same-size clusters** (a 40 GB video; 10,000 files of exactly 1,048,576 bytes): hashing streams in fixed buffers, partial hashes split clusters first, and cancel stops within one file read: Task 3 (`hashing_streams_without_loading_the_file`, `cancel_stops_between_files`, `big_same_size_cluster_splits_on_partials`).
4. **Rule paths written oddly** (`~/Work/`, `/Users/me/work` on a case-insensitive volume, a folder that no longer exists, an extension typed as `.MOV`): normalised and matched like the file system does; a missing folder moves 0 bytes and stays listed: Task 7 (`rule_paths_normalise_tilde_slash_and_case`, `extension_rules_ignore_dot_and_case`, `a_missing_folder_rule_moves_nothing`).
5. **A rescan or FSEvents change while a check runs:** results built over an old generation are never shown against the new index (node ids differ); the check restarts: Task 9 (`a_new_generation_cancels_and_restarts_the_check`, `stale_results_are_never_served`).

---

## Engine (grain-core)

### Task 1: Hashing and the hash cache

**Files:**
- Create: `core/src/dupes/mod.rs`, `core/src/dupes/hash.rs`, `core/src/dupes/cache.rs`
- Modify: `core/src/lib.rs` (`pub mod dupes;`), `core/Cargo.toml` + workspace `Cargo.toml` (`blake3 = "1"`), `core/src/qos.rs` (`Qos::background()`)

**Interfaces:**
- Produces:
  - `type Digest = [u8; 32]`
  - `partial_hash(path: &Path, size: u64) -> io::Result<Digest>`: BLAKE3 over the first and last 16,384 bytes (whole file when `size <= 32_768`), plus `size` mixed in.
  - `full_hash(path: &Path, cancel: &CancelToken) -> io::Result<Option<Digest>>`: streamed in 1 MiB buffers; `Ok(None)` when cancelled. Opens with `O_NOFOLLOW`; a symlink is an error.
  - `CacheKey { dev: u64, inode: u64, size: u64, mtime: i64 }`; `HashCache::load(dir: &Path) -> (HashCache, Option<String> /* notice */)`, `get(&self, k: &CacheKey) -> Option<(Digest, Option<Digest>)>` (partial, full), `put_partial`, `put_full`, `retain(&mut self, live: impl Fn(&CacheKey) -> bool)`, `save(&self) -> Result<()>`.
  - File `dupes-hashes.v1.bin` in the support dir: versioned, zstd + bincode like `store`, temp-then-rename, mode `0o600`, keys and digests only (no paths). Bad or wrong-version file → moved aside to `.bad`, empty cache, notice.

- [ ] **Step 1: Write the failing tests** (in `hash.rs` / `cache.rs`, using `testkit::Fixture`):
  - `same_bytes_same_digests`, `different_middle_same_partial_different_full` (two 100 KB files equal in the first and last 16 KiB)
  - `small_file_partial_covers_whole_file`
  - `hashing_streams_without_loading_the_file` (Review Focus 3: a 64 MB sparse file hashes with peak heap growth < 4 MB, measured with the testkit allocator counter if present, else by asserting the buffer size constant is 1 MiB and the function never calls `fs::read`)
  - `full_hash_refuses_a_symlink`, `full_hash_returns_none_when_cancelled`
  - `cache_round_trip`, `a_changed_mtime_is_a_miss`, `cache_file_is_0600_and_holds_no_paths` (saved bytes don't contain the fixture's folder name), `a_bad_cache_is_moved_aside`
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit dupes::`. Expected: FAIL (no module).
- [ ] **Step 3: Implement.** Add `blake3` (fetching it needs the network once; if the fetch fails, stop and report).
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): duplicate hashing and hash cache`.

### Task 2: Candidates and scope

**Files:**
- Create: `core/src/dupes/scope.rs`

**Interfaces:**
- Consumes: `Index`, `flags`, `classify::ProjectPart` (`Node.part`), `safety::Safety`, `classify::home_from_env`.
- Produces:
  - `DupeScope { home: String, min_size: u64, excluded: Vec<PathBuf>, screenshot_dir: Option<String> }`
  - `Role { Candidate, KeeperOnly }`
  - `candidates(index: &Index, scope: &DupeScope) -> Vec<(NodeId, Role)>`: files with `allocated > 0`, `logical >= min_size`, under home, `/Users/Shared` or `/Applications` (only via `.app` packages, which Task 4 handles; files inside packages are never returned). Excluded per Global Constraints. A protected file in scope → `KeeperOnly`.
  - `place_rank(index: &Index, id: NodeId, scope: &DupeScope) -> u8`: 0 protected, 1 filed or project source, 2 Documents/Pictures/Movies/Music/iCloud Drive (`~/Library/Mobile Documents/com~apple~CloudDocs`), 3 Desktop, 4 Downloads, temp folders, the screenshot folder; "filed" = parent folder is not home, not a standard folder, not the screenshot folder, not Downloads (3b's rule; reuse `relevance::kind::Scope::is_filed` logic if it can take an `Index` path, else mirror it).
- [ ] **Step 1: Write the failing tests:** `only_user_areas_are_candidates` (a file under `/opt/homebrew`-like fixture root path and `/Library` → none), `library_hidden_packages_deps_git_dataless_trash_excluded`, `project_source_is_in_scope`, `min_size_is_inclusive` (exactly 1,000,000 bytes → candidate; 999,999 → not), `hard_link_second_sighting_is_skipped`, `protected_is_keeper_only`, `user_exclusions_apply`, `place_rank_order` (one file per rank).
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit dupes::scope`. Expected: FAIL.
- [ ] **Step 3: Implement.** Fixture paths: tests build the tree under a fake home via `testkit` and pass `home` explicitly (never read `$HOME`).
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): duplicate candidates and scope`.

### Task 3: The file pipeline

**Files:**
- Create: `core/src/dupes/find.rs`

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces:
  - `FileGroup { digest: Digest, size: u64, copies: Vec<NodeId>, keeper_only: Vec<NodeId>, clone_like: bool }`. `clone_like` = the removable copies' summed `private` is < 50 % of their summed `allocated` (APFS clones; the index keeps only the `CLONE` flag and `private`, not clone ids).
  - `FindProgress { done_bytes: u64, total_bytes: u64, groups: u32, unreadable: u32 }`
  - `find_files(index: &Index, cands: &[(NodeId, Role)], path_of: &dyn Fn(NodeId) -> PathBuf, dev: u64, cache: &mut HashCache, cancel: &CancelToken, progress: &dyn Fn(FindProgress)) -> FindResult`; `FindResult { groups: Vec<FileGroup>, unreadable: u32, cancelled: bool }`.
  - Steps: bucket by `logical` size; drop buckets of one candidate (a `KeeperOnly` alone never forms a group); partial hashes for every file in remaining buckets (cache first), regroup; full hashes for collisions; a group needs ≥ 2 distinct (dev, inode) and ≥ 1 `Candidate`. Reads run on a pool of 4 threads at `Qos::background()`. Unreadable files count once and drop out.
- [ ] **Step 1: Write the failing tests:** `identical_files_group`, `same_size_different_content_never_group`, `same_partials_different_middle_never_group`, `hard_links_are_one_file`, `keeper_only_alone_forms_no_group`, `keeper_only_joins_a_group`, `clones_are_clone_like` (on APFS via `cp -c` when the fixture volume supports clones, else construct nodes with `private = 0` and the `CLONE` flag), `unreadable_files_are_counted_and_dropped` (chmod 000), `cache_hits_skip_reads` (second run with a read counter reads 0 files), `cancel_stops_between_files` (Review Focus 3), `big_same_size_cluster_splits_on_partials` (10,000 × 1,048,576-byte files differing in the first byte: no full hash is computed; scale down to 2,000 files in debug builds), `progress_reaches_total`.
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit dupes::find`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): duplicate file pipeline`.

### Task 4: Duplicate folders and similar projects

**Files:**
- Create: `core/src/dupes/folders.rs`, `core/src/dupes/projects.rs`

**Interfaces:**
- Consumes: Tasks 1–3; `usage::git` (read `.git` without a process: root commit, remote URL, last commit time).
- Produces:
  - `FolderGroup { fingerprint: Digest, bytes: u64, copies: Vec<NodeId> /* folders */, keeper_only: Vec<NodeId> }`
  - `find_folders(index, scope, path_of, dev, cache, cancel) -> Vec<FolderGroup>`: folders (and `.app` packages under `/Applications` or home) with ≥ 2 files and `allocated >= min_size`. Pre-match on `(total logical bytes, file count, sorted relative names)` over **everything** inside (hidden, `.git`, deps, small files included); only colliding sets are hashed (full hash of every file, cache used). Outermost pairs only: a folder inside a folder already in a group is not reported, and file groups whose every copy lies inside reported folder copies are removed from Task 3's result (`subtract_folder_members(files: &mut Vec<FileGroup>, folders: &[FolderGroup], index)`).
  - `SimilarProjects { folders: Vec<NodeId>, newest: NodeId, reason: SimilarReason }`, `SimilarReason { RootCommit, Remote, SourceOverlap(u8 /* percent */) }`
  - `find_similar_projects(index, scope, file_groups: &[FileGroup]) -> Vec<SimilarProjects>`: sibling project roots (same parent) where one name equals the other plus a suffix starting with `-`, `_`, ` ` or `.`; and shared root commit, or shared remote, or ≥ 80 % of the shorter project's source files (by count) in shared file groups or with equal (relative path, size, partial hash). `newest` = latest last-commit time, else latest mtime. Pairs that are already a `FolderGroup` are not repeated.
- [ ] **Step 1: Write the failing tests:** `identical_trees_are_a_folder_group`, `a_different_dot_git_breaks_the_match` (same source, one extra commit object → no group), `hidden_and_small_files_count`, `outermost_only_and_files_not_repeated`, `app_copies_compare_whole`, `similar_by_root_commit`, `similar_by_remote`, `similar_by_80_percent_source` (79 % → no), `suffix_rule` (`blog`/`blog-project` yes, `blog`/`myblog` no), `similar_projects_never_overlap_folder_groups`.
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit dupes::folders dupes::projects`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): duplicate folders and similar projects`.

### Task 5: Keeper, ticks, group overrides and the plan checks

**Files:**
- Create: `core/src/dupes/keep.rs`, `core/src/dupes/plan.rs`
- Modify: `core/src/overrides.rs` (a `duplicates` section), `core/tests/suggest_rules.rs` (extend `one_file_in_two_findings_counts_once_in_combined`)

**Interfaces:**
- Consumes: Tasks 2–4; `Overrides`; `totals::of`.
- Produces:
  - `Strategy { Recommended, Newest, Oldest, ShortestPath }`
  - `CopyPersonal { No, Personal, Unread, Unreadable }` (the FFI maps 3b's `Sensitivity`: `No` → No; `Maybe`/`Sensitive` → Personal; none yet → Unread; content `readable = false` → Unreadable)
  - `GroupKey(String)`: hex of BLAKE3 over the sorted member list of `(path, inode)`; `group_key(index, members: &[NodeId]) -> GroupKey`
  - `Group { key: GroupKey, kind: GroupKind /* File, Folder, Clone */, members: Vec<NodeId>, keeper: NodeId, ticked: Vec<NodeId>, personal: PersonalState /* Clear, Checking, Personal */ }`
  - `arrange(index, scope, files: Vec<FileGroup>, folders: Vec<FolderGroup>, strategy: Strategy, ov: &Overrides, personal: &dyn Fn(NodeId) -> CopyPersonal) -> Vec<Group>`: keeper = override if set and still a member, else by strategy (Recommended uses `place_rank`, then oldest birth time — use `mtime` when the index has no birth time — then shortest path); a `KeeperOnly` member always wins as keeper. Ticks = every non-keeper `Candidate` unless the group is `clone_like`, or any member is `Personal`/`Unreadable` (→ `Personal`) or `Unread` (→ `Checking`). Hidden groups (Keep, or Not now within 30 days) are left out; groups with no removable copy are dropped.
  - `Overrides`: `keep_group(&GroupKey)`, `not_now_group(&GroupKey)`, `set_keeper(&GroupKey, path: &str, inode: u64)`, `group_hidden(&GroupKey) -> bool`, `keeper_for(&GroupKey) -> Option<(String, u64)>`; saved in `overrides.json` under `"duplicates"`, never touching per-item `keep` entries. Older files without the section load as empty.
  - `duplicates_total(index, groups: &[Group]) -> Totals`: `totals::of` over every non-keeper `Candidate` member of every File/Folder/Clone group, ticked or not (spec §A3).
  - `check_plan(index, groups: &[Group], targets: &[NodeId], stat: &dyn Fn(NodeId) -> Option<(u64 /* inode */, u64 /* size */, i64 /* mtime */)>) -> DupePlanCheck`; `DupePlanCheck { allowed: Vec<NodeId>, skipped: Vec<(GroupKey, SkipReason)> }`; `SkipReason { KeeperTargeted, KeeperChanged, KeeperGone, TargetChanged, WholeGroup, NotAMember }`. `stat` is the on-disk check (the FFI passes `lstat`); a group whose keeper fails skips all its targets.
- [ ] **Step 1: Write the failing tests:**
  - `recommended_keeps_the_home_copy` (Documents vs Downloads → Documents), `ties_go_to_oldest_then_shortest`, `strategies_pick_newest_oldest_shortest`, `keeper_only_always_keeps`, `a_keeper_override_survives_until_the_group_changes`
  - `personal_or_unreadable_copy_unticks_the_group`, `unread_copy_shows_checking_unticked`, `clone_groups_are_never_ticked`
  - `group_keep_hides_only_the_group` (the same files' per-item overrides stay empty; `Overrides::is_hidden` on each member → false), `a_new_copy_makes_a_new_group`, `not_now_is_30_days`
  - `groups_without_a_removable_copy_are_dropped` (Review Focus 2)
  - `plan_refuses_the_keeper_and_whole_groups`, `plan_skips_a_group_whose_keeper_changed`, `plan_skips_a_group_whose_keeper_vanished`, `plan_skips_a_changed_target_only` (Review Focus 1)
  - `duplicates_total_counts_unticked_extras_and_clone_private_bytes_only`
  - extended `one_file_in_two_findings_counts_once_in_combined`: one file that is a junk finding, a smart suggestion and a duplicate extra counts once in the combined total.
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit dupes:: overrides && cargo test -p grain-core --features testkit --test suggest_rules`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): duplicate keeper, ticks, group overrides and plan checks`.

### Task 6: `grain dupes`

**Files:**
- Modify: `cli/src/main.rs`, `cli/src/output.rs`; Create: `cli/tests/dupes.rs` (or extend the existing CLI test file)

**Interfaces:**
- Consumes: Tasks 1–5. `dupes::run(index, scope, cache, cancel, progress) -> DupeReport` — add this one-call wrapper in `core/src/dupes/mod.rs` (files → folders → subtract → similar projects → arrange with `Strategy::Recommended`, empty overrides, and a `personal` callback). The CLI passes `CopyPersonal::No` for every copy and prints the note "personal-file check runs in the app". The app's runner (Task 9) passes real states. The runner also saves the hash cache after each run, keeping only live keys.
- Produces: `grain dupes [<path>] [--min-size 1mb|10mb|100mb] [--json]` on the latest snapshot (or a path, like `categories`); human output lists groups by reclaimable, with keeper marked `keeps`; JSON has `groups[{kind, bytes_each, copies[{path, keeps}], frees}]`, `similar_projects`, `unreadable`, `total_reclaimable`.
- [ ] **Step 1: Write the failing test:** `dupes_json_lists_a_fixture_group_with_one_keeper`.
- [ ] **Step 2: Run** `cargo test -p grain-cli dupes`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same, then on this Mac (read-only): `perl -e 'alarm 1800; exec @ARGV' cargo run --release -p grain-cli -- dupes --json > /dev/null` twice; print both wall times (cold, warm cache). Expected: PASS; record both times in the ledger.
- [ ] **Step 5: Commit** `feat(cli): grain dupes`.

### Task 7: User category rules and the built-in side array

**Files:**
- Create: `core/src/classify/user_rules.rs`
- Modify: `core/src/classify/mod.rs` (`pub mod user_rules;`, `group_name` covers user ids), `core/src/index/mod.rs` (built-in side array), the decision readers: `core/src/safety.rs`, `core/src/junk/matchers.rs`, `core/src/relevance/{features,kind,synthetic,noise,ids,sensitive}.rs`, `core/src/accounting/{mod,system_data}.rs` — every read of `node.category` / `node.group` that decides something switches to `index.builtin_category(id)` / `index.builtin_group(id)`

**Interfaces:**
- Produces:
  - `RuleMatch { FolderIs(String), ExtensionIs(Vec<String>), NameContains(String) }`; `UserRule { id: String, matcher: RuleMatch, target: Category, subgroup: Option<String> }`; `UserRules { version: u32, rules: Vec<UserRule> }`
  - `UserRules::load(dir) -> (UserRules, Option<String>)`, `save(&self, dir) -> Result<()>`: `category-rules.json`, mode 0600, temp-then-rename; broken → `.broken`, empty, notice.
  - `allowed_target(c: Category) -> bool` (false for MacOS, SystemInternals, OtherAccounts, Unattributed)
  - `apply_overlay(index: &mut Index, rules: &UserRules, home: Option<&str>) -> OverlayStats`: first restores built-in values from the side array (or creates it on first use), then sets `Node.category` / `Node.group` (shown) for matched nodes. Specificity: FolderIs (deepest first) → NameContains → ExtensionIs → list order. A folder match covers its subtree; ExtensionIs on a package moves it whole; inside packages and projects only FolderIs on or above the package/project root applies. Unmovable: built-in MacOS/SystemInternals/OtherAccounts/Unattributed and `Safety::Protected`. Then rebuilds the folder rollups the lens and `category_totals` read.
  - `Index::builtin_category(id) -> u8`, `Index::builtin_group(id) -> u8` (side array when present, else the node's own); the side array is never saved: snapshots store built-in values (save writes from the side array when present), and the overlay is applied after every load and every `classify::apply` / `apply_subtree` (this replaces the spec's "hash in the snapshot" with the same outcome: a snapshot never carries user rules).
  - User sub-group ids: from `rules::GROUPS.len()` up to that + 63, names in `OverlayStats.subgroups: Vec<String>` and readable through `classify::group_name`; a 65th distinct name → that rule saves without a sub-group and the save reports it.
- [ ] **Step 1: Write the failing tests:**
  - `folder_rule_moves_the_subtree`, `name_contains_folder_moves_its_files`, `extension_rule_on_a_package_moves_it_whole`, `specificity_order` (a deeper folder beats a shallower one; folder beats name beats extension; list order breaks ties)
  - `unmovable_categories_and_protected_stay`, `inside_projects_only_folder_rules_on_the_root`
  - `rules_change_no_decision` (a rule moving a caches folder into Documents: every node's safety, every junk finding, every smart finding on the 3b synthetic fixture, and the System Data total are equal before and after)
  - `snapshot_round_trip_stores_builtin_values` (save with an overlay, load without rules → built-in categories)
  - `rule_paths_normalise_tilde_slash_and_case`, `extension_rules_ignore_dot_and_case`, `a_missing_folder_rule_moves_nothing` (Review Focus 4)
  - `sixty_fifth_subgroup_is_refused`, `a_broken_rules_file_is_set_aside`
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit classify::user_rules && cargo test -p grain-core --features testkit`. Expected: FAIL (new tests), existing tests still green.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): user category rules shown over built-in decisions`.

### Task 8: Rule preview, the Other report and the reclassify budget

**Files:**
- Modify: `core/src/classify/user_rules.rs`; `ffi/tests/level_load.rs` (budget, real disk)

**Interfaces:**
- Consumes: Task 7.
- Produces:
  - `preview(index: &Index, rules: &UserRules, candidate: &UserRule) -> Preview`; `Preview { bytes: u64, files: u32, from: Vec<(Category, u64)> /* largest first */ }`. Computed over the index with `candidate` inserted in its specificity place, without changing the index. Equal to what `apply_overlay` would move (tested).
  - `other_report(index: &Index, limit: u32 /* 20 */) -> OtherReport`; `OtherReport { other_bytes: u64, used_bytes: u64, folders: Vec<(NodeId, u64)>, extensions: Vec<(String, u64)> }`: shown-Other bytes; the biggest folders whose own Other bytes are largest (a folder is listed only if no listed ancestor already holds ≥ 90 % of its Other bytes); top extensions by Other bytes.
- [ ] **Step 1: Write the failing tests:** `preview_equals_apply`, `preview_lists_sources_largest_first`, `other_report_lists_folders_without_nesting_repeats`, `other_report_extensions`, and in `level_load.rs` with `GRAIN_REAL_DISK=1`: `reclassify_budget` (apply a 3-rule set on the real snapshot ≤ 1,000 ms; preview ≤ 200 ms; prints both).
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit classify::user_rules`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same and `GRAIN_REAL_DISK=1 cargo test -p grain-ffi --features test-hooks --release --test level_load reclassify_budget -- --nocapture`. Expected: PASS within budget.
- [ ] **Step 5: Commit** `feat(core): rule preview and the Other report`.

---

## Bridge (grain-ffi)

### Task 9: Duplicates over FFI

**Files:**
- Create: `ffi/src/dupes.rs`, `ffi/tests/dupes.rs`
- Modify: `ffi/src/engine.rs` (`Shared.dupes: DupesShared`; `Loaded.dupes: Mutex<Option<Arc<DupesState>>>`), `ffi/src/trash.rs` (after install / content change, start the check), `ffi/src/relevance.rs` (`needs_content` appends duplicate copies whose sensitivity is unread, after smart's own; those get a stub `FileFeatures` with empty usage and meta), `ffi/src/reclaim.rs` (`SuggestionsPage.duplicates: TotalsRec` for the sidebar, and duplicates in combined totals), `ffi/src/types.rs`, `ffi/src/lib.rs`

**Interfaces:**
- Produces (UniFFI):
  - `DupesStatus { checking: bool, percent: u8, unreadable: u32, stamp: u64 }`; `Engine::dupes_status() -> DupesStatus`. `stamp` moves whenever groups change (new results, personal checks landing, overrides).
  - `DupesPage { groups: Vec<DupeGroupRow>, similar: Vec<SimilarProjectsRow>, totals: TotalsRec, status: DupesStatus }`; `DupeGroupRow { key: String, kind: DupeKindRec /* File, Folder, Clone */, name: String, bytes_each: u64, copies: Vec<DupeCopy>, frees: u64, personal: PersonalRec /* Clear, Checking, Personal */, category: u8 }`; `DupeCopy { node: NodeRef, path: String, keeps: bool, ticked: bool, can_remove: bool, modified: i64 }`; `SimilarProjectsRow { key: String, folders: Vec<DupeCopy>, newest_path: String, reason: String }`. `Engine::duplicates() -> DupesPage` (sorted by `frees`, Similar last).
  - `Engine::set_dupe_strategy(s: DupeStrategyRec)` (all groups; stored in overrides), `Engine::set_keeper(group: String, node: NodeRef)`, `Engine::keep_group(group: String)`, `Engine::not_now_group(group: String)`, `Engine::set_dupes_min_size(bytes: u64)` (one of the three values, else `Invalid`; restarts the check).
  - `Engine::plan_duplicates(targets: Vec<NodeRef>) -> DupePlan`; `DupePlan { trash: TrashPlan, skipped: Vec<DupeSkip> }`, `DupeSkip { group: String, reason: String /* copy */ }`. Runs `check_plan` with `lstat`, then `plan_trash` over `allowed`. Reasons: KeeperChanged/KeeperGone → "The copy Grain was keeping changed — checked again".
  - The runner: on each new generation or content version, cancel the old check and run `dupes::run` on a `grain-dupes` thread at background QoS, holding the content read lock only to collect candidates and paths (never while reading files); results carry their generation and are dropped if the generation moved (Review Focus 5). Personal states come from the 3b feature store at page time.
- [ ] **Step 1: Write the failing tests** (fixture engine): `duplicates_page_has_one_keeper_per_group`, `status_reports_progress_then_done`, `unread_copies_are_requested_by_needs_content_and_untick_until_read`, `personal_copy_keeps_the_group_unticked`, `strategy_and_keeper_change_the_page_and_stamp`, `keep_group_hides_it_but_not_from_suggestions`, `plan_duplicates_skips_a_changed_keeper`, `duplicates_join_combined_totals_once`, `a_new_generation_cancels_and_restarts_the_check`, `stale_results_are_never_served` (Review Focus 5), `min_size_rejects_other_values`.
- [ ] **Step 2: Run** `cargo test -p grain-ffi --features test-hooks --test dupes`. Expected: FAIL.
- [ ] **Step 3: Implement**, then `make ffi`.
- [ ] **Step 4: Run** `cargo test -p grain-ffi --features test-hooks && make lint && make perf`. Expected: PASS; existing budgets unchanged (`suggestions()` still within its budget with duplicates in combined totals).
- [ ] **Step 5: Commit** `feat(ffi): duplicates runner, page, keeper and plan`.

### Task 10: Category rules over FFI

**Files:**
- Create: `ffi/src/categories.rs`, `ffi/tests/categories.rs`
- Modify: `ffi/src/engine.rs` (`Shared.user_rules: Mutex<UserRules>`, loaded at `Engine::new`; overlay applied in `install` and after subtree reclassify), `ffi/src/types.rs`, `ffi/src/lib.rs`

**Interfaces:**
- Produces (UniFFI):
  - `CategoryRuleRec { id: String, kind: RuleKindRec /* FolderIs, ExtensionIs, NameContains */, value: String /* extensions comma-separated */, target: u8, subgroup: Option<String>, moves: u64 }`
  - `Engine::category_rules() -> CategoryRulesPage`; `CategoryRulesPage { rules: Vec<CategoryRuleRec>, notice: Option<String>, targets: Vec<u8> /* allowed */ }`
  - `Engine::set_category_rules(rules: Vec<CategoryRuleRec>) -> Result<CategoryRulesPage>`: validates, saves, re-applies the overlay on the live index (write lock), clears map/projection caches and `reclaim` caches that read shown categories, bumps the generation-local content version so open screens reload.
  - `Engine::preview_rule(rule: CategoryRuleRec) -> RulePreviewRec { bytes: u64, files: u32, from: Vec<CategoryBytes> }`
  - `Engine::other_report() -> OtherReportRec { other_bytes: u64, used_bytes: u64, folders: Vec<OtherFolder { node: NodeRef, path: String, bytes: u64 }>, extensions: Vec<OtherExt { ext: String, bytes: u64 }> }`
- [ ] **Step 1: Write the failing tests:** `set_rules_moves_bytes_in_the_map_and_sidebar_totals`, `rules_survive_a_restart`, `preview_matches_after_save`, `other_report_shrinks_after_put_in`, `invalid_target_is_refused`, `rules_change_no_suggestion_or_junk_row`.
- [ ] **Step 2: Run** `cargo test -p grain-ffi --features test-hooks --test categories`. Expected: FAIL.
- [ ] **Step 3: Implement**, then `make ffi`.
- [ ] **Step 4: Run** `cargo test -p grain-ffi --features test-hooks && make lint`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(ffi): category rules, preview and Other report`.

---

## App (SwiftUI)

### Task 11: Engine API and fake engine

**Files:**
- Modify: `app/Sources/Grain/Engine/EngineAPI.swift`, `EngineClient.swift` (duplicates and category calls on the existing reclaim queue; `preview_rule` cancels a superseded call), `app/Tests/GrainTests/Support/FakeEngine.swift`

**Interfaces:**
- Produces: async wrappers for every Task 9–10 call; FakeEngine handlers for each.
- [ ] **Step 1:** Write `EngineClientTests.dupesAndCategoryCallsReachTheEngine` and `previewKeepsOnlyTheLatest`; confirm they fail.
- [ ] **Step 2:** Implement until `scripts/swift-test.sh --package-path app --filter EngineClientTests` passes.
- [ ] **Step 3: Commit** `feat(app): duplicates and category engine API`.

### Task 12: The Duplicates screen

**Files:**
- Create: `app/Sources/Grain/Reclaim/DuplicatesModel.swift`, `DuplicatesView.swift`, `DuplicatesInspector.swift`, `app/Tests/GrainTests/DuplicatesTests.swift`
- Modify: `Sidebar/SidebarModel.swift` (`case duplicates` between `suggestions` and `junk`, symbol `doc.on.doc`, value = `page.duplicates.reclaimable`, spinner while `checking`), `SidebarView.swift`, the content switch that maps sidebar items to screens, `Relevance/RelevanceScheduler.swift` (also restarts pass 2 when `dupes_status().stamp` moves while checking), `Debug/FixtureBuilder.swift` (a duplicate group)

**Interfaces:**
- Consumes: Task 11; `TrashService` (verify → trash → `record_trashed` → Undo toast), `ConfirmSheet` (> 10 GB), `ReclaimHeader`, `PlaceholderRows`.
- Produces: `@MainActor @Observable final class DuplicatesModel { page: DupesPage?; selection: String?; func reload(); func toggle(_ copy: NodeRef); func makeKeeper(_ copy: NodeRef, in group: String); func setStrategy(_ s: DupeStrategyRec); func keep(_ group: String); func notNow(_ group: String); func trashTicked() async }`. It polls `dupes_status()` while checking (deadline-bound, 1 s) and reloads on stamp change.
- Layout (mockup `drawDupes`): group list on the left (name, `bytes_each × copies`, where they live), copies on the right with "Keeps" on the keeper and checkboxes on the rest; header strategy menu; sections Files, Folders, Similar projects, Clones; Clones collapsed with "frees X of Y: clones share their space"; personal groups show their line; footer "N of M ticked · Frees X" and "Move N copies to Trash". Inspector: donut by category (reclaimable), "Largest groups", "How duplicates are found". Empty state and placeholders as in the Copy list. Rows carry `accessibilityIdentifier` = group key.
- [ ] **Step 1: Write the failing tests:** `sidebarHasDuplicatesBetweenSuggestionsAndJunk`, `sidebarShowsCheckingThenTotal`, `keeperIsMarkedAndNeverTickable`, `clickingACopyMakesItTheKeeper`, `personalGroupsShowTheLineAndStartUnticked`, `footerCountsTickedAndFrees`, `trashGoesThroughPlanDuplicatesAndTrashService`, `keeperChangedShowsTheReason` (Review Focus 1), `bigTrashShowsTheConfirmSheet`, `emptyStateWhenNoGroups`, `clonesStartCollapsed`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter 'DuplicatesTests|SidebarModelTests|RelevanceSchedulerTests'`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): Duplicates screen`.

### Task 13: Settings › Categories and the minimum-size row

**Files:**
- Create: `app/Sources/Grain/Settings/CategoriesSettingsView.swift`, `app/Tests/GrainTests/CategoriesSettingsTests.swift`
- Modify: `Settings/SettingsView.swift` (`SettingsTab.categories`, fifth tab, symbol `square.grid.2x2`), `Settings/SettingsStore.swift` (`dupesMinBytes: UInt64`, default 1,000,000, pushed to `set_dupes_min_size` at launch and on change), the Scanning tab ("Check duplicates for files over": 1 MB / 10 MB / 100 MB)

**Interfaces:**
- Consumes: Task 11.
- Produces: `CategoriesSettingsModel { rules, notice, report, preview; func add(); func save(_ rules:); func previewDraft(_ rule:) /* debounced 150 ms */; func putIn(folder:category:); func putIn(ext:category:) }`. Sections "Your rules" (list with kind, value, category dot + name › sub-group, `moves`, + / −, drag to reorder), the add/edit form with the live preview line, "What's still in Other" (share line, 20 folders, top extensions, each with "Put in…"), "Built-in categories" (17, read-only, colours from `Palette`). The notice shows when `category_rules().notice` is set.
- [ ] **Step 1: Write the failing tests:** `categoriesIsTheFifthTab`, `previewUpdatesAfterTyping`, `putInCreatesARuleAndSaves`, `unmovableTargetsAreNotOffered`, `minSizeRowSetsTheEngine`, `brokenRulesNoticeShows`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter 'CategoriesSettingsTests|SettingsStoreTests'`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): Settings › Categories and duplicate minimum size`.

### Task 14: Audit, acceptance on this Mac, results

**Files:**
- Modify: `app/Sources/Grain/Debug/AuditScene.swift` (states `duplicates`, `duplicatesChecking`, `duplicatesEmpty`, `settings(.categories)`), `app/Tests/GrainTests/UIAuditTests.swift`, `docs/next-session-prompt.md`
- Create: `docs/m3c-results.md`

- [ ] **Step 1:** Add the audit states at 1000 / 1280 / 1728 pt, light → dark → light. Run `scripts/ui-audit.sh` until it reports `0 issues`.
- [ ] **Step 2:** `make lint && perl -e 'alarm 2700; exec @ARGV' make test`. Expected: exit 0.
- [ ] **Step 3: On this Mac** (`make app`; ask the user before using the screen, ~3 minutes):
  - Duplicates fills in after launch without the UI stalling; record the first-run and warm re-run times and the number of groups and reclaimable bytes.
  - With the user's OK, trash one real extra copy from Duplicates, then Put back from Cleanup history; the group returns.
  - Add one rule from "What's still in Other"; record Other's share before and after and the reclassify time; delete the rule afterwards if the user wants.
- [ ] **Step 4:** Write `docs/m3c-results.md` (times, counts, audit, what wasn't verified) and update `docs/next-session-prompt.md`.
- [ ] **Step 5: Commit** `docs: stage 3c results`.

---

## Final review (after Task 14)

One opus reviewer over the branch against the spec and this plan, the anti-goals as the first lens. One fix pass. Then push `m3c-duplicates-categories` and ask before touching `main`.
