# Milestone 2 (Rust half): ledger

Tasks 2–20 of `docs/superpowers/plans/2026-10-31-m2-app-map.md`, run in a Linux
cloud session on branch `m2-app-map` (from `main` = 2728f28). Task 1 (Mac
toolchain, `make doctor`) and Task 21 (`make ffi`, lipo, Swift bindings into
SwiftPM) are the Mac's. Tasks 22–42 are the app.

Format of ruling lines: `Ruling: <what> — <why> — <cost if wrong>`.
Steps that need macOS are listed with their exact command in `docs/m2-unverified.md`.

## Method

- Subagent-driven, every subagent on opus. Per the user: **no per-task reviews**;
  Tasks 2–20 one after another, each test-first with its own commit, then one
  final whole-range review (`origin/main..HEAD`), one fix pass, one scoped re-review.
- Implementers are dispatched in small batches of adjacent tasks (2–4, 5–6, 7–8,
  9–11, 12–13, 14, 15–16, 17, 18, 19, 20); every task still gets its own commit.
- **Gate before every commit** (Linux container): `cargo fmt --all --check`,
  `cargo clippy --workspace --all-targets --all-features -- -D warnings` and
  `cargo test --workspace --all-features`, run as a non-root user on a copy of the
  working tree with HOME under `/home` (see the ruling below), plus
  `cargo check` and `cargo clippy -D warnings` for `aarch64-apple-darwin` and
  `x86_64-apple-darwin` (the macOS `cfg` paths; C dependencies get empty objects,
  since check never links).

## Environment baseline (Linux container, before Task 2)

- As **root**, 7 M1 tests fail: `cli_reports_unreadable_folders`,
  `unreadable_root_exits_3`, `save_is_atomic`,
  `unreadable_dir_is_unreadable_and_cleaned_up`, `unreadable_root_is_permission_denied`,
  `permission_denied_is_skipped_not_fatal` (root ignores permission bits) and
  `project_parts` (needs the repo under `$HOME`; here HOME=/root, repo in /home/user).
- As a non-root user `tester` with HOME=/home/tester: all 222 pass (7 + 10 + 190 + 15, 5 ignored).
- Ruling: run the gate as the non-root user `tester` on a mirrored copy of the working tree — these tests verify permission handling that root bypasses; running as root would hide regressions — cost if wrong: none to code; the Mac re-verifies as a normal user anyway.

## Preflight rulings

- Ruling: branch `m2-app-map`, as the user's task says, not the session's default `claude/laughing-bohr-1kv8cp` — the user named the branch explicitly — cost if wrong: push the same commits to the other branch.
- Ruling: every function and method the FFI exports returns `Result<_, FfiError>` and runs inside `guard_ffi`, including the ones the plan writes as infallible (`root_view -> u64`, `more_contains -> bool`, `freed_since -> u64`, `memory_report`, `ScanTask::cancel`) — Global Constraints say "Every exported function returns `Result<_, FfiError>`", Swift's `EngineAPI` mirrors every method as `async throws` anyway, and UniFFI turns a panic in a non-throwing function into a Swift crash — cost if wrong: Swift call sites write `try` where they needn't.
- Ruling: Task 11's counting allocator: prefer the dev-only crate `peak_alloc` (no `unsafe` in our code); only if it can't do reset-and-peak, hand-write the `GlobalAlloc` in the test file `core/tests/search_peak.rs` with SAFETY comments — the user's rule is "unsafe only in attrs.rs, fsevents.rs, purgeable.rs", and a `GlobalAlloc` impl can't be written without `unsafe impl` — cost if wrong: one dev-dependency.
- Ruling: Task 10's minimum (90 × 56 pt after the gutter) stands over spec §2.1's "100 × 58" — the plan's decision table records that design plan §26 wins on visuals, and the spec defers visuals to the design plan — cost if wrong: two constants.
- Ruling: `Engine` paths with `data_dir` set: snapshots in `<data_dir>/snapshots/<data-volume uuid>.bin`, `fixture.bin` in fixture mode; history in `<data_dir>/history.jsonl`; without `data_dir`, `store::snapshot_file` / `store::history_file` — the plan names `data_dir` but not the layout below it — cost if wrong: file names.
- Ruling: a version-1 snapshot makes `load_snapshot` return `Ok(None)` but isn't deleted (the next save overwrites it); only a corrupt one is deleted — spec §4 deletes corrupt snapshots, and a v1 file is valid, just old — cost if wrong: a stale file until the first save.
- Ruling: UniFFI Swift bindgen (`uniffi-bindgen generate --library … --language swift`) is run once by hand on Linux after Tasks 18 and 20, as a smoke check that the exported surface generates; its output isn't committed (Task 21 owns it) — the plan doesn't ask for a test of it — cost if wrong: none.
- Ruling: M1's parked items "`grain categories /` and `large /` don't map / to the Data volume" and "`make test` skips scan_integration" aren't in Tasks 2–20, so they stay parked (not fixed here) — scope — cost if wrong: they surface again in M2's Mac half.

## Preflight conflict scan

| Tasks | Produces → consumes | Finding |
|---|---|---|
| 2 → 7, 18 | `Index::root_dev` (`IndexBuilder::set_root_dev`) → `recheck` compares `st_dev`; FFI `VerifiedTarget.dev: i64` | Task 7's test calls `index.set_root_dev` on an `Index`: needs a `#[cfg(test)]` setter on `Index` too. OK |
| 2 → 12, 18 | `load_with_meta` + `RULES_VERSION` → `store::load_classified` → `Engine::load_snapshot` | consistent |
| 2 → 14, 17, 19 | `Category::index()` 0..17 → `Scope.groups[17]`, `category_bytes[17]`, `Vec<u64>` of 17 | consistent |
| 3 ↔ 12 | unique tmp + parent fsync → `store::save_snapshot` | consistent |
| 4 → 5 | `is_live` (in range) → gains `REMOVED` | the plan says so. OK |
| 4 → 18–20 | `try_*` accessors → `ffi/src/checked.rs`; `scripts/ffi-lint.sh` greps `\.(node\|name\|path\|display_path)\(` | the grep also hits `DirEntry::path()` etc.; those go in checked.rs or use another form. OK |
| 5 → 20 | `detach`, `replace_children`, `apply_subtree` → `record_trashed`, `refresh_folder` | consistent |
| 6 → 14–16, 18 | `Derived` (`newest`, `files`) → `LensCtx.derived`, filters, `Detail.items` | consistent |
| 7 → 20 | `Verified { path, dev, inode }` → `verify_target` | consistent |
| 8 → 16, 20 | `finish` rolls `private` up without `HARDLINKED` → `Detail.reclaimable`, `TrashItem.reclaimable` | Task 8 changes M1 rollup; CLI/accounting outputs that read `private` may move. Task 8 must check |
| 9 → 18 | `run_with_timeout` → accounting in `load_snapshot` | consistent |
| 11 → 19 | bounded build → background search build | consistent |
| 12 → 13, 20 | `history_file()` → `actions::History` → `record_trashed` | consistent |
| 13 → 20 | `HistoryEntry` (core, with dev/inode) → FFI `HistoryEntry` (without) | the FFI type is a projection. OK |
| 14 → 15, 16 | `View`, `Scope`, `Entry`, `LensCtx`, `children` → owners, filters, inspect, pages | `View` derives `Hash, Eq`, so `Scope` and `Owner` must too. OK |
| 16 → 19 | `SortBy`, `sorted`, `page`, `Detail` → FFI `children`, `inspect` | FFI mirrors as its own uniffi types. OK |
| 17 → 19 | `ScanProgress.category_bytes` → `ScanProgressInfo.category_bytes` | consistent (`top_level_done/total` already exist in M1) |
| 18 → 19 → 20 | `Loaded`, `ViewRegistry`, generation → scan swap, `content_version` → trash bumps it | Task 19's children LRU keys on `content_version`, which first changes in Task 20: Task 19 adds the field at 0. OK |
| GC ↔ 19, 20 | "Every exported function returns Result" vs `root_view -> u64` etc. | ruled above |
| GC ↔ 11 | "unsafe only in three files" vs a counting `#[global_allocator]` | ruled above |

