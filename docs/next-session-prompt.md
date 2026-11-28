# Next session prompt (Grain)

Milestone 4 "Live" is finished on branch `m4-live` and pushed. It is waiting for the user's OK to merge into `main`; never merge without asking. The results are in `docs/m4-results.md`.

## Next
1. Merge `m4-live` into `main`, if the user hasn't already said yes. Ask first.
2. **The Grain website** (the user's next request).
   - Design it from the product, the way the references do: https://twin-desk.vercel.app/ (sketchbook look, problem-first cartoons, click-to-try live demo, a download button that stays on screen) and https://ardia.dev/ (bold painterly hero, the live app as the hero, benchmarks with honest small print).
   - Start with brainstorming: one idea that runs through the art, copy and interaction. Then mockups to pick a look, then build.
   - Ideas already floated:
     - the treemap as the hero visual
     - a clickable demo on a pretend disk
     - problem first: "System Data 108 GB — what is that?"
     - a proof section: scan time, idle CPU (8.3 % with the window open, 1.8 % in the menu bar), never reads file contents, nothing leaves the Mac, every cleanup can be put back
     - one feature at a time
     - "Download for macOS" always on screen
3. Then milestone 5.

## Open items from m4 (see `docs/m4-results.md`, "Left for later")
- An APFS clone counts as growth, so a large clone can raise a false fast-growth alert.
- UIAuditTests and the full `make test` were last run on f1e07ad. Run them before the merge.

## Standing preferences
- Use subagent-driven development, and pick each subagent's model by task.
- No per-task reviews: one final Opus review, then one fix pass.
- Commit after every task. Each commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- No Xcode: SwiftPM plus the scripts.
- Check things on this Mac with the user away from the computer.
- If a usage limit hits, update this file.
