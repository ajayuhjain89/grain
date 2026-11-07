# Next-session prompt (Grain)

Copy everything in the block below into a new Claude Code session opened in `/Users/ayushjain/grain`.
This file is updated after every completed step.

---

```
Continue building Grain, my native macOS storage manager (Rust core + SwiftUI app). Repo: /Users/ayushjain/grain (private GitHub repo ajayuhjain89/grain).

STATE (last updated: 2026-11-07, all automated M2 work done)
- Milestone 1 is DONE and on `main`. Results: docs/m1-results.md.
- Milestone 2 (App v1: the map), branch `m2-app-map`. Plan: docs/superpowers/plans/2026-10-31-m2-app-map.md (42 tasks).
  - Tasks 1–42 DONE + fix batches 1–4 + final whole-branch review (opus) + ONE fix wave (acee140, 19b157e, e12b291) + scoped re-review: all findings addressed. Controller verified e12b291: `make test` exit 0 (Rust 382; Swift 178 + 9 + 6 UI audit + 11 perf). Results: docs/m2-results.md (human rows "pending").
  - `main` was last fast-forwarded at 37bcf0c (Task 33); it is behind the branch — don't touch it without asking.
  - Ledger: .superpowers/sdd/2026-10-31-m2-app-map/progress.md (git-ignored); final-review.md, final-fix-report.md, final-rereview.md beside it.
  - Deferred minors (OK for merge per re-review): page fetch on main thread not guaranteed cached (M3); panic mid-write leaves index inconsistent; thumbnail key uses scan-time mtime; fallback whole-folder refresh can show a just-trashed item until rescan; folder re-read during rescan install blocks trash calls; Finder Put Back during a rescan hides the item until the next scan.
  - 401 empty `grain-test-*.plist` files from old test runs sit in ~/Library/Preferences (tests no longer create them) — ask the user before deleting.

NEXT
1. The user runs the hand checks in docs/m2-unverified.md: "Task 40" (keyboard/focus/VoiceOver/right-click, both themes), "Task 42" (real-disk acceptance incl. a real Trash + Put back of a throwaway mkfile), "Final-review fixes" (⌘⌫ routing). Record results in docs/m2-results.md; fix anything they find (one opus fix agent, then make test).
2. Ask the user about merging m2-app-map into main (fast-forward) and pushing; then delete the SDD workspace and collect its Ruling lines for the user.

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
