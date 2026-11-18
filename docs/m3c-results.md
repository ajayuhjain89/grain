# Milestone 3c results: duplicates and your categories

Branch `m3c-duplicates-categories`. Part A (audit, full test run, read-only timing) 2026-11-15; part B (screen checks on this Mac) 2026-11-16 to 2026-11-18.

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

Run through the real app, launched with `open`, with the user off the Mac. Only Grain's windows were captured.

- **Duplicates loads after launch** without stalling the UI: 88 extra copies, 306 MB to free, 69 ticked (248 MB) once the personal-file reads finish, "Couldn't read 7 files". `grain dupes` timings are in the table above (cold 7.4 s, warm 4.0 s).
- **Trash one copy, then Put back (2026-11-16):** one extra copy of a release .dmg, 7 MB, from a group of 3. Move took 30 ms: plan, then verify, then move to the Trash. The footer went to "0 of 87 ticked" and the copy showed in Cleanup history, "from Duplicates". Put back returned it: Trash empty again, 3 copies on disk, the group back with 88 extra copies.
- **One category rule (2026-11-18):** "Put in… › Developer" on a 147 MB speech-model folder from "What's still in Other". Other went from 0.4 % · 976 MB to 0.4 % · 830 MB, and the rule row showed 147 MB. The change showed within the 2 s screenshot wait (the FFI save takes 220–894 ms, table above). After the rule was removed, Other was 976 MB again.

### Found during the screen checks, all fixed

- **F1, Duplicates footer below the window** (Move unreachable at 1280 × 800). AppKit worked out the window's minimum size at zero width, where the header wrapped one word per line (1,099 pt). Fixed by giving the header a minimum width (f58cf01).
- **F2, Grain's own build output pre-ticked.** Fixed in the fix pass (I2).
- **F3, a rules save over 1 s while the check runs.** Fixed in the fix pass (I3; worst now 894 ms).
- **F4, Move did nothing on the real disk.** There were three causes, one after another:
  1. The footer was a safe-area inset, so the scroll view under it took the clicks (31bbb4b).
  2. Planning waited in the reclaim queue behind slow listings with 10 s timeouts. It now uses the interactive queue, and `os.Logger` lines (subsystem `app.grain`, categories `duplicates` and `trash`) record each step (e0ed4a4).
  3. Those log lines then showed every item refused as "Changed since the scan". **The saved scan stores the root's `st_dev`, and macOS renumbers devices at mount, so after a restart every recheck failed.** This was a 3a bug: Suggestions and Junk trashes failed the same way until a rescan. A loaded snapshot now takes the root's device from the disk when the root is still the folder the scan saw (same inode). Test: `load_takes_the_root_device_from_the_disk_after_a_restart` (a956a03). The trash log now names the refusal reason and the error kind.
- **F5, Settings › Cleanup and Categories opened only 243 pt tall,** cutting off "What's still in Other". A scroll view has no height of its own. Both tabs now take a 480 pt minimum and open at 560 pt.

## Not verified

- The real duplicate groups' contents were not read; only counts and sizes were. The one group that was acted on is the user's own release .dmg.
- The in-app reclassify time is bounded by the screenshot wait (≤ 2 s). The measured figure is the FFI timing above.
