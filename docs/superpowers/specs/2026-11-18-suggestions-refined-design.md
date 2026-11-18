# Suggestions, refined — design

Date: 2026-11-18 · Branch: `suggestions-refined` · Mockup: `docs/mockups/suggestions-refined.html` (option B, the user's pick)

## Why
Free up space › Suggestions reads as cluttered: each row runs 3–4 lines (title, a reason wrapping to two lines,
an evidence line that mostly repeats the title · rule), every row carries a full-size button and a safety tag,
and the header stacks three lines of pills. The user wants it to look refined: less text, clearer structure,
calmer hierarchy — with every behaviour kept.

## Goals
- At most two lines per row; shorter header; detail moved to the inspector, the detail view, tooltips or a disclosure.
- Structure from grouping, not from repeated tags.
- Same look as `grain-disk-map.html` (tokens, 0.5 pt hairlines, quiet `ink3` secondary text).

## Non-goals / anti-goals
- No change to the engine, the rows' data, ordering rules, confidence, Keep / Not now, the detail view,
  "Probably important to you", trash + Undo, Put back, or the inspector's rings.
- Junk files keeps its header as it is (the shared header gains an opt-in compact style).
- Anti-goal: hiding anything a user needs to decide — the reason stays on the row (one line, full text on hover).

## Approaches considered
- **A · One line per row:** title + truncated reason on one line, tag kept, hover action. Compact, but reasons get cut hard.
- **B · Two groups, two lines (picked):** "Safe to clean" and "Review first" headings carry the safety, the clean-all
  action sits in the safe heading, rows are title + one-line reason. Clear structure, reason still readable.
- **C · Table + inspector:** most rows per screen, but the reason disappears until a row is selected.

## Design (B)
**Header (Suggestions only, `ReclaimHeader` compact style):**
- "You could free" / **39 GB** / `of 42 GB on disk` (the "· N is shared with other files" part moves to the line's tooltip).
- One quiet 12 pt `ink3` line replaces both pills: `Also 4.4 GB purgeable · 143 KB in the Trash  Show Trash` (each part
  only when non-zero; purgeable's "macOS frees it by itself" and the Trash's "empty it…" go to tooltips).
- The "Clean N safe items" button leaves the header and moves into the safe group's heading.

**Groups:** rows split by `safety` in their current order.
- `Safe to clean · 7.3 GB` — a 8 pt safe-colour swatch, 12 pt semibold `ink2`, the sum in `ink3`; at the right a small
  prominent button "Clean all" (accessibility label and tooltip = today's `SafeClean.title`, e.g. "Clean 203 safe
  items · 7.3 GB"; disabled exactly as today).
- `Review first · 31 GB` — the review-colour swatch, no button.
- `Couldn't tell` stays a third group after them; its text shortens to one line ("Spotlight has no date for these apps yet.")
  with the rest in its tooltip.
- A group with no rows is not shown.

**Row (≈50 pt):** 28 pt icon tile · title (13 pt semibold) over the reason (12 pt `ink3`, one line, truncated, full
reason in the tooltip) · confidence dots · size (14 pt semibold, on-disk in tooltip as today) · trailing slot.
- No safety tag on rows (the group says it). No evidence line (it is in the detail's "Why Grain suggests this").
- Trailing slot: a chevron in `ink3`; when the row is hovered (or the action has keyboard focus) the action button
  ("Move to Trash" / "Review", small control size) replaces it. The button is always in the accessibility tree, so
  VoiceOver, AXPress and keyboard reach it as today. Row accessibility label unchanged (still reads safety + evidence).

**Footer:** the admin note, "Still reading N images", the Spotlight note and the protected link stay in that order, 12 pt
`ink3`. The protected link gains a `lock.shield` icon. The Spotlight note shortens to one sentence
("Spotlight is off, so Grain goes by the dates files keep themselves." / "…so Grain can't tell which files you've stopped
using.") with the rest — "Fairly sure" ceiling, how to turn it on, the settings button — behind "Show how".

## Left to the builder
Exact spacings within the tokens above; the swatch colours come from the existing safety palette (same as the inspector
ring). Loading placeholders keep their shape but drop to two lines.

## Done
`make test` and `scripts/ui-audit.sh` (0 issues) pass; checked on this Mac at 1280×800, light and dark, screenshots of
Grain's window only; results in `docs/suggestions-refined-results.md`; branch pushed.
