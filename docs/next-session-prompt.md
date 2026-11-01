# Next-session prompt (Grain)

Copy everything in the block below into a new Claude Code session opened in `/Users/ayushjain/grain`.
This file is updated after every completed step.

---

```
Continue building Grain, my native macOS storage manager (Rust core + SwiftUI app). Repo: /Users/ayushjain/grain (private GitHub repo ajayuhjain89/grain).

STATE (last updated: 2026-11-01, after M2 Task 33; stopped for usage limit)
- Milestone 1 is DONE and on `main`. Results: docs/m1-results.md.
- Milestone 2 (App v1: the map), branch `m2-app-map`. Plan: docs/superpowers/plans/2026-10-31-m2-app-map.md (42 tasks).
  - Tasks 1–33 DONE + fix batches 1 and 2. `main` is fast-forwarded to the branch at the user's request (main == m2-app-map at the handoff commit). README.md at the root.
  - Ledger with every ruling and carry-in: .superpowers/sdd/2026-10-31-m2-app-map/progress.md (git-ignored; per-task reports, briefs and app-dispatch-common.md beside it). READ IT FIRST.
  - The Task 33 agent was stopped right after its commit (832cccf) while adding more tests. Verify Task 33's tests against its brief, and that the inspector's "Add to selection" carry-in is wired. task-31-33-report.md may be incomplete.

NEXT
1. Run `make test` to confirm the state. Then dispatch ONE opus implementer for any missing Task 33 tests + the concerns in task-31-33-report.md, then Tasks 34–36 (Quick Look, ⌘K search, keyboard + right-click menu; Task 36 adds "Lock Inspector" for folders). Dispatch pattern: app-dispatch-common.md + brief paths + report path.
2. Then Tasks 37–39 (Trash + Undo — replace AppModel.toast with ToastCenter; history + Put back; Settings), then 40–42 (UI audit — pixel checks through RenderLock; perf; acceptance).
3. The user wants every concern an implementer reports fixed in a fix pass right after that batch.
4. [GUI] steps that need a human are in docs/m2-unverified.md; show them to the user at Task 42.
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
