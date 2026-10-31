# Next-session prompt (Grain)

Copy everything in the block below into a new Claude Code session opened in `/Users/ayushjain/grain`.
This file is updated after every completed step.

---

```
Continue building Grain, my native macOS storage manager (Rust core + SwiftUI app). Repo: /Users/ayushjain/grain (private GitHub repo ajayuhjain89/grain).

STATE (last updated: 2026-10-31, during M2 Tasks 18–20)
- Milestone 1 (read-only Rust engine + `grain` CLI) is DONE, accepted on this Mac, and merged to `main` (2728f28). Results: docs/m1-results.md. Decision records: docs/m1-engine-notes.md, docs/m1-pure-notes.md.
- Milestone 2 (App v1: the map) is in progress on branch `m2-app-map`. Plan: docs/superpowers/plans/2026-10-31-m2-app-map.md (42 tasks).
  - Tasks 2–13: DONE (cloud session) incl. its final review + fixes; verified on this Mac (295 tests pass, real-disk scan OK: macOS 34 GB / System Data 98 GB). Notes: docs/m2-rust-notes.md, docs/m2-rust-review.md, docs/m2-unverified.md.
  - Tasks 14–17: DONE locally (200e163..23fa7a2; 327 tests). Rulings: .superpowers/sdd/2026-10-31-m2-app-map/task-14-17-report.md (git-ignored) — key ones copied into docs/m2-rust-notes.md by the FFI step.
  - Tasks 18–20 (grain-ffi): DONE locally (6c1cd13, then Task 19 and Task 20 commits; carry-ins done). Report: .superpowers/sdd/2026-10-31-m2-app-map/task-19-20-report.md (git-ignored); rulings in docs/m2-rust-notes.md.
  - Task 1 (Mac toolchain check / `make doctor`) was skipped by the cloud — do it when Task 21/22 starts.

NEXT
1. Tasks 18–20 are committed (check git log); their local review is still due with the final review.
2. (was) Tasks 18–20: `grain-ffi` UniFFI crate (Engine, refs, errors, panic guard; scan/map/search; trash/history/Put back). UniFFI pinned =0.28.3.
3. Task 21: `make ffi` — universal static lib (lipo arm64+x86_64), Swift bindings, C module `grain_ffiFFI` for SwiftPM.
4. Tasks 22–42: the SwiftPM app in `app/` (no Xcode — built like ~/lucid-macos: Package.swift + build.sh + codesign; Swift Testing). Then UI audit (offscreen render, both themes), perf checks, acceptance (scan → explore → trash → Undo → Put back).
5. One final whole-branch review on opus, ONE fix pass, scoped re-review; then ask me how to merge m2-app-map into main.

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
