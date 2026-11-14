# Milestone 3b results — Smart suggestions (draft)

Branch `m3b-smart-suggestions`, from `main` at c11964b (BASE dfca9b6). Draft written at Task 13; the real-disk acceptance section is pending (it needs the user's OK to read real personal files and use the screen).

## What 3b adds

- **Smart groups as ordinary Suggestions rows:** "Screenshots you don't go back to", "Downloads you never opened", "AI images you made once", "Videos you haven't watched in a year" and "Installers you already used". The last two replace 3a's age-only packs (`downloads.videos`, `installers.old`). Every smart rule is `review`, `comes_back = no` and `action = trash`, and none is ever part of "Clean N safe items".
- **Usage, not age:** each kind of file in each folder has its own reuse window: the 90th percentile of "last use − date added". A file is suggested only when it has gone unused for `max(2 × window, 14 days)`. A file that was never opened needs proof that use is recorded there: 5 other files in its group opened after it arrived. Low confidence is never suggested.
- **Spotlight off (this Mac):** the last-opened fallback. Each file carries its own last-opened date and birth time, so no index is needed. Suggestions from it are at most "Fairly sure", and a quiet note in Suggestions explains what Grain goes by and how to turn Spotlight on.
- **A last-opened stamp at arrival is not an open:** browsers and `screencapture` stamp the date when the file is created. A stamp within 120 s of the date added counts as "never opened" (the 5-file proof applies) and reads "arrived N ago, not opened since".
- **Personal files are never suggested:**
  - Pass 2 reads only candidates: text through PDFKit, `NSAttributedString` and plain text (first 1 MB), and images through Vision, all on the Mac.
  - Anything sensitive, `maybe` or unknown stays out of every suggestion, Junk files row, Clean action and total.
  - Such files appear only in "Probably important to you". That page is the quiet line at the end of Suggestions ("N files kept out because they look personal ›"), and it opens in place: by category, 50 files at a time, each with its reason and "Not sensitive".
- **Learning:** Trash, Keep, Not now and Put back move a per-(kind, folder) multiplier, bounded to [0.25, 2.0], that drifts back to 1.0. A group is hidden below 0.5. Settings › Cleanup has "Learn from my choices" and "Reset what Grain learned" (with a confirmation).
- **Explained:**
  - "How suggestions work" gains "How Grain decides" (your usual window, what counts as personal, learning).
  - A smart detail shows "Times opened" and "never opened", and Space opens Quick Look.
  - "Still reading N images" shows while pass 2 runs.
- **No new screen or sidebar item** (user, 2026-11-14).

## Suites

- `make lint && perl -e 'alarm 2700; exec @ARGV' make test`: **exit 0** at Task 13 (2026-11-14). Core lib 495, smart 13 and the rest green; FFI lib 14, engine 38, reclaim 24, relevance 12; Swift parallel 296, window renders 66, UI audit 8 tests (747 s), perf 11. It covers the core suite (lib and `tests/smart.rs`, including the seeded anti-goal property test with 3a findings and fallback usage), the FFI suites (lib, engine, reclaim, relevance), the parallel Swift suite, the window renders (including the new smart renders and learning settings), the UI audit (every state light → dark → light, now with `suggestions-smart`, `suggestions-spotlightOff`, `suggestions-protectedList` and `suggestions-smartDetail` at 1000, 1280 and 1728 pt, plus Settings › Cleanup with the learning controls) and the perf budgets.
- Anti-goal tests: no sensitive, `maybe` or unknown file appears in any suggestion, Junk row, Clean action or total; age alone never suggests; a missing signal is never "unused"; the feature store holds no extracted text (grep test).

## Perf

| Measure | Budget | Result (this Mac, 2.82M-node snapshot) |
|---|---|---|
| `suggestions()` cold, no features (3a budget) | ≤ 300 ms | worst 240 ms (Task 7), 286 ms (Task 0 run) |
| Smart scoring added to `suggestions()` with features cached | ≤ 100 ms | delta in the noise (−8 ms worst) with synthetic features for 9,313 in-scope files; the smart layer runs on the prefetch thread, about 36 ms (Scope 9, Baselines 12, evaluate 15); the first `suggestions()` after the warm-up takes 0.0 ms with 5 smart rows |
| Spotlight bulk query over home | ≤ 30 s | 0 results in 0.077 s (indexing is off on the Data volume); scale proxy 217,609 results in 6.0 s |
| Last-opened fallback pass over the scope | well under 30 s | 9,105 records in 1.48 s (walk 0.50 s, reads 1.17 s) |
| Vision per image (synthetic screenshots, warm) | — | about 104 ms; about 70 s once for the first-ever model compile |
| Pass 2 over the real candidates (911 waiting, 788 images, after the fallback pass) | — | **pending** (real-disk step) |

## Real disk (pending: needs the user's OK)

To be filled after the read-only run of `make app` on this Mac (Task 13 step 3), with about 2 minutes of screen. `scripts/ui-audit.sh` (a real on-screen window) was not run in this draft; the new states pass `UIAuditTests` offscreen.

- Do screenshots in `~/Documents` and the AI images show as smart groups with baseline reasons, at "Fairly sure" (fallback) and with the Spotlight note? — pending
- Does any CV, result or ID scan show only under "Probably important to you"? — pending
- Do iPhone backups and AI chat histories appear nowhere? — pending
- `smart_ms`, the Spotlight query time, the number of images read by pass 2, and how many screenshots weak terms or document detection protect — pending

## Open findings

- See the Concerns in the Task 12–13 report.
