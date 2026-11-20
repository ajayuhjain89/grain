# Suggestions, refined — results (2026-11-18)

Branch `suggestions-refined` (from main db42062). Spec: `docs/superpowers/specs/2026-11-18-suggestions-refined-design.md`.
Plan: `docs/superpowers/plans/2026-11-18-suggestions-refined.md`. Mockups: `docs/mockups/suggestions-refined.html`
(the user picked option B).

## What changed
- **Header (Suggestions only):** "You could free / 39 GB / of 42 GB on disk", plus one quiet line, "Also 3.6 GB purgeable · 143 KB
  in the Trash  Show Trash". The shared amount and the pill explanations moved into tooltips. `ReclaimHeader` gained
  `style: .compact`, and Junk files and Duplicates keep `.pills`.
- **Groups:** "Safe to clean · 7.3 GB" (with a small **Clean all** button; its tooltip and VoiceOver label are the full
  "Clean N safe items · X GB") and "Review first · 31 GB". Each heading has a swatch in the ring's colours. "Couldn't tell" is a third,
  one-line heading.
- **Rows:** two lines, the title over a one-line reason (the full reason is on hover). Each row keeps its confidence dots and size, and
  ends in a chevron. The safety tag and the evidence line are gone from rows: the group heading says the safety, and the
  detail's "Why Grain suggests this" shows the evidence. The action ("Move to Trash" / "Review") appears when you point at the row,
  when it has keyboard focus, or always with VoiceOver on. It is always in the accessibility tree, a hidden one takes no clicks,
  and clicking the empty slot opens the row.
- **Notes:** the Spotlight note is now one sentence, with the rest (including the "Fairly sure" ceiling) behind "Show how". The
  protected link gained a shield icon. Loading placeholders now take the new row and header shape.
- Unchanged: the engine, ordering, confidence, Keep / Not now, the detail view, "Probably important to you", trash with Undo,
  Put back, and the inspector rings.

## Checks
- `make test`: Rust passed, and all Swift suites passed (326 + 87 window-render + perf + audit suites). `make lint` and `scripts/app-lint.sh` are clean.
- `scripts/ui-audit.sh`: `audit-done 861 views, 0 issues`, both before and after the fix pass.
- Final review (Opus) found no critical defects. The fix pass covered all 9 findings: the hidden action no longer catches clicks, VoiceOver
  always shows the action, the icon tile no longer disappears on hover, the error, placeholder and "Couldn't tell" alignment is fixed, the placeholder
  header is compact, the compact header falls back to a stacked layout when narrow, there are no empty tooltips, and hover resets when a row disappears.
- On this Mac at 1280×800, capturing Grain's window only: dark mode (the system appearance) and light mode (Grain's own theme
  set to light for the check, then removed). The list, both groups, Clean all, the end of the list (admin note, Spotlight
  note, protected link) all look right. Pressing a "Review" action through AXPress opens the detail with its evidence in the
  inspector, and Esc goes back.

## Not checked by hand
- The pointer-hover reveal itself: the check didn't move the user's pointer. It is covered by the code review, and the button's
  presence and press by tests and AX.
- Trash + Undo and Put back were not run on the real disk this time. Their code paths are unchanged, and the render and flow tests pass.

## Note for later
With grouping, many small safe rows can push the biggest review rows below the fold (here 9 safe rows sit above a
12 GB review row). If that bothers the user, an option is to put the group with the biggest total first, or to collapse the
safe group to its top few rows.

## Round 2: "more refined" (user's picks: all four)
- **Quieter rows:** no lines between rows (a row lights up on hover), a plain 15 pt grey icon instead of a tile, title and
  size in medium weight, the chevron right after the size. The action appears in a slot before the size.
- **Confidence only when unsure:** "Sure" rows show nothing; others show a small grey "Fairly sure" or "Not sure" in
  the slot, with the dots' explanation as its tooltip. VoiceOver and the detail still give every row's confidence.
- **Show 4, then more:** each group (and "Couldn't tell") shows its first 4 rows, then "Show 26 more · 9.4 GB" or "Show
  fewer". A group of 5 shows all 5. The open groups are kept in `SuggestionsModel.expandedGroups`, so they stay open
  across the detail view.
