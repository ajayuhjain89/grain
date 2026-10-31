# Next-session prompt (Grain)

Copy everything in the block below into a new Claude Code session opened in `/Users/ayushjain/grain`.
This file is updated after every completed step.

---

```
Continue building Grain, my native macOS storage manager (Rust core + SwiftUI app). Repo: /Users/ayushjain/grain (private GitHub repo ajayuhjain89/grain).

STATE (last updated: 2026-10-31, after M2 Task 30 + fix batch 1; stopped for usage limit)
- Milestone 1 is DONE and on `main`. Results: docs/m1-results.md.
- Milestone 2 (App v1: the map), branch `m2-app-map`. Plan: docs/superpowers/plans/2026-10-31-m2-app-map.md (42 tasks).
  - Tasks 1–30 DONE + fix batch 1 (125188b). Rust 371 tests, Swift 103 + `make perf` (2 budget tests, optimized, serialized). `main` was fast-forwarded to the branch at the user's request (main == m2-app-map at the handoff commit).
  - Ledger with every ruling and carry-in: .superpowers/sdd/2026-10-31-m2-app-map/progress.md (git-ignored; per-task reports, briefs and app-dispatch-common.md beside it). READ IT FIRST.
  - UNCOMMITTED: ffi/Cargo.toml has a partial edit for fix-batch-2 item 4 (required-features for ffi/tests/engine.rs). Keep it or redo it as part of fix batch 2.

NEXT
1. Re-dispatch ONE opus implementer for: fix batch 2 (.superpowers/sdd/2026-10-31-m2-app-map/fix-batch-2-brief.md: secondary label lines ≥4.5:1, darken ink3 to ≥4.5:1 and update the design doc, S tier never truncates the size, clippy --all-targets without features), then Tasks 31–33 (filters, list view, gallery + selection; wire the inspector's hidden "Add to selection"). The dispatch prompt pattern is in the ledger dir (app-dispatch-common.md + brief paths + report path).
2. Then Tasks 34–42 in batches of 2–3. Carry-ins in the ledger: Task 36 right-click "Lock Inspector" for folders; Task 37 replaces AppModel.toast with ToastCenter; Task 40 pixel checks must use RenderLock.
3. The user wants every concern an implementer reports to be fixed in a fix pass right after that batch (not saved for the end).
4. [GUI] steps that need a human are collected in docs/m2-unverified.md and shown to the user at Task 42.
5. One final whole-branch review on opus, ONE fix pass, scoped re-review; then ask the user about merging.

MY STANDING PREFERENCES
- Use the superpowers:subagent-driven-development approach, but EVERY subagent on model opus.
- No per-task reviews; one final opus review at the end + one fix pass.
- Commit after every task; every commit message ends with: Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
- Never touch `main` without asking; push the working branch when asked or at milestones.
- No Xcode: SwiftPM + build script like Lucid. Sign dev builds with my self-signed "Grain Development" certificate (exists in my keychain; untrusted is fine — codesign works), fall back to ad-hoc if missing.
- I prefer cloud credits when available: Linux-safe Rust tasks can go to a cloud session; macOS/Swift tasks must run on this Mac.
- If a usage limit hits, end with an updated copy of this prompt (docs/next-session-prompt.md).

DECISIONS ALREADY MADE (don't re-ask)
- Memory target: ~500 MB at 5M nodes + search index (spec §5 revised).
- System Settings mapping: Apple Intelligence → macOS; VM swap + Other → System Data (reconciled on this Mac).
- Category 0 = unclassified (snapshot v2); layout minimum 90×56 pt; Sunburst map style is out of M2.
- Rust: `source ~/.cargo/env` first in every shell. The Mac has Full Disk Access granted to Claude.

Start by reading docs/next-session-prompt.md (this file) and the M2 plan, run `git log --oneline main..m2-app-map` and `cargo test --workspace --all-features` to confirm state, then continue from NEXT.
```
