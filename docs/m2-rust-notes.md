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

Controller rulings during execution:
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
