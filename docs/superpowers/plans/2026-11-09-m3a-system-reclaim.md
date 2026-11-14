# Grain Milestone 3a: System and reclaim — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Grain explains and reclaims space: a TOML rule engine with built-in packs finds junk; Suggestions ranks it with evidence, confidence and Keep / Not now, and opens an explainable detail view; Junk files, System Data and macOS screens show every item with an explanation and an action; every reclaim total shows the three numbers without double counting.

**Architecture:**
- **Core:** new pure modules in `grain-core`:
  - `explain`: shared `Evidence` / `Confidence` / `ExplainedFinding`, reused by Storage Health in M4
  - `overrides`: Keep / Not now / rules off
  - `rules`: TOML packs and load-time checks
  - `junk`: evaluating rules over the `Index`
  - `usage`: Spotlight app dates, git project activity
  - `totals`: distinct-file sums
  - `suggest`: findings + usage + overrides → ranked suggestions

  Command rules ask a `ToolRunner` trait for their items. Nothing in the core runs a cleanup.
- **Bridge:** `grain-ffi` computes findings and suggestions once per content version (cached on `Loaded` beside `projections` and `caches`, cleared in `after_change`) and exposes them as UniFFI records. Trashes reuse M2's `plan_trash` / `verify_target` / `record_trashed`.
- **App:** new sidebar sections route to Suggestions (list + in-place detail), Junk files, System Data and macOS screens. A `CommandRunner` runs command rules as a child process. Settings gets a Cleanup tab. Every screen joins the UI audit.

**Tech Stack:**
- Rust 1.99, plus two new workspace dependencies: `toml = "0.8"` (rule files) and `globset = "0.4"` (`path_glob`).
- CoreServices `MDItem` through `extern "C"` in one new allowed-unsafe file.
- UniFFI `=0.28.3`; SwiftUI / Swift Testing as in M2 (SwiftPM, `scripts/swift-test.sh`, no Xcode).

**Spec:**
- `docs/superpowers/specs/2026-11-09-m3a-system-reclaim-design.md`: binding; section numbers below (§3.2 etc.) refer to it.
- Product spec `docs/superpowers/specs/2026-10-30-grain-storage-manager-design.md` §2.1 (`junk`, `safety`, `accounting`), with the 2026-11-08 amendments.
- Design plan `docs/design/2026-10-30-grain-ui-design-plan.md` §18, §23, §24, §27, §32, §34: wins on visuals. Chosen screens: `docs/mockups/m3a/*.html`. Tokens: `docs/mockups/grain-disk-map.html`.

## Global Constraints

- **Branch:** `m3-system-reclaim` (already created from `main` at 9775573). Commit after every task. Every commit message ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never touch `main`.
- **Shell:** `source ~/.cargo/env` first. `ls` is aliased to eza; use `/bin/ls`. Run long test commands under `perl -e 'alarm N; exec @ARGV' …` (macOS has no `timeout`).
- **Tests:** `make test` (Rust all + FFI + Swift parallel + window renders + UI audit + perf, ≈18 min), `make lint` (fmt, clippy `-D warnings`, ffi-lint, unsafe-lint), `scripts/ui-audit.sh`. A Swift test must never await without a deadline (the M2 hang): wait with a deadline, and on timeout `Issue.record` and return.
- **Safety:** no test cleans anything on the real disk. Trash tests use `grain_core::testkit::Fixture` folders. Command tests put a fake `docker` / `xcrun` script first on `PATH` in a temp dir. Do not click or type on the real screen.
- **Unsafe:** only in the files `scripts/unsafe-lint.sh` allows. This plan adds exactly one: `core/src/usage/spotlight.rs`.
- **No network** at runtime. No shell for commands: arguments are passed as an array.
- **Age never makes anything `safe`** (§3.1): enforced at rule load and by a property test.
- **Three numbers:** headline = reclaimable; on-disk shown only when it differs; purgeable never added to "you could free" (§5.2, design §34).
- **Copy:** labels exactly as design plan §34 and spec §5: "You could free", "of X on disk · Y is shared with other files", "Also X purgeable · macOS frees it by itself", "Frees", "Keep", "Not now", "unknown", "This can't be undone", "Comes with the admin helper".
- **Paths:** overrides at `~/Library/Application Support/Grain/overrides.json`; user rules at `~/Library/Application Support/Grain/rules/*.toml`. Both come from `EngineConfig`'s existing support directory, so tests use a temp dir.
- **Not now** lasts 30 days. **Unused app** means not opened in 6+ months (183 days). An **idle project** has git untouched for 6+ months (183 days). **Old installer** means 30+ days in Downloads. Command timeout: 10 s for listing, 10 min for running.
- **Perf:** `suggestions()` ≤ 300 ms on the real snapshot (2.66M nodes) once derived data is ready.
- **Amendment 2026-11-11** (spec §11): new packs, specific-beats-broad, `stays`, `toolchain_not_default`, app extras, `needs_admin`, the running-app guard, the Trash reported apart, stoppable trashes and the three Junk tiers are folded into Tasks 5, 6, 9, 11, 13, 15, 16, 17, 18, 21 and 22 below. Extra copy: "Stays", "Slim <App>", "Needs an administrator · comes with the admin helper (milestone 4)", "<App> is open. Quit it first.", "X in the Trash · empty it to free the space", "Show Trash", "Moved X to the Trash · Empty the Trash to get the space back", "Moving N of M…", "Stop", "Nothing breaks", "Comes back if you need it", "Gone for good", "Docker may take a while to hand this space back to macOS."

## Review Focus

1. **A file reached two ways** (hard link, APFS clone, an item inside a matched folder that another rule also matches) must count once in every combined total and appear once in Suggestions: Task 8 (`totals`) and Task 9 (`suggest`) test it.
2. **A folder recreated at a kept path** (new inode) must be suggested again; a kept folder that is renamed or moved is a new key and may be suggested again (accepted: Keep follows path + inode). Task 1 tests the first; the second is documented in `overrides.rs`.
3. **Spotlight returns nothing** (indexing off, external tool never recorded use) must give "unknown" and low confidence, never "unused": Tasks 4 and 9.
4. **Docker installed but its daemon not running**, or `xcrun` present without simulators: the rule shows nothing and Settings › Cleanup gives the reason; no hang beyond 10 s. Task 7.
5. **Unticking every item in a detail view** must disable the action and show "Frees Zero KB", never run an empty command or trash nothing: Task 16.
6. **A broad rule and a specific rule over the same bytes** (`Caches/*` vs `Caches/ms-playwright`, `~/.cache/*` vs `~/.cache/*/models`): the specific rule takes its node, the broad one keeps only the rest, and no byte is in two findings: Task 5.
7. **Items the user can't move** (root-owned, or owned by a running app) must never be in a "Frees" total or reach `TrashService`: Tasks 11, 13 and 16.

---

## Engine (grain-core)

### Task 1: Shared explanation types and the overrides store

**Files:**
- Create: `core/src/explain.rs`, `core/src/overrides.rs`
- Modify: `core/src/lib.rs` (add `pub mod explain; pub mod overrides;`)

**Interfaces:**
- Produces:
  - `explain::Confidence { Low, Medium, High }` (`Ord`, Low < High), `Confidence::label() -> &'static str` ("Not sure" / "Fairly sure" / "Sure")
  - `explain::Evidence { claim: String, source: String, reliable: bool, observed_at: Option<i64> }`
  - `explain::ComesBack { Automatically, ByCommand(String), No }`
  - `explain::ExplainedFinding { title, what, evidence: Vec<Evidence>, confidence, consequence: String, comes_back: ComesBack, dismissable: bool }`
  - `overrides::ItemKey { path: String, inode: u64 }`, `overrides::Clock` trait with `now() -> i64`, `SystemClock`
  - `overrides::Overrides::load(dir: &Path, clock: Arc<dyn Clock>) -> (Overrides, Option<String>)`; the second value is the one-time notice when a bad file was moved aside
  - `Overrides::{keep(&ItemKey), not_now(&ItemKey), clear(&ItemKey), set_rule(&str, bool), is_hidden(&ItemKey) -> bool, rule_on(&str) -> bool, kept() -> Vec<(ItemKey, i64)>, save() -> Result<()>}`