Per-task self-consistency (tests vs code vs files): Tasks 2–20 each agree with
themselves, with one note: Task 12's `load_classified_reapplies_only_on_rules_change`
needs "save with rules_version 0 via a test hook" — a `#[cfg(test)]` save variant in
`snapshot.rs`. Task 18's `stale_generation_ref_is_refused` calls `checked::resolve`
from an integration test, so the engine exposes it under the `test-hooks` feature.

## Commits (controller)

| Task | Commit | Tests added | Suite after (gate) |
|---|---|---|---|
| ledger | 642901f | – | 222 / 5 ignored (baseline) |
| 2 | 7f48351 | 6 | 228 / 5 ignored |
| 3 | 6333f84 | 8 | 236 / 5 ignored |
| 4 | a28ea3a | 3 | 239 / 5 ignored |
| 5 | d000e9b | 6 | 245 / 5 ignored |
| 6 | 050df38 | 6 | 251 / 5 ignored |
| 7 | 4e46faa | 3 | 254 / 5 ignored |
| 8 | 1a22678 | 7 | 261 / 5 ignored |
| 9 | 5a5bc31 | 4 | 265 / 5 ignored |
| 10 | 7c696f6 | 2 (+1 updated) | 267 / 5 ignored |
| 11 | 6e1a9f3 | 2 | 269 / 5 ignored |
| 12 | b54f00f | 5 (net +4) | 273 / 5 ignored |
| 13 | 7877cd2 | 8 | 281 / 5 ignored |
| final-review fixes | f736658 | 11 (+1 ignored, macOS-only) | 292 / 5 ignored |

Controller rulings during execution:
- Ruling (user, 2026-10-31): stop after Task 13 (cloud credits); Tasks 14–20 run locally on the Mac. The final review covers Tasks 2–13 (`origin/main..HEAD`) — cost if wrong: none; 14–20 get their own review locally.
- Note: the container restarted while Tasks 5–6 ran; both commits had landed and been pushed, the report file was lost; the controller re-ran the gate (251 passed) and the macOS check (clean) on 050df38.
- Ruling: commit messages end with the `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` line only, without the session's `Claude-Session:` trailer — the user's instruction says every message *ends with* that line, and user instructions take precedence over the harness default — cost if wrong: session links missing from commit messages.

## Per-task status


### Task 2: Category 0 = unclassified, hard-link and device facts, snapshot format v2
- Status: done. Tests: 6 new (`category_zero_is_unclassified`, `unclassified_nodes_read_as_none_until_apply`, `hardlinked_flag_on_every_link`, `scan_records_root_dev`, `version_1_is_rejected`, `round_trip_keeps_root_dev_flags_and_rules_version`); `category_basics`, `wrong_version_is_rejected` and the garbage-body case updated to the new discriminants / v2 header; suite 228 passed / 5 ignored (gate).
- RED: lib tests don't compile, 10 errors (`load_with_meta`, `HARDLINKED`, `RULES_VERSION`, `Category::index`, `Index::root_dev` missing). GREEN: the 6 pass; gate passes, CLI labels unchanged.
- Ruling: `category_totals` leaves out nodes with category 0 rather than counting them as Other — before `apply` nothing has a category, after it every node does, so classified totals are unchanged (before, unclassified bytes silently landed in Videos) — cost if wrong: an unclassified index's totals sum below the root.
- Ruling: search's one-byte category column keeps the raw stored byte and compares it with `c as u8` (no `index()`), so it is correct for any discriminant; only the search test generator that wrote raw 0..2 now writes Videos/Developer/Photos — cost if wrong: none.
- Ruling: `root_dev` is set through one `builder_for(root, dev)` helper in walk.rs, so the excluded-root and dataless-root early returns record it too — cost if wrong: none.
- Ruling: the `#[cfg(test)]` `Index::set_root_dev` is left to Task 7 — unused, it fails clippy `-D warnings` (dead code) — cost if wrong: Task 7 adds three lines.
- Ruling: the `RULES_VERSION` doc sentence from Task 3's brief is written here, where the const is born — cost if wrong: none.

### Task 3: Snapshot save for two writers; name-table validation tests; rules version pin
- Status: done. Tests: 8 new (`concurrent_saves_to_one_path_all_succeed`, `foreign_tmp_file_is_left_alone`, `corrupt_name_table_is_invalid_data`, `validate_rejects_offsets_not_starting_at_zero`, `validate_rejects_decreasing_offsets`, `validate_rejects_offsets_past_data`, `get_of_unknown_handle_is_empty`, `rules_version_is_pinned_to_rule_sources`); `round_trip_preserves_everything` and `save_is_atomic` now check for any `*.tmp`; suite 236 passed / 5 ignored (gate).
- RED: 6 compile errors (`from_parts`, `fnv1a`, `RULES_SOURCE_HASH`); with those stubbed, `concurrent_saves_…` panics on the shared `.tmp`, `foreign_tmp_…` finds its file gone, and the pin prints 15880009294289817322. GREEN: all pass; concurrent test stable over 15 runs.
- Ruling: `<nanos>` is the wall clock in ns made unique per process by a compare-exchange on a static (`max(now, last + 1)`), and the temp file is opened `create_new` (a name collision fails without removing the other file) — two threads read the same tick easily on macOS's µs clock — cost if wrong: none; the name format is the brief's.
- Ruling: a failed parent-directory fsync is returned as an error after the rename (the new snapshot is already in place) — the caller asked for a durable save — cost if wrong: a caller retries a save that had landed.
- Ruling: `fnv1a` and `RULES_SOURCE_HASH` are `#[cfg(test)]` (only the test reads them; otherwise dead code), next to `RULES_VERSION`; the test also checks two published FNV-1a vectors; `.gitattributes` pins `core/src/classify/rules.rs` to `eol=lf` so a CRLF checkout can't change the hash — cost if wrong: one attribute line.

### Task 4: Checked index accessors; search never panics
- Status: done. Tests: 3 new (`try_accessors_are_none_out_of_range`, `search_never_panics_on_a_foreign_index`, `search_on_a_grown_index_still_answers`); suite 239 passed / 5 ignored (gate).
- RED: 12 compile errors (`try_node`, `try_name`, `try_path`, `try_display_path`, `is_live` missing); with the accessors in, `search_on_a_grown_index_still_answers` fails (the `node_count != len` guard returns nothing). GREEN: all 3 pass, search tests 37 + 1 ignored pass.
- Ruling: every query-side lookup in search goes through `try_node`/`try_name`/`try_display_path` (a miss drops the candidate) and `children` is only walked from a live id; `SearchIndex::build`'s own lookups stay direct, since it walks the ids of the index it is given — cost if wrong: none at runtime; ffi-lint greps only `ffi/`.
- Ruling: `search_never_panics_on_a_foreign_index` also asserts that some searches against B return hits (64 of 200 do), so the lookups really run; C (10 nodes) is below `node_count` and always gets an empty result — cost if wrong: none.
- Deferred: on a grown index, a folder walked by its children (not by its id run) can offer nodes added after the build; they are live and pass the filters, so they may appear (not ranked by the build) — Task 5's `REMOVED` and the rebuild on rescan bound it.
- Measured: `search_5m_names_under_16ms` (release, root, Linux container): all 342 runs p50 0.68 ms, p95 3.87 ms, max 6.91 ms (worst class path + filter, "thumbnailcache/ ext:c"); M1 Linux was p95 5.3 ms.

