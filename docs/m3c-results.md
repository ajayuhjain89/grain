# Milestone 3c results: duplicates and your categories (DRAFT)

Branch `m3c-duplicates-categories`. **Draft** written at Task 14 part A (audit, full test run, read-only timing), 2026-11-15. The controller fills in "On this Mac (screen checks)" after part B.

## What 3c adds

- **Free up space › Duplicates:** identical files, identical folders (everything inside counted), similar projects (shown, never ticked) and APFS clones (collapsed; they free only their private bytes). One copy is always kept; the keeper follows the strategy (Recommended · Newest · Oldest · Shortest path) or the user's click. Personal groups start unticked. Trashing goes through `plan_duplicates` (the keeper is checked again on disk) and the usual TrashService, with Put back from Cleanup history.
- **The duplicate check** runs after each scan off the interactive path, with a content-hash cache, so a re-run is seconds. The sidebar shows a spinner while it runs, then the Duplicates total; Suggestions' combined figure includes it.
- **Settings › Categories:** your own rules (Folder is · Extension is · Name contains → a category and an optional sub-group), with a live preview, drag to reorder, and "What's still in Other" with "Put in…". Rules reclassify in memory, with no rescan; safety and cleanup suggestions don't change.
- **Settings › Scanning:** the duplicate minimum-size row ("Check duplicates for files over").

## Audit

- New states: `duplicates`, `duplicates-checking` and `duplicates-empty` at 1000 / 1280 / 1728 pt, plus `settings-categories` (520 × 380). Each runs light → dark → light. They are seeded from `AuditReclaim.duplicatesPage` and `AuditReclaim.categories`, using the real disk's long names and deep paths.
- `UIAuditTests.duplicatesAndCategoriesStatesShowTheirContent` checks that each state shows what it is there for.
- `scripts/ui-audit.sh` (real window): **846 views, 0 issues** (2026-11-15; load 11.5 at start, 2.1 at end).

## Suites

- **Task 14 part A, 2026-11-15:** `make lint && perl -e 'alarm 2700; exec @ARGV' make test`: **exit 0**, on the first clean run (load 4.4 at start, 6.2 at end). An earlier attempt stopped at `make lint` (rustfmt on the new test) before any test ran.
  - Core: lib 607 (11 ignored), plus integration suites 22 / 20 / 2 / 14 / 18 and the rest.
  - FFI: 14 / 6 / 11 / 38 / 24 / 16 and the rest.
  - Swift: parallel 322, window renders 79, UI audit 10 tests (823 s).
  - `make perf`: level_load 4 passed; PerfBudgetTests 11/11, release, alone. No timing failures this run.

## Perf (read-only, this Mac's snapshot)

| Measure | Budget | Result |
|---|---|---|
| `set_category_rules`, 3 rules, through the FFI (save to the scratch support folder plus reload) | ≤ 1,000 ms | 2,823,771 nodes, release. Part A (before the fix pass): 723–1,130 ms while the duplicate check ran, **over budget**. **After the fix pass** (load average 5.8): saves and clears back to back, the first ones while the check runs: 577–894 ms, worst **894 ms**; check idle: 223–719 ms. Stopping the check now takes about 1.3 ms (was up to 500 ms). The rules move 7.4 GB, 1.4 GB and 1 MB; Other goes from 976 MB to 927 MB |
| Clearing the rules again (`set_category_rules([])`) | ≤ 1,000 ms | part A: 594–1,271 ms while the check ran; after the fix pass: 565–643 ms |
| Core `apply_overlay`, 3 rules (Task 8) | ≤ 1,000 ms | worst 123 ms (2,823,771 nodes) |
| Rule live preview (Task 8) | ≤ 200 ms | worst 136 ms |
| Other report (Task 8) | — | 38 ms |
| Duplicate check after the other derived data (Task 9, `suggestions_budget`) | — | 8.8–9.8 s, 55 unreadable files; duplicates 421 MB |
| `suggestions()` with duplicates joined (Task 9) | ≤ 300 ms | worst 199 ms |

`set_category_rules_budget` (in `ffi/tests/level_load.rs`, gated by `GRAIN_REAL_DISK=1`) copies the snapshot to a temporary support folder. The engine's rules file is written there, never to Grain's own Application Support folder.

**Finding (part A), fixed in the fix pass: a save while the duplicate check ran cost about 0.6–1.3 s.**

- Cause: a writer called `dupes::stop`, which waited up to 500 ms for the check to let go of the index; the whole-index passes (candidates, folder shapes, project roots, the cache's live keys) never read the cancel token.
- Fix: every whole-index pass reads it every 4,096 nodes, so `stop` returns in about 1 ms. A rules save no longer restarts an idle check (the check reads built-in values only; the donut takes the shown category at page time). Put back doesn't stop the check at all.
- What remains of a save's time when saves come back to back (about 0.5 s of the worst 894 ms) is the previous save's search-index rebuild, which holds the content's read lock while it builds. A single save takes about 220 ms.

**How the check runs again (deviation from §A2).** After each scan, load, trash, refresh or minimum-size change, the whole check runs again; it isn't limited to the groups whose nodes changed, and nothing is debounced from FSEvents (the app has no live watcher). With the warm hash cache a re-run costs about 4 s on this snapshot (7.4 s cold), so a narrower re-run wasn't needed.

## On this Mac (screen checks)

**TODO (controller, Task 14 part B, with the user's OK):**

- Duplicates fills in after launch without the UI stalling. To record: first-run and warm re-run times, number of groups, reclaimable bytes.
- Trash one real extra copy from Duplicates, then Put back from Cleanup history; the group comes back.
- Add one rule from "What's still in Other". To record: Other's share before and after, and the reclassify time as seen in the app. Delete the rule afterwards if the user wants.

## Not verified

- Everything under "On this Mac (screen checks)" until part B runs.
- The real duplicate groups' contents were not looked at (part A reads only counts and times).