- [ ] **Step 1: Write the failing tests** in `overrides.rs` `mod tests`, using a `FakeClock(Cell<i64>)`:
  - `keep_hides_until_cleared`: after `keep(k)`, `is_hidden(k)`; after `clear(k)`, not hidden.
  - `not_now_returns_after_30_days`: `not_now(k)` at t; hidden at t + 30·86400 − 1; visible at t + 30·86400.
  - `a_new_inode_at_the_same_path_is_not_kept`: keep `{p, 1}`, so `{p, 2}` is not hidden.
  - `rules_off_round_trip_through_save_and_load`: `set_rule("xcode.derived_data", false)`, save, load again, and `rule_on` is false.
  - `a_bad_file_is_moved_aside_and_started_empty`: write `"{ nope"` to `overrides.json`; load returns empty overrides and `Some(notice)`, and `overrides.json.bad` exists.
  - `save_is_atomic`: save writes `overrides.json.tmp` then renames; a leftover `.tmp` is ignored on load.
- [ ] **Step 2: Run** `cargo test -p grain-core overrides`. Expected: FAIL (module missing).
- [ ] **Step 3: Implement** `explain.rs` (plain data, `serde` derives) and `overrides.rs`. File format: `{"v":1,"keep":[{"path","inode","at"}],"not_now":[{"path","inode","until"}],"rules_off":["id"]}`, written with `serde_json`, temp file + `rename`.
- [ ] **Step 4: Run** `cargo test -p grain-core overrides explain`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): shared explanation types and the overrides store`.

### Task 2: Rule packs: model, loading, load-time checks

**Files:**
- Create: `core/src/rules/mod.rs` (public API), `core/src/rules/model.rs` (types), `core/src/rules/load.rs` (parse + checks), `rules/README.md` (field reference, one paragraph per field)
- Modify: `Cargo.toml` (workspace deps `toml = "0.8"`, `globset = "0.4"`), `core/Cargo.toml`, `core/src/lib.rs`

**Interfaces:**
- Consumes: `explain::ComesBack`.
- Produces:
  - `rules::Rule { id, title, pack, safety: RuleSafety, explanation, consequence, comes_back: ComesBack, evidence: Vec<EvidenceKind>, action: RuleAction, matchers: Vec<Matcher> }`
  - `RuleSafety { Safe, Review }`
  - `RuleAction { Trash, Command { tool: String, args: Vec<String> } }`
  - `EvidenceKind { Rule, Spotlight, Git, Tool, Mtime }`, with `EvidenceKind::reliable() -> bool` (Mtime is not reliable; the rest are)
  - `Matcher { PathGlob(String), DirName(Vec<String>), FileExt(Vec<String>), InsideProject, OlderThanDays(u32), UnusedDays(u32), ProjectUntouchedDays(u32), AppNotInstalled, InDownloads }`
  - `rules::RuleSet { rules: Vec<Rule>, errors: Vec<LoadError> }`, `LoadError { file: String, line: Option<usize>, reason: String }`
  - `rules::load(builtin: &[(&str, &str)], user_dir: Option<&Path>) -> RuleSet`
  - `rules::builtin() -> &'static [(&'static str, &'static str)]` (`include_str!` of `rules/*.toml`; empty list until Task 6)

TOML shape (one file = one pack, `[[rule]]` tables):
```toml
pack = "Xcode"
[[rule]]
id = "xcode.derived_data"
title = "Xcode DerivedData"
safety = "safe"
explanation = "Build products and indexes Xcode makes for each project."
consequence = "The next build of each project takes longer while Xcode rebuilds them."
comes_back = "automatically"          # or "no", or { by_command = "npm install" }
evidence = ["rule"]
action = "trash"                      # or { command = "xcrun", args = ["simctl", "delete", "unavailable"] }
match = { path_glob = "~/Library/Developer/Xcode/DerivedData/*" }
```

- [ ] **Step 1: Write the failing tests** in `load.rs`:
  - `missing_consequence_comes_back_or_evidence_is_an_error`: each of the three omitted gives a `LoadError` naming the field, and the rule is skipped.
  - `a_safe_rule_cannot_use_older_than_days_or_unused_days`: an error mentioning "age never makes anything safe".
  - `a_safe_rule_must_come_back_automatically`: `safety="safe"` with `comes_back="no"` gives an error.
  - `project_untouched_days_is_allowed_on_a_safe_rule_that_comes_back_automatically`: loads.
  - `a_user_rule_with_a_builtin_id_is_reported_and_the_builtin_wins`.
  - `a_bad_user_file_is_skipped_with_its_line_and_builtins_still_load`: user TOML with a syntax error on line 3 gives `LoadError { line: Some(3) }`, and the built-in rules are present.
  - `unknown_matcher_is_an_error`.
- [ ] **Step 2: Run** `cargo test -p grain-core rules::`. Expected: FAIL.
- [ ] **Step 3: Implement** with `toml::from_str` into serde structs, then checks. `toml`'s span gives the line.
- [ ] **Step 4: Run** `cargo test -p grain-core rules::`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): rule packs with load-time checks`.

### Task 3: Safety correction: dependencies are review

**Files:**
- Modify: `core/src/safety.rs` (rule 6, doc comment), `core/src/classify/mod.rs` only if `keeps_review` needs to take dependencies
- Test: `core/src/safety.rs` `mod tests`

- [ ] **Step 1: Write the failing tests:**
  - `project_dependencies_are_review`: a `node_modules` file inside a fixture project (`package.json` marker) → `Safety::Review`; the same for `.venv` and `Pods`.
  - `project_build_output_stays_safe`: `target/` under a `Cargo.toml` project → `Safety::Safe`.
- [ ] **Step 2: Run** `cargo test -p grain-core safety::`. Expected: `project_dependencies_are_review` FAILS.
- [ ] **Step 3: Implement:** remove `ProjectPart::Dependencies` from the Safe list in `safety_for` and update the module doc (item 6). Fix any existing test that pinned dependencies as Safe, and note it in the commit body.
- [ ] **Step 4: Run** `cargo test --workspace --exclude grain-ffi --features grain-core/testkit`. Expected: PASS.
- [ ] **Step 5: Commit** `fix(core): project dependencies are review, not safe (amended spec)`.

### Task 4: `usage`: Spotlight app dates and git project activity

**Files:**
- Create: `core/src/usage/mod.rs` (`UsageLookup`, `Usage`), `core/src/usage/git.rs`, `core/src/usage/spotlight.rs` (`#![allow(unsafe_code)]`, `extern "C"` for `MDItemCreate`, `MDItemCopyAttribute`, `CFRelease`, CFDate → seconds)
- Modify: `scripts/unsafe-lint.sh` (allow `core/src/usage/spotlight\.rs`; update the comment to "four files"), `core/src/lib.rs`

**Interfaces:**
- Produces:
  - `usage::UsageLookup` trait: `app_last_used(&self, app_path: &str) -> Option<i64>`, `app_use_count(&self, app_path: &str) -> Option<u32>`, `project_last_active(&self, project_root: &str) -> Option<i64>`
  - `usage::Usage::gather(apps: &[String], projects: &[String], spotlight: &dyn SpotlightSource) -> Usage` (implements `UsageLookup`; cached by path + mtime)
  - `usage::SpotlightSource` trait: `last_used(&self, path: &str) -> Option<(i64, u32)>`; `spotlight::MdItemSource` is the real one
  - `usage::git::last_active(root: &Path) -> Option<i64>`: the max of the last line's timestamp in `.git/logs/HEAD`, the `.git/index` mtime and the `.git/FETCH_HEAD` mtime

- [ ] **Step 1: Write the failing tests:**
  - `git_last_active_reads_the_head_log_index_and_fetch_head`: fixture `.git` with a `logs/HEAD` whose last line has `… 1700000000 +0100\tcommit: x`, an older `index` and no FETCH_HEAD → 1700000000. Touching `index` newer → its mtime.
  - `git_last_active_is_none_without_a_git_dir`.
  - `gather_uses_the_injected_spotlight_source`.
  - `real_spotlight_reads_an_app_date`: `#[ignore]` unless `GRAIN_REAL_DISK=1`; on this Mac `/System/Applications/Calculator.app` returns `Some`.
