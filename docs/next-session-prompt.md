# Next-session prompt (Grain)

Copy everything in the block below into a new Claude Code session opened in `/Users/ayushjain/grain`.
This file is updated after every completed step.

---

```
Continue building Grain, my native macOS storage manager (Rust core + SwiftUI app). Repo: /Users/ayushjain/grain (private GitHub repo ajayuhjain89/grain).

STATE (last updated: 2026-10-31, after M2 Task 22)
- Milestone 1 (read-only Rust engine + `grain` CLI) is DONE, accepted on this Mac, and merged to `main` (2728f28). Results: docs/m1-results.md. Decision records: docs/m1-engine-notes.md, docs/m1-pure-notes.md.
- Milestone 2 (App v1: the map) is in progress on branch `m2-app-map`. Plan: docs/superpowers/plans/2026-10-31-m2-app-map.md (42 tasks).
  - Tasks 1–22: DONE. Rust 367 tests; grain-ffi complete (scan/map/search/trash/history/Put back); `make doctor` (SDK = MacOSX26.5, 27.2 lacks SwiftUIMacros), `make ffi` (universal lib), SwiftPM app shell in app/ signed "Grain Development". Notes: docs/m2-rust-notes.md, docs/m2-unverified.md.
  - Ledger with every ruling: .superpowers/sdd/2026-10-31-m2-app-map/progress.md (git-ignored; per-task reports beside it).
  - Tasks 23–42 (SwiftUI app, audit, perf, acceptance): NOT STARTED unless git log says otherwise.

NEXT
1. Tasks 23–42: dispatch in batches of 2–3 tasks per opus implementer (briefs already extracted in the ledger dir). [GUI] steps that need a human (real FDA grant, visual checks) are collected for the user at Task 42, not done by subagents.
2. Known carry-ins: clippy without --all-features fails (2 test-hooks-only fields in ffi/src/scan.rs); Swift must rescan on RESCAN_NEEDED from refresh_folder; entries cache not counted in memory_report.
3. One final whole-branch review on opus, ONE fix pass, scoped re-review; then ask me how to merge m2-app-map into main.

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
