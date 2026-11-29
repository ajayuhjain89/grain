# M5 part 1 results: fixed-rule floor (2026-11-29)

Design: `docs/superpowers/specs/2026-11-29-fixed-rule-floor-design.md`. Plan: `docs/superpowers/plans/2026-11-29-fixed-rule-floor.md`. Branch `m5-fixed-floor`.

## Why

On the user's M1 (8 GB) Spotlight indexing caused about three restarts a day, so it stays off. With it off, the habit rules suggested almost nothing: of 206 AI images, 0 could ever be suggested; of 556 screenshots, 2.

## What changed

- `core/src/relevance/floor.rs`: fixed waits when no habit is learned. AI images 60 days, screenshots 30, installers in Downloads 30, other never-opened downloads 90, downloads of 100 MB or more that were opened 90.
- `baseline::candidates`: a group with no learned window uses its floor instead of twice the 180-day default. Floor items are at most Medium and are worded as what Grain saw ("Grain hasn't seen this opened in 2 months").
- On a learned window, a never-opened AI image, screenshot or installer with no proof of later opens is decided by its floor instead (never sooner, floor wording). Other downloads keep the proof. The kind-level check (5 real opens ever) stays.
- Rows that mix floors, kinds, or floor and habit items quote no wait and say only what Grain saw.
- The Spotlight-off note now reads: "Some suggestions use fixed waits instead of your habits, and go no higher than “Fairly sure”. With Spotlight on, Grain learns your habits sooner."
- Rows: a big download opened once joins the Downloads row; installers say whether they were opened; the evidence line for floor items quotes no number.
- Keep clicks stretch a floor (`floor / multiplier`, at most 365 days); Trash never shortens it. Applied in `smart::evaluate` and again in the FFI learning layer over cached results.

## Real data, before and after (read-only diagnostic over the saved feature store)

Candidates before the content check, which still protects anything that looks personal:

| Kind | Files | Before | After |
|---|---|---|---|
| AI images | 206 | 0 | 149 |
| Screenshots | 556 | 2 | 410 |
| Installers | 22 | 0 | 18 |
| Videos | 136 | 2 | 7 |
| Other images | 2,352 | 153 | 153 |
| Documents | 780 | 81 | 81 |

Screenshots have a learned 1-day habit on this Mac (from 27 screenshots, mostly filed) but no proof of later opens, so the 30-day floor decides them (final review C1).

## Tests

`cargo test --workspace --all-features` and `cargo clippy --workspace --all-features -- -D warnings`: all pass. A fresh whole-branch review found two issues (C1, I1); both are fixed with tests. New tests in `floor.rs`, `baseline.rs`, `core/tests/smart.rs` and `ffi/tests/relevance.rs`. Six older tests that checked the generic fallback and proof rules with screenshots now use PDFs, a kind without a floor, so they keep guarding those rules.