- [ ] **Step 2: Run** `cargo test -p grain-core usage::`. Expected: FAIL.
- [ ] **Step 3: Implement.** `MDItemCreate(kCFAllocatorDefault, CFString path)` and `MDItemCopyAttribute(item, kMDItemLastUsedDate)` and `kMDItemUseCount`; null means `None`. Release every CF object. Link `CoreServices` (already linked by the app; add `#[link(name = "CoreServices", kind = "framework")]`).
- [ ] **Step 4: Run** `cargo test -p grain-core usage:: && GRAIN_REAL_DISK=1 cargo test -p grain-core real_spotlight -- --ignored && scripts/unsafe-lint.sh`. Expected: PASS, `unsafe-lint: ok`.
- [ ] **Step 5: Commit** `feat(core): usage signals from Spotlight and git`.

### Task 5: `junk`: evaluating rules over the index

**Files:**
- Create: `core/src/junk/mod.rs` (`evaluate`), `core/src/junk/matchers.rs` (one fn per matcher), `core/src/junk/prefilter.rs`, `core/src/junk/toolchains.rs` (reads each tool's default)
- Modify: `core/src/lib.rs`, `core/src/testkit/fixture.rs` (helpers below), `core/src/rules/model.rs` and `core/src/rules/load.rs` (the new matcher; spec §3.1, amended 2026-11-11)

**Interfaces:**
- Consumes: `rules::{RuleSet, Rule, Matcher}`, `index::{Index, NodeId}`, `safety::{Safety, is_protected}`, `overrides::Overrides`, `usage::UsageLookup` (Task 4; tests pass a fake with fixed dates).
- Produces:
  - `junk::Finding { rule_id: String, items: Vec<FindingItem> }`
  - `junk::FindingItem { node: NodeId, evidence: Vec<Evidence> }`
  - `junk::Context<'a> { index: &'a Index, home: &'a str, now: i64, usage: &'a dyn UsageLookup, installed_apps: &'a HashSet<String>, excluded: &'a [PathBuf] }`
  - `junk::evaluate(rules: &RuleSet, cx: &Context, overrides: &Overrides) -> Vec<Finding>`
  - testkit: `Fixture::project(&self, rel: &str, marker: &str) -> PathBuf`, `Fixture::file_aged(&self, rel: &str, bytes: u64, days_old: u32) -> PathBuf`
  - `Matcher::ToolchainNotDefault(Toolchain)`, `Toolchain { Nvm, Rustup, Pyenv }` (TOML `toolchain_not_default = "nvm"`); `Context` gains `toolchain_defaults: &'a HashMap<Toolchain, String>` filled by `toolchains::read_defaults(home)` from `~/.nvm/alias/default` (an alias such as `node` or `lts/*` resolves to the newest installed matching version), `~/.rustup/settings.toml` (`default_toolchain`) and `~/.pyenv/version`. A tool with no readable default is absent from the map, and then the matcher matches nothing.
  - **Specificity** (spec §3.3): `Rule::specificity() -> usize` = literal path components (no wildcard, wherever they are) in its `path_glob`, 0 without one.

- [ ] **Step 1: Write the failing tests** (fixture tree, inline rules):
  - `path_glob_dir_name_and_file_ext_match`
  - `outermost_match_wins`: a rule on `Caches/*` and one on `*.log` both match `Caches/app/x.log`, and only the folder is reported (the `Caches/*` rule is also the more specific one).
  - `specific_beats_broad_on_the_same_node`: `~/Library/Caches/*` (safe) and `~/Library/Caches/ms-playwright` (review) → `ms-playwright` is in the second rule's finding only.
  - `specific_beats_broad_inside_a_folder`: `~/.cache/*` and `~/.cache/*/models` over `~/.cache/x/{models,other}` → `models` under the second rule; the first rule's items are `~/.cache/x/other` (narrowed), not `~/.cache/x`; the bytes of the two findings add up to `~/.cache/x` exactly once.
  - `equal_specificity_ties_go_to_the_first_loaded`
  - `toolchain_not_default_skips_the_default`: fixture `~/.nvm/versions/node/{v23.7.0,v24.13.0,v25.6.0}` with `alias/default` = `v25.6.0` → the other two match; `alias/default` = `node` → the newest stays; no `alias/default` → nothing matches. One case each for rustup (`settings.toml`) and pyenv (`version`).
  - `protected_managed_and_package_contents_never_match`
  - `user_exclusions_never_match`
  - `a_rule_turned_off_finds_nothing`
  - `kept_and_snoozed_items_are_left_out`
  - `inside_project_and_project_untouched_days`: build output in a project whose fake git date is 200 days old matches, and 10 days old does not.
  - `app_not_installed_matches_leftovers_only`: `~/Library/Application Support/OldApp` with `OldApp` not in `installed_apps` matches; an installed app's folder does not.
  - `in_downloads_and_older_than_days`
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit junk::`. Expected: FAIL.
- [ ] **Step 3: Implement:** one pass over live nodes. The prefilter maps lowercased dir names / extensions / glob literal prefixes → candidate rules, so most nodes check no rule. Skip descendants of a matched node (outermost wins) unless a more specific rule is a candidate below it: collect the matches, then resolve them so each node goes to its most specific rule and a broader ancestor match is narrowed to the ancestor's remaining children along the path. Each item's evidence: `Evidence { claim: rule.title, source: format!("{} rule", rule.pack), reliable: true }`, plus usage evidence where an age matcher fired.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): junk rule evaluation over the index`.

### Task 6: Built-in packs (trash rules) with a fixture test per rule

**Files:**
- Create: `rules/caches.toml`, `rules/xcode.toml`, `rules/projects.toml`, `rules/package-managers.toml`, `rules/installers.toml`, `rules/leftovers.toml`, `rules/ios.toml`, and (amendment 2026-11-11) `rules/app-extras.toml`, `rules/ai-models.toml`, `rules/virtual-machines.toml`, `rules/dev-tools.toml`, `rules/updaters.toml`, `rules/assistants.toml`, `rules/downloads.toml`; `core/tests/rule_packs.rs` (`required-features = ["testkit"]`)
- Modify: `core/src/rules/mod.rs` (`builtin()` lists them), `core/src/rules/model.rs` and `load.rs` (`Rule.stays: Option<String>`, TOML `stays`), `rules/README.md` (document `stays` and `toolchain_not_default`), `core/Cargo.toml` (`[[test]]`)

Every built-in rule has a `stays` sentence (checked by the test below); user rules may leave it out. Titles name what is removed, never only the tool: "Homebrew download cache", not "Homebrew".

Rules, ids and values exactly as spec §3.2:

| id | safety | comes_back |
|---|---|---|
| `caches.app_caches`, `caches.logs`, `caches.diagnostics` | safe | automatically |
| `xcode.derived_data` | safe | automatically |
| `xcode.archives` | review | no |
| `xcode.device_support` | review | automatically |
| `projects.build_output` (`project_untouched_days = 183`) | safe | automatically |
| `projects.dependencies` (`project_untouched_days = 183`) | review | `{ by_command = "npm install" }` (per ecosystem in the explanation) |
| `pkg.npm`, `pkg.pnpm`, `pkg.yarn`, `pkg.pip`, `pkg.uv` (`~/.cache/uv`), `pkg.bun` (`~/.bun/install/cache`), `pkg.cargo_registry`, `pkg.go_build` (`~/Library/Caches/go-build`), `pkg.gradle` (`~/.gradle/caches`), `pkg.cocoapods` (`~/Library/Caches/CocoaPods`), `pkg.homebrew` (title "Homebrew download cache", `stays` "Homebrew and the packages you installed with it") | safe; `review` where `classify::keeps_review` applies | automatically |
| `installers.old` (`in_downloads`, `older_than_days = 30`, `.dmg`/`.pkg`) | review | no |
| `leftovers.deleted_apps` (`app_not_installed`) | review | no |
| `ios.software_updates` (`.ipsw`) | safe | automatically |
| `ios.device_backups` (`MobileSync/Backup/*`) | review | no |
| `extras.garageband_sounds` (`/Library/Application Support/GarageBand`, `/Library/Application Support/Logic`, `/Library/Audio/Apple Loops`), `extras.matlab_servicehost` (`~/Library/Application Support/MathWorks/ServiceHost`); title "Slim <App>", `stays` "<App> itself, its settings and your projects" | review | automatically |
| `models.huggingface` (`~/.cache/huggingface/hub/*`), `models.lmstudio` (`~/.lmstudio/models/*`), `models.cache_models` (`~/.cache/*/models`) | review | automatically |
| `models.ollama` (`~/.ollama/models`) | review | `{ by_command = "ollama pull <model>" }` |
| `vms.app_managed` (`~/Library/Application Support/Claude/vm_bundles/*`) | review | automatically |
| `vms.user` (`*.utm` under `~/Library/Containers/com.utmapp.UTM/Data/Documents`, `*.pvm` under `~/Parallels`) | review | no |
| `devtools.browser_binaries` (`~/Library/Caches/ms-playwright*`, `~/.cache/puppeteer`) | review | `{ by_command = "npx playwright install" }` |
| `devtools.xdg_cache` (`~/.cache/*`) | review | automatically |
| `devtools.old_node` (`~/.nvm/versions/node/*`, `toolchain_not_default = "nvm"`), `devtools.old_rust` (`~/.rustup/toolchains/*`, `"rustup"`), `devtools.old_python` (`~/.pyenv/versions/*`, `"pyenv"`) | review | by command (`nvm install <version>` etc.) |
| `updaters.leftovers` (`~/Library/Caches/*.ShipIt`, `~/Library/Caches/*-updater`) | safe | automatically |
| `assistants.histories` (`~/.claude/projects/*`, `~/.codex/sessions/*`, `~/.gemini/tmp/*`, `older_than_days = 90`) | review | no |
| `downloads.videos` (`in_downloads`, `older_than_days = 30`, `.mp4`/`.mkv`/`.mov`/`.avi`/`.webm`) | review | no |

- [ ] **Step 1: Write the failing tests** in `core/tests/rule_packs.rs`:
  - `every_builtin_rule_loads_without_errors`: `rules::load(builtin(), None).errors.is_empty()`.
  - `every_builtin_rule_says_what_stays`: `stays` is `Some` and non-empty on every built-in rule; a user rule without it loads.
  - `docker_raw_matches_no_rule`: a fixture `~/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw` is in no finding.
  - `playwright_is_review_not_an_app_cache` and `cache_models_take_their_folder_from_xdg`: the specific-beats-broad cases of spec §7 over the real packs.
  - `every_builtin_rule_has_a_fixture_test`: the set of ids in `builtin()` equals the set of ids covered by the `case!` table in this file (so a new rule without a test fails).
  - One `case!(id, matches: [...], not: [...])` per rule above: the paths it must match in a fixture home and near-misses it must not, e.g. `projects.dependencies` matches `idle/node_modules` (git 200 days old) and not `active/node_modules` (10 days) or `idle/src`.
  - `every_rule_has_consequence_comes_back_evidence_and_stays` (non-empty strings).
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit --test rule_packs`. Expected: FAIL.
- [ ] **Step 3: Write the TOML packs.** Explanations and consequences in plain words, in the style of design plan §23's one-liners.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(rules): built-in trash packs with a fixture test per rule`.

### Task 7: Command rules, unused apps, and App-lens grouping fixes

**Files:**
- Create: `core/src/junk/tools.rs` (`ToolRunner`, `SystemTools`), `rules/docker.toml`, `rules/simulators.toml`, `rules/apps.toml`
- Modify: `core/src/junk/mod.rs` (command rules call the runner), `core/src/lens/apps.rs` (`in_system_place`; stale-id canonicalisation), `core/tests/rule_packs.rs` (cases for the new rules)

**Interfaces:**
- Produces:
  - `junk::tools::ToolRunner` trait: `run(&self, tool: &str, args: &[&str], timeout: Duration) -> Result<ToolOutput, ToolError>`
  - `ToolOutput { stdout: String, status: i32 }`; `ToolError { Missing, Failed(i32, String), TimedOut }`
  - `SystemTools`: `std::process::Command`, looks the tool up on `PATH`, 10 s timeout, kills on timeout
  - `junk::CommandFinding { rule_id, items: Vec<CommandItem>, skipped: Option<String> }`; `CommandItem { id: String, name: String, bytes: u64, last_used: Option<i64> }`
  - `junk::evaluate_commands(rules: &RuleSet, tools: &dyn ToolRunner, overrides: &Overrides) -> Vec<CommandFinding>`
- Rules:
  - `docker.unused_images`: review, `{ by_command = "docker pull" }`. Items from `docker image ls --format '{{json .}}'` minus images used by `docker ps -a --format '{{.Image}}'`. Action `docker image rm <ids>`.
  - `docker.build_cache`: review. Size from `docker system df --format '{{json .}}'`. Action `docker builder prune -f`.
  - `simulators.unavailable`: review, comes back `no`. Items from `xcrun simctl list devices unavailable -j`. Action `xcrun simctl delete unavailable`.
  - `apps.unused`: review, `unused_days = 183`, evidence `["spotlight"]`. The items are the app bundle plus every data folder `lens::apps` attributes to it.

- [ ] **Step 1: Write the failing tests** with a `FakeTools` map from `(tool, args)` to an output:
  - `docker_lists_only_images_no_container_uses`
  - `a_missing_tool_skips_the_rule_with_a_reason`: `skipped == Some("docker isn't installed")`.
  - `a_failing_tool_skips_with_its_message`: daemon not running, exit 1 + stderr → `skipped` contains it.
  - `a_timeout_skips`: `ToolError::TimedOut` → `skipped == Some("docker didn't answer within 10 s")`.
  - `system_tools_kills_a_hung_tool`: a temp script `sleep 30` first on `PATH`; `SystemTools.run` returns `TimedOut` within 11 s.
  - `unused_app_lists_the_bundle_and_its_data_folders`: a fixture app with Spotlight last-used 200 days ago gives one finding with 3 items; 10 days ago gives none; no Spotlight date gives a finding whose evidence says "unknown" (Task 9 makes it low confidence).
  - `apple_helpers_in_library_join_macos_services`: a `com.apple.*` bundle under `/Library/Image Capture/Devices` and under `/Library/Printers` → `macOS services`, not its own app (M2 re-review minor).
  - `a_stale_app_view_equals_the_fresh_one`: after an app's key moves, `View::Owner(Owner::App(old))` resolves to the same canonical view as `Owner::App(new)` (M2 re-review minor M3).
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit junk:: lens::apps`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace --exclude grain-ffi --features grain-core/testkit`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): command rules, unused apps; Apple helpers and stale app views`.

### Task 8: `totals` and the plan's three numbers

**Files:**
- Create: `core/src/totals.rs`
- Modify: `core/src/safety.rs` (`Plan` gains `on_disk: u64`, `shared: u64`; `reclaimable` unchanged), `core/src/lib.rs`

**Interfaces:**
- Produces:
  - `totals::Totals { on_disk: u64, reclaimable: u64, shared: u64 }` (`shared = on_disk - reclaimable`)
  - `totals::of(index: &Index, nodes: &[NodeId]) -> Totals`: descends into folders and counts each `(dev, inode)` once; a hard link counts once in both; a clone counts its `private` in `reclaimable` and its `allocated` in `on_disk`
  - `Plan.on_disk`, `Plan.shared`

- [ ] **Step 1: Write the failing tests** (testkit fixture with a hard link pair and an APFS clone via `clonefile`):
  - `a_folder_and_a_file_inside_it_count_once`
  - `two_hard_links_count_once`
  - `a_clone_frees_only_its_private_bytes`: `reclaimable < on_disk`, and `shared` equals the clone's shared bytes.
  - `plan_reports_on_disk_and_shared`
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit totals:: safety::plan`. Expected: FAIL.
- [ ] **Step 3: Implement** with a `HashSet<(u64 dev, u64 inode)>`; walk children through the index's first-child/next-sibling links.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): distinct-file totals; plans report on disk and shared`.

