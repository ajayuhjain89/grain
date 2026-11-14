# Milestone 3b results — Smart suggestions

Branch `m3b-smart-suggestions`, from `main` at c11964b (BASE dfca9b6). Written at Task 13 and brought up to date after the final review's fix pass (part 1 `8c534da..27f7757`, engine and content reader; part 2 from `27f7757`, app and docs), 2026-11-14.

## What 3b adds

- **Smart groups as ordinary Suggestions rows:** "Screenshots you don't go back to", "Downloads you never opened", "AI images you made once", "Videos you haven't watched in a year" and "Installers you already used". The last two replace 3a's age-only packs (`downloads.videos`, `installers.old`). Every smart rule is `review`, `comes_back = no` and `action = trash`, and none is ever part of "Clean N safe items".
- **Usage, not age:** each kind of file in each folder has its own reuse window: the 90th percentile of "last use − date added". A file is suggested only when it has gone unused for `max(2 × window, 14 days)`. A file that was never opened needs proof that use is recorded there: 5 other files in its kind and folder opened after it arrived. Low confidence is never suggested.
- **User decision D1 (2026-11-14):** a kind counts as recorded once 5 of its files have a real open (replaces the 10 % rule). A never-opened file with its 5-file proof stays "Fairly sure" on the 180-day default window.
- **Spotlight off (this Mac):** the last-opened fallback. Each file carries its own last-opened date and birth time, so no index is needed. Suggestions from it are at most "Fairly sure", and a quiet note in Suggestions explains what Grain goes by and how to turn Spotlight on.
- **A last-opened stamp at arrival is not an open:** browsers and `screencapture` stamp the date when the file is created. A stamp within 120 s of the date added counts as "never opened" (the 5-file proof applies) and reads "arrived N ago, not opened since". The detail's "never opened" says on hover that an open in the first 2 minutes can't be told apart (final review M3).
- **Personal files are kept out:**
  - Pass 2 reads only candidates, on the Mac: text through PDFKit, `NSAttributedString` and plain text (first 1 MB), images through Vision. Scanned PDF pages (under 200 characters of text) are read by Vision, up to 6 per file; a PDF with scanned pages left unread is Unknown (final review C1).
  - Anything sensitive, `maybe` or unknown stays out of every suggestion, Junk files row, Clean action and total.
  - The label follows the evidence (most strong terms, then a validated number…), with "Other personal files" when no category is clear. Number checks only count whole, standalone number groups outside tables (I1, I2). Long documents (over 2,000 words) count terms only in the title area, when repeated, or in clusters (user decision D2).
  - Such files appear only in "Probably important to you": the quiet line at the end of Suggestions ("N files kept out because they look personal ›") opens in place, by category, 50 files at a time, each with its reason and "Not sensitive".
  - **"Not sensitive" asks first** ("Mark <file> as not sensitive?" · "Grain will be able to suggest this file. You can protect it again in Settings › Cleanup."), its toast has Undo, and Settings › Cleanup lists the marked files under "Marked not sensitive" with "Protect again" (I5). "Reset what Grain learned" leaves those marks alone, and says so.
- **Learning:** Trash, Keep, Not now and Put back move a per-(kind, folder) multiplier, bounded to [0.25, 2.0], that drifts back to 1.0. A group is hidden below 0.5 (four Keeps). One action counts once per group, so a batch trash and its Undo don't hide a group (I7). Settings › Cleanup has "Learn from my choices" and "Reset what Grain learned" (with a confirmation).
- **Explained:**
  - A smart row's reason describes its group; each file's own sentence is under its path in the detail, without the habit they share (I4).
  - "How suggestions work" gains "How Grain decides" (your usual window, what counts as personal including how much of a long document is read, learning).
  - A smart detail shows "Times opened" and "never opened", and Space opens Quick Look.
  - "Still reading N images" shows while pass 2 runs. Pass 2 reloads Suggestions only when the page changed, at most every 10 s, and once at the end (M8).
- **Accessibility:** a suggestion row's name is its AXDescription (System Events `description`, not `name`), with no "Opens it" hint replacing the tooltips; rows carry their id as AXIdentifier. Each protected file reads as one element (M1).
- **No new screen or sidebar item** (user, 2026-11-14).

## Suites