### Task 5: Index mutation for trash and Put back
- Status: done. Tests: 6 new (`detach_subtracts_sizes_and_removes_the_subtree`, `detach_root_is_protected_and_twice_is_not_found`, `replace_children_matches_a_fresh_full_scan`, `replace_children_refuses_another_path`, `apply_subtree_equals_full_apply`, `search_skips_removed_nodes`); suite 245 passed / 5 ignored (gate).
- RED: 20 compile errors (`flags::REMOVED`, `detach`, `replace_children`, `classify::apply_subtree_with_home`, `safety::apply_subtree_in` missing). GREEN: all 6 pass; with `node_ok`'s REMOVED check taken out, `search_skips_removed_nodes` fails (limits no longer fill), and with `apply_subtree` starting from `Ctx::ROOT`, `apply_subtree_equals_full_apply` fails.
- Ruling: `detach` returns the bytes it took off the root, so 0 for a `HARDLINK_DUP` (never counted); a removed node keeps its `parent` link (paths for history) and loses `next_sibling`; `NotFound` carries the path for a removed id and an empty path out of range (as `recheck`) — the brief says "the allocated bytes removed" — cost if wrong: a trashed hard-link duplicate reports its size as freed.
- Ruling: `replace_children` maps `fresh`'s root onto `parent`: `parent` keeps id, name, inode and flags except `SKIPPED`/`DATALESS` (taken from `fresh`), and takes `fresh`'s mtime and totals; ancestors get `new - old`; the current children are flagged REMOVED without walking the sibling list per child (O(subtree), not O(k²)) — a rescan reports the folder's current state — cost if wrong: one flag rule.
- Ruling: `replace_children` also returns `Changed` for a parent that is not live or not a folder (via `try_path`, as the brief's check), and `Io("the index is full")` before changing anything when the appended nodes would pass the `u32` node limit — the builder's silent cap would corrupt links here — cost if wrong: none.
- Ruling: `Index::children` (and so `find`, `children_sorted`, classify/safety passes and search's folder walks) leaves REMOVED nodes out, so a removed folder has no children; `largest_files`, `category_totals`/`group_totals` skip REMOVED where they iterate ids — the controller asked for it; detached nodes are unlinked anyway, so this only matters below a removed folder — cost if wrong: none.
- Ruling: search's `node_ok` rejects REMOVED, not just the final `is_live` filter, so a removed hit makes room for a live one within `limit` — otherwise a search right after a trash returns short pages — cost if wrong: none.
- Ruling: `safety::plan_cleanup` and `safety::recheck` refuse a non-live id (out of range or removed) with `NotFound` and an empty path — a trashed node must not be planned or acted on again — cost if wrong: none; docs updated.
- Ruling: `classify::apply_subtree` re-decides root → `id`'s parent with the same `decide` (marker checks included) without writing them; `safety::apply_subtree` rebuilds only `id`'s display path (a level depends on the node's own fields and its path); both build the path from raw names as the full passes do (`classify::pass_path`, `push_component`), and are no-ops for a non-live id. `apply_subtree_equals_full_apply` sits in `safety.rs`'s tests (injected home `/Users/me`, in-memory trees) over 7 rescans: project subfolder, project root, a folder that gains a marker, Caches, DerivedData, inside a photo library, another account — cost if wrong: none.
- Deferred: `HARDLINK_DUP` in a folder rescan is decided within that scan only: a file hard-linked from inside and outside the folder is counted twice until the next full scan.
- Deferred: removed nodes and their names stay in the arenas (the index only grows) until the next full scan replaces it; a `SearchIndex` built before `replace_children` doesn't rank the appended nodes (rebuild, as Task 4's note).

### Task 6: Derived folder facts; children order tests
- Status: done. Tests: 6 new (`derived_newest_is_the_max_mtime_below`, `derived_files_skips_dirs_hardlink_dups_and_removed`, `children_sorted_modified_is_newest_first_ties_by_name`, `children_sorted_name_is_bytewise_ascending`, `children_sorted_limit_keeps_the_top_k_in_order`, `children_skip_detached_nodes`); suite 251 passed / 5 ignored (gate).
- RED: 3 compile errors (`Derived` missing); the four children tests compile in the same crate, so they could only run once `Derived` existed, and then passed unchanged (pins, as the brief expects). GREEN: all 6 pass (one of my expected counts in the files test was miscounted and fixed: 4 files, not 5).
- Ruling: `newest` counts every live file's mtime, hard-link duplicates included (their mtime is real), and ignores folders' own mtimes, symlinks and other entries; with no file below it is the node's own mtime — the brief says "any live file" — cost if wrong: one condition.
- Ruling: REMOVED nodes fold into nothing and read as `files 0`, `newest` = own mtime; ids the build never saw (out of range, or appended later) read 0 for both rather than panicking — the derived data is reachable from the FFI — cost if wrong: none.
- Ruling: `files` is stored as `u32` (saturating) per the brief's 12 B/node and returned as `u64` — cost if wrong: a folder of more than 4 billion files caps.
- Measured: `Derived::build` at 2.66M nodes, release, Linux container, synthetic tree with random parents (worst-case locality): best of 7 = 61 ms (the brief's ~20 ms is the Mac figure; a real scan's ids are more local). Measured with a throwaway test, not committed.

### Task 7: `recheck` that never follows a symlink and compares the device
- Status: done. Tests: 3 new (`recheck_returns_the_verified_identity`, `recheck_refuses_symlinked_parent`, `recheck_refuses_other_device`); M1's recheck tests kept unchanged (6, incl. `recheck_detects_modification`, `recheck_detects_replacement`); suite 254 passed / 5 ignored (gate).
- RED: 4 compile errors (no fields `inode`/`dev`/`path` on `()`, no `Index::set_root_dev`); with M1's single `lstat` of the full path patched back in, `recheck_refuses_symlinked_parent` fails (the link is followed). GREEN: all 9 recheck tests pass.
- Ruling: the root node itself is rechecked by `fstatat(AT_FDCWD, root, AT_SYMLINK_NOFOLLOW)` — there is no component below the root to walk, and the scan root is canonical, so a symlink there reads as a type change — cost if wrong: none.
- Ruling: the scan root is opened as the brief says (`O_RDONLY | O_DIRECTORY | O_CLOEXEC`, following links); only components below it get `O_NOFOLLOW`, and nothing above the root is checked — the brief's walk starts at the scan root — cost if wrong: a symlink swapped in at or above the root is only caught through the device and inode compare.
- Ruling: errors from every step map the same way: `ELOOP`/`ENOTDIR` → `Changed`, `ENOENT` → `NotFound`, `EACCES`/`EPERM` → `PermissionDenied`, else `Io` — cost if wrong: one match arm.
- Ruling: the device is compared as `st_dev as u64 as i32`, the truncation `walk.rs` applies to `MetadataExt::dev()` when it records `root_dev` (`dev_t` is `u64` on Linux, `i32` on macOS, so both round-trip) — cost if wrong: every recheck on a Mac reads Changed; the Mac's `cargo test` catches it.
- Ruling: `Index::set_root_dev` is `#[cfg(test)] pub(crate)` — tests only — cost if wrong: none.
- Deferred: each folder on the way is opened `O_RDONLY`, so one with search but not read permission gives `PermissionDenied` where M1's `lstat` passed; the scan can't list such a folder, so no scanned node sits below one.

### Task 8: Linear, correct `plan_cleanup` (the four findings) and honest reclaimable
- Status: done. Tests: 7 new (`plan_visits_each_node_at_most_once`, `protected_flag_below_a_target_refuses_it`, `photos_library_inside_a_folder_still_refuses_it`, `non_bundled_exe_protects_only_itself`, `bundled_app_still_protects_its_ancestors`, `hardlinked_files_reclaim_nothing`, and in index `hardlinked_files_stay_out_of_folder_private`); suite 261 passed / 5 ignored (gate).
- RED: 1 compile error (`PLAN_VISITS` missing); with only the counter added to the old walk, `plan_visits…` (2,001,000 visits for 2,004 nodes), `protected_flag…`, `non_bundled…`, `hardlinked…` and the index test fail; `photos_library…` and `bundled_app…` pass (pins, as the brief expects). GREEN: all pass; `-- safety index` 86 passed as root, with M1's known root-only `save_is_atomic` failing as in the baseline (passes in the gate).
- Ruling: `PLAN_VISITS` is a `#[cfg(test)] thread_local!` static `AtomicU64`, not a process-wide one — a plan runs on the caller's thread, and a global count picks up other tests' plans running in parallel — cost if wrong: none outside tests.
- Ruling: "deepest first" is descending `NodeId` — a parent's id is always below its children's (builder order, `replace_children` appends, `validate` checks it), so every target is decided after all targets below it, with no depth computation (which would itself be O(depth) per target) — cost if wrong: none; the bound test pins it.
- Ruling: the memo holds "this node, or something below it the walk looks at, is protected"; on the first protected node the walk marks the folders on its stack true and stops; an `IN_PACKAGE` node is memoized false and not entered, as before — target-independent, so one memo serves every target — cost if wrong: none.
- Ruling: `has_ancestor_in` (dropping targets inside an accepted one) got its own memo too, so the 2,000-level chain is linear end to end — the brief's title says linear and the old walk up was O(depth) per target — cost if wrong: none.
- Ruling: the walk's own check is `walk_protects`: `PROTECTED` flag, other account/macOS, name ends with `.photoslibrary`, the running app *bundle*, and `is_protected_place` (`is_protected_in` without the app and the full-path Photos scan); a target's own checks still use the full `is_protected_in` — a target inside a library is refused by its path, so the walk only meets libraries from above — cost if wrong: none.
- Ruling: "bundled" means the running app's protected unit (`app_unit`) ends with `.app`; only then is it in `protected_roots` and matched by the walk; the bare executable stays protected as a target — cost if wrong: one predicate.
- Ruling: `detach` of a `HARDLINKED` file subtracts its allocated and logical sizes but 0 private, matching `finish` (which never added it) — otherwise ancestors' private would drop by bytes it never held — cost if wrong: none; pinned by the index test.
- Ruling: the hard-link test makes the second link outside the scan root (same temp dir, so same filesystem), so the scan sees one `HARDLINKED` sighting and no duplicate, whatever the walk order — cost if wrong: none.
- Checked: nothing outside `safety.rs` reads `Node.private` (grep across core, cli and their tests), so no CLI or accounting output moved; M1's CLI tests (7 + 10 + 17) pass unchanged.
- Deferred: `refusal` still builds each target's display path from the root (O(depth) per target, so about 4M bytes copied for the 2,000-level chain); it isn't a walk visit and costs little, but isn't linear in the strict sense.
- Deferred: the brief's step-4 command `cargo test -p grain-core --features testkit safety index` fails as written (cargo test takes one filter before `--`); `-- safety index` works.
- Measured: `plan_visits_each_node_at_most_once`: 2,001 visits for 2,004 nodes (bound 4,008); before: 2,001,000.

### Task 9: Timeouts on `diskutil` and `tmutil`
- Status: done. Tests: 4 new (`hung_command_is_killed`, `failure_keeps_stderr`, `success_returns_stdout`, `large_output_does_not_deadlock`); suite 265 passed / 5 ignored (gate).
- RED: 10 compile errors (`run_with_timeout`, `Duration` missing). GREEN: all 4 pass (`hung…` 0.3 s, `large…` well under 2 s); accounting 21 passed / 3 ignored.
- Ruling: the drain threads hand their bytes over a channel and are waited for only until the same deadline (`recv_timeout`), so a grandchild holding a pipe open after the child exits also ends in `TimedOut` instead of hanging the caller; stdin is `Stdio::null()` — "a hung tool can't hang the engine" is the point of the task — cost if wrong: none.
- Ruling: the error's `path` is the program (`/usr/sbin/diskutil`, `/usr/bin/tmutil`); the timeout message prints N with `as_secs_f64` (`10 s`, `0.3 s`); a spawn failure stays `Io` with the OS error, as M1 did — cost if wrong: message wording.
- Ruling: `DISKUTIL_TIMEOUT` sits in `accounting/mod.rs` and `TMUTIL_TIMEOUT` in `snapshots.rs`, next to the program each covers; both private — cost if wrong: none.
- Deferred: the real `diskutil`/`tmutil` paths are Mac-only: `docs/m2-unverified.md` § Task 9.

### Task 10: Layout minimum 90 × 56 pt after the gutter
- Status: done. Tests: 2 new (`readable_minimum_follows_the_gutter`, `readable_minimum_holds_on_every_canvas_size`), `no_block_below_readable_minimum` updated to 90 × 56; internal tests (`score`, `best_layout`, `fit`) take the app's minimum (`APP` = 98 × 64 before an 8 pt gutter); suite 267 passed / 5 ignored (gate).
- RED: the brief's two tests pass on the old code (the 704 × 700 mockup's smallest block is 97.7 × 100.5 after the gutter), so they are pins; the sweep (mockup categories, widths 400–900 step 16 × heights 300–800 step 20, gutters 8 and 0) fails on the old code: 49 of 832 canvases at gutter 8 leave a block 50–55 pt tall or under 90 pt wide (first: 400 × 440, h 51.7). GREEN: 0 of 832 fail at either gutter; layout 33 passed / 1 ignored.
- Ruling: added `readable_minimum_holds_on_every_canvas_size` — the brief's tests can't go red with its numbers, and "heights of 50–55 pass today" is true only on other canvases — cost if wrong: a 1,664-layout test (≈0.1 s debug).
- Ruling: the minimum travels as a private `MinSize { w, h }` = `MIN_LABEL_W/H + gutter` into `fit`, `best_layout`, `score`, `is_small`, `fails_fit`; the gutter is the sanitized one (`2 × half_gutter`: NaN, infinite or negative → 0); a huge gutter makes every block "small", which only raises scores (`bad_gutters_are_ignored_or_clamped` still passes) — cost if wrong: none.
- Ruling: `MIN_BLOCK_AREA` (7,000 pt²) is unchanged — the brief names only the two side minimums, and 98 × 64 = 6,272 pt² sits under it — cost if wrong: one constant.
- Measured: `layout_2000_blocks_under_4ms` (release, Linux container), best of 20 over 3 runs: 5000 × 4000 → 1,934 blocks, 8 passes, 0.78–1.20 ms; 5000 × 4400 → 2,000 blocks, 8 passes, 0.83–1.25 ms.

### Task 11: Bounded search-index build
- Status: done. Tests: 2 new in `core/tests/search_peak.rs` (`build_peak_is_at_most_2_5x_the_final_heap`, `bounded_build_answers_like_before`); the brute-force oracle's 64-rank builds pass the wave too; suite 269 passed / 5 ignored (gate).
- RED: 1 compile error (`build_with_wave` missing); with a stub delegating to `build`, the peak test fails at 5.35× (37.5 MB over a 7.0 MB index). GREEN: 2.05× (14.4 MB), stable over 5 runs, release and debug; all 200 queries hit and match the unbounded build.
- Ruling: the counting allocator is the dev-only crate `peak_alloc` 0.3 (MIT, no dependencies; `current_usage`, `peak_usage`, `reset_peak_usage`) — no `unsafe` in our code, as the preflight ruling prefers; it reallocs by alloc + copy + free, so the peak it reports is an upper bound — cost if wrong: one dev-dependency.
- Ruling: the hook is `#[doc(hidden)] pub fn SearchIndex::build_with_wave(index, wave)` (same chunk length, `wave` chunks in flight); the private `build_with(index, chunk_len, wave)` stays for the unit tests — the integration test can't reach a private fn, and this exposes only the wave — cost if wrong: one hidden public fn.
- Ruling: the test's 300,000-node index is built with `IndexBuilder` in the test file (bench names `d00`…`d04` / `f0000123.bin`, fanout 5, 8 levels, LCG sizes and mtimes), so it needs no `testkit` feature — cost if wrong: none.
- Ruling: waves alone gave 2.74×, so `BUILD_CHUNK` is halved to 2^15 (the brief's fallback) — cost if wrong: none; results are chunk-independent (oracle tests).
- Ruling: the accumulators are one `Acc { key, count, last, bytes }` per key (varint gaps from zero), in 512 shards by the key's first byte (trigram byte, or 256 + a prefix key's byte), each sorted by key, folded in parallel; a list grows by a quarter (`reserve_exact`), not double; groups are cut as before and encoded from the accumulators, freeing each list as it is copied — slack and a second copy are what the peak is made of — cost if wrong: none.
- Ruling: within a chunk the work runs on all cores: postings per node id are bounded once (`entry_bound`, id order, exact for non-ASCII names), each chunk's buffer is sized to its names' bounds, 1,024-rank pieces fill and sort their own slices (cache-sized sorts) and record their shard cuts; the pieces' runs stay in rank order, so a chunk needs no sort and no re-encoding of its own — with only 2 chunks in flight, one-chunk-per-thread took 5.2 s at 5M — cost if wrong: `u32` per node id (4 B/node) while the chunks run.
- Ruling: the rank keys are collected with an indexed `map` (hard-link duplicates as `u128::MAX`, cut after the sort) rather than `filter_map`, whose collect goes through a list of vectors — cost if wrong: none.
- Measured: peak/heap 2.05× bounded vs 6.38× through the same code with `wave = usize::MAX` (300k bench nodes, 4 threads). 5M build (`search_5m_names_under_16ms`, release, 4 threads, min of 3, interleaved): old 2.27 s, bounded 2.68 s (+18%); 146.1 MB heap (29.2 B/node), RSS high-water +266 MB vs +310 MB; all 342 queries p95 6.7 ms, max 10.3 ms. The brief's "≤ 2 s (was 1.05 s)" is the Mac's figure; this container's old build was already 2.27 s: `docs/m2-unverified.md` § Task 11.
- Deferred: the 5M test reports RSS high-water, not allocator bytes; only the 300k test measures the ratio.

### Task 12: Shared `store` module; the CLI uses it
- Status: done. Tests: 5 new in `store` (`app_support_dir_needs_an_absolute_home`, `app_support_dir_uses_the_sudo_users_home`, `save_under_sudo_is_skipped`, `load_classified_reapplies_only_on_rules_change`, `snapshot_file_is_under_application_support` — the last replaces snapshot.rs's `snapshot_path_is_under_application_support`); no CLI test changed; suite 273 passed / 5 ignored (gate).
- RED: 51 compile errors (`app_support_dir_in`, `snapshot_file_in`, `history_file_in`, `save_snapshot_as`, `load_classified`, `SaveOutcome`, … missing). GREEN: the 5 pass; CLI 7 + 10 + 17 pass unchanged.
- Ruling: the inner functions are `app_support_dir_in(home)`, `snapshot_file_in(c, home)`, `history_file_in(home)` and `save_snapshot_as(…, sudo_user)`; the sudo test feeds `classify::select_home` (now `pub(crate)`) into `app_support_dir_in`, the same composition `home_from_env` does — no test touches the environment — cost if wrong: none.
- Ruling: `snapshot_file` checks the Data volume before the home and returns `NotFound("Data volume")` without one; the CLI's `snapshot_or_warn` picks its warning by `data_volume().is_none()`, so both texts are unchanged — cost if wrong: none.
- Ruling: a home that is empty, `/` or relative is `NotFound("home directory")` (`/` is no home, as in `classify::normalize_home`); with `$HOME` unset (and no sudo) there is no user-database fallback any more, as the brief says the home comes from `home_from_env` — M1's `snapshot_path` used `std::env::home_dir` — cost if wrong: a process without `$HOME` gets no snapshot (the CLI warns "no home directory").
- Ruling: `snapshot::snapshot_path` is removed (its uuid sanitizing moved into `store`), so the relative-path fallback from M1's ledger is gone and there is one way to name the file — cost if wrong: none; nothing else called it.
- Ruling: the test hook is `#[cfg(test)] pub(crate) snapshot::save_with_rules_version`; `save` and it share a private `save_stamped` — cost if wrong: none.
- Ruling: the CLI's snapshot path no longer reclassifies a snapshot saved with the current `RULES_VERSION` (about 1 s at 2.5M nodes); `age` is `None` for a future mtime, as the CLI did — the brief's intent — cost if wrong: none.
- Deferred: a snapshot's stored safety levels come from the process that saved it (its running app and home), so one saved by the CLI marks the CLI binary, not Grain.app; `plan_cleanup` re-derives protection at plan time (`plan_rederives_protection_and_does_not_trust_stored_safety`), so only displayed levels can differ.

### Task 13: Action log (`history.jsonl`)
- Status: done. Tests: 8 new in `actions` (the brief's 5: `append_then_read_back_newest_first`, `put_back_folds_into_its_entry`, `torn_last_line_is_ignored`, `two_writers_never_interleave`, `odd_paths_round_trip`; plus `ids_never_repeat_in_one_process`, `lines_have_the_documented_format`, `append_after_a_torn_line_is_kept`); suite 281 passed / 5 ignored (gate).
- RED: 17 compile errors (`History`, `NewEntry`, `HistoryEntry`, `new_id` missing). GREEN: all 8 pass, 30 of 30 runs; mutations caught: no torn-line guard → `append_after_a_torn_line_is_kept` fails; lossy paths → `odd_paths_round_trip` fails; the write split in two → `two_writers_never_interleave` fails.
- Ruling: a path is a JSON string when it is UTF-8, else `{"hex":"<bytes>"}` (lowercase hex), so non-UTF-8 paths round-trip exactly and the common case stays readable — macOS paths are bytes — cost if wrong: Task 20's FFI projection (`original_path: String`) still has to choose lossy or not.
- Ruling: one `append`/`mark_put_back` call is one `write_all` of all its lines and one `sync_data` (each line is inside a single write, so never split; a batch of N trashes costs one sync, not N); a call with no entries/ids writes nothing; a newly created file also gets its folder synced — cost if wrong: none.
- Ruling: before writing, the last byte is read (`pread`); if it isn't `\n` (a writer died mid-line) the write starts with `\n`, so the torn line can't swallow the next entry. With two live writers the size can catch the other's append half copied, which only adds an empty line (seen here: 0–5 per 1,000); empty lines are skipped, and the test counts non-empty lines — no lock, as the brief's mechanism is O_APPEND alone — cost if wrong: occasional blank lines in the file.
- Ruling: `id` = `{:016x}` of `snapshot::unique_nanos()` (wall clock in ns made strictly increasing per process: the process counter) xor the pid rotated left 44 bits; xor with a constant is a bijection, so two ids from one process never collide; `unique_nanos` is now `pub(crate)` and shared with snapshot temp names — cost if wrong: none in one process; across processes a collision needs the clocks to differ by exactly the pids' bit pattern.
- Ruling: `entries()` is newest first by file order (reversed), not by `time` — file order is the real append order across writers and clock changes; `put_back_at` is the first Put back of an id in file order, wherever it sits; Put backs of unknown ids, lines with `v` ≠ 1 or another `kind` (the spec's later shrink/exclude/move) are skipped — cost if wrong: one sort.
- Ruling: `History::open(path) -> History` does no I/O (the folder and file are created by the first append; a missing file reads as empty); `time` is the caller's `now`, stored as given — the brief gives `open` no result type and `now` no unit — cost if wrong: one signature.
- Ruling: `snapshot.rs`'s `io_error` moved to `error.rs` (`pub(crate)`) for both modules; `serde_json` moved from dev- to normal dependency — cost if wrong: none.
- Deferred: `entries()` reads the whole file each call (≈300 B a line, so ~30 MB at 100k trashes); fine for M2, a tail reader if it grows.

### Tasks 14–17: lenses, filters, inspector and pages, live scan bytes (local, on the Mac)
- Status: done, 200e163 (14), 6a34a88 (15), e85c6c2 (16), 23fa7a2 (17); suite 327 passed / 8 ignored. Release gates: projection pass at 2.5M nodes 6–13 ms (gate 40), `sorted()` of a 200k folder 26–29 ms (gate 60), `page(…, 500)` ≤ 0.17 ms (gate 2), scan bench within 1 % of base. The full report (git-ignored) is `.superpowers/sdd/2026-10-31-m2-app-map/task-14-17-report.md`; its key rulings:
- Ruling: a "file" is any live non-directory node that isn't `HARDLINK_DUP` (symlinks included), and under `Scope::all()` a `HARDLINK_DUP` reads 0 bytes — the same rule as `category_totals` and the rollup, so children add up to the folder — cost if wrong: tiny symlink bytes in scopes.
- Ruling: unclassified nodes (category 0) are in no scope — after `classify::apply` there are none — cost if wrong: none.
- Ruling: every `Children` entry has bytes > 0, so the Age root drops empty buckets (fewer than five) — an empty block can't be drawn — cost if wrong: Swift must not assume five.
- Ruling: System internals never skips its group level while the VM volume is > 0 — else the VM leaf is lost — cost if wrong: one extra level.
- Ruling: the projection cache is keyed by the `Scope` alone; whoever changes the index or moves `now` calls `clear()` — as the brief — cost if wrong: stale age projections.
- Ruling: frontier entries carry the frontier folder's shown path (`~`) as context, `Folder` entries none, a `More` entry is named "N more" — the mockup — cost if wrong: copy.
- Ruling: owner table: `MacosAndSystem` also takes MacOS and Unattributed files; `DeveloperTools` is every Developer group except Docker, Xcode, Simulators and AI models; `Owner(App(id))` opens as `Folder{id, Scope::all()}` and its label is "App" — every (category, group) has exactly one owner — cost if wrong: small mismatches in odd bundles.
- Ruling: filter rules: age passes when `now − newest ≥ months × 2,629,746 s`; a virtual entry's safety is its largest child's, recursively, to the first node; macOS volumes are Protected, VM and Unattributed Managed; a set `safety_mask` fails an entry with no level — one rule each — cost if wrong: one rule each.
- Ruling: the inspector path is the lens chain's names (" › "), "Category" for every top-level view, "Grouped because each is small" for `More`, "" for a root — the mockup's `anc(n)` — cost if wrong: copy.
- Ruling: `Detail.safety` is `None` for virtual levels (locks only on items, design §26); a `DATALESS` node can't be trashed (`trash_block` "Not downloaded"), which closes the parked "plan doesn't refuse dataless" item on the UI side — `recheck` always refuses it — cost if wrong: one string.
- Ruling: an `Owner(App(id))` block can't be trashed from the inspector (only `Folder` views and files can); `reclaimable` is 0 for a `HARDLINKED` file — the brief; Task 8's rollup — cost if wrong: trash the app from its folder; under-reported Frees.
- Ruling: `path_to` of a folder goes to the (category, group) holding most of its bytes; zero-byte, gone and root items give `[Root(Type)]` — one fly-to target is needed — cost if wrong: fly-to one level off.
- Ruling: sorting ties break by name ascending whatever the direction; names compare as raw bytes; node entries in `sorted` lists have empty names until `page` fills them, frontier entries carry `Some("")` as a context marker — speed (200k names) — cost if wrong: one convention.
- Ruling: `$HOME` is read once per scan for the live category bytes; the final progress call happens only for a walk that wasn't cancelled — cost if wrong: no final call on two degenerate scans.
- Concerns carried into Task 19 (all three handled there): the root safety filter thrashes the 2-entry projection cache; `inspect` of a big folder was never timed at 2.5M; the category chip hides plain folders.

### Task 19: FFI scan, map, search (local, on the Mac)
- Status: done. `ffi/src/scan.rs` (`ScanListener`, `ScanTask`, `start_scan`, `live_layout`), `ffi/src/map.rs` (`root_view`, `layout`, `children`, `inspect`, `inspect_node`, `more_contains`, `path_to`, `memory_report`, prefetch), `ffi/src/search.rs` (search and the background name-index build); records in `types.rs`; `Loaded` gains the name index, the caches (`lists` 24, `sorted` 4, `details` 64, keyed by `content_version`) and the prefetch queue. Tests: the brief's 10 plus `category_chip_keeps_plain_folders_holding_the_category` (FFI), and in core `category_chip_keeps_folders_that_hold_the_category`, `virtual_safety_is_computed_once_per_cache`, `alternating_root_categories_never_recompute_safety`, `both_subtree_walks_visit_the_same_nodes`, the ignored `inspect_2_5m_nodes_is_interactive`; an ignored `ffi/tests/real_disk.rs` times this Mac's snapshot.
- Carry-in 1 (projection thrash): instead of caching more projections (20 MB each at 2.5M nodes; 17 would be 340 MB), the `ProjectionCache` now also keeps, per index, the safety level of every virtual level asked about, the (category, group) and (age, category) sums, and the categories below every node. A root safety filter lists each category once per index, never again however the UI alternates — test `alternating_root_categories_never_recompute_safety` fails (40 passes vs 5) with the per-level cache disabled.
- Carry-in 2 (inspect timing), release, generated 2.5M-node index, first call / then best of 5: Root(Type) 23 / 20 ms; Category 11 / 7 ms; Folder(root, all) 18 / 18 ms; Folder(root, one category) 29 / 12 ms; the largest top-level folder (1.5M files) 13 / 13 ms; a 244k-file folder 3 / 3 ms; `inspect_file(root)` 18 ms. Budget: the list's first page, 60 ms; no fix needed beyond the walk the Task 19 tree already had (a subtree over 1 / 8 of the arena after it is walked by one linear pass over ids instead of child lists). On this Mac's real snapshot (2.61M nodes): `inspect(~)` 15 ms first (1.2M files), `inspect_node(~)` 31 ms, `~/Library` 9 / 14 ms; cached 0.003 ms; prefetch makes the top blocks' details 0.01 ms.
- Carry-in 3 (chip bug): a folder's categories for the chip filter are the categories of the files with bytes at or below it (one cached bottom-up pass, `contained_categories`), within its scope's categories when it has one; a file keeps its own. Reproduced first: with the old own-category rule the core test gets `["loose.pdf"]` instead of `["Documents", "Mixed", "loose.pdf"]`.
- Real snapshot (2.61M nodes, release): `load_snapshot` 2.6 s; first Type-root layout 98 ms (search build held), then cached; first Safe-filter root layout 7 ms; App root with Safe filter 76 ms first; search keystrokes 0.03–0.10 ms; memory: index 352 MB, search 105 MB, derived 31 MB, projections and lists 41 MB.
- Ruling: the root safety filter is served by a per-index cache of each virtual level's safety (plus the sums and category masks), not by a bigger projection LRU — carry-in 1 says "cache per category", and what the filter needs per category is its level, not its 20 MB projection — cost if wrong: a scope's projection is still recomputed (~7 ms) when a third scope is laid out.
- Ruling: the name index starts building only after `on_finished` (scan) or after the swap (`load_snapshot`); the snapshot save follows on the scan's own thread — the brief's order; search answers `ready: false` with category hits until then — cost if wrong: none.
- Ruling: a file block's key is `2^40 + node id` (files have no view id), a `More` block's is its view id, live-layout "N more" is key 3 — keys must be unique and stable within a generation — cost if wrong: Swift animation keys only.
- Ruling: tone 2 also for Unattributed, beside More, Other and Other accounts — the mockup's grey categories — cost if wrong: one tone.
- Ruling: prefetch fills the level-entries cache (what `layout` reads on zoom) and the detail cache for the level itself, its 6 largest zoomable blocks and the Type root, one thread per generation, a newer layout replacing the queue — "children cache" read as the level's entries, since the sorted list depends on a sort and filter the prefetch can't know — cost if wrong: the list's first page isn't prefetched (≤ 30 ms at 200k).
- Ruling: `ScanRequest.root: None` in fixture mode scans the fixture; only a scan of the Data volume itself (by canonical path), outside fixture mode and not under `sudo`, is saved as the snapshot — fixture mode never saves — cost if wrong: none.
- Ruling: dropping the `Engine` cancels a running scan; background threads hold `Arc<Shared>`/`Arc<Loaded>` and end on their own — Review Focus 3 — cost if wrong: none.

### Task 20: FFI trash, history and Put back (local, on the Mac)
- Status: done. `ffi/src/trash.rs`: `plan_trash`, `verify_target`, `record_trashed`, `history`, `record_put_back`, `refresh_folder`, `freed_since`, and the debounced snapshot save; core gains `Index::detach_all` (parked M5). Tests: the brief's 5 plus `a_trash_recorded_across_a_rescan_still_leaves_the_index`, `trashed_folder_views_read_as_gone`; unit tests `rescan_is_needed_past_a_quarter_removed_and_a_floor`, `debounce_runs_once_after_the_last_poke`; core `detach_all_matches_detaching_one_by_one`, `round_trip_keeps_detached_nodes_out_of_the_tree`. UniFFI Swift bindgen (library mode, debug dylib) generates the whole surface (smoke check, not committed).
- Ruling: `record_trashed` detaches every item in one `Index::detach_all` (each parent's child list rewritten once) — parked M5: one by one is O(k²) for k siblings — cost if wrong: none; the test pins it to one-by-one results.
- Ruling: a `TrashedItem` whose ref is from an older generation (a rescan finished between `verify_target` and `record_trashed`) is found in the current index by its original path and inode — else the new scan's copy of a trashed item stays on the map — cost if wrong: none; no match is skipped.
- Ruling: the items leave the index even when `history.jsonl` can't be written; the append error is returned after — the items are already in the Trash — cost if wrong: an item missing from Cleanup history (Swift's Undo toast still has its trash URL).
- Ruling: after a trash the container isn't read again; the trashed bytes (still on the disk, in the Trash) read as Unattributed until the next scan, so the map keeps adding up to the used space — cost if wrong: the free space and Unattributed are stale by the trashed bytes until a rescan.
- Ruling: refusals: stale refs `Changed` "Changed since the scan" (name ""), removed or out-of-range refs `NotFound` "No longer there", `plan_cleanup`'s Protected `Protected` with "Grain never touches this" or "Managed by macOS", and two new refusals before the plan: a cloud-only (`DATALESS`) target `Protected` "Not downloaded" (closes the parked recheck/plan mismatch) and a target whose path isn't UTF-8 `Protected` "Its name can't be handed over exactly" (Swift gets paths as `String`); in the order asked, duplicates once — cost if wrong: copy and one code each.
- Ruling: `TrashItem.path` and `VerifiedTarget.path` are the index's real path (`/System/Volumes/Data/…` on the volume), `display_path` is Finder's form without `~` — `FileManager` needs the real one — cost if wrong: none.
- Ruling: `HistoryEntry` paths are lossy strings (core keeps a non-UTF-8 path as `{"hex":…}`; only another tool could write one, since the app's are `String`s) — the parked Task 13 question — cost if wrong: a Put back of such an entry fails with NotFound.
- Ruling: `freed_since` sums `bytes` (the brief: "trashed bytes") of every entry not put back, over the whole log — cost if wrong: Cleanup history shows allocated, not "Frees".
- Ruling: `refresh_folder(path)` refreshes the nearest live folder at or above `path` (the path itself when it is a live folder), scans it by the index's own path form with the scan's exclusions, without holding a lock, then swaps it in under the write lock (`replace_children` refuses with `Changed` if the folder changed meanwhile); `NotFound` when nothing above `path` is in the index — carry-in (m2-unverified § Task 5) — cost if wrong: Changed on firmlinked paths (see m2-unverified § Task 20).
- Ruling: arena growth (parked): `refresh_folder` refuses with `Io { message: "the index is full: a full rescan is needed" }` (since M2 Task 25 the typed `FfiError::RescanNeeded { path }`) once removed nodes are ≥ 100,000 and over a quarter of the arena, or when `replace_children` reports the index full; the app starts a full rescan — a refresh can't compact the arena without new ids (a new generation) — cost if wrong: one rescan after very heavy trash and refresh use.
- Ruling: the name index isn't rebuilt after a trash (search already skips removed nodes) but is after a refresh, in the background, stored while the content is read-locked so it always matches the current content — the brief — cost if wrong: none.
- Ruling: the snapshot save after a trash or refresh is debounced 10 s on its own thread and only for a whole-volume index (never in fixture mode); a quit within the 10 s loses it, and the older snapshot's trashed items then fail their recheck (Review Focus 2) — cost if wrong: one stale snapshot.
- Ruling: a folder view (or App owner) whose node is gone answers `NotFound` in `layout`, `children`, `inspect` and a search `within`, never an empty level — so the app zooms out — cost if wrong: none.

## Final review fix pass

Items from `final-review.md` as the fix brief lists them; each test failed before its fix (RED in
the fix report). Suite after: 292 passed / 5 ignored (gate), +11 tests; macOS check clean.

- C1: fixed — `replace_children` ORs `IN_PACKAGE` into every appended node when `parent` is `PACKAGE` or `IN_PACKAGE` (a scan rooted inside a package can't see it), and `parent` keeps its own `IN_PACKAGE` — tests: `refresh_inside_a_package_keeps_its_nodes_in_the_package` (refresh of `Foo.app/Contents/Frameworks`: every appended node `IN_PACKAGE` and Protected after both `apply_subtree`s, `plan_cleanup` refuses `big.dylib`, `new.dylib`, `Lib`, `Lib/x.so`; a plain folder's refresh gains nothing).
- I1: fixed — `parent` keeps only its id, name and `IN_PACKAGE`; inode, mtime, kind, flags and totals come from `fresh`'s root; `fresh.root_dev() != self.root_dev()` is `Changed(fresh root)` with nothing changed — tests: `replace_children_takes_the_folders_new_identity` (in-place change, then delete-and-recreate with a new inode: `recheck(parent)` Ok both times), `replace_children_refuses_another_device`, and `replace_children_matches_a_fresh_full_scan` now also rechecks the parent.
- Ruling: this reverses Task 5's "parent keeps id, name, inode and flags except SKIPPED/DATALESS" — the scan records the folder's real inode and flags (`PACKAGE` by its name, `SKIPPED`, `DATALESS`); the only flag a scan rooted at the folder can't know is `IN_PACKAGE`, and the scan never sets `PROTECTED` — cost if wrong: one flag mask.
- Ruling: no separate "parent flagged SKIPPED for another volume" check — a rescan of a mount point reports that volume's `root_dev`, so the device compare refuses it — cost if wrong: a graft only when the other volume reports the same `st_dev`.
- I2: fixed — `stat_nofollow` `fstatat`s the root (followed, as its `open`) and every folder (`AT_SYMLINK_NOFOLLOW`) before opening it, and the target after; `SF_DATALESS` in `st_flags` (macOS; `cfg`-gated `st_flags`, 0 elsewhere, through `attrs::is_dataless`) stops the walk with `Changed`; `recheck` calls `attrs::disable_dataless_materialization()` (the existing safe wrapper, no new `unsafe`) first, ignoring a failure as the scan does — tests: `recheck_refuses_a_dataless_ancestor_or_target` (Linux, through a `#[cfg(test)]` thread-local `FAKE_DATALESS` name list: an evicted folder refuses itself and everything below and nothing beside or above, an evicted file, the root), `recheck_refuses_an_evicted_file_without_downloading_it` (macOS, `#[ignore]`, needs `GRAIN_EVICTED_FILE`); Mac steps in `docs/m2-unverified.md` § Task 7.
- Ruling: the fake is a test-only name list read inside `is_dataless_now`, because `SF_DATALESS` can't be set on Linux (or by a user on macOS); it proves every component and the target are checked, the macOS test proves the real flag — cost if wrong: none outside tests.
- Ruling: `disable_dataless_materialization()` runs on every `recheck` rather than once per process — one idempotent system call next to a walk of one `openat` per component; a `Once` would never retry a failure — cost if wrong: one syscall per recheck.
- Item 4 (Task 12 deferred): fixed — `load_classified` always runs `safety::apply` after load; `classify::apply` still only on a rules change (or item 5); `reclassified` keeps meaning "classify re-ran" — tests: `load_classified_derives_safety_for_this_process` (levels saved as if another process's running app were `a/big.bin` come back as this process's).
- M2(a): fixed — `load_classified` also classifies when the root's category is 0 — tests: `load_classified_classifies_a_never_classified_snapshot`; `load_classified_reapplies_only_on_rules_change` now saves a classified index for the current-rules case (with one category changed by hand, kept on load), since an unclassified one is now classified.
- M1: fixed — before saving, `snapshot::save` removes siblings named exactly `<file name>.<pid>.<nanos>.tmp` (both decimal, pid > 0) that are regular files whose pid is not live (`kill(pid, 0)` is `ESRCH`; nix's safe `kill`, new nix feature `signal`) or that are over an hour old; best effort — tests: `stale_temp_files_of_dead_saves_are_removed` (a reaped child's pid and a 2-hour-old one of this pid removed; this pid's fresh one and seven near-miss names kept); `foreign_tmp_file_is_left_alone` and `concurrent_saves_to_one_path_all_succeed` pass unchanged.
- Ruling: a pid of 0 never matches — `kill(0, …)` addresses the process group — cost if wrong: such a file stays.
- M3: fixed — `contains_protected` first checks `walk_protects` on `id` itself and memoizes true, so the memo never says false for a protected target whatever `refusal` checked before (one comment line says so) — tests: `contains_protected_counts_the_node_itself`; `plan_visits_each_node_at_most_once` unchanged.
- M6: fixed — `SearchIndex::build` sorts `REMOVED` nodes to `u128::MAX` with `HARDLINK_DUP` and cuts them; the brute-force oracle skips non-live nodes — tests: `build_leaves_removed_nodes_out` (random tree, every 9th node detached: ranks hold only live nodes, heap smaller than before the detach, and default/walk/scan settings match brute force on all `BRUTE_QUERIES` at limits 1, 5, 1000).
- Ruling: the per-folder child counts (`fanout`, runs) still count removed children — a removed id met in a run is rejected by `node_ok`, and a gap makes the folder fall back to its child list; the oracle test passes either way — cost if wrong: a little cost-estimate slack after detaches until Task 20's rebuild.
- M7: fixed — once the child exits, the drains are waited for until `max(deadline, now + DRAIN_GRACE)`, `DRAIN_GRACE` = 250 ms — tests: `output_finished_just_after_the_deadline_is_kept` (timeout 100 ms, output ends at about 150 ms), `grandchild_holding_a_pipe_times_out` (pins the bound: a 5 s grandchild still ends in `TimedOut` under 2 s).
- docs/m2-unverified.md: fixed — added §§ Task 2, 3, 5, 6, 7 (with I2's evict steps), 8, 12, 13 and the Task 9 `diskutil` timing, each with its Mac command; the review's "sudo grain scan" and recheck-on-the-real-tree items name the commands that exist (`grain scan` only saves a whole-volume snapshot; no CLI command rechecks).
- Not in this pass (controller): M2(b), M4, M5, M8, M9, M10, the arena-growth policy.

## Final review outcome

- Whole-range review (opus) of 2728f28..4d455db, Tasks 2–13: **With fixes**. 1 Critical, 2 Important, 10 Minor. The full text is in `docs/m2-rust-review.md`.
  - C1: `replace_children` dropped `IN_PACKAGE` on nodes refreshed inside a package, so `plan_cleanup` accepted a file inside an app bundle.
  - I1: `replace_children` kept the folder's old inode and ignored the fresh device.
  - I2: `recheck` opened ancestors without a dataless check.
- One fix pass (opus), f736658: the 10 items in the fix brief (C1, I1, I2, the Task 12 safety re-derive, M2(a), M1, M3, M6, M7, the m2-unverified additions).
- Scoped re-review (opus): **all 10 ADDRESSED**, no new Critical or Important problems; 3 new Minors (parked below).
- Ruling: the Task 5 ruling "parent keeps id, name, inode and flags" is reversed by I1 — the reviewer showed a recreated `node_modules` failed recheck until a full rescan — cost if wrong: none; the parent now keeps id, name and `IN_PACKAGE`.
- Ruling: the Task 12 deferral is fixed, not parked: `load_classified` always re-runs `safety::apply`, against the plan's "only when rules_version changes", which now holds for `classify::apply` alone — safety levels depend on the running process (its app, its home), so a CLI-saved snapshot showed Grain.app as trashable — cost if wrong: one safety pass per launch (cheap next to classify).

## Parked findings (not fixed; for the Mac session)

- Parked: M2(b), the rules pin hashes only `rules.rs`, not `classify::decide` or safety's tables — Ruling: keep the pin narrow; hashing `classify/mod.rs` would change it on every test edit; bump `RULES_VERSION` by hand when `decide` or the safety tables change (the doc says so) — cost if wrong: stale levels until the next scan after a missed bump.
- Parked: M4, the `plan_cleanup` memos are `HashMap<NodeId, bool>` (~40 MB for a 1M-node plan) — Ruling: real but no dependent task builds on it; switch to a dense `Vec<u8>` if Task 20 plans huge folders — cost if wrong: memory on huge plans.
- Parked: M5, `detach` walks the parent's child list to find the previous sibling (O(k²) for k siblings trashed one by one) — Ruling: real; Task 20's batch `record_trashed` should rebuild each parent's child list once — cost if wrong: slow batch trash of a 100k-file folder.
- Parked: M8, `reclaimable` is 0 for a `HARDLINKED` file even when every link is in the plan — Ruling: conservative and documented; the UI copy may say "at least" — cost if wrong: under-reported Frees.
- Parked: M9, `History` has no sudo guard — Ruling: no M2 code path writes history under sudo (the CLI's `clean`/`history` are M3) — cost if wrong: a root-owned `history.jsonl` once a sudo CLI path writes it.
- Parked: M10, after trashing the counted link of a hard-linked pair the other sighting stays `HARDLINK_DUP` until the next full scan — Ruling: cosmetic (bytes show as Unattributed) — cost if wrong: a temporary gap in the map totals.
- Parked: arena growth (Task 5 deferred line, triaged "must be designed in Task 20") — Ruling: Task 20 owns it: `refresh_folder` must fall back to a full rescan once removed nodes pass a share of the arena (e.g. 25 %) or on `Io("the index is full")` — cost if wrong: unbounded memory in a long-running app.
- Parked (re-review minor): `recheck` refuses any target that is dataless now, even one the scan saw as dataless, while `plan_cleanup` doesn't refuse dataless files — Ruling: keep the strict rule (never touch a dataless object); Task 16 (`can_trash`) or Task 20 must make the plan refuse dataless targets too, so the UI never offers a trash recheck always blocks — cost if wrong: an evicted iCloud file can't be trashed from Grain in M2.
- Parked (re-review minor): `replace_children` drops `PROTECTED` on the refreshed folder — Ruling: only tests set `PROTECTED` on folders today; a task that sets it keeps it like `IN_PACKAGE` — cost if wrong: none today.
- Parked (re-review minor): the one-hour stale-temp rule can delete the temp file of a save that's still running if the Mac slept mid-save for over an hour — Ruling: that save fails with an error and the existing snapshot is untouched — cost if wrong: one lost save.
- Parked (re-review minor): three m2-unverified items have no single runnable command (Task 6 `Derived::build` timing, Task 7 real-tree walk, the I2 dataless-ancestor step) — Ruling: they need Task 18/20 code or a throwaway test; run them there — cost if wrong: none.

## Handoff to the Mac session

- Branch `m2-app-map` holds Tasks 2–13 plus the final-review fixes, reviewed. The Mac first runs `docs/m2-unverified.md` ("Always" and §§ Tasks 2–13).
- Tasks 14–20 are **not started** (the user stopped the cloud run after Task 13). They build on this branch as the plan says; carry these into them:
  - Task 16 / 20: refuse dataless targets in the plan (parked above), and the arena-growth policy in `refresh_folder` (parked above).
  - Task 20: `refresh_folder` passes the index's real-path form to the scan (m2-unverified § Task 5), and batches `detach` per parent (M5).
  - Task 18: preflight rulings above (every export returns `Result` inside `guard_ffi`; the `data_dir` layout; a v1 snapshot is `Ok(None)`, not deleted).
  - Task 20: FFI `HistoryEntry.original_path: String` must decide how to show a non-UTF-8 path; core stores those as `{"hex":…}`.
- The plan's preflight table above still applies to Tasks 14–20.
