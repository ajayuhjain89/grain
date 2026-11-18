# Suggestions, refined — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rebuild the Suggestions list as option B: two groups, two-line rows, a compact header, shorter notes.

**Architecture:** View-only change in `app/Sources/Grain/Reclaim/`. Pure text/grouping helpers (`ReclaimNumbers`,
`SuggestionGroups`, `SuggestionRowText`) carry the copy and are unit-tested; the views draw them; render tests
(`ReclaimRenderTests`) check what is drawn. No engine or FFI change.

**Tech Stack:** SwiftUI (macOS 15), Swift Testing, `make test`, `scripts/ui-audit.sh`.

**Spec:** `docs/superpowers/specs/2026-11-18-suggestions-refined-design.md`

## Global Constraints
- Colours/fonts only from `Tokens` and the existing safety palette (`GrainSafety` / the inspector ring's colours).
- Every `Text` keeps `.auditText()` (truncating ones: `.auditText(allowsTruncation: true)`).
- Junk files' header unchanged: `ReclaimHeader` default style stays as today.
- Commit after every task; messages end `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review Focus
1. No safe rows (all review) → no "Safe to clean" heading and no Clean-all button; nothing else shifts.
2. Only safe rows → no "Review first" heading.
3. A long reason or title at 1052 pt content width → one line each, truncated, never overlapping dots/size.
4. Keyboard/VoiceOver: the hidden action button stays in the AX tree and pressable (AXPress "Move to Trash: X").
5. Couldn't-tell rows (review safety) appear only under "Couldn't tell", never also under "Review first".

---

### Task 1: Compact header
**Files:** Modify `Reclaim/ReclaimHeader.swift`, `Reclaim/SuggestionsView.swift` (header); Test `ReclaimRenderTests.swift`.
**Produces:** `ReclaimNumbers.onDiskShort: String?` ("of 61 GB on disk"), `ReclaimNumbers.sharedHelp: String?`
("3.0 GB is shared with other files"), `ReclaimNumbers.quietLine: String?` ("Also 4.0 GB purgeable · 6.2 GB in the Trash";
either part alone; nil when both 0); `ReclaimHeader(numbers:style:action:)` with `enum Style { case pills, compact }`
(default `.pills`). Compact: label, headline + `onDiskShort` (help = `sharedHelp`), then one row: `quietLine` 12 pt ink3
(help: purgeable's / Trash's existing explanations) + "Show Trash" link when inTrash > 0; `action()` is not drawn.
- [ ] Test `compactHeaderIsOneQuietLine`: the three properties' values above; drawn compact header contains
  "Also 4.0 GB purgeable · 6.2 GB in the Trash", "Show Trash", "58 GB", and not the old pill strings.
- [ ] Implement; Suggestions passes `.compact`. Run `make test-swift`-filtered render tests; commit.

### Task 2: Groups and two-line rows
**Files:** Modify `SuggestionsView.swift`, `SuggestionRowView.swift`, `PlaceholderRows.swift` (suggestion style → 2 lines); Test `ReclaimRenderTests.swift`.
**Produces:** `struct SuggestionGroups { safe: [SuggestionRow]; review: [SuggestionRow]; init(rows:) }` (order kept,
by `safety`); `SuggestionGroups.heading(_ safety: SafetyLevel, bytes: UInt64, binary: Bool) -> String`
("Safe to clean · 7.3 GB" / "Review first · 31 GB"); `SuggestionsList.cleanAllTitle = "Clean all"`.
Row: tile 28 pt, title 13 semibold, reason 12 ink3 `lineLimit(1)` with `.help(row.reason)`, dots, size 14 semibold,
trailing slot 92 pt wide: chevron (ink3) unless hovered or the action is focused, then the action button at `.small`
(opacity switch — the button always exists). No `SafetyTag`, no evidence line. `accessibilityLabel` unchanged.
Group heading: 8 pt swatch, 12 pt semibold ink2 title + ink3 size; safe heading's trailing `.borderedProminent .small`
button "Clean all", `.help`/`.accessibilityLabel` = `safe.title(binary:)`, disabled as before.
- [ ] Tests: `groupsSplitBySafetyKeepingOrder` (FakeReclaim rows), `groupHeadingsCopy`, update
  `rowShowsEvidenceLineAndDots` → `rowIsTwoLinesWithoutTagOrEvidence` (title, reason, "14 GB" drawn; "review" and
  "No container uses them" not drawn); `suggestionsDrawsGroupHeadings` (screen contains both headings and "Clean all");
  `allReviewRowsShowNoSafeHeading`. Existing AX test still finds "Move to Trash: Xcode DerivedData".
- [ ] Implement; run render tests; commit.

### Task 3: Shorter notes
**Files:** Modify `SuggestionsView.swift`; Test `ReclaimRenderTests.swift`, `UIAuditTests.swift` if it names changed copy.
- `couldntTellText = "Spotlight has no date for these apps yet."`, the old sentence as its `.help` (`couldntTellHelp`).
- `SpotlightNote.text(fallback:)`: true → "Spotlight is off, so Grain goes by the dates files keep themselves.";
  false → "Spotlight is off, so Grain can't tell which files you've stopped using.". New `SpotlightNote.more(fallback:)`
  inside "Show how", before `how`: true → "Suggestions from them go no higher than \u{201C}Fairly sure\u{201D}. Turning
  Spotlight on gives better ones."; false → "Turning Spotlight on lets it suggest them.".
- Protected link: `lock.shield` icon before the text.
- [ ] Update `spotlightOffShowsTheNote` (the "Fairly sure" check moves to `more(fallback: true)`, drawn when open) and
  `couldntTellAppsShowOnTheirOwnLine`; implement; run; commit.

### Task 4: Verify and write up
- [ ] `make test` and `make lint` pass; `scripts/ui-audit.sh` → `audit-done … 0 issues`.
- [ ] `make app`, relaunch, screen check at 1280×800 light + dark (Grain's window only), loading state, hover action,
  open a row and back, protected page and back.
- [ ] Final opus review of the branch + one fix pass. Write `docs/suggestions-refined-results.md`; commit; push branch.