### Task 9: `suggest`: ranked, explained suggestions

**Files:**
- Create: `core/src/suggest.rs`, `core/tests/suggest_rules.rs` (`required-features = ["testkit"]`)
- Modify: `core/src/lib.rs`, `core/Cargo.toml`

**Interfaces:**
- Consumes: `junk::{Finding, CommandFinding}`, `rules::RuleSet`, `usage::UsageLookup`, `overrides::Overrides`, `totals::of`, `explain::*`.
- Produces:
  - `suggest::Suggestion { id: String /* "<rule_id>:<root path>" */, rule_id, title, reason, top_evidence: Evidence, evidence: Vec<Evidence>, safety: Safety, confidence: Confidence, totals: Totals, items: Vec<SuggestionItem>, consequence, comes_back: ComesBack, stays: Option<String>, action: RuleAction }`; `ExplainedFinding` gains `stays: Option<String>` with its `action` (spec §3.6)
  - `SuggestionItem { target: ItemTarget, name, path, last_used: Option<i64>, totals: Totals, owner_app: Option<(String /* bundle id */, String /* name */)> }`; `ItemTarget { Node(NodeId), Command(String) }`. `owner_app` comes from the App lens; `needs_admin` is added at the FFI (Task 11), since it reads the disk.
  - App extras: one suggestion per app ("Slim GarageBand"), reason "Keeps <App>; removes what it downloads again by itself".
  - `suggest::build(rules, findings, commands, index, usage, overrides) -> Vec<Suggestion>`, ranked
  - `suggest::confidence(evidence: &[Evidence], needs: &[EvidenceKind]) -> Confidence`
  - `suggest::combined(index, suggestions: &[&Suggestion]) -> Totals` (distinct files across all of them)

