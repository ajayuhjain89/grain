# Grouped cards — Implementation Plan (slice 1: shared pieces, Suggestions, Junk)

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:subagent-driven-development or superpowers:executing-plans.

**Goal:** Shared hero + group card + card row, applied to Suggestions and Junk files. Slice 2 (System Data, macOS, Duplicates,
History) follows after the user sees slice 1.
**Spec:** `docs/superpowers/specs/2026-11-19-reclaim-cards-design.md`
**Tech:** SwiftUI macOS 15, Swift Testing, `make test-swift`, `scripts/ui-audit.sh`.

## Global constraints
- Colours only from `Tokens` and `Palette.chartSafety`; every `Text` keeps `.auditText()`.
- Behaviour unchanged: AX identifiers (suggestion id on the row's open button), "Move to Trash: X" labels, Junk tick/expand/Run….
- Commit per task, ending `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Review focus
1. Junk tier tick box: ticking the tier ticks every tickable rule in it; a partly ticked tier shows mixed. Commands (Run…) aren't ticked.
2. Empty groups draw no card; a card with no rows (admin-only) is not drawn.
3. Long names at 1052 pt content width truncate on one line, never overlap the size.
4. Narrow window (inspector overlay): hero stacks without clipping (ui-audit).
5. Suggestions inspector no longer draws the safe/review donut; "Biggest wins" and "How suggestions work" remain.

### Task 1: Shared pieces — `app/Sources/Grain/Reclaim/ReclaimCards.swift`
- `Ring.Style.hero` (size 64, radius 27, lineWidth 9, gap 2).
- `struct ReclaimHero<Action: View>: View` — `init(shares: [Ring.Share], label: String, headline: String, line: String?,
  lineHelp: String?, trailingLine: (() -> AnyView)? = nil, @ViewBuilder action: () -> Action)`; ring at left (no centre text),
  then label (12 ink2) / headline (30 semibold) / line (12 ink3), action right-aligned; stacks under 520 pt (ViewThatFits).
- `struct GroupCard<Trailing: View, Content: View>: View` — `init(symbol: String, tint: Color, title: String, note: String?,
  size: String, @ViewBuilder trailing:, @ViewBuilder content:)`; fill `Tokens.hover.opacity(0.55)`, ring 0.5 `line2`, radius 12;
  header 11/14 padding, divider `line` below.
- `struct CardDivider: View` — 0.5 pt `line`, leading inset 44.
- `struct CardFooterButton: View` — "Show N more · X GB" / "Show fewer" line, leading 44.
- Test `reclaimCardsDraw`: a GroupCard with two rows draws title, note, size; ReclaimHero draws label/headline/line.

### Task 2: Suggestions on cards
- `SuggestionsList`: hero = `ReclaimHero` (shares: review/safe bytes with safety colours; line = `ReclaimNumbers.quietLine`
  prefixed by `onDiskShort`), groups as `GroupCard`s (icon `eye` / `checkmark.circle` / `questionmark.circle`; notes "You decide",
  "Nothing breaks", "No Spotlight date"; safe trailing = Clean all). `SuggestionRowView` gains `inCard: Bool` (no own hover
  radius/padding change beyond 14 pt sides) — rows separated by `CardDivider`. Footer toggle = `CardFooterButton`.
- `SuggestionsInspector`: drop the first donut + its legend; keep Biggest wins + How suggestions work.
- Tests: update group heading/notes expectations; `suggestionsInspectorHasNoSafeReviewDonut`.

### Task 3: Junk on cards
- `JunkList`: hero with tier ring + "Move N items to Trash" action; each tier a `GroupCard` with the tier symbol tinted, note =
  `JunkTier.note` (new, 2–4 words), trailing = tier tick box (`JunkModel.tierState(_:) -> TierTick` {all, some, none},
  `toggleTier(_:)`). `JunkRuleRow` one line: chevron · tick · title · size · Run… slot; explanation as `.help`.
- `JunkInspector`: remove "By rule" bars.
- Tests: tier tick toggles all tickable rules; row draws title + size, not the explanation.

### Task 4: Verify
- `make test-swift`, `scripts/app-lint.sh`, `scripts/ui-audit.sh` 0 issues; screen check both pages light + dark; commit; push.
