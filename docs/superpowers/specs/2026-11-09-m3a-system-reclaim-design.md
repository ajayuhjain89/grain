# Milestone 3a: System and reclaim (rules, Suggestions, Junk files, System Data)

- **Date:** 2026-11-09
- **Status:** Pending written-spec review
- **Branch:** `m3-system-reclaim`
- **Builds on:** the product spec [`2026-10-30-grain-storage-manager-design.md`](2026-10-30-grain-storage-manager-design.md), including its 2026-11-08 amendments, and design plan §33. Where they overlap, the product spec wins on behaviour; this document fills in the engineering choices it leaves open. Design plan §34 (revision 10) records the visual decisions.
- **Mockups chosen:** [`docs/mockups/m3a/`](../../mockups/m3a/): `confidence-on-rows.html` (option C), `three-numbers.html` (option A), `suggestion-detail.html` (option A).

## 1. Scope

Milestone 3 is split into two stages, each with its own plan, final review and real-disk check.

| Stage | Contents |
|---|---|
| **3a (this spec)** | The `rules` / `junk` / `usage` / `suggest` / `totals` engine; Suggestions with the explainable detail view, evidence, confidence and Keep / Not now; Junk files; the macOS and System Data screens; the three numbers everywhere a reclaim total appears; command rules; Settings › Cleanup |
| **3b (later spec)** | `dupes` and the Duplicates screen (internal disk); Settings › Categories; Duplicates joins the distinct-file totals |

**Not in milestone 3** (milestone 4, unchanged): Live activity by owner and its timeline, Storage Health. 3a prepares for them by making the evidence and finding types shared (§3.6).

**Usage signals in 3a:** Spotlight last-used dates for **apps** and git activity for **projects** only. Per-file relevance (photos, documents, downloads) stays in milestone 5.

## 2. What is already settled

From the product spec (§2.1, §7) and the 2026-11-08 amendments; not re-decided here:

- Four safety levels; **age alone never makes anything `safe`**. `safe` means it comes back by itself with no loss; anything that costs effort, bandwidth or time to get back is at most `review`.
- Every suggestion carries **evidence** (each with a source) and a **confidence** (high / medium / low). A missing or unreliable signal lowers confidence and is never read as "unused".
- **Keep** (never suggest this item again) and **Not now** (snooze) per item; rules can be turned off per rule.
- Rules are TOML with `consequence`, `comes_back` (`automatically` / `by_command` + command / `no`) and `evidence`.
- **Three numbers, never mixed:** size on disk, reclaimable, purgeable. Purgeable is never part of "you could free".
- **No double counting:** combined totals are over distinct files (device + inode).
- Suggestions never include managed or protected items. Ranking is reclaimable × 1.6 when safe.
- Move to Trash only, with Undo; Grain never empties the Trash.

## 3. Engine (Rust core)

### 3.1 `rules`: rule packs

- **Sources:** built-in packs embedded from `rules/*.toml` at build time; user packs from `~/Library/Application Support/Grain/rules/*.toml`.
- **Rule fields:** `id`, `title`, `pack`, `safety` (`safe` / `review`), `explanation`, `consequence`, `comes_back` (`automatically` | `{ by_command = "<cmd>" }` | `no`), `evidence` (the signals it reads), `action` (`trash` | `{ command = "<cmd>", tool = "<binary>" }`), and matchers.
- **Matchers:** `path_glob`, `dir_name`, `file_ext`, `inside_project`, `older_than_days`, `unused_days`, `project_untouched_days`, `app_not_installed`, `in_downloads`. A rule matches when all its matchers match.
- **Load-time checks**, each failure naming the file, line and reason:
  - `consequence`, `comes_back` and `evidence` are required.
  - A rule with `safety = "safe"` may not use `older_than_days` or `unused_days`. It may use `project_untouched_days` only to choose *which projects* to look in (see §3.2); the safety still has to come from `comes_back = "automatically"`. This makes "age never makes safe" a load error, not a convention.
  - A `safe` rule must have `comes_back = "automatically"`.
  - Duplicate ids: the built-in rule wins, and the user rule is reported.
- **Bad user files** are skipped and listed in Settings › Cleanup; built-in rules always load (a broken built-in pack fails `make test`).
- **Rule state:** on/off per rule, stored with the overrides (§3.5).

### 3.2 Built-in packs (3a)