- **After the fix pass (part 2), 2026-11-14:** `make lint && perl -e 'alarm 2700; exec @ARGV' make test`: **exit 0**. Core lib 510, smart 14 and the rest green; FFI lib 14, engine 38, reclaim 24, relevance 14; Swift parallel 301, window renders 71, UI audit 8 tests (772 s), perf 11. `scripts/ui-audit.sh` (real window): **780 views, 0 issues**.
- **Task 13 (before the fix pass):** exit 0. Core lib 495, smart 13; FFI lib 14, engine 38, reclaim 24, relevance 12; Swift parallel 296, window renders 66, UI audit 8 tests (747 s), perf 11.
- **Fix pass part 1:** core 510 + smart 14, FFI 14/38/24/14, focused Swift 115 (3 C1 tests with real Vision), `make lint` green.
- Coverage: the core suite (lib and `tests/smart.rs`, including the seeded anti-goal property test and the synthetic-text verdicts), the FFI suites, the parallel Swift suite, the window renders (smart renders, the "Not sensitive" confirmation, "Protect again", the accessibility tree of smart rows and the protected list), the UI audit offscreen (every state light → dark → light, now with `suggestions-notSensitiveAsk`) and the perf budgets.
- Anti-goal tests: no sensitive, `maybe` or unknown file appears in any suggestion, Junk row, Clean action or total; age alone never suggests; a missing signal is never "unused"; the feature store holds no extracted text and no zip member names (grep tests).

## Perf

| Measure | Budget | Result (this Mac, 2.82M-node snapshot) |
|---|---|---|
| `suggestions()` cold, no features (3a budget) | ≤ 300 ms | after the fix pass (`GRAIN_REAL_DISK=1 make perf`): 215, 280, 296 ms over 3 loads, worst **296 ms** (close to the budget; earlier 240 and 286 ms) |
| Smart scoring added to `suggestions()` with features cached | ≤ 100 ms | after the fix pass: `smart_ms` delta median −28 ms (with features median 246 / worst 248 ms vs without median 274 / worst 399 ms, the 399 being the first cold load), synthetic features for 9,313 in-scope files, 5 smart rows; the smart layer runs off the `suggestions()` path, worst 42 ms (scope 9–12, baselines 12–15, evaluate 15–16); first `suggestions()` after the warm-up 0.1 ms. Synthetic features, so the real labels are not measured here |
| Spotlight bulk query over home | ≤ 30 s | 0 results in 0.077 s (indexing is off on the Data volume); scale proxy 217,609 results in 6.0 s |
| Last-opened fallback pass over the scope | well under 30 s | 9,105 records in 1.48 s (walk 0.50 s, reads 1.17 s) |
| Vision per image (synthetic screenshots, warm) | — | about 104 ms; about 70 s once for the first-ever model compile. Scanned PDFs now take up to 6 pages (under about 1 s a file) |
| Pass 2 over the real candidates | — | both passes finished within about 4 min at the 2026-11-14 acceptance (no "Still reading" line after). Not timed precisely; re-check after the fix pass (the store version change makes pass 2 read every candidate again on first launch) |

## Real disk (2026-11-14 acceptance, before the fix pass)

Run by the controller with the user's OK: read-only, app build at `8c534da`. Spotlight indexing is off on this Mac, so Grain used the last-opened fallback.