- **Bigger group first:** the group that frees more comes first (safe first on a tie).
- Checks: `make test-swift` passes (326 + 90 window-render + perf + audit suites). `scripts/app-lint.sh` is clean, and
  `scripts/ui-audit.sh` reports `audit-done 861 views, 0 issues`. Screen check on this Mac at 1280×800,
  Grain's window only: dark (the system appearance) and light (Grain's own theme, set back afterwards) look right. Review
  first (31 GB) is on top with 4 rows and "Show 24 more · 9.8 GB", then Safe to clean, and the footer is visible without
  scrolling. Pressing "Show more" through AXPress opens the group in place. The pointer happened to rest on a row
  during one capture, which showed the hover fill and the Review button replacing the confidence word.
- Observation: with Spotlight off, almost every rule-based row is capped at "Fairly sure", so the word shows on most
  rows on this Mac (apps from Spotlight dates show nothing). Once Spotlight finishes indexing it should become the exception.

## Grouped cards — slice 1 (Suggestions and Junk files)

Checked on this Mac at 1280×800, Grain's window only, dark and light (Grain's own theme setting).

- **Suggestions:** hero ring (review vs safe) beside "You could free 38 GB" and one quiet line with Show Trash; a
  "Review first · You decide" card first (the bigger group), then "Safe to clean · Nothing breaks" with Clean all;
  4 rows each, then "Show N more · size". Inspector: Biggest wins and How suggestions work only.
- **Junk files:** hero ring of tiers, "Selected to remove 29 GB", Move 229 items to Trash; one card per tier with a
  tier tick box; one-line rule rows, explanation as tooltip.
- **Fixed on screen:** at this width the hero's action didn't fit beside the text and dropped under the ring; it now
  sits under the text, in the text's column. Junk's sizes sat ~50 pt left of the card total because of an empty
  "Run…" slot; the slot is now only as wide as the card needs, and sizes line up with the total.
- Checks: ReclaimRenderTests 62/62, app lint ok, UI audit ok, 0 issues.

## Polished, all six pages (2026-11-20)

Built from the approved mockup (`docs/mockups/reclaim-polished.html`) on Suggestions, Junk files, Duplicates, macOS, System
Data and Cleanup history. Checked on this Mac at 1280×800, Grain's window only, dark and light.

- **Hero:** a 112 pt gradient ring with round caps, a 48 pt number with a small unit, and colour-key pills. Suggestions shows
  "Scanned N ago" and Scan again at the right; Junk shows its Move button.
- **Groups:** the header sits above a white well (light) or a raised well (dark) on a slightly greyer page.
- **Rows:** real icons from macOS (apps, the app that owns a support or cache folder, folders, file kinds). A short note shows
  only when it fits, never a cut-off sentence or a repeat of the title. Sizes are set as number plus small unit, in one column.
- **Inspectors use their room:** an "After this cleanup" disk ring (free now, freed, free after) on Suggestions, Junk and
  Duplicates. Suggestions adds Last cleanup, Freed with Grain so far, On this disk and How suggestions work. Junk adds Left out
  and After you move them. System Data shows the whole disk. The map's inspector gains "Free up space" with Suggestions, Junk
  files and Duplicates, one click away. Nothing repeats the page.
- **Sidebar:** the disk card shows a small ring instead of the bar.
- **Fixed on screen:** notes that repeated the title; long notes cut off mid-sentence; "Zero KB" as the history figure;
  "Free now" wrapping in the inspector card; the light-mode page now greyer, so wells read without borders.

## Nine experience fixes (2026-11-20)

1. **Duplicates:** each copy shows its folder by name over "Modified …" (the whole path is the tooltip), never "…ng". The
   file list shows real icons, "3 copies in 3 folders" without dots, and section headings in the page's style. The
   inspector drops its old grey heading and gains "After this cleanup".
2. **Cleanup history:** put-back rows are no longer faded. They say "✓ Put back" in plain text, so it never reads as a button.
   The hero adds a "Put back · N items" pill, and an empty month chart becomes one sentence.
