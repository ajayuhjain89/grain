# Next session prompt (Grain, milestone 4 "Live", branch m4-live)

Continue milestone 4 on branch `m4-live`. Do not touch `main` without asking. Use subagent-driven development, pick each subagent's model by task, and commit after every task (each commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`). Ledger: `.superpowers/sdd/2026-11-26-m4-live/progress.md`, which is git-ignored, so trust it and `git log`.

## Done
- Tasks 1–16 and 16b, the final Opus review plus its fix pass (ca47ef4), and three leftover fixes (f1e07ad).
- `make test`, `make lint`, `scripts/app-lint.sh` and `make perf` passed on f1e07ad. `scripts/ui-audit.sh` reports 993 views, 0 issues. dc8c9a2 makes the audit skip map blocks that don't exist at 1000 pt; it failed the same way on main.
- On-screen checks on this Mac: a new file shows in 1.8 s and a delete in 2.7 s, the alert fires, the 15 GB jump shows in both the CLI and the app, and the menu bar works (popover, close, Open Grain, Quit in 2 s, amber dot).
- Fixes for the findings from the on-screen checks: 8879250 (F3), 156bc61 (F4, F6), 0f665c0 (F1, F2, F5). Details are in `.superpowers/sdd/2026-11-26-m4-live/onscreen-findings.md` and `onscreen-fix-report.md`. With no window open, idle CPU went from 15.7 s to 0.67 s per minute of batches, measured headless.
- After 0f665c0 only targeted tests were run. UIAuditTests and the full `make test` were not.

## Left
1. **Idle CPU with the window open is still high.** On this Mac it measured about 60%, with spikes to 196%; the screen was locked and the window was open but nobody was looking. `sample` shows `lens::inspect::Facts::of`, `SearchIndex::build_with`, `FileTable::build`, `Projection::new` and `Derived::build` running on every batch.
   - Fix by treating a hidden or occluded window, a locked screen or an inactive app as "not viewing" (`Engine.set_viewing(false)`), driven by `NSWindow.occlusionState` and the screen-lock notifications.
   - When viewing, rebuild the search index only when a search is used, and recompute inspector facts only when the inspector is shown and its data changed.
   - Add a test.
   - Then re-measure idle CPU on screen with the window closed AND with the window open. The user only wants this CPU re-check done on screen; the other on-screen checks already passed.
2. **F6 is untested on screen:** check that AXPress on "Open Grain" works.
3. **Wrap up:**
   - Write `docs/m4-results.md`: what changed, the checks, and what wasn't checked by hand (notifications need the user to approve macOS's prompt).
   - Update this file for milestone 5.
   - Commit `docs: milestone 4 Live — results`, push `m4-live`, and ask before merging to `main`.
