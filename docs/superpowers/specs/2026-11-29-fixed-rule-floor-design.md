# Fixed-rule floor: Suggestions that work without Spotlight (M5, part 1)

Date: 2026-11-29. Status: approved 2026-11-29, with improvements 1 to 3 below added at the user's request.

## Why

On the user's M1 Mac (8 GB), Spotlight indexing caused about three restarts a day, so it stays off. With it off, Grain reads usage from each file's own `com.apple.lastuseddate#PS` (`DiskUsageFallback`): one date, no open count, no per-day history. The habit rules (spec §6.2, user decision D1 of 2026-11-14) were built so this never produces a wrong suggestion, and in practice they produce almost none. On the user's real data (57,294 tracked files, 2026-11-29):

| Kind | Files | Could ever be suggested |
|---|---|---|
| AI images | 206 | 0 |
| Screenshots | 556 | 2 |
| Installers | 22 | 0 |
| Videos | 136 | 2 |

The causes, all in `relevance::baseline::candidates`:

1. A kind needs 20 reopened files for a learned window. Without counts, and with browser and `screencapture` arrival stamps (correctly) read as "not opened", most kinds never get there and fall back to 180 days.
2. "Past the window" is twice the window, so 360 days.
3. A file with a last-opened date from the fallback, in a fallback window, is skipped outright.
4. A never-opened file also needs 5 later opens in its own group (`PROOF`).

The same gap hits people with Spotlight on: new installs, new or migrated Macs (open counts reset), and kinds a person has too few of to learn from. Many people keep indexing off for performance or privacy. Grain must not quietly do less for them.

## Goals

- AI images, screenshots, installers in Downloads and old downloads show up in Suggestions with Spotlight off, on day one.
- Learned habits still refine the result when there is enough data.
- Nothing becomes less safe: the sensitive check, Keep, Not now, tags, renamed files, filed folders, "Probably important to you" and the iCloud consequence all apply as today.

## Non-goals

- Organize (Tidy Downloads, Offload, cloud-only, Uninstall). That is M5 part 2, built on this.
- Asking anyone to turn Spotlight on.
- New screens or new Suggestions rows (no UI rearranging).
- Changing the 3a rule packs, Junk, Duplicates or the learning from Keep and Trash.

## Anti-goals

- Suggesting documents, photos or anything that isn't a throwaway kind on a fixed timer. Age alone is still never a reason outside these groups.
- High confidence without content read. Floor-only suggestions are at most Medium.

## Approaches considered

1. **Fixed-rule floor per throwaway group, learned window on top (chosen).** Each smart group whose files are short-lived by nature gets a fixed idle threshold that needs no learning. When Grain has learned a window for that group, it uses that instead. Works on day one, for everyone, and stays narrow.
2. **Loosen the fallback gates for every kind** (shorter "past", allow opened files). Simple, but it would start suggesting documents and photos on age alone, which the spec forbids.
3. **Tell people to turn Spotlight on.** Not acceptable: on some Macs it costs stability, and it leaves new installs and migrated Macs just as empty.

## Design

### The floor

| Smart group | Floor (decided by Claude, adjustable later) | Counts from |
|---|---|---|
| `AiImages` | not opened in 60 days | last real open, else arrival |
| `Screenshots` | not opened in 30 days | last real open, else arrival |
| `InstallersUsed` (`.dmg` / `.pkg` directly in Downloads) | 30 days since it arrived, opened or not | arrival |
| `DownloadsUnopened` (anything else directly in Downloads, never opened) | 90 days since it arrived | arrival |
| `DownloadsUnopened`, extended: 100 MB or larger, opened before | not opened in 90 days | last real open |
| `VideosUnwatched` | unchanged (365 days) | |

"Real open" is as today: a last-opened date more than `ARRIVAL_STAMP` (120 s) after arrival.

The large-and-opened case joins `DownloadsUnopened` so no new row appears. Its per-file reason says it was opened, with the date. Whether the row's title needs a gentler word than "unopened" is left to the builder, as copy only (see below).

### How the floor combines with learning

For a candidate in a floor group:

- **Learned window exists** (not `fallback`): today's rule, unchanged (`past_days(window)`, High when Spotlight counts back it).
- **No learned window:** the floor replaces "twice 180 days". Gate 3 (skip opened files in a fallback window) and gate 4 (`PROOF` in its own group) do not apply. What stays: the kind must record use on this Mac at all (`recorded(kind)`, 5 files with a real open), so "never opened" means something.
- Confidence: Medium. The reason string names the floor, never a learned habit it doesn't have (wording below).
- `OFTEN` (opened 3 or more times) still excludes a file when Spotlight provides a count.

Files outside floor groups go through `candidates` exactly as today.

### Improvement 1: Keep and Trash move the floor

Clicks are the one learning that needs no Spotlight, so they tune the floor itself, not only the order of rows.

- The stretched floor is `floor × stretch(m)`, where `m` is the group's existing learning multiplier (`Learning::multiplier`, same storage, same monthly drift back to 1.0) and `stretch(m) = clamp(1 / m, 1.0, …)`, capped so the result is at most 365 days.
- Keep (m × 0.8) lengthens the wait: one Keep turns 60 days into 75, three into about 117. Below `m` 0.5 the group is already hidden, as today.
- Trash (m above 1.0) never shortens it below the floor.
- Where it is applied: `smart::evaluate` runs with neutral learning so its result can be cached (ffi `compute`). It finds floor candidates at the plain floor, the shortest possible wait, and records the floor on each item's facts. The learning layer (`Smart::findings` in `ffi/src/relevance.rs`) then drops an item whose idle time is under its stretched floor, next to where it already drops hidden groups. A stretched floor only ever removes items, so the cached set stays a superset.
- Only floor-based items are stretched. Items that came from a learned window are untouched (learning already adjusts their score).

### Improvement 2: honest wording

With Spotlight off, "opened" only covers opening in an app (Launch Services writes the date). Quick Look, uploading to a website, and dragging the file elsewhere leave no trace. Floor reasons therefore say what Grain saw, not what the user did:

- Opened before: "Grain hasn't seen this opened in 2 months."
- Never opened: "Grain hasn't seen this opened since it arrived 3 months ago."
- The group line (evidence) states the rule: "Grain suggests AI images it hasn't seen opened in 60 days." With a stretched floor it quotes the stretched number.

Smart rows are already `safety = "review"`, so they never join "Clean N safe items", and everything goes to the Trash with Undo. That stays.

### Improvement 3: honest installer reasons

`InstallersUsed` keeps its 30-day floor for both cases, but a never-opened installer's reason says so: "Downloaded 2 months ago, never opened." An opened one: "You opened this installer 2 months ago." The row title is not changed in this part; the builder may propose a title that fits both (copy only, shown before it ships).

### What stays the same

Scope, filed folders, tags, renamed files, dataless (iCloud-only) files, Keep / Not now, `claimed` (one rule per byte), the sensitive judge and content pass, `Probably important to you`, learning multipliers and hiding, and the iCloud consequence line.

The existing Spotlight-off note in Suggestions (`SpotlightNote`, ruling F44) stays as it is. Its text gets one review so it no longer implies suggestions are mostly unavailable.

## Verification

- Unit tests in `core/tests/smart.rs` and `baseline.rs` for each floor row: just under and just over the threshold, fallback and Spotlight usage, a learned window overriding the floor, a renamed, tagged, kept or sensitive file still excluded, and installers opened or not.
- Tests for the stretch: no decisions keeps the floor, one and three Keeps lengthen it as above, Trash never shortens it, the 365-day cap, and only floor items are affected.
- Tests that floor reasons use the "hasn't seen" wording and never quote a habit.
- An end-to-end check on the user's saved data (the read-only diagnostic used to find this, run again): AI images, screenshots and installers now appear, with counts reported before and after.
- The app: Suggestions shows the rows on this Mac with Spotlight off, Trash and Undo work, and no layout changes.

## Left to the builder

- Where the floor table lives (next to `SmartGroup`, or on the rule definitions).
- The exact reason and title copy, following the house style (plain, no dashes in site copy).
- How the floor is recorded on `ItemFacts` (needed by improvement 1 and the detail view).