3. **Icons:** rows without a specific app or file icon get a symbol tile per kind: packages brown, builds blue, AI purple,
   browsers teal, downloads green, logs grey, memory indigo, containers cyan, backups orange, caches mint.
4. **"Fairly sure"** is said once on a group's header (with why, on hover) when Spotlight is off. Rows keep "Not sure".
5. **Junk** is calmer: the varied tiles replace nine identical blue folders.
6. **System Data:** generic grey document icons give way to kind tiles. Its item names come from the engine and are unchanged
   ("Swap" vs "Swap and sleep image"); their short notes tell them apart.
7. **Hero pills jump** to their group on Suggestions, Junk and System Data.
8. **Scan again** asks first: "A full scan takes a few minutes. Grain stays usable meanwhile."
9. **States:** loading shows the hero's shape (ring, number and pills placeholders). Empty Suggestions, Junk and Duplicates
   share one card (green tick, title, one line), and Suggestions' carries Scan again. Narrow windows were checked in the
   audit's 1000 pt renders. Motion (hover fade, Show more, pill jump) is animated in code but was not filmed.

Checks: Swift tests pass (the one failing test was updated for the new empty copy); UI audit 861 views, 0 issues; app lint ok.

## The flows behind the pages, and polish (2026-11-20)

1. **Suggestion detail:** a back pill; a header with the item's real icon, a 22 pt title, a safety pill, confidence ("Sure, 2 of
   3 signals") and "Frees up to" in the hero number style; items in a well with icons, plain paths and sizes in number-plus-unit;
   the footer on the page tone.
2. **Sheets and the protected list:** the confirmation, the command sheet and "Not sensitive" use the tile language. Trash is
   blue; a command's tile turns green when it worked and orange when it stopped or failed. Radius 20, and the confirmation's
   numbers sit in an inset box. "Probably important to you" has a shield header, groups above wells, file icons,
   "Not sensitive" as a small button, and "Show 49 more".
3. **Duplicates thumbnails:** Quick Look previews in the file list, plus a 96 pt preview above the copies.
4. **No middle dots** in Grain's own strings: "3 identical copies, 14 MB each", "Keep  Not now", "69 of 88 ticked, frees 248 MB",
   "Listed by docker: postgres:15". Reasons that come from the engine keep theirs.
5. **"After cleaning"** has a Safe items / Everything choice and starts on Safe items.
6. **Inspectors** beside the reclaim pages share the page tone.
7. **Duplicates' person icon** sits on the subtitle's line.

Checks: Swift tests pass; UI audit 861 views, 0 issues; app lint ok. Checked in the audit's fresh renders (detail, confirm,
command result, protected list, in light and dark) and live (Duplicates, dark).

## Trust, banners, headings, first launch (2026-11-20)

1. **Duplicates shows one number:** the hero leads with what the ticked copies free ("Selected to remove 248 MB"), the
   same as the footer and the inspector's "Freed". "All 81 groups 306 MB" (the sidebar's value) is the second pill.
2. **Open apps:** "Slack is open. Quit it first." is a banner above the detail's footer with a "Quit Slack" button
   (`NSRunningApplication.terminate()`, as the Dock's Quit; never a force quit). The footer no longer wraps.
3. **One inspector heading style** (13 pt semibold ink) everywhere: the Why inspector, the map's "How System Settings sees
   it", History, macOS and the disclosure labels. The map's disk card title is now "Whole disk".
4. **Last dots in Grain's own wording:** the confirmation's "Left out" joins with ";", and the scan line reads
   "648 files, 0 of 7 categories". The scan's path no longer uses the typewriter font.
5. **Onboarding** has a preview ring in the category colours around the disk symbol, "See what's filling your Mac", one
   line on what Grain does, a large Scan button, and Full Disk Access in a card with a lock tile and Open Settings.
   Settings already used the native grouped form and was left as is.

Checks: all Swift tests (439) pass; UI audit 861 views, 0 issues; app lint ok. Checked in fresh renders (onboarding, detail
with the banner, Why inspector) and live (Duplicates, map, dark).
