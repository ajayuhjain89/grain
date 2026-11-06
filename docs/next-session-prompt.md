# Next-session prompt (Grain)

Copy everything in the block below into a new Claude Code session opened in `/Users/ayushjain/grain`.
This file is updated after every completed step.

---

```
Continue building Grain, my native macOS storage manager (Rust core + SwiftUI app). Repo: /Users/ayushjain/grain (private GitHub repo ajayuhjain89/grain).

STATE (last updated: 2026-11-06, fix batch 4 stopped mid-way at the user's request)
- Milestone 1 is DONE and on `main`. Results: docs/m1-results.md.
- Milestone 2 (App v1: the map), branch `m2-app-map`. Plan: docs/superpowers/plans/2026-10-31-m2-app-map.md (42 tasks).
  - Tasks 1–39 DONE + fix batches 1–3. Controller verified Tasks 37–39 at 694dbfc: `make test` 3/3 green (Rust 373; Swift 168 + 9 + 2 perf). `main` was last fast-forwarded at 37bcf0c (Task 33); it is behind the branch — don't touch it without asking. README.md at the root.
  - Ledger with every ruling and carry-in: .superpowers/sdd/2026-10-31-m2-app-map/progress.md (git-ignored; per-task reports, briefs and app-dispatch-common.md beside it). READ IT FIRST.
  - Fix batch 4 (brief: fix-batch-4-brief.md) is UNCOMMITTED in the working tree (12 modified + 3 new files: app/Sources/Grain/App/Sleeper.swift, app/Tests/GrainTests/Support/{Locked,ManualSleeper}.swift; Rust: core/src/lens/mod.rs, ffi/src/{engine,trash}.rs, ffi/tests/engine.rs). Its report fix-batch-4-report.md is mostly written: flake root cause = main-actor starvation vs wall-clock asserts → injectable Sleeper + ManualSleeper; map Free grows in Rust per history id (Swift locallyFreed removed); RED table for 37/39 tests; render tests now count drawn pixels. Placeholders FILL_FILES / FILL_CONCERNS / FILL_GREEN_RUNS are still unfilled.
  - Second (finisher) agent, stopped at the user's request right after: 5/5 consecutive full `make test` GREEN on this uncommitted tree (Swift 168 + 9 + 2 perf every run; Rust all ok) and clippy clean (per agent). The earlier single-test hang of `accessGrantedStartsTheScanAutomatically` did not recur; the report has no hang-cause section yet and still has the FILL_GREEN_RUNS placeholder.

NEXT
1. Finish fix batch 4 (small, one opus agent or quick controller check): `git diff` for leftover RED breakage; confirm ManualSleeper waits fail fast (bounded) so a test can't hang; fill FILL_GREEN_RUNS (5/5 green, 2026-11-06) + a hang note in fix-batch-4-report.md; `cargo fmt --all --check`, scripts/app-lint.sh; ONE `make test`; commit `fix(app): deterministic timing tests, map Free grows after Trash` (Co-Authored-By line).
2. Tasks 40–42 (UI audit — pixel checks through RenderLock, MapScreen.swift split; perf; acceptance).
3. [GUI] steps that need a human are in docs/m2-unverified.md; show them to the user at Task 42.
4. One final whole-branch review on opus, ONE fix pass, scoped re-review; then ask the user about merging.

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