Confidence table (spec §3.5), as the test table:

| evidence | needs | result |
|---|---|---|
| rule (reliable) + tool "no container uses it" (reliable) | rule, tool | High |
| rule only | rule | Medium |
| rule + Spotlight date | rule, spotlight | High |
| rule, Spotlight missing | rule, spotlight | Low |
| rule + mtime (unreliable) only | rule, mtime | Medium (mtime adds nothing) |

Safety: `min(rule.safety, node safety)`, then `Review` if confidence is Low. Ranking: `reclaimable × (1.6 if Safe else 1.0)` descending; ties by confidence, then size.

- [ ] **Step 1: Write the failing tests:**
  - `confidence_table` (the 5 rows above)
  - `low_confidence_is_never_safe`
  - `age_never_makes_safe` (property test): for random fixture items and every built-in rule, no suggestion is `Safe` unless its rule is safe and `comes_back == Automatically`; no suggestion's only reliable evidence is an age signal while `Safe`.
  - `dependencies_suggest_as_review`
  - `ranking_weights_safe_by_1_6`
  - `managed_and_protected_never_appear`
  - `one_file_in_two_findings_counts_once_in_combined`: the double-counting fixture (one file matched by `caches.app_caches` and inside a `projects.build_output` folder) → `combined().reclaimable` equals the file's private bytes once.
  - `kept_items_vanish_and_reappear_after_clear`
  - `ids_are_stable_across_rebuilds`
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit --test suggest_rules suggest::`. Expected: FAIL.
- [ ] **Step 3: Implement.** Reason line: the rule's `explanation` shortened to its first sentence, or for `apps.unused` "Not opened in N months". `top_evidence` is the most specific reliable evidence (tool > spotlight > git > rule), or the first unreliable one when there is no reliable evidence.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): explained, ranked suggestions with confidence`.

### Task 10: History records command runs; CLI `junk` and `suggestions`

**Files:**
- Modify: `core/src/actions.rs` (kind `command`), `cli/src/main.rs`, `cli/src/output.rs`

**Interfaces:**
- Produces:
  - `actions::CommandRecord { rule_id, command: Vec<String>, exit: i32, bytes_before: u64, bytes_after: u64, time: i64 }`
  - history line `{"v":1,"kind":"command","id":…,"time":…,"rule":…,"command":[…],"exit":…,"freed":…}`
  - `HistoryEntry` gains `kind: EntryKind { Trash, Command }`; Put back is refused for `Command`
  - CLI: `grain junk [--json]` (findings by safety and rule, with totals), `grain suggestions [--json]` (ranked rows with confidence and top evidence)

- [ ] **Step 1: Write the failing tests:**
  - `a_command_record_round_trips_and_freed_is_measured`: `freed = bytes_before.saturating_sub(bytes_after)`; a failed run (`exit != 0`) records `freed = 0`.
  - `put_back_refuses_a_command_entry`
  - `old_history_lines_still_parse`: v1 trash lines without `kind` read as `Trash`.
  - CLI integration: `grain suggestions --json` on a fixture prints valid JSON with `confidence` and `top_evidence` keys.
- [ ] **Step 2: Run** `cargo test -p grain-core actions:: && cargo test -p grain-cli`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same commands. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core,cli): command runs in history; grain junk and grain suggestions`.

## Bridge (grain-ffi)

### Task 11: Suggestions, junk, rules and overrides over FFI

**Files:**
- Create: `ffi/src/reclaim.rs` (cache + exports), `ffi/tests/reclaim.rs`
- Modify: `ffi/src/engine.rs` (`Loaded.reclaim: Mutex<Option<Arc<Reclaim>>>`; `Shared.overrides: Mutex<Overrides>`; `Shared.rules: RuleSet` loaded at `Engine::new`), `ffi/src/trash.rs` (`after_change` clears `reclaim`), `ffi/src/types.rs`, `ffi/src/lib.rs`

**Interfaces:**
- Consumes: Tasks 1–10.
- Produces (UniFFI records and `Engine` methods):
  - `SuggestionRow { id, title, reason, top_evidence: EvidenceRec, safety: SafetyLevel, confidence: ConfidenceLevel, reclaimable: u64, on_disk: u64, item_count: u32 }`
  - `EvidenceRec { claim, source, reliable: bool }`; `ConfidenceLevel { Low, Medium, High }`
  - `SuggestionsPage { rows: Vec<SuggestionRow>, totals: TotalsRec, safe_totals: TotalsRec, safe_count: u32, purgeable: u64, in_trash: u64, needs_admin: u64 }`; `TotalsRec { on_disk, reclaimable, shared }`. `in_trash` is `~/.Trash` from the index; neither it nor `needs_admin` is in `totals` or `safe_totals`.
  - `SuggestionDetail { row: SuggestionRow, items: Vec<DetailItem>, evidence: Vec<EvidenceRec>, consequence, comes_back: ComesBackRec, stays: Option<String>, action: ActionRec, rule_id, rule_title }`
  - `DetailItem { key: ItemKeyRec, node: Option<NodeRef>, command_item: Option<String>, name, path, last_used: Option<i64>, reclaimable, on_disk, owner_bundle_id: Option<String>, owner_name: Option<String>, needs_admin: bool }`. `needs_admin` = the item's parent folder isn't writable by the user (`access(parent, W_OK) != 0`), checked when the page is built; such items are left out of every total.
  - `ComesBackRec { Automatically, ByCommand { command: String }, No }`; `ActionRec { Trash, Command { tool: String, args: Vec<String> } }`
  - `JunkTier { NothingBreaks, ComesBack, GoneForGood }` (spec §5.3: safe; review that comes back automatically or by command; review with `no`)
  - `JunkGroup { tier: JunkTier, rules: Vec<JunkRule> }`; `JunkRule { id, title, explanation, stays: Option<String>, totals: TotalsRec, items: Vec<DetailItem> }`
  - `RuleInfo { id, title, pack, on: bool, item_count: u32, problem: Option<String> }`; `RulesPage { rules: Vec<RuleInfo>, load_errors: Vec<String>, kept: Vec<KeptItem> }`
  - `Engine::suggestions() -> SuggestionsPage`, `suggestion_detail(id: String) -> SuggestionDetail` (`NotFound` when gone), `junk_findings() -> Vec<JunkGroup>`, `rules() -> RulesPage`, `set_rule_enabled(id, on)`, `keep(key)`, `not_now(key)`, `clear_override(key)`, `totals(nodes: Vec<NodeRef>) -> TotalsRec`, `overrides_notice() -> Option<String>`
  - Every method goes through `guard_ffi`. Override and rule changes save the file and clear `reclaim`.

- [ ] **Step 1: Write the failing tests** in `ffi/tests/reclaim.rs` (engine over a testkit fixture with `FakeTools` and a fake Spotlight injected via `EngineConfig` test hooks):
  - `suggestions_are_computed_once_per_content_version`: two calls → one build (a test-hook counter); a `record_trashed` → rebuilt.
  - `detail_items_tick_into_plan_trash`: `plan_trash` over the detail's nodes gives `reclaimable` equal to the row's.
  - `keep_hides_a_row_and_clear_brings_it_back`
  - `a_rule_turned_off_disappears_from_suggestions_and_junk`
  - `purgeable_is_reported_apart_and_not_in_totals`
  - `the_trash_is_reported_apart_and_not_in_totals`
  - `an_item_in_a_read_only_folder_needs_admin_and_is_left_out_of_totals` (fixture folder `chmod 0555`, restored after)
  - `detail_items_carry_their_owning_app`
  - `junk_groups_by_tier`: a safe rule → `NothingBreaks`; review + automatically and review + by command → `ComesBack`; review + no → `GoneForGood`
  - `a_stale_suggestion_id_is_not_found`
- [ ] **Step 2: Run** `cargo test -p grain-ffi --features test-hooks --test reclaim`. Expected: FAIL.
- [ ] **Step 3: Implement.** `Reclaim { version: u64, findings, commands, suggestions }` is built under a read lock of `content`. `usage` is gathered from the App lens's app list and the projects classify found. Command listing runs outside every lock.
- [ ] **Step 4: Run** the same command plus `make lint`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(ffi): suggestions, junk findings, rules and overrides`.

