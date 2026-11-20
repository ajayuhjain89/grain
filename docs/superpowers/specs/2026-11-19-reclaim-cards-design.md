# Free up space & Your Mac: grouped cards — design

Date: 2026-11-19 · Branch: `suggestions-refined` · Mockup: `docs/mockups/reclaim-pages.html`, direction **B · Grouped cards** (the user's pick).

## Why
After the Suggestions pass, the user said the screens still look generic, "like random notes, headings". Looking at all of
them (Suggestions, Duplicates, Junk files, macOS, System Data, Cleanup history):
- Every page uses the same document template: a grey label, a giant number, a grey sentence, then rows made of a bold title, a grey
  sentence, a monospace path, a size and a grey button. Each section heading adds yet another sentence.
- The inspector repeats the page (macOS lists every part's description twice, Junk's "By rule" repeats the list, and System Data
  draws its group split twice, once as a ring and once as a stacked bar).
- There is no shared language: swatch headings, dots plus sentences, icons plus sentences, a stacked bar (against the user's rings rule), and four different
  button styles.

## Goal
One page anatomy used everywhere, so the app reads as one designed instrument:
1. **Hero:** a small ring (the page's group split, in the group colours) beside the label, the number and one quiet line,
   with the page's primary action at the right where it has one.
2. **Group cards:** a soft rounded card per group (`Tokens.hover`-tinted fill at low opacity, a 0.5 pt `line2` ring, radius 12).
   - Header: an icon in the group colour, the name (13 semibold), a 2–4 word note (12 `ink3`), the size (13 semibold) and the group's one action.
   - Body: one-line rows, with hairlines inset past the icon.
   - Optional footer: "Show N more · X GB" or "Show fewer".
3. **Card row (one line, ~40 pt):** an icon (or a tick box on Junk) · the name (13) · an optional short note after it, in 12 `ink3`
   and truncated · an optional quiet word ("Fairly sure", "macOS frees this") · the size (13 medium) · a chevron or the row's action.
   Long explanations and paths go to tooltips, the details popover, the detail view or the inspector.
4. **Inspector never repeats the hero:** it shows what the page can't, such as "Biggest wins", "Why System Data is big", the
   macOS version and "Can it get smaller?", or the months.

## Pages
- **Suggestions:** hero ring = Review vs Safe. Cards: Review first (note "You decide"), Safe to clean ("Nothing breaks", **Clean all**),
  Couldn't tell ("No Spotlight date"). Rows keep the round-2 behaviour: the reason as the short note, the confidence word only when
  unsure, the action on hover, 4 rows then "Show more", the bigger group first. The inspector drops its first donut (now in the hero)
  and keeps "Biggest wins" and "How suggestions work". The footer notes stay below the cards.
- **Junk files:** hero ring = tiers. The primary action "Move N items to Trash" sits in the hero. Cards per tier: the note is the tier's
  subtitle shortened, and the header shows a tick box for the whole tier. Rows: a tick box · the title · the size · a disclosure chevron
  (or "Run…" for a command); the explanation is the tooltip. Open items stay inside the card, indented. Inspector: the "By rule" bars
  are removed; the selected/review/unselected ring stays.
- **System Data:** the stacked bar and its legend are removed; the hero ring = groups. Cards per group, with the group symbol in its colour.
  Rows: name · short note (the explanation's first clause, else none) · "macOS frees this" for managed items · size · the
  item's one action (small, bordered). The path moves to the tooltip and the Details popover. The unattributed line stays as
  a quiet footer. Inspector: its group ring is removed (it is the hero), and "Biggest items", "Why System Data is big" and "Whole disk" stay.
- **macOS:** hero = "Sealed and read-only" shield line + 34 GB + "5 parts", with a ring of the parts in greys. One card,
  "Read-only · verified at every start", whose rows are the parts with Details. Inspector: "What each part is" is removed (it repeats
  the rows); the version, "Can it get smaller?" and "Open System Data" stay.
- **Duplicates:** the hero comes from the shared header (number, quiet line, the Keep menu and "Couldn't read" as one quiet line), and the
  ring = categories. The file list sits in a card; the copies pane is unchanged.
- **Cleanup history:** hero = freed total, with a ring by source (Suggestions, Junk, Duplicates, List). One card per day, with rows: icon ·
  name · "from Suggestions · 20:31" · size · Put back. Inspector: the repeated total is removed, and "By month" and "How it works" stay.

## Non-goals
No engine or FFI change, no behaviour change: trash and Undo, Put back, Keep / Not now, ticks, commands, Details, Show in map,
admin notes, Spotlight note and the protected page all stay. Rows are never shortened to fewer facts than VoiceOver reads today.

## Calls left to the builder
Exact paddings within these tokens; the short-note wording per System Data item (derived from the explanation's first clause,
up to about 6 words); the greys for the macOS ring (the `gray` ramp tones).

## Done
`make test` + `scripts/ui-audit.sh` (0 issues); every page checked on this Mac at 1280×800, light and dark, capturing Grain's window only;
results appended to `docs/suggestions-refined-results.md`; branch pushed.

## Revision 2026-11-20: polished (mockup `docs/mockups/reclaim-polished.html`)
The user asked for a result that looks made by a professional designer. Changes from the grouped-cards design:
- **Hero:** a 112 pt ring with round caps and a gradient per group, with a soft shadow. Beside it: the label, a 48 pt number with
  the unit at 22 pt `ink3`, and a colour key of pills (dot, name, size) in place of the dotted quiet line. Purgeable space and
  the Trash move to the inspector. At the right: the page's primary action (Junk), or "Scanned N ago" and "Scan again"
  (Suggestions).
- **Groups:** the header sits above its well (name 15 semibold, a 2–4 word note, the size at 15 with a split unit, one action).
  The well is white on a page a touch greyer than the sheet in light (`ReclaimStyle`), and a step lighter than the page in dark.
  Radius 14.
- **Rows:** the item's real icon (`ItemIcon`: the app, or the app owning a support or cache folder, else the folder itself), the
  name and a short note that fits, a faint confidence word that crossfades with the hover action, the size with a split unit,
  and a chevron. Junk: tick box, 20 pt icon, name, size, chevron. System Data: 20 pt icon, name and note, size, action.
  "macOS frees this" is said once, by the group.
- **Inspectors** show what the page can't. Suggestions: Last cleanup, On this disk (purgeable, Trash, Show Trash), How
  suggestions work. Junk: Left out, After you move them, What counts as junk. System Data: Whole disk, Why. History: cleanups
  and By month; the total and the sources are the hero.
- **Sidebar:** the disk card's capacity bar becomes a 34 pt ring (the rings rule).
- **Copy:** no "(milestone 4)"; no strings joined with middle dots in the new parts.