| Pack | Safety | Comes back | Action |
|---|---|---|---|
| Caches and logs (app caches, `~/Library/Logs`, diagnostics) | safe | automatically | trash |
| Xcode DerivedData | safe | automatically | trash |
| Xcode Archives | review | no | trash |
| Xcode DeviceSupport (iOS versions no connected device runs) | review | automatically (re-copied when a device on that version connects) | trash |
| Unavailable simulators (their runtime is gone, so they can't run) | review | no (their data is gone) | command `xcrun simctl delete unavailable` |
| Project build output (`target/`, `build/`, `dist/`, `.next/`…) in idle projects (git untouched 6+ months, from `usage`) | safe | automatically (next build) | trash |
| Project dependencies (`node_modules/`, `.venv/`, `Pods/`…) in idle projects | review | by command (`npm install` etc.) | trash |
| Package manager caches (npm, pnpm, yarn, pip, cargo registry, Homebrew) | safe, except where `classify::keeps_review` keeps them at review | automatically | trash |
| Docker images not used by any container, build cache | review | by command (`docker pull`) | command `docker image rm <ticked image ids>` and `docker builder prune` (only what's ticked) |
| Old installers (`.dmg`, `.pkg` in Downloads, 30+ days) | review | no (may not be downloadable) | trash |
| Leftovers of deleted apps (`app_not_installed`) | review | no | trash |
| iOS software updates (`.ipsw`) | safe | automatically | trash |
| Device backups (`MobileSync/Backup`) | review | no | trash |
| Unused apps (from `usage`, not opened in 6+ months) | review | no (reinstall) | trash: the app and every data folder the App lens gives it, each ticked separately |

"Idle" is the `project_untouched_days` matcher fed by `usage` (§3.4). Build output is still `safe` with it: age only picks which projects to suggest, and the safety comes from build output being rebuilt by the next build. The load-time check allows an age matcher on a `safe` rule only when the matched content itself comes back automatically, and only with `project_untouched_days`, which picks projects, not files. `older_than_days` and `unused_days` are never allowed on a `safe` rule.

The **safety correction** from §33 is in this table: build output stays `safe` and dependencies are `review`. `safety.rs` rule 6 changes to match (dependencies leave the Safe list), so the map's safety colouring agrees with Suggestions.

### 3.3 `junk`: evaluating rules

- Runs after a scan (and after an FSEvents update), over the index. It makes one pass over the nodes, using a prefilter keyed by directory name and extension so that only candidate nodes are checked against full matchers.
- **Output:** a `Finding` per rule: rule id plus matched nodes, each with its own evidence (§3.6). A node inside a matched folder is not matched again (the outermost match wins).
- Never matches protected or managed nodes, anything inside a package (except the Final Cut media already marked safe), or user exclusions.
- **Command rules** produce one finding whose items come from the tool (`docker image ls`, `docker system df`, `xcrun simctl list`), run with a 10 s timeout. If the tool is missing or fails, the rule produces nothing and records why (Settings › Cleanup shows it).

### 3.4 `usage`: signals for apps and projects

- **Apps:** one Spotlight query over application bundles, reading `kMDItemLastUsedDate` and `kMDItemUseCount`. It lives in its own small module (CoreServices FFI), allowed `unsafe` and listed in `scripts/unsafe-lint.sh` as `qos.rs` is. Spotlight disabled or the volume not indexed: no dates, recorded as "unknown".
- **Projects:** the newest of `.git/logs/HEAD` (last line's timestamp), the `.git/index` mtime and `.git/FETCH_HEAD` mtime. No git process is run.
- **Cache:** results keyed by path + mtime, kept in memory and rebuilt on rescan.
- **Testability:** both sources sit behind a trait, so tests inject a fake Spotlight and fixture repos.

### 3.5 `suggest`: suggestions, confidence, overrides

- **Input:** findings + usage + overrides. **Output:** ranked `Suggestion`s, each with `id` (stable: rule id + root path), title, reason, the strongest evidence line, safety, confidence, reclaimable / on-disk bytes, items, consequence, comes back, action.
- **Confidence:**

| Evidence | Confidence |
|---|---|
| 2+ independent, reliable signals agree (e.g. rule match + "no container uses it"; Spotlight date + no data-folder writes) | high |
| exactly 1 reliable signal (e.g. a path rule for a build cache) | medium |
| a needed signal is missing or unreliable (no Spotlight date, app that doesn't record use) | low |

  Low confidence is always at most `review`. "Reliable" is set per evidence source in the rule (e.g. Spotlight last-used for apps: reliable; directory mtime: not reliable).
- **Overrides** in `~/Library/Application Support/Grain/overrides.json` (versioned, written atomically):
  - `keep`: item key → time kept. The key is path + inode, so a deleted-and-recreated folder is new.
  - `not_now`: item key → until (now + 30 days).
  - `rules_off`: rule ids.

  Overrides win over every rule. A kept item disappears from Suggestions and Junk files and is listed in Settings › Cleanup, where it can be un-kept.
- **Ranking:** reclaimable × 1.6 when safe; ties broken by confidence, then by size.
- **Excluded:** managed and protected nodes; items under a kept folder; empty findings.

### 3.6 Shared types for milestone 4

- `Evidence { claim, source, reliable, observed_at? }`, e.g. `("Last opened 12 April", "Spotlight", true)`.
- `ExplainedFinding { title, what, evidence[], confidence, consequence, comes_back, action, dismissable }`.

Suggestions use them now; Storage Health findings (milestone 4) reuse the same types and the same detail-view layout.

### 3.7 `totals`: the three numbers

- `totals(items)` returns `{ on_disk, reclaimable, shared }` over the **distinct** files in the items (device + inode, descending into folders). Hard-linked and cloned blocks count once in `reclaimable`. `shared = on_disk − reclaimable`.
- **Purgeable** comes from `accounting` and is never added to these.
- Every header and plan total in the app comes from `totals` or `plan`; no screen adds up other screens' numbers.

### 3.8 Plans, commands and history

- `plan(targets)` returns reclaimable, on-disk and shared bytes plus the per-item refusals it already gives.
- `plan_command(rule)` returns the exact command, the tool path, the items it affects, estimated bytes, and `undoable = false`.
- Command runs happen in Swift as a separate process (no shell, arguments passed as an array, no admin rights), with live output and a 10 min timeout. History records `{"kind":"command", rule, command, exit, bytes_before, bytes_after}`. Freed bytes are measured, not estimated; a failed run records 0.

## 4. FFI

New calls on `grain-ffi`, following the existing error rules (typed errors, no panics across the boundary):

| Call | Returns |
|---|---|
| `suggestions()` | ranked rows: id, title, reason, top evidence, safety, confidence, reclaimable |
| `suggestion_detail(id)` | items (node, name, path, last used or unknown, reclaimable), all evidence, consequence, comes back, action / command, rule |
| `junk_findings()` | findings grouped by safety, then rule |
| `set_override(key, keep \| not_now)`, `clear_override(key)` | — |
| `set_rule_enabled(id, on)`, `rules()` | rule list with on/off, item counts, load errors |
| `plan(targets)` | adds `on_disk`, `shared` |
| `plan_command(rule_id)` | command plan (§3.8) |
| `totals(keys)` | `{ on_disk, reclaimable, shared }` |
| `system_data()` | items grouped as §23: group, explanation, path, size, action |
| `record_command(...)` | history line for a command run |

## 5. App

### 5.1 Sidebar

New sections, as in the mockup: **Free up space** (Suggestions, Junk files; each with its reclaimable total) and **Your Mac** (macOS, System Data). Duplicates is added in 3b.

### 5.2 Suggestions

- **Header** (three-numbers option A): "You could free **58 GB**"; "of 61 GB on disk · 3 GB is shared with other files" only when on-disk differs; "Clean N safe items · X GB"; a separate grey pill "◌ Also 4.0 GB purgeable · macOS frees it by itself".
- **Rows** (confidence option C): icon, title, reason, an evidence line (strongest evidence · source, e.g. "Last opened 12 April · Spotlight"), confidence dots (3 / 2 / 1 filled; hover gives "High confidence: 3 signals agree"), safety tag, reclaimable size (hover: "61 GB on disk · 58 GB freed"), action.
- **Detail view** (option A): opens in place with a breadcrumb back to Suggestions.
  - The main area is a table of items: tick box, name (click flies to it in the map), path, last used ("unknown" when not reliably known), what it frees, Keep · Not now.
  - The footer reads "N of M ticked · Frees X GB" next to the action button: "Move to Trash" or "Run <tool> command…".
  - The inspector shows "Why Grain suggests this": evidence with sources (✓ reliable, ? missing), "If you remove it", "Comes back" (with the command when there is one), and the rule with a link to turn it off.
  - Unticking updates "Frees" at once; it is `plan()` over exactly what's ticked.
- **Keep / Not now** take effect at once, with a toast offering Undo.
- **Inspector on the list** (no row open): the donut of safe vs review with reclaimable in the centre labelled "frees", "Biggest wins", and how suggestions work.

### 5.3 Junk files

Rules grouped by safety (Safe, Review), each expanding to its findings and the rule's explanation. Each rule has a tick box; the header follows three-numbers option A. Build output and dependencies are separate rules.

### 5.4 System Data and macOS

- **System Data** (design plan §23): header with the System Settings total, item count and a safety donut. The four groups, each row with icon, name, one-line explanation, monospace path, size and one action:

  | Group | Action |
  |---|---|
  | Shrinks on its own (managed) | Details (what it is, how macOS frees it) |
  | Safe to clear | Move to Trash |
  | Worth reviewing | Show in map |
  | Needs an administrator | Unlock, shown disabled with "Comes with the admin helper (milestone 4)" |

  Managed sizes say "macOS frees this" and are never in a "you could free" total. The inspector shows why System Data is big and the APFS container.
- **macOS** (§27): monochrome, sealed, read-only; every item explained, no actions.

### 5.5 Command runs

A sheet shows the exact command, what it affects and "This can't be undone", then runs with live output. The result reports measured bytes freed (or the failure and exit code). Written to Cleanup history; Put back is not offered.

### 5.6 Settings › Cleanup

Rule list grouped by pack, each with an on/off switch, its item count and, for a missing tool or a bad user file, the reason. Below it, the kept items with Un-keep. A button opens the user rules folder.

### 5.7 After any clean

The index updates, the map re-lays out with motion, suggestions and totals are recomputed, and the toast offers Undo for trashes (as in M2).

## 6. Errors

| Case | Behaviour |
|---|---|
| Bad user rule file | Skipped; listed with file, line and reason in Settings › Cleanup; built-ins unaffected |
| Spotlight off / not indexed | Last used "unknown"; confidence low; never treated as unused |
| Tool missing (`docker`, `xcrun`) | Its rules produce nothing; Settings › Cleanup says why |
| Command fails or times out | Sheet shows output and exit code; history records 0 freed |
| Target changed since the scan | Skipped and reported per item (M2 behaviour) |
| `overrides.json` unreadable | Moved aside as `overrides.json.bad`; started empty; a one-time notice |

## 7. Testing

Nothing on the real disk is cleaned by any test; trash tests use fixture folders, and command tests put a fake `docker` / `xcrun` first on the `PATH`.

- **Every built-in rule:** a fixture test that it matches what it should and nothing else, and that its `consequence`, `comes_back` and `evidence` are present.
- **Age never makes safe:**
  - a `safe` rule with `older_than_days` or `unused_days` fails to load, and so does a `safe` rule whose `comes_back` isn't `automatically`;
  - a property test checks that no suggestion is `safe` where the only signal is age;
  - dependencies are `review` in both `safety` and the rules.
- **No double counting:** a fixture file that is in two findings and a suggestion counts once in every combined total; hard links and clones count once in `reclaimable`. 3b adds Duplicates to the same test.
- **Confidence:** a table test of signal combinations, including missing Spotlight → low → at most `review`.
- **Overrides:** Keep survives a rescan; Not now returns after 30 days (injected clock); a rule turned off produces nothing; a recreated folder (new inode) is not kept.
- **`usage`:** fixture git repos (HEAD log, index, FETCH_HEAD) and a fake Spotlight source.
- **Swift:** the new FFI calls against the fixture; the UI audit covers every new screen and state (list, detail, Junk files, System Data, macOS, command sheet, Settings › Cleanup) in light, dark and light at 3 window sizes; **gallery cards join the audit** (M2 backlog).
- **Perf:** `make perf` gets a budget: `suggestions()` within 300 ms on the real snapshot (2.66M nodes) after the scan's derived data is ready.

## 8. Done when (3a)

- `make lint`, `make test` and `scripts/ui-audit.sh` pass.
- System Data shows every item with an explanation and an action.
- On this Mac's real disk (with the user's OK for the screen): Suggestions lists real items with evidence and confidence; a safe item is moved to the Trash from its detail view and put back from Cleanup history; Keep hides an item and Settings › Cleanup un-keeps it.
- A command rule runs end to end against a fake `docker`.
- Design plan §34 and the mockup reflect the 3a screens.

## 9. Process

The user's standing preferences apply: plan → subagent-driven build with every subagent on opus; a commit after every task; no per-task reviews; one final opus review and one fix pass; a real-disk check with the user's OK; push at the end of the stage, and ask before touching `main`.

## 10. Backlog carried from milestone 2

- Apple helper apps elsewhere in `/Library` show up as separate apps in the App lens (fix with the `usage` app list in 3a, since unused-app suggestions depend on correct app grouping).
- A stale app id gives a second view of the same app (same fix).
- Gallery cards are not covered by the UI audit (§7).
- The engine's prefetch holds up to ~210 MB for ~12 s after a layout (milestone 4, with live updates).