### Task 12: Command plans and runs, System Data, perf budget

**Files:**
- Modify: `ffi/src/reclaim.rs`, `ffi/src/types.rs`, `ffi/src/trash.rs` (`TrashPlan` gains `on_disk`, `shared`), `ffi/tests/reclaim.rs`, `ffi/tests/level_load.rs` (perf budget; it already runs in `make perf`)

**Interfaces:**
- Produces:
  - `CommandPlan { rule_id, tool_path: String, args: Vec<String>, items: Vec<DetailItem>, estimated: u64, undoable: bool /* always false */ }`
  - `Engine::plan_command(rule_id: String, items: Vec<String>) -> CommandPlan`: for `docker.unused_images`, `args` = `["image", "rm", <ticked ids>…]`; an empty `items` → `FfiError::Invalid("nothing ticked")`
  - `Engine::measure_command(rule_id) -> u64` (bytes now, re-run through the tool; for before/after)
  - `Engine::record_command(rec: CommandRunRec)`; `CommandRunRec { rule_id, args, exit: i32, bytes_before, bytes_after }`
  - `SystemDataItem { group: SystemGroup, name, explanation, path, bytes: u64, action: SystemAction, node: Option<NodeRef> }`
  - `SystemGroup { ShrinksOnItsOwn, SafeToClear, WorthReviewing, NeedsAdmin }`; `SystemAction { Details, Trash, ShowInMap, Unlock }`
  - `Engine::system_data() -> SystemDataPage { total: u64 /* System Settings' figure */, items: Vec<SystemDataItem>, container: ContainerRec }`
  - `Engine::macos_items() -> Vec<SystemDataItem>` (all `Details`)

- [ ] **Step 1: Write the failing tests:**
  - `plan_command_lists_only_ticked_images`
  - `plan_command_refuses_nothing_ticked`
  - `a_recorded_command_shows_in_history_without_put_back`
  - `system_data_puts_every_item_in_one_group_with_an_explanation_and_action`: every item has non-empty `explanation` and `path`; managed nodes → `ShrinksOnItsOwn`/`Details`; caches → `SafeToClear`/`Trash`; Docker data → `WorthReviewing`/`ShowInMap`; `/Library/Caches` and other accounts → `NeedsAdmin`/`Unlock`; the sum of items + unattributed equals `total`.
  - `suggestions_budget` in `level_load.rs`: on the real snapshot (`GRAIN_REAL_DISK=1`), the first `suggestions()` after `load_snapshot` and derived data takes ≤ 300 ms; print `suggestions_ms`.
- [ ] **Step 2: Run** `cargo test -p grain-ffi --features test-hooks --test reclaim`. Expected: FAIL.
- [ ] **Step 3: Implement.** System Data grouping maps the existing System Settings mapping (`accounting`) plus node safety: Managed → shrinks on its own; Safe → safe to clear; Review → worth reviewing; paths needing root (unreadable `/Library/Caches`, other accounts) → needs admin.
- [ ] **Step 4: Run** `cargo test -p grain-ffi --features test-hooks && make perf`. Expected: PASS, `suggestions_ms` ≤ 300.
- [ ] **Step 5: Commit** `feat(ffi): command plans and runs, System Data, suggestions budget`.

## App (SwiftUI)

### Task 13: Engine API, fake engine and the reclaim model

**Files:**
- Modify: `app/Sources/Grain/Engine/EngineAPI.swift`, `app/Sources/Grain/Engine/EngineClient.swift`, `app/Tests/GrainTests/Support/FakeEngine.swift` (new methods with fixture data matching `docs/mockups/m3a`)
- Create: `app/Sources/Grain/Reclaim/ReclaimModel.swift`, `app/Sources/Grain/Reclaim/RunningApps.swift`, `app/Tests/GrainTests/ReclaimModelTests.swift`

**Interfaces:**
- Consumes: Task 11–12 FFI methods.
- Produces:
  - `@Observable @MainActor final class ReclaimModel`: `page: SuggestionsPage?`, `junk: [JunkGroup]`, `systemData: SystemDataPage?`, `detail: DetailState?`, `func reload() async`, `func open(_ id: String) async`, `func close()`, `func toggle(_ key: ItemKeyRec)`, `func keep(_ key) async`, `func notNow(_ key) async` (each shows an Undo toast through `ToastCenter`)
  - `struct DetailState { detail: SuggestionDetail; ticked: Set<ItemKeyRec>; frees: TotalsRec; canAct: Bool }`: `frees` comes from `engine.totals(tickedNodes)` (debounced 50 ms); `canAct == !ticked.isEmpty`
  - `ReclaimModel` reloads on the app's existing content-changed signal (the one the map uses after a trash or rescan)
  - `protocol RunningApps: Sendable { func running() -> Set<String> /* bundle ids */; func changes() -> AsyncStream<Void> }`; `SystemRunningApps` reads `NSWorkspace.shared.runningApplications` and streams `didLaunch` / `didTerminate` notifications; tests use a fake.
  - `DetailState` also has `openApps: [String]` (names of running apps that own ticked items); `canAct == !ticked.isEmpty && openApps.isEmpty`. Items with `needs_admin` start unticked and can't be ticked.

Extra tests in Step 1 (amendment 2026-11-11): `needsAdminItemsCantBeTicked`, `anOpenAppDisablesTheActionUntilItQuits` (the fake reports the app running, then quit → `canAct` flips back), `cleanSafeItemsLeavesOutOpenAppsAndNeedsAdmin`.