- **Opening:** Suggestions opened instantly with fixed rows. Pass 1 and pass 2 finished within about 4 min. "You could free" went from 38 to 39 GB.
- **Smart rows: 1.** "Downloads you never opened", 80 MB, review, "Fairly sure". Its reason quoted one file ("This one is 1 year old…"). **Addressed** by fix part 1 (I4): the row's reason describes the group and each file's sentence is in the detail. With D1, screenshots in `~/Documents` (19 real opens) and AI images (5) now qualify by the metadata count. **Re-check after the fix pass.**
- **Spotlight note:** shown, with "Show how". The admin-only note was intact.
- **Protected: 58 files** ("58 files kept out because they look personal ›"). The page opened in place with categories, reasons and "Not sensitive". Mislabels found:
  - lecture and course PDFs (bit manipulation, logic gates, C programming, K-maps, an RDBMS lecture) labelled "Looks like an identity document": 7 through Vision's "photo of a document" on rendered slides, 10 through text;
  - income-tax PDFs labelled identity instead of money and tax.
  **Addressed** by fix part 1 (I1 number checks, I2 labels by evidence, I3 document photos only for camera photos, D2 long documents). On synthetic copies the study notes are now not sensitive and the tax papers are "Money and tax". The real count is **not re-measured** (the fix pass doesn't read personal file contents). **Re-check after the fix pass.**
- **Accessibility:** suggestion rows showed no `name` to System Events, only the hint "Opens it", and the tooltips were gone. **Addressed** by fix part 2 (M1); the name is the AXDescription. See "Fix pass, part 2".
- **Not done at the acceptance:** the smart detail by hand (Times opened, never opened, Quick Look); `scripts/ui-audit.sh` in a real window; `GRAIN_REAL_DISK=1 make perf` after the arrival-stamp fix (now run, see below).
- iPhone backups and AI chat histories are protected folders (3a follow-up) and were not seen anywhere.

## Fix pass, part 2

Details in `.superpowers/sdd/2026-11-13-smart-suggestions/fix-2-report.md`.

- Suites, the real-window UI audit and the real-snapshot perf: see above (all green).
- **Accessibility check:** the in-process AX tree (what VoiceOver and System Events read) gives each suggestion row its name as AXDescription, no "Opens it" help, and its rule id; the protected line and each protected file are readable. Reading it with System Events (`description of`) wasn't possible here: the UI audit's window isn't exposed to System Events, and reaching Suggestions in a normal launch needs a click on the real screen, which this pass doesn't do. **Re-check by hand:** `description of` a suggestion row in the running app.
- The mockup's "Biggest wins" is a donut like the app's (checked in the browser pane).

## Open findings

- **Re-check after the fix pass, on the real disk:** the number of smart rows and protected files, the labels of the protected files, the smart detail by hand, and pass 2's time on first launch (store version 3 re-reads every candidate).
- **Not done (judged out of scope):** the card-shaped region check for document photos (I3); an Undo that cancels a trash's learning instead of applying Put back ×0.7 (I7); Spotlight's use count to tell an early open from an arrival stamp (M3); the reclaim slot held during a utility-QoS build (M9) and the store clone in `apply_pending` (M10), both unmeasured on a Spotlight-on Mac; `.dmg` / `.pkg` judged by their download source alone (M12). Smart rows stay in Junk files' "Gone for good" (M13, spec §6.4 and preflight).
- **More PDFs are Unknown:** slide decks with more than 6 sparse pages, scanned pages after page 20, and PDFs over 200 pages are never suggested.

## Re-check after the fix pass (2026-11-14, this Mac, Spotlight indexing off → fallback)

App built at the fix-pass head, relaunched, Suggestions opened through accessibility; read-only, nothing trashed.

- **Pass 2 time:** finished about 74 s after launch (store v3 re-read every candidate; "Still reading 172 images" at 20 s).
- **Smart rows: 3** (was 1), all review, "Fairly sure":
  - "Downloads you never opened", 91 MB — "You usually stop opening images in Downloads after 9 days. These 36 haven't been opened since they arrived, the newest 2 months ago."
  - "AI images you made once", 6 MB (2 images) — 180-day default window with the never-opened proof.
  - "Screenshots you don't go back to", 2 MB (3 screenshots, 29-day window).
  - Row reasons now describe the group.
- **Protected: 163 files** (was 58), by category: Identity documents 4, Money and tax 13, Medical 5, Education and work 7, Keys/passwords/secrets (backup and recovery codes, plus some diagrams), Private messages 6, Personal photos and recordings 116 (mostly WhatsApp images — I6), Other personal files 4.
  - The lecture and course PDFs are no longer "identity documents"; the income-tax papers are under Money and tax; the real ID card image, marksheets, admit card and recovery-code files are protected under the right labels.
  - Remaining over-protection (safe direction): a CS project about a clinic (ER diagrams, an ICMI paper, a hackathon PDF) under Medical; some ER diagrams under keys/passwords (a "password" field in the diagram); "…RDBMS Recording…pdf" under Personal photos and recordings (its name). Not suggested, so no risk — a follow-up can tighten name and diagram rules.
- **Not re-checked by hand:** the smart detail view (Times opened / never opened / Quick Look) and `description of` on a row.
