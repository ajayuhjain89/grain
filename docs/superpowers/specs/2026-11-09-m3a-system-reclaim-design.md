# Milestone 3a: System and reclaim (rules, Suggestions, Junk files, System Data)

- **Date:** 2026-11-09
- **Status:** Pending written-spec review
- **Branch:** `m3-system-reclaim`
- **Builds on:** the product spec [`2026-10-30-grain-storage-manager-design.md`](2026-10-30-grain-storage-manager-design.md), including its 2026-11-08 amendments, and design plan §33. Where they overlap, the product spec wins on behaviour; this document fills in the engineering choices it leaves open. Design plan §34 (revision 10) records the visual decisions.
- **Amended 2026-11-11:** lessons from a real cleanup of this Mac: new packs, specific-beats-broad matching, "Stays", app extras, needs-administrator and running-app guards, Trash honesty, stoppable trashes, three tiers in Junk files. Summary in §11; the sections below are already updated.
- **Mockups chosen:** [`docs/mockups/m3a/`](../../mockups/m3a/): `confidence-on-rows.html` (option C), `three-numbers.html` (option A), `suggestion-detail.html` (option A).

## 1. Scope

Milestone 3 is split into two stages, each with its own plan, final review and real-disk check.

| Stage | Contents |
|---|---|
| **3a (this spec)** | The `rules` / `junk` / `usage` / `suggest` / `totals` engine; Suggestions with the explainable detail view, evidence, confidence and Keep / Not now; Junk files; the macOS and System Data screens; the three numbers everywhere a reclaim total appears; command rules; Settings › Cleanup |
| **3b (later spec)** | `dupes` and the Duplicates screen (internal disk); look-alike projects (sibling folders such as `blog` / `blog-project` or `lattice` / `lattice-project` / `lattice-p112-verify`) as a Duplicates group; Settings › Categories; Duplicates joins the distinct-file totals |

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
- **Rule fields:** `id`, `title`, `pack`, `safety` (`safe` / `review`), `explanation`, `consequence`, `comes_back` (`automatically` | `{ by_command = "<cmd>" }` | `no`), `evidence` (the signals it reads), `action` (`trash` | `{ command = "<cmd>", tool = "<binary>" }`), `stays` (one sentence on what the rule never touches, e.g. "Homebrew and the packages you installed with it"; required on built-in rules, optional on user rules), and matchers.
- **Matchers:** `path_glob`, `dir_name`, `file_ext`, `inside_project`, `older_than_days`, `unused_days`, `project_untouched_days`, `app_not_installed`, `in_downloads`, `not_macos`, `toolchain_not_default` (`"nvm"` | `"rustup"` | `"pyenv"`: a version folder that isn't the tool's default, read from `~/.nvm/alias/default`, `~/.rustup/settings.toml` or `~/.pyenv/version`; when the default can't be read, nothing matches). A rule matches when all its matchers match.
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
| Caches and logs (app caches, `~/Library/Logs`, diagnostics). App caches leave out macOS's and Apple's own caches entirely (`not_macos`: `com.apple.*`, framework caches such as `CloudKit`, daemons' folders), user decision D5 | safe | automatically | trash |
| Xcode DerivedData | safe | automatically | trash |
| Xcode Archives | review | no | trash |
| Xcode DeviceSupport (iOS versions no connected device runs) | review | automatically (re-copied when a device on that version connects) | trash |
| Unavailable simulators (their runtime is gone, so they can't run) | review | no (their data is gone) | command `xcrun simctl delete unavailable` |
| Project build output (`target/`, `build/`, `dist/`, `.next/`…) in idle projects (git untouched 6+ months, from `usage`) | safe | automatically (next build) | trash |
| Project dependencies (`node_modules/`, `.venv/`, `Pods/`…) in idle projects | review | by command (`npm install` etc.) | trash |
| Package manager caches (npm, pnpm, yarn, pip, uv, Bun, cargo registry, Go build cache, Gradle, CocoaPods, Homebrew's download cache) | safe, except where `classify::keeps_review` keeps them at review | automatically | trash. Titles name the cache, not the tool ("Homebrew download cache"), and `stays` names the tool and its packages |
| Docker images not used by any container, build cache | review | by command (`docker pull`) | command `docker image rm <ticked image ids>` and `docker builder prune` (only what's ticked). Docker's own disk file (`Docker.raw`) is never matched by any rule: it holds every image, container and volume |
| Old installers (`.dmg`, `.pkg` in Downloads, 30+ days) | review | no (may not be downloadable) | trash |
| Leftovers of deleted apps (`app_not_installed`: only a folder or file named by the bundle id of an app that isn't installed, nor of an installed app's vendor; never macOS's settings or services, Apple's apps' data, or sign-ins — see `rules/README.md`) | review | no | trash |
| iOS software updates (`.ipsw`) | safe | automatically | trash |
| Unused apps (from `usage`, not opened in 6+ months) | review | no (reinstall) | trash: the app and every data folder the App lens gives it, each ticked separately |
| App extras of installed apps: content the app downloads again by itself (GarageBand and Logic sound library in `/Library/Application Support/{GarageBand,Logic}` and `/Library/Audio/Apple Loops`; MATLAB's `~/Library/Application Support/MathWorks/ServiceHost`) | review | automatically (the app downloads it again when it needs it) | trash; **the app stays**. Titled "Slim <App>" |
| AI model caches: Hugging Face (`~/.cache/huggingface/hub/*`), LM Studio (`~/.lmstudio/models/*`), any `~/.cache/*/models` | review | automatically (downloaded again when a program next loads it; often many GB) | trash |
| Ollama models (`~/.ollama/models`) | review | by command (`ollama pull <model>`) | trash |
| App-managed VM images (Claude Desktop's `~/Library/Application Support/Claude/vm_bundles/*`) | review | automatically (the app downloads it again the next time the feature is used) | trash |
| Virtual machines (UTM `*.utm`, Parallels `*.pvm`) | review | no (everything inside the VM is lost) | trash |
| Browser test binaries (`~/Library/Caches/ms-playwright*`, `~/.cache/puppeteer`) | review | by command (`npx playwright install`, `npx puppeteer browsers install`) | trash |
| Other caches in `~/.cache` (the XDG cache folder) | review | automatically | trash |
| Old toolchain versions (`toolchain_not_default`: nvm Node versions, rustup toolchains, pyenv versions) | review | by command (`nvm install <version>`, `rustup toolchain install <name>`, `pyenv install <version>`) | trash |
| App updater leftovers (`~/Library/Caches/*.ShipIt`, `~/Library/Caches/*-updater`) | safe | automatically (fetched again at the next update) | trash |
| Videos in Downloads (`.mp4`, `.mkv`, `.mov`, `.avi`, `.webm`, 30+ days) | review | no | trash |

Device backups (`~/Library/Application Support/MobileSync/Backup`) and AI assistant histories (`~/.claude/projects`, `~/.codex/sessions`, `~/.gemini/tmp`) have no rule: they are protected in `safety.rs` with everything below them (user decision 2026-11-13, "protect completely"): a backup can't be made again, and a session's age can't be read reliably from modification times.

"Idle" is the `project_untouched_days` matcher fed by `usage` (§3.4). Build output is still `safe` with it: age only picks which projects to suggest, and the safety comes from build output being rebuilt by the next build. The load-time check allows an age matcher on a `safe` rule only when the matched content itself comes back automatically, and only with `project_untouched_days`, which picks projects, not files. `older_than_days` and `unused_days` are never allowed on a `safe` rule.

The **safety correction** from §33 is in this table: build output stays `safe` and dependencies are `review`. `safety.rs` rule 6 changes to match (dependencies leave the Safe list), so the map's safety colouring agrees with Suggestions.

### 3.3 `junk`: evaluating rules

- Runs after a scan (and after an FSEvents update), over the index. It makes one pass over the nodes, using a prefilter keyed by directory name and extension so that only candidate nodes are checked against full matchers.
- **Output:** a `Finding` per rule: rule id plus matched nodes, each with its own evidence (§3.6). A node inside a matched folder is not matched again (the outermost match wins), so every byte is under at most one rule.
- **Specific beats broad.** When two rules match the same node, or one matches a folder and another matches something inside it, the **more specific** rule takes its node: the one with more literal path components in `path_glob` (components with no wildcard, wherever they are; a rule without `path_glob` counts 0); ties go to the rule loaded first. The broader rule's item is narrowed to what's left: the folder's other children along the path. Examples: `~/Library/Caches/ms-playwright` belongs to Browser test binaries (review), not app caches (safe); `~/.cache/lattice/models` belongs to AI model caches, and the rest of `~/.cache/lattice` stays under Other caches. Outermost-wins still applies between rules of equal specificity.
- Never matches protected or managed nodes, anything inside a package (except the Final Cut media already marked safe), or user exclusions.
- **Command rules** produce one finding whose items come from the tool (`docker image ls`, `docker system df`, `xcrun simctl list`), run with a 10 s timeout. If the tool is missing or fails, the rule produces nothing and records why (Settings › Cleanup shows it).

### 3.4 `usage`: signals for apps and projects

- **Apps:** one Spotlight query over application bundles, reading `kMDItemLastUsedDate` and `kMDItemUseCount`. It lives in its own small module (CoreServices FFI), allowed `unsafe` and listed in `scripts/unsafe-lint.sh` as `qos.rs` is. Spotlight disabled or the volume not indexed: no dates, recorded as "unknown".
- **Projects:** the newest of `.git/logs/HEAD` (last line's timestamp), the `.git/index` mtime and `.git/FETCH_HEAD` mtime. No git process is run.
- **Cache:** results keyed by path + mtime, kept in memory and rebuilt on rescan.
- **Testability:** both sources sit behind a trait, so tests inject a fake Spotlight and fixture repos.

### 3.5 `suggest`: suggestions, confidence, overrides

- **Input:** findings + usage + overrides. **Output:** ranked `Suggestion`s, each with `id` (stable: rule id + root path), title, reason, the strongest evidence line, safety, confidence, reclaimable / on-disk bytes, items, consequence, comes back, stays, action.
- **Per item:** the owning app (bundle id and name, from the App lens, when known) and `needs_admin` (the user can't move it to the Trash: its parent folder isn't writable by the user, e.g. root-owned `/Library/Application Support/GarageBand`). Items that need an administrator are listed but are left out of every "you could free" and "Frees" total; their size shows separately as "X needs an administrator" until the admin helper (milestone 4).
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

  Overrides win over every rule. A kept item disappears from Suggestions and Junk files and is listed in Settings › Cleanup, where it can be un-kept. Items put off ("Not now") are listed there too, with the date they come back and "Show again" (user decision D3). An all-or-nothing command's items (`simctl delete unavailable`, `docker builder prune`) have no Keep or Not now: the command removes every one of them, and they are all listed.
- **Ranking:** Low-confidence suggestions always rank below Medium and High ones (user decision D1, 2026-11-14); within each band, reclaimable × 1.6 when safe, highest first; ties broken by confidence, then by size.
- **Default ticks:** a suggestion's items start ticked, except when its confidence is Low or its rule is review and what it removes doesn't come back (leftovers, unused apps and their data, old installers, videos): then none is (D4).
- **Couldn't tell:** an app Spotlight has no date for is not an unused-app candidate like the others: its suggestion is flagged `couldnt_tell`, shown on its own "Couldn't tell" line, never ticked, never in "Clean N safe items" nor in "You could free".
- **In use:** an app that is running, starts at login (a launchd job in its bundle or naming its bundle id, or a login helper in `Contents/Library/LoginItems`) or lives in the menu bar or the background (`LSUIElement`, `LSBackgroundOnly`) is never an unused-app candidate. The app passes the running apps (`set_running_apps`); the CLI reads `ps`.
- **Specific beats broad** also between an unused app and the tree rules: an app's data folder holding another rule's item (Claude's `vm_bundles`) is narrowed to its other children, and that item is its own row. Only rules that are on claim nodes.
- **Excluded:** managed and protected nodes; nodes taking nothing on disk; items under a kept folder; empty findings.

### 3.6 Shared types for milestone 4

- `Evidence { claim, source, reliable, observed_at? }`, e.g. `("Last opened 12 April", "Spotlight", true)`.
- `ExplainedFinding { title, what, evidence[], confidence, consequence, comes_back, stays?, action, dismissable }`.

Suggestions use them now; Storage Health findings (milestone 4) reuse the same types and the same detail-view layout.

### 3.7 `totals`: the three numbers

- `totals(items)` returns `{ on_disk, reclaimable, shared }` over the **distinct** files in the items (device + inode, descending into folders). Hard-linked and cloned blocks count once in `reclaimable`. `shared = on_disk − reclaimable`.
- **Purgeable** comes from `accounting` and is never added to these.
- **In the Trash:** the size of `~/.Trash` (from the index) is reported on its own and never added either. Trashed files still take space until the user empties the Trash, which Grain never does.
- Every header and plan total in the app comes from `totals` or `plan`; no screen adds up other screens' numbers.

### 3.8 Plans, commands and history

- `plan(targets)` returns reclaimable, on-disk and shared bytes plus the per-item refusals it already gives.
- `plan_command(rule)` returns the exact command, the tool path, the items it affects, estimated bytes, and `undoable = false`.
- Command runs happen in Swift as a separate process (no shell, arguments passed as an array, no admin rights), with live output and a 10 min timeout. History records `{"kind":"command", rule, command, exit, bytes_before, bytes_after}`. Freed bytes are measured, not estimated; a failed run records 0.

## 4. FFI

New calls on `grain-ffi`, following the existing error rules (typed errors, no panics across the boundary):

| Call | Returns |
|---|---|
| `suggestions()` | ranked rows: id, title, reason, top evidence, safety, confidence, reclaimable; plus the Trash size and the needs-administrator size, apart from the totals |
| `suggestion_detail(id)` | items (node, name, path, last used or unknown, reclaimable, owning app, needs admin), all evidence, consequence, comes back, stays, action / command, rule |
| `junk_findings()` | findings grouped by tier (§5.3), then rule |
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

- **Header** (three-numbers option A): "You could free **58 GB**"; "of 61 GB on disk · 3 GB is shared with other files" only when on-disk differs; "Clean N safe items · X GB"; a separate grey pill "◌ Also 4.0 GB purgeable · macOS frees it by itself"; and, when the Trash isn't empty, a second grey pill "6.2 GB in the Trash · empty it to free the space" with "Show Trash" (opens it in Finder). Neither pill is part of the headline.
- **Rows** (confidence option C): icon, title, reason, an evidence line (strongest evidence · source, e.g. "Last opened 12 April · Spotlight"), confidence dots (3 / 2 / 1 filled; hover gives "High confidence: 3 signals agree"), safety tag, reclaimable size (hover: "61 GB on disk · 58 GB freed"), action.
- **Detail view** (option A): opens in place with a breadcrumb back to Suggestions.
  - The main area is a table of items: tick box, name (click flies to it in the map), path, last used ("unknown" when not reliably known), what it frees, Keep · Not now.
  - The footer reads "N of M ticked · Frees X GB" next to the action button: "Move to Trash" or "Run <tool> command…".
  - The inspector shows "Why Grain suggests this": evidence with sources (✓ reliable, ? missing), "If you remove it", **"Stays"** (the rule's `stays`, e.g. "Homebrew and your packages"), "Comes back" (with the command when there is one), and the rule with a link to turn it off. The confirmation sheet repeats the "Stays" line.
  - Unticking updates "Frees" at once; it is `plan()` over exactly what's ticked.
  - **Needs an administrator:** such an item's tick box is disabled, with the help "Needs an administrator · comes with the admin helper (milestone 4)".
  - **App is open:** when a ticked item belongs to an app that is running, the footer says "<App> is open. Quit it first." and the action stays disabled until the app quits (re-checked when an app quits). "Clean N safe items" leaves such items out and says so.
- **Keep / Not now** take effect at once, with a toast offering Undo.
- **Inspector on the list** (no row open): the donut of safe vs review with reclaimable in the centre labelled "frees", "Biggest wins", and how suggestions work.

### 5.3 Junk files

Rules grouped in three tiers, each expanding to its findings and the rule's explanation:

| Tier | Rules in it |
|---|---|
| **Nothing breaks** | `safe` |
| **Comes back if you need it** | `review`, `comes_back` automatically or by command |
| **Gone for good** | `review`, `comes_back = "no"` |

The tiers only group rows; safety stays two levels everywhere else. Each rule has a tick box; the header follows three-numbers option A. Build output and dependencies are separate rules.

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

A sheet shows the exact command, what it affects and "This can't be undone", then runs with live output. The result reports measured bytes freed (or the failure and exit code). Written to Cleanup history; Put back is not offered. After a Docker command the result adds "Docker may take a while to hand this space back to macOS.", since its disk file doesn't shrink at once.

### 5.6 Settings › Cleanup

Rule list grouped by pack, each with an on/off switch, its item count and, for a missing tool or a bad user file, the reason. Below it, the kept items with Un-keep. A button opens the user rules folder.

### 5.7 After any clean

The index updates, the map re-lays out with motion, suggestions and totals are recomputed, and the toast offers Undo for trashes (as in M2).

- **Honest wording:** a trash never says "freed". The toast reads "Moved 6.2 GB to the Trash · Empty the Trash to get the space back", with Undo. Only command runs report bytes freed, and those are measured.
- **Stoppable:** a trash of more than one item runs item by item (as M2's `TrashService` already does) with a progress line ("Moving 3 of 8…") and **Stop**. Stop finishes the item in progress and starts no more; the result lists what moved, what was skipped and why, and what wasn't started. History records only what moved.

## 6. Errors

| Case | Behaviour |
|---|---|
| Bad user rule file | Skipped; listed with file, line and reason in Settings › Cleanup; built-ins unaffected |
| Spotlight off / not indexed | Last used "unknown"; confidence low; never treated as unused |
| Tool missing (`docker`, `xcrun`) | Its rules produce nothing; Settings › Cleanup says why |
| Command fails or times out | Sheet shows output and exit code; history records 0 freed |
| Target changed since the scan | Skipped and reported per item (M2 behaviour) |
| `overrides.json` unreadable | Moved aside as `overrides.json.bad`; started empty; a one-time notice |
| Item needs an administrator | Listed, not tickable, left out of totals; shown as "X needs an administrator" |
| Item's app is running | Action disabled with "<App> is open. Quit it first."; enabled again when the app quits |
| Trash stopped part-way | Moved items stay moved (Undo offered); the rest are listed as not started |
| Toolchain default unreadable | `toolchain_not_default` matches nothing for that tool (never guesses) |

## 7. Testing

Nothing on the real disk is cleaned by any test; trash tests use fixture folders, and command tests put a fake `docker` / `xcrun` first on the `PATH`.

- **Every built-in rule:** a fixture test that it matches what it should and nothing else, and that its `consequence`, `comes_back`, `evidence` and `stays` are present.
- **Specific beats broad:** `~/Library/Caches/ms-playwright` goes to Browser test binaries and not app caches; `~/.cache/x/models` goes to AI model caches while `~/.cache/x/other` stays under Other caches; no byte is in two findings. `Docker.raw` matches no rule.
- **`toolchain_not_default`:** fixture `~/.nvm` with three versions and `alias/default` → two match; no `alias/default` → none match. The same for rustup and pyenv.
- **Guards:** an item under a fixture folder that isn't writable is `needs_admin` and left out of totals; a fake running-apps source disables the action for an open app's items; a fake mover stopped after 2 of 5 items records exactly 2 in history and reports 3 not started.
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
- On this Mac, the 2026-11-11 packs show real findings where the content exists (Claude `vm_bundles`, `~/.cache`, old nvm versions, GarageBand's sound library as "needs an administrator"), and a detail view shows its "Stays" line.
- Design plan §34 and the mockup reflect the 3a screens.

## 9. Process

The user's standing preferences apply: plan → subagent-driven build with every subagent on opus; a commit after every task; no per-task reviews; one final opus review and one fix pass; a real-disk check with the user's OK; push at the end of the stage, and ask before touching `main`.

## 10. Backlog carried from milestone 2

- Apple helper apps elsewhere in `/Library` show up as separate apps in the App lens (fix with the `usage` app list in 3a, since unused-app suggestions depend on correct app grouping).
- A stale app id gives a second view of the same app (same fix).
- Gallery cards are not covered by the UI audit (§7).
- The engine's prefetch holds up to ~210 MB for ~12 s after a layout (milestone 4, with live updates).

## 11. Amendment 2026-11-11: lessons from a real cleanup

On 2026-11-11 this Mac was cleaned by hand: 36 GB free at the start, 49 GB at the end. What the cleanup showed, and where the spec now covers it:

| Seen on the real disk | Change |
|---|---|
| About 30 GB that the 3a packs wouldn't have found: Claude `vm_bundles` (11 GB), `~/.cache/lattice/models` (3.9 GB), Playwright (1.6 GB), uv, dotslash, puppeteer, an old nvm Node, a ShipIt update leftover, `~/.claude/projects` (1.1 GB), videos in Downloads | New packs in §3.2; new matcher `toolchain_not_default` (§3.1) |
| Playwright sits in `~/Library/Caches`, so the safe app-caches rule would have claimed it, though it needs a command to come back | Specific beats broad (§3.3) |
| "Clear Homebrew" read as deleting Homebrew, and the user stopped it | Titles name the cache; new `stays` field shown in the detail and the confirmation (§3.1, §5.2) |
| The user wanted to keep MATLAB, DaVinci Resolve, iMovie and GarageBand and remove only their data | App extras ("Slim <App>", the app stays) in §3.2 |
| GarageBand's 1.8 GB sound library is root-owned | `needs_admin` items, left out of totals (§3.5, §5.2) |
| Trashing data of an app that's open can corrupt it, or it comes straight back | Running-app guard (§5.2) |
| Space moved to the Trash isn't freed until the Trash is emptied, and Grain never empties it | The Trash is reported apart (§3.7); trash wording never says "freed" (§5.7) |
| The user changed their mind part-way through a batch | Stoppable trashes (§5.7) |
| Grouping by "Nothing breaks / Comes back if you need it / Gone for good" was easy to decide on | Three tiers in Junk files (§5.3) |
| Docker's disk file doesn't shrink as soon as images go | Docker note after a command run (§5.5); `Docker.raw` is never matched (§3.2) |
| Look-alike project folders | Moved to 3b Duplicates (§1) |