- [ ] **Step 1: Write the failing tests** (`ReclaimModelTests`, over `FakeEngine`, deadlines on every wait):
  - `openingADetailTicksEveryItem`
  - `untickingUpdatesFrees`: untick the 2.4 GB row → `frees.reclaimable` drops by it.
  - `untickingEverythingDisablesTheAction`: `canAct == false`, and `ByteFormat.string(frees.reclaimable) == "Zero KB"` (Review Focus 5).
  - `keepRemovesTheItemAndUndoRestoresIt`
  - `aTrashElsewhereReloadsSuggestions`
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter ReclaimModelTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): reclaim model over the engine`.

### Task 14: Sidebar sections and routing

**Files:**
- Modify: `app/Sources/Grain/Sidebar/SidebarModel.swift` (`SidebarItem` gains `suggestions, junk, macOS, systemData`), `SidebarView.swift`, the app's root view that switches on the selection (find it via `case .history`), `app/Tests/GrainTests/SidebarModelTests.swift`

**Interfaces:**
- Produces: sidebar sections "Free up space" (Suggestions, Junk files; trailing value = reclaimable in `ByteFormat`) and "Your Mac" (macOS, System Data; trailing value = size), in the order and style of the mockup's sidebar (`docs/mockups/grain-disk-map.html` lines ~195–215).

- [ ] **Step 1: Write the failing tests:** `sidebarHasFreeUpSpaceAndYourMacSections` (titles and order), `suggestionsRowShowsReclaimable` (`"58 GB"` from the fake), `selectingEachItemRoutesToItsScreen`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter SidebarModelTests`. Expected: FAIL.
- [ ] **Step 3: Implement**, with placeholder screens that Tasks 15–19 replace.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): Free up space and Your Mac sidebar sections`.

### Task 15: Suggestions list

**Files:**
- Create: `app/Sources/Grain/Reclaim/SuggestionsView.swift`, `SuggestionRowView.swift`, `ReclaimHeader.swift` (shared with Junk files), `ConfidenceDots.swift`, `app/Sources/Grain/Inspector/SuggestionsInspector.swift`
- Modify: `app/Sources/Grain/Actions/TrashService.swift`, `app/Sources/Grain/Actions/ConfirmSheet.swift` (progress, Stop, toast wording, "Stays")
- Test: `app/Tests/GrainTests/ReclaimRenderTests.swift`

Visuals exactly per design plan §34 and `docs/mockups/m3a/three-numbers.html` (A) and `confidence-on-rows.html` (C):
- **Header:** "You could free" (12 pt ink2), the number (30 pt semibold, tabular). "of X on disk · Y is shared with other files" (12 pt ink3) only when `on_disk != reclaimable`. Primary button "Clean N safe items · X". Trailing pill "Also X purgeable · macOS frees it by itself" with `circle.dashed`, hidden when purgeable = 0.
- **Row:** 34 pt icon tile; title (13 pt semibold); reason (12 pt ink3); evidence line (11 pt ink3, claim in ink2 500 · source); `ConfidenceDots` (5 pt, 2 pt gap, filled 0.9 / empty 0.25, `.help` "High confidence: 3 signals agree" / "Medium confidence: 1 signal" / "Low confidence: a signal is missing"); safety tag; size (15 pt semibold, `.help` "X on disk · Y freed" when they differ); action button ("Move to Trash" for safe, "Review" otherwise; both open the detail view; "Move to Trash" goes straight to the confirmation sheet).
- **Empty state:** "All caught up. Grain will suggest more as things change."
- **Inspector:** donut (`RingView` `.compactDonut` / regular as in M2) of safe vs review, centre = reclaimable, label "frees"; "Biggest wins" hbars; the "How suggestions work" text from the mockup (line 927).
- **"Clean N safe items"** → M2 `ConfirmSheet` with "Frees" (bold), "Size on disk" and "X is shared with files that stay, so it isn't freed." when they differ, and the "Stays" lines of the rules involved, then `TrashService.trash(nodes, source: "Suggestions", shown:)`. Items of open apps and items that need an administrator are left out, with a line saying how many.
- **Trash pill:** when `in_trash > 0`, a second grey pill "X in the Trash · empty it to free the space" with a "Show Trash" link (`NSWorkspace.open` on `~/.Trash`). Never in the headline.
- **TrashService (amendment 2026-11-11)**, in `app/Sources/Grain/Actions/TrashService.swift`: `trash(_:source:shown:)` gains a `progress` callback ("Moving N of M…") and a `stop` check read before each item; Stop finishes the item in progress and marks the rest `notStarted` in `TrashOutcome`. The success toast becomes "Moved X to the Trash · Empty the Trash to get the space back" everywhere (M2 call sites too); fix any M2 test that pins the old toast. The progress line and Stop show in the confirmation sheet while it runs.

Extra tests in Step 1: `trashPillIsApartAndNotInTheHeadline`, `confirmSheetShowsStays`, `stopAfterTwoOfFiveMovesTwoAndReportsThreeNotStarted` (fake mover; history has 2 entries), `trashToastNeverSaysFreed`.

- [ ] **Step 1: Write the failing tests:**
  - `headerHidesOnDiskWhenEqual`, `headerShowsSharedLineWhenDifferent`
  - `purgeablePillIsApartAndNotInTheHeadline`: the headline string doesn't change when purgeable changes.
  - `rowShowsEvidenceLineAndDots`: render offscreen; the evidence text is present; 3 dots, of which `filled == 2` for Medium.
  - `confirmSheetShowsFreesAndOnDisk`
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter ReclaimRenderTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): Suggestions list with three numbers and confidence`.

### Task 16: Suggestion detail view and its inspector

**Files:**
- Create: `app/Sources/Grain/Reclaim/SuggestionDetailView.swift`, `app/Sources/Grain/Inspector/WhyInspector.swift`
- Modify: `SuggestionsView.swift` (in-place navigation with the breadcrumb "Suggestions › <title>", back via ⌘[ and Esc using the existing `KeyBinding` actions)
- Test: `ReclaimRenderTests.swift`, `KeyboardTests.swift`

Visuals per `docs/mockups/m3a/suggestion-detail.html` (A) and design §34:
- Title, safety tag, `ConfidenceDots` + `confidence.label` · "N of M signals".
- Table columns: tick box, Item (name + mono path), Last used (relative date, or "unknown" in ink3), Frees, "Keep · Not now" links. Clicking a name flies to it in the map (M2 fly-to).
- Footer: "N of M ticked", "Frees X" bold, then the action. The action is disabled when nothing is ticked.
- **Rows that can't be moved:** `needs_admin` rows have a disabled tick box with `.help` "Needs an administrator · comes with the admin helper (milestone 4)", and the footer adds "X needs an administrator" in ink3. When `openApps` isn't empty the footer reads "<App> is open. Quit it first." and the action is disabled.
- **WhyInspector:** "Why Grain suggests this"; Evidence rows (✓ reliable / ? missing, source right-aligned ink3); "If you remove it"; "Stays" (the rule's `stays`, hidden when none); "Comes back" ("Automatically" / "By command, when needed" + mono box / "No"); "Rule" + link "turn off in Settings › Cleanup".
- **Action:** Trash → M2 confirm + `TrashService` with `source: "Suggestions"`; Command → Task 17's sheet.

- [ ] **Step 1: Write the failing tests:**
  - `detailShowsUnknownForMissingDates`
  - `footerFollowsTicks`
  - `nothingTickedDisablesAction`: the button is disabled and the footer says "Frees Zero KB".
  - `backReturnsToTheListAtTheSameScroll`
  - `whyInspectorShowsCommandForByCommand`
  - `whyInspectorShowsStays`
  - `needsAdminRowIsDisabledWithItsHelp`
  - `footerSaysWhichAppIsOpen`
  - Keyboard: `escClosesDetail`, `cmdBracketClosesDetail`
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter 'ReclaimRenderTests|KeyboardTests'`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): explainable suggestion detail with Keep and Not now`.

### Task 17: Command runs

**Files:**
- Create: `app/Sources/Grain/Actions/CommandRunner.swift`, `app/Sources/Grain/Actions/CommandSheet.swift`, `app/Tests/GrainTests/CommandRunnerTests.swift`

**Interfaces:**
- Produces:
  - `protocol ProcessLauncher: Sendable { func run(_ tool: String, _ args: [String], timeout: Duration, output: @Sendable (String) -> Void) async -> Int32 }`; `SystemProcessLauncher` uses `Process` with `executableURL` = the plan's `tool_path`, no shell, and terminates on timeout (exit −1)
  - `@MainActor final class CommandRunner`: `run(_ plan: CommandPlan) async -> CommandResult` = `measure_command` → launch → `measure_command` → `record_command`
  - `CommandResult { exit: Int32, freed: UInt64, output: String }`
  - **Sheet:** the exact command in a mono box (args joined with spaces, each quoted when it has a space); "Affects N items"; "This can't be undone"; Cancel / Run. While running, live output (mono, last 200 lines). Afterwards, "Freed X" or "<tool> failed (exit N)" with the output. For `docker.*` rules a successful result adds "Docker may take a while to hand this space back to macOS." (ink3); test `dockerResultAddsTheSpaceNote`.

- [ ] **Step 1: Write the failing tests** (a fake `ProcessLauncher`, plus one real run of a temp script):
  - `aRunRecordsMeasuredBytes`: before 10 GB, after 7 GB → `freed == 3 GB`, recorded once.
  - `aFailedRunRecordsZero`
  - `theSheetShowsTheExactCommand`: `docker image rm a1b2 c3d4`.
  - `aRealScriptRunsWithoutAShell`: a temp `fake-docker` printing `$@`; args with a space arrive as one arg.
  - `aHungProcessIsTerminated`: fake timeout 1 s → exit −1, within 3 s.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter CommandRunnerTests`. Expected: FAIL.
- [ ] **Step 3: Implement.** After a successful run, call the engine's existing rescan of the affected folder when there is one (Docker's data folder), so the map updates.
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): run command rules with the exact command shown first`.

### Task 18: Junk files screen

**Files:**
- Create: `app/Sources/Grain/Reclaim/JunkView.swift`, `app/Sources/Grain/Inspector/JunkInspector.swift`
- Test: `ReclaimRenderTests.swift`

Per design plan §18 and the mockup's Junk screen (mockup line ~932 for the inspector): three tier groups (spec §5.3, amended 2026-11-11), "Nothing breaks", "Comes back if you need it" and "Gone for good", from `JunkGroup.tier`, each hidden when empty; each rule row has a tick box, title, explanation, size and a disclosure that expands to its items (name, path, size, Keep · Not now). The `ReclaimHeader` total follows the ticked rules (via `engine.totals`). The action is "Move N to Trash" (trash rules only; command rules show "Run…" per rule). Build output and dependencies are separate rows.

- [ ] **Step 1: Write the failing tests:** `junkGroupsByTier` (three groups, in that order, empty ones hidden), `untickingARuleUpdatesTheHeader`, `buildOutputAndDependenciesAreSeparateRows`, `expandingARuleListsItsItems`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter ReclaimRenderTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): Junk files screen`.

### Task 19: System Data and macOS screens

**Files:**
- Create: `app/Sources/Grain/Reclaim/SystemDataView.swift`, `app/Sources/Grain/Reclaim/MacOSView.swift`, `app/Sources/Grain/Inspector/SystemDataInspector.swift`
- Test: `ReclaimRenderTests.swift`

Per design plan §23 and §27 and the mockup (line ~969 for the inspector):
- **System Data header:** the System Settings total, the item count, and a safety donut.
- **Groups:** Shrinks on its own / Safe to clear / Worth reviewing / Needs an administrator. Each row: icon, name, one-line explanation, mono path, size, one action:
  - Details: a popover with the explanation and how macOS frees it
  - Move to Trash: M2 flow, `source: "System Data"`
  - Show in map: M2 fly-to
  - Unlock: disabled, `.help` "Comes with the admin helper"
- Managed sizes carry "macOS frees this". The header never adds them to a "you could free" figure.
- **Inspector:** "Why System Data is big", the APFS container (volumes, snapshots, purgeable, free).
- **macOS:** monochrome, sealed, read-only; the same row layout with Details only.

- [ ] **Step 1: Write the failing tests:** `everySystemDataItemHasAnExplanationAndAnAction`, `unlockIsDisabledWithItsHelp`, `managedItemsSayMacOSFreesThis`, `macOSHasNoDestructiveActions`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter ReclaimRenderTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): System Data and macOS screens`.

### Task 20: Settings › Cleanup

**Files:**
- Modify: `app/Sources/Grain/Settings/SettingsView.swift` (new tab "Cleanup", icon `sparkles`, after Appearance), `app/Sources/Grain/Debug/AuditScene.swift` (`AuditSettingsTab.cleanup`)
- Create: `app/Sources/Grain/Settings/CleanupSettingsView.swift`
- Test: `SettingsStoreTests.swift` or a new `CleanupSettingsTests.swift`

Content: rules grouped by pack, each with a switch (`set_rule_enabled`), its item count, and its `problem` in ink3 when present ("docker isn't installed", a load error). Then "Kept items" with Un-keep (`clear_override`), "Open rules folder" (Finder at the user rules dir, created on demand), and the overrides notice when `overrides_notice()` returns one.

- [ ] **Step 1: Write the failing tests:** `turningARuleOffCallsTheEngineAndReloads`, `keptItemsListAndUnkeep`, `aSkippedRuleShowsItsReason`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter CleanupSettingsTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): Settings › Cleanup with rules and kept items`.

### Task 21: UI audit coverage and the mockup

**Files:**
- Modify: `app/Sources/Grain/Debug/AuditScene.swift` (states `suggestions`, `suggestionsWithTrash`, `suggestionDetail`, `suggestionDetailNothingTicked`, `suggestionDetailNeedsAdmin`, `suggestionDetailAppOpen`, `trashRunning(stop: true)`, `junk`, `junkExpanded`, `systemData`, `macOS`, `commandSheet(running: Bool)`, `settings(.cleanup)`, `gallery(cards)`), `app/Tests/GrainTests/UIAuditTests.swift`, `docs/mockups/grain-disk-map.html` (fold in design §34: row evidence line + dots, header A, detail view A, split build output / dependencies, simulators → review)

- [ ] **Step 1: Add the audit states.** Each renders from `FakeEngine` at 1000, 1280 and 1728 pt widths, light → dark → light. Gallery cards join the audit (M2 backlog).
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter UIAuditTests`, then `scripts/ui-audit.sh`. Expected: any issue is fixed in its owning view until `audit-done N views, 0 issues`.
- [ ] **Step 3: Update the mockup** and check it in the browser pane (open `docs/mockups/grain-disk-map.html`, Suggestions → a row → detail; light and dark).
- [ ] **Step 4: Run** `make lint && perl -e 'alarm 2700; exec @ARGV' make test`. Expected: exit 0.
- [ ] **Step 5: Commit** `test(app): audit covers the reclaim screens and gallery cards; mockup revision 10`.

### Task 22: Real-disk acceptance and results

**Files:**
- Create: `docs/m3a-results.md`
- Modify: `docs/next-session-prompt.md`

- [ ] **Step 1:** `make app`; check `codesign -dv build.noindex/Grain.app` says "Grain Development".
- [ ] **Step 2:** `GRAIN_REAL_DISK=1 cargo run --release -p grain-cli -- suggestions` on the real disk. Record the top 10 rows (title, safety, confidence, reclaimable) and `suggestions_ms` from `make perf` in the results. Also confirm the 2026-11-11 packs fire where the content exists on this Mac (spec §8): Claude `vm_bundles`, `~/.cache`, the nvm versions that aren't the default, "Slim GarageBand" with its sound library as needs-administrator, and that `Docker.raw` and Homebrew itself appear nowhere.
- [ ] **Step 3: Controller only, with the user's OK for ~2 minutes of screen.** Open Suggestions and confirm real items with evidence lines and dots. Open a safe suggestion's detail, untick all but one small item, move it to the Trash, and Put it back from Cleanup history. Keep an item, then un-keep it in Settings › Cleanup. Open System Data and confirm every row has an explanation and an action. Prefer keyboard (⌘[, ⌘1, ⌘2) over synthetic clicks.
- [ ] **Step 4:** write `docs/m3a-results.md`: suite results, perf, the real-disk table, the screen check, and open findings.
- [ ] **Step 5: Commit** `docs: milestone 3a results`.

---

## Final review (after Task 22)

One opus reviewer over `9775573..HEAD` against the spec and this plan. One fix pass, as in M2. Then push `m3-system-reclaim` and ask before touching `main`.
