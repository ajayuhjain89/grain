# Grain Stage 3b: Smart suggestions — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Suggestions learn how this user uses their files: usage baselines per kind and folder pick candidates, a content check protects anything sensitive or personal, decisions tune the ranking, and the results show as ordinary Suggestions rows (no new screen), with the protected list as a quiet line at the end of Suggestions.

**Architecture:**
- **Core:** a new `grain-core::relevance` module, all pure and testable: `features` (types + store), `kind`, `baseline`, `sensitive`, `learn`, `smart`.
  - `smart` emits ordinary `junk::Finding`s for **smart rules** declared in `rules/smart.toml`, so `suggest`, `totals`, overrides, the FFI and the 3a screens reuse everything.
  - Text never reaches disk: Swift hands extracted text to Rust in memory (`text_hits`), and Rust keeps only the hits.
- **Bridge:** `grain-ffi` gains feature ingest, candidate lists, the protected list and learning controls, cached per content version like 3a's `Reclaim`.
- **App:** a `Relevance/` folder:
  - `SpotlightCollector`: pass 1, one bulk `MDQuery`.
  - `ContentReader`: pass 2 (PDFKit, `NSAttributedString`, plain text, zip listing, ImageIO, Vision), only for candidates.
  - `RelevanceScheduler`: utility QoS, pauses on low battery and during scans.
  - Inside Suggestions: the "Probably important to you" line and page, "How Grain decides" in "How suggestions work", the Spotlight-off note; and the Settings learning controls. No new sidebar item.

**Tech Stack:** Rust 1.99 (no new crates unless a task names one); Swift 6 / SwiftUI, Swift Testing, SwiftPM (no Xcode); CoreServices `MDQuery`, PDFKit, Vision, ImageIO, AppKit `NSAttributedString`, IOKit power sources; UniFFI `=0.28.3`.

**Spec:**
- `docs/superpowers/specs/2026-11-13-smart-suggestions-design.md`: binding; § numbers below refer to it.
- Builds on 3a: `docs/superpowers/specs/2026-11-09-m3a-system-reclaim-design.md` and the finished 3a code (`suggest`, `junk`, `totals`, `overrides`, `ffi/src/reclaim.rs`, `ReclaimModel`, the Suggestions screens).

## Global Constraints

- **Branch:** `m3b-smart-suggestions`, cut from `m3-system-reclaim` **after 3a is complete and its final review is done**. Commit after every task; every message ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Never touch `main`.
- **Prerequisite (3a follow-up, not in this plan):** `ios.device_backups` and `assistants.histories` are removed and their folders are protected (§6.7).
- **Shell:** `source ~/.cargo/env`; `ls` is eza, so use `/bin/ls`; wrap long runs in `perl -e 'alarm N; exec @ARGV' …`.
- **Tests:** `make test`, `make lint`, `scripts/ui-audit.sh`. Swift tests never await without a deadline (on timeout, `Issue.record` and return). No test reads or cleans the real home folder except tests gated by `GRAIN_REAL_DISK=1`, which only read.
- **Offline:** no network. **Unsafe:** only in files `scripts/unsafe-lint.sh` allows; this plan adds none in Rust (Spotlight bulk querying is in Swift).
- **Anti-goals (§2), enforced by tests:**
  - A `sensitive`, `maybe` or `unknown` file is never in any suggestion, Junk files row, Clean action or total.
  - Nothing is suggested only because it is old.
  - A missing signal is never "unused".
  - No extracted text is stored anywhere.
- **Smart rules** are `safety = "review"`, `comes_back = "no"`, `action = "trash"`, and never part of "Clean N safe items".
- **Values (verbatim from §6):**
  - Reuse window = 90th percentile of (last use − date added) over files reopened at least once.
  - Past window = not used for `max(2 × window, 14 days)` and added at least that long ago.
  - Never-opened proof = ≥ 5 other files in the same folder and kind group with a used date after this file's date-added.
  - Fallback when fewer than 20 reopened files: 180 days, confidence −1 level.
  - Kind group skipped when < 10 % of its files have any used date.
  - Low confidence is never suggested.
  - Score = base × multiplier. Base uses the past-window ratio capped at 4, ×1.2 if never opened, a log-size term, ×1.1 if default name.
  - Multiplier starts at 1.0, bounded [0.25, 2.0]. Trash ×1.1, Keep ×0.8, Not now ×0.94, Put back ×0.7. Drifts 10 % a month toward 1.0. Hidden below 0.5.
  - Text cap: the first 1 MB of plain text.
  - Vision pauses on battery below 20 % and during a scan.
  - "Probably important to you": 50 files per category per page.
- **Perf:** with features cached, smart scoring adds ≤ 100 ms to `suggestions()` on the real snapshot; the Spotlight bulk query over this Mac's home finishes ≤ 30 s.
- **Copy (§6.5, §6.6):**
  - "Screenshots you don't go back to", "Downloads you never opened", "AI images you made once", "Videos you haven't watched in a year", "Installers you already used"
  - "Probably important to you", "files kept out because they look personal", "Not sensitive", "How Grain decides", "never opened", "Still reading N images"
  - "Learn from my choices", "Reset what Grain learned"
  - "Moving it to the Trash removes it from your other devices too"
  - Stays: "Anything you renamed, tagged, filed or keep opening, and anything that looks personal"
  - Baseline reason: "You usually stop opening <group> after <N days>."

## Review Focus

1. **A judged file is renamed or edited later** (e.g. `notes.pdf` → `passport.pdf`, or text added): it must be re-judged before it can be shown. The store key includes mtime and size, and names are re-checked at show time: Task 6.
2. **Huge or odd files** (a 40 GB video, a 3,000-page PDF, a 2 GB `.txt`) must never stall pass 2. Text is capped at 1 MB, PDFs at the first 20 pages, scanned PDFs get Vision on page 1 only, videos are metadata only: Task 10.
3. **Encrypted, password-protected or corrupt files** give `unknown`, so they are never suggested and never crash: Tasks 4 and 10.
4. **Spotlight returns stale paths** (moved or deleted since indexing): a result whose inode doesn't match the index is dropped, never attributed to another file: Task 9.
5. **Impossible dates** (a used date in the future, a missing date-added, a used date before date-added): treated as missing, so the file is never a candidate on them: Task 3.

---

## Engine (grain-core)

### Task 1: Feature types and the feature store

**Files:**
- Create: `core/src/relevance/mod.rs`, `core/src/relevance/features.rs`
- Modify: `core/src/lib.rs` (`pub mod relevance;`)

**Interfaces:**
- Produces:
  - `FileKey { dev: u64, inode: u64, mtime: i64, size: u64 }` (`Hash`, `Eq`, serde)
  - `Usage { last_used: Option<i64>, use_count: Option<u32>, used_dates: Vec<i64>, date_added: Option<i64>, where_from: Option<String> }`
  - `Meta { content_type: String, is_screen_capture: bool, tags: Vec<String>, camera_make: Option<String>, ai_source: bool, dataless: bool }`
  - `Content { text_hits: Option<TextHits>, vision: Option<VisionResult>, archive_names: Option<Vec<String>>, readable: bool }`
  - `TextHits { validated: Vec<SensitiveCategory>, format_only: Vec<(SensitiveCategory, bool /* term nearby */)>, strong_terms: Vec<SensitiveCategory>, weak_terms: Vec<SensitiveCategory> }`
  - `VisionResult { document: bool, faces: u32, text_hits: TextHits }`
  - `SensitiveCategory { Identity, Financial, Medical, Legal, EducationWork, Credentials, Communication, PersonalMedia }`
  - `FileFeatures { key: FileKey, path: String, name: String, usage: Usage, meta: Meta, content: Option<Content> }`
  - `FeatureStore::load(dir: &Path) -> (FeatureStore, Option<String> /* notice */)`, `put(&mut self, f: FileFeatures)`, `put_content(&mut self, key: &FileKey, c: Content)`, `get(&self, key: &FileKey) -> Option<&FileFeatures>`, `retain_live(&mut self, live: &HashSet<FileKey>)`, `save(&self) -> Result<()>`
  - The file is `relevance.v1.bin` in the support dir: versioned, written temp-then-rename, mode `0o600`. An unreadable file is moved aside to `.bad` and the store starts empty with a notice (3a overrides pattern).

- [ ] **Step 1: Write the failing tests** in `features.rs`:
  - `round_trip_keeps_every_field`
  - `a_changed_mtime_or_size_is_a_new_key`: `get` on the old key after `put` of the new one → `None` for the new key's content.
  - `retain_live_drops_deleted_files`
  - `the_file_is_0600_and_atomic`
  - `a_bad_file_is_moved_aside`
  - `no_text_is_ever_stored`: put features built from a text containing `"ZEBRA-PHRASE-7781"`; the saved bytes don't contain it (TextHits holds categories only, so this guards future fields).
- [ ] **Step 2: Run** `cargo test -p grain-core relevance::features`. Expected: FAIL.
- [ ] **Step 3: Implement** with `serde` + the workspace's existing binary encoding used by `store` (zstd + bincode-style; reuse what `store` uses).
- [ ] **Step 4: Run** the same command. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): relevance feature store`.

### Task 2: Kind groups, default names, filing and scope

**Files:**
- Create: `core/src/relevance/kind.rs`

**Interfaces:**
- Consumes: `FileFeatures`; `index::Index`; `classify` project detection (as `usage::project_roots` uses it); `safety::is_protected`.
- Produces:
  - `KindGroup { Screenshots, ScreenRecordings, AiImages, CameraPhotos, OtherImages, Videos, Documents, Spreadsheets, Presentations, Archives, Installers, Audio, Other }`
  - `kind_of(f: &FileFeatures) -> KindGroup`. Screenshot vs recording comes from `is_screen_capture` plus image/movie type; `AiImages` from `ai_source` or a name pattern; `CameraPhotos` from an image with `camera_make`.
  - `has_default_name(f: &FileFeatures) -> bool`. Patterns: `Screenshot *`, `Screen Shot *`, `Screen Recording *`, `IMG_[0-9]{4}*`, `ChatGPT Image *`, `DALL·E *` and `DALL-E *`, `Gemini_Generated_Image_*`, and the file name at the end of `where_from`.
  - `Scope::new(home: &str, screenshot_dir: &str, download_dirs: &[String], index: &Index) -> Scope`; `Scope::contains(&self, path: &str) -> bool`; `Scope::is_filed(&self, path: &str) -> bool`.
  - **Out of scope:** `~/Library`, hidden components, `~/Pictures/Photos Library.photoslibrary`, project roots and everything under them, notes vaults (an ancestor holding `.obsidian` or `.logseq`), protected paths.
  - **Filed:** the parent is a user-made folder: not home, not a standard folder (Desktop, Documents, Downloads, Pictures, Movies, Music), not `screenshot_dir`, not a download dir.
- [ ] **Step 1: Write the failing tests:** `screenshots_and_recordings_split`, `ai_images_by_metadata_or_name`, `camera_photo_needs_make`, `default_names` (each pattern, plus a renamed screenshot → false), `scope_excludes_library_hidden_photos_projects_vaults_protected`, `screenshot_dir_and_downloads_are_not_filing` (with `screenshot_dir = "~/Documents"`, `~/Documents/x.png` is not filed and `~/Documents/Trips/x.png` is).
- [ ] **Step 2: Run** `cargo test -p grain-core relevance::kind`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): relevance kind groups, default names and scope`.

### Task 3: Baselines, candidates and confidence

**Files:**
- Create: `core/src/relevance/baseline.rs`

**Interfaces:**
- Consumes: `FileFeatures`, `KindGroup`, `kind_of`, `Scope`.
- Produces:
  - `GroupKey { kind: KindGroup, folder: String }`. `folder` is the top-level folder under home, or the parent folder when that has ≥ 20 reopened files.
  - `Baselines::build(files: &[&FileFeatures], now: i64) -> Baselines`
  - `Baselines::window(&self, g: &GroupKey) -> Window`; `Window { days: u32, fallback: bool }`
  - `Baselines::recorded(&self, kind: KindGroup) -> bool` (≥ 10 %)
  - `Candidate { key: FileKey, group: GroupKey, ratio: f64 /* idle ÷ threshold */, never_opened: bool, confidence: Confidence, reason: String }`
  - `candidates(files: &[&FileFeatures], b: &Baselines, scope: &Scope, now: i64) -> Vec<Candidate>`. Only in-scope, not dataless, not filed, not tagged, not renamed-from-default when reopened 3+ times, not reopened 3+ times, and confidence ≥ Medium.
- Confidence: High = used dates + non-fallback window (sensitivity raises nothing here; Task 6 drops non-`No` files). Medium = fallback window, or never opened with proof. Otherwise Low, which is not returned.
- `reason` = "You usually stop opening <group plural> after <N days>." plus " This one is <age> old and was never reopened." or " You last opened it <age> ago." Ages use 3a's relative-date formatter.

- [ ] **Step 1: Write the failing tests:**
  - `window_is_p90_of_reuse_span` (10 files with spans 1…10 days → 9 days)
  - `past_window_uses_max_of_twice_window_and_14_days` (window 3 → threshold 14; window 30 → 60)
  - `never_opened_needs_five_later_opens_in_group` (4 → not a candidate; 5 → candidate, Medium)
  - `fallback_is_180_days_and_lowers_confidence` (19 reopened → fallback)
  - `unrecorded_kind_groups_are_skipped` (9 % with dates → no candidates of that kind)
  - `no_usage_signals_is_never_a_candidate`
  - `future_or_inverted_dates_count_as_missing` (Review Focus 5)
  - `filed_tagged_and_often_reopened_are_never_candidates`
  - `reason_quotes_the_window`
- [ ] **Step 2: Run** `cargo test -p grain-core relevance::baseline`. Expected: FAIL.
- [ ] **Step 3: Implement.** Percentile by sort + nearest-rank.
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): usage baselines and smart candidates`.

### Task 4: Sensitivity

**Files:**
- Create: `core/src/relevance/sensitive.rs`, `core/src/relevance/terms/en.txt`, `core/src/relevance/terms/hi.txt`, `core/src/relevance/ids.rs` (validators + locale ID table)

**Interfaces:**
- Produces:
  - `text_hits(text: &str) -> TextHits` (pure; the FFI calls it with text Swift extracted)
  - `Sensitivity { No, Maybe(SensitiveCategory), Sensitive(SensitiveCategory), Unknown }`
  - `judge(f: &FileFeatures, kind: KindGroup) -> (Sensitivity, String /* reason, names the category, never the matched text */)`
  - `luhn(&str) -> bool`, `iban_mod97(&str) -> bool`, `verhoeff(&str) -> bool`
- Term files: one line per term, `category<TAB>strength<TAB>term`, whole-word, case-insensitive; Hindi in both Devanagari and Latin script. Start each category with at least the §6.3 examples.
- Rules (§6.3), in order:
  1. A data file by type or name (`.pem`, `.key`, `.p12`, `.pfx`, `id_*`, `.kdbx`, `.1pux`, `.agilekeychain`, wallet names, `.env`, a CSV with `password` and `username` headers, chat exports) → Sensitive(Credentials or Communication).
  2. Validated number → Sensitive.
  3. Format-only ID with a term nearby → Sensitive; without → Maybe.
  4. A strong term, or terms from 2+ categories → Sensitive; one weak term → Maybe.
  5. Vision `document` → Maybe; plus rule 2 or 4 on its text → Sensitive.
  6. Faces > 0 → Maybe(PersonalMedia), unless the kind is Screenshots, ScreenRecordings or AiImages.
  7. `CameraPhotos`, camera videos (`camera_make` on a video), voice recordings (audio of type `com.apple.m4a-audio` with no music tags) → Maybe(PersonalMedia).
  8. Archive names hitting rule 1 or a strong term → Sensitive.
  9. `content` missing or `readable == false` → Unknown.
  10. Otherwise No.

- [ ] **Step 1: Write the failing tests:**
  - `validators` (a known valid and an invalid case each for Luhn, mod-97 and Verhoeff)
  - `random_digit_runs_are_not_cards`
  - `pan_needs_a_term`
  - `hindi_terms_match_both_scripts`
  - `whole_words_only` ("passportable" doesn't match)
  - `data_files_are_credentials`
  - `document_photo_is_maybe_and_with_a_number_sensitive`
  - `faces_are_personal_except_screenshots_and_ai`
  - `camera_media_and_voice_memos_are_personal`
  - `unreadable_and_encrypted_are_unknown` (Review Focus 3)
  - `reason_never_contains_the_matched_text`
- [ ] **Step 2: Run** `cargo test -p grain-core relevance::sensitive`. Expected: FAIL.
- [ ] **Step 3: Implement**; the term files are embedded with `include_str!`.
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): content-based sensitivity with validated numbers`.

### Task 5: Learning from decisions

**Files:**
- Create: `core/src/relevance/learn.rs`

**Interfaces:**
- Consumes: `GroupKey`, `overrides::Clock`.
- Produces:
  - `Decision { Trash, Keep, NotNow, PutBack }`
  - `Learning::load(dir: &Path, clock: Arc<dyn Clock>) -> Learning` (file `learning.v1.json`, atomic, 0600)
  - `record(&mut self, g: &GroupKey, d: Decision)`, `multiplier(&self, g: &GroupKey) -> f64` (drift applied on read)
  - `hidden(&self, g: &GroupKey) -> bool` (< 0.5)
  - `set_enabled(&mut self, on: bool)`, `enabled() -> bool`, `reset(&mut self)`, `save() -> Result<()>`
  - When disabled, `multiplier` is 1.0 and `record` is a no-op.
  - `score(c: &Candidate, size: u64, default_name: bool, m: f64) -> f64` = `min(c.ratio, 4.0) × (1.2 if never_opened) × (1.1 if default_name) × (1 + log10(max(size, 1 MB) / 1 MB)) × m`

- [ ] **Step 1: Write the failing tests:** `factors_and_bounds` (ten trashes cap at 2.0; ten keeps floor at 0.25), `three_keeps_hide_a_group` (0.8³ = 0.512 → visible; a 4th → hidden; with a NotNow mix, check exact values), `put_back_lowers_more_than_keep`, `drift_is_ten_percent_a_month_toward_one` (injected clock: 0.5 after 30 days → 0.55), `disabled_is_neutral`, `reset_restores_one`, `score_formula`.
- [ ] **Step 2: Run** `cargo test -p grain-core relevance::learn`. Expected: FAIL.
- [ ] **Step 3: Implement.** Drift: `m ← 1 + (m − 1) × 0.9^(days/30)`.
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): learning from Keep, Not now, trash and Put back`.

### Task 6: Smart rules and findings; 3a pack changes; protection over 3a findings

**Files:**
- Create: `rules/smart.toml`, `core/src/relevance/smart.rs`
- Modify:
  - `core/src/rules/model.rs`, `load.rs`: `Matcher::Smart(SmartGroup)`, TOML `match = { smart = "screenshots" }`, and a load check: a smart rule must be review / `no` / trash and use no other matcher.
  - `core/src/junk/mod.rs`: `evaluate` skips smart rules.
  - `core/src/suggest.rs`: for a smart rule, `reason` is the top item's baseline reason, and the detail adds use count; `Input` gains `protected: &'a HashSet<NodeId>`, and items in it are dropped.
  - `rules/downloads.toml`: remove `downloads.videos`.
  - `rules/installers.toml`: remove `installers.old`.
  - `core/tests/rule_packs.rs`: update the cases.
  - `rules/README.md`: document `smart`.

**Interfaces:**
- Consumes: Tasks 1–5; `junk::Finding`, `FindingItem`; `explain::Evidence`.
- Produces:
  - `SmartGroup { Screenshots, DownloadsUnopened, AiImages, VideosUnwatched, InstallersUsed }`. Rule ids `smart.screenshots`, `smart.downloads_unopened`, `smart.ai_images`, `smart.videos_unwatched`, `smart.installers_used`, with the §6.5 titles and Stays copy.
  - Group membership:
    - `DownloadsUnopened`: in a download dir, never opened.
    - `InstallersUsed`: a `.dmg` or `.pkg` in a download dir that is opened, or never opened with proof.
    - `VideosUnwatched`: Videos past window and idle ≥ 365 days.
    - The others by `KindGroup`.
  - `SmartInput<'a> { store: &'a FeatureStore, index: &'a Index, scope: &'a Scope, baselines: &'a Baselines, learning: &'a Learning, rules: &'a RuleSet, overrides: &'a Overrides, now: i64 }`
  - `smart::evaluate(i: &SmartInput) -> SmartOutput`
  - `SmartOutput { findings: Vec<Finding>, protected: Vec<Protected>, needs_content: Vec<FileKey> }`
  - `Protected { node: NodeId, category: SensitiveCategory, reason: String }`
  - Each item's evidence: the baseline reason (source "Spotlight", reliable), use count, and "Content checked on this Mac".
  - A candidate becomes a finding item only when `judge` is `No`, its group isn't hidden, and its name still passes `has_default_name`, as recorded (Review Focus 1). Maybe and Sensitive go to `protected`; Unknown goes to `needs_content`.
  - `smart::protect_rule_findings(findings: &mut [Finding], store: &FeatureStore, scope: &Scope, index: &Index) -> Vec<Protected>`. A 3a item that is an in-scope user file with judged features is dropped when it isn't `No` (§6.7).
  - Items sorted by `score`.
  - The iCloud consequence: an item under `~/Library/Mobile Documents` or an iCloud-synced Desktop/Documents (`com.apple.bird` sync flag passed in `Meta`) adds "Moving it to the Trash removes it from your other devices too" to its evidence. Add `icloud: bool` to `Meta` in this task.

- [ ] **Step 1: Write the failing tests** in `core/tests/smart.rs` (testkit fixture home + synthetic features):
  - `anti_goal_no_protected_or_unknown_file_is_ever_suggested`: a property test over random usage, random learning state and a fixture set containing a fake Aadhaar with a valid Verhoeff digit, a Luhn card, a CV, a bank statement, `.env`, `id_ed25519`, a document photo, a camera photo, and a face photo. None appear in findings, `suggest::build` output or `suggest::combined`. They appear in `protected` or `needs_content`.
  - `age_alone_never_suggests`: files with no usage signals never appear, however old.
  - `smart_rules_load_only_as_review_no_trash`
  - `screenshots_in_documents_become_a_group_with_a_baseline_reason`
  - `installers_used_replaces_installers_old`, and `downloads_videos_is_gone`
  - `a_renamed_file_is_rejudged` (Review Focus 1)
  - `rule_findings_drop_protected_user_files`
  - `hidden_group_produces_nothing`
  - `icloud_items_say_they_leave_other_devices`
  - `one_rule_per_byte_with_3a` (a node matched by a 3a rule is not a smart item)
- [ ] **Step 2: Run** `cargo test -p grain-core --features testkit --test smart`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace --exclude grain-ffi --features grain-core/testkit`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): smart suggestion groups; usage-based installers; protection over rule findings`.

## Bridge (grain-ffi)

### Task 7: Relevance over FFI, learning hooks and the perf budget

**Files:**
- Create: `ffi/src/relevance.rs`, `ffi/tests/relevance.rs`
- Modify:
  - `ffi/src/engine.rs`: `Shared.features: Mutex<FeatureStore>` and `Shared.learning: Mutex<Learning>`, loaded at `Engine::new` from the support dir.
  - `ffi/src/reclaim.rs`: the `Reclaim` build runs `smart::evaluate` and `protect_rule_findings` and feeds `suggest::build`. Baselines are cached per (content version, feature generation).
  - `ffi/src/trash.rs`: `record_trashed` and `put_back` call `learning.record` for smart items.
  - `ffi/src/types.rs`, `ffi/src/lib.rs`, `ffi/tests/level_load.rs` (budget).

**Interfaces:**
- Produces (UniFFI):
  - `RelevanceScope { home: String, paths: Vec<String>, excluded: Vec<String> }`; `Engine::relevance_scope(screenshot_dir: String, download_dirs: Vec<String>) -> RelevanceScope`
  - `UsageRec`, `MetaRec` (mirrors of Task 1, with `FileKeyRec { dev, inode, mtime, size }`)
  - `Engine::put_usage(batch: Vec<FileUsageRec>)`, with `FileUsageRec { key, path, name, usage: UsageRec, meta: MetaRec }`. A record whose `(dev, inode)` isn't the index's node at `path` is dropped (Review Focus 4).
  - `Engine::needs_content(limit: u32) -> Vec<ContentRequest>`, with `ContentRequest { key: FileKeyRec, path: String, kind: KindRec }`, newest first.
  - `Engine::text_hits(text: String) -> TextHitsRec` (in memory; the text is dropped on return)
  - `Engine::put_content(key: FileKeyRec, content: ContentRec)`
  - Smart groups come back in the existing `suggestions()` page as ordinary `SuggestionRow`s. `SuggestionsPage` gains `protected_count: u32`, `pending_images: u32`, `spotlight_off: bool`; `Engine::protected_files() -> Vec<ProtectedCategory>` with `ProtectedCategory { category: String, count: u32 }` (paged per category as before). No `files_to_review()`.
  - `Engine::protected_page(category: String, offset: u32, limit: u32 /* 50 */) -> Vec<ProtectedItem>`, with `ProtectedItem { key: ItemKeyRec, name, path, reason }`
  - `Engine::mark_not_sensitive(key: ItemKeyRec)` (stored with the overrides as a per-file entry)
  - `Engine::set_learning(on: bool)`, `learning_enabled() -> bool`, `reset_learning()`
  - `keep` / `not_now` (3a) also call `learning.record` for smart items.
  - Every call goes through `guard_ffi`; writes save their file and clear `reclaim`.

- [ ] **Step 1: Write the failing tests** (fixture engine with injected features):
  - `put_usage_drops_stale_paths` (Review Focus 4)
  - `needs_content_lists_only_candidates_newest_first`
  - `text_hits_finds_a_luhn_card_and_keeps_no_text`
  - `smart_rows_join_suggestions_and_totals_once`
  - `protected_files_are_paged_by_category_50_at_a_time`
  - `not_sensitive_unprotects_one_file_only`
  - `keep_three_times_hides_the_group`, `put_back_records_a_put_back`
  - `learning_off_is_neutral`
  - `smart_budget` in `level_load.rs` with `GRAIN_REAL_DISK=1`: features for the real home synthesised from Spotlight-free fixtures at the real scale; `suggestions()` with smart groups ≤ 100 ms more than without; prints `smart_ms`.
- [ ] **Step 2: Run** `cargo test -p grain-ffi --features test-hooks --test relevance`. Expected: FAIL.
- [ ] **Step 3: Implement**, then `make ffi` to regenerate the bindings.
- [ ] **Step 4: Run** `cargo test -p grain-ffi --features test-hooks && make lint && make perf`. Expected: PASS; `smart_ms` ≤ 100.
- [ ] **Step 5: Commit** `feat(ffi): relevance ingest, protected list, learning hooks, smart budget`.

## App (SwiftUI)

### Task 8: Engine API and fake engine for relevance

**Files:**
- Modify: `app/Sources/Grain/Engine/EngineAPI.swift`, `EngineClient.swift` (relevance calls go on a new serial `relevanceQueue` at `.utility`), `app/Tests/GrainTests/Support/FakeEngine.swift`

**Interfaces:**
- Produces: async wrappers for every Task 7 call; FakeEngine handlers for each.
- [ ] **Step 1:** Write `EngineClientTests.relevanceCallsRunOnTheUtilityQueue`, and confirm it fails.
- [ ] **Step 2:** Implement until it passes (`scripts/swift-test.sh --package-path app --filter EngineClientTests`).
- [ ] **Step 3: Commit** `feat(app): relevance engine API`.

### Task 9: Pass 1: the Spotlight collector

**Files:**
- Create: `app/Sources/Grain/Relevance/SpotlightCollector.swift`, `app/Tests/GrainTests/SpotlightCollectorTests.swift`

**Interfaces:**
- Produces:
  - `protocol MetadataQuery: Sendable { func run(scope: [String], attributes: [String]) async throws -> [[String: Any]] }`. `SystemMetadataQuery` uses `NSMetadataQuery` on a private run loop thread, or `MDQueryCreate` with batching.
  - `SpotlightCollector(engine:query:)`. `func collect() async -> CollectResult { files: Int, spotlightOff: Bool }`: one bulk query over `relevance_scope().paths`, mapping each result into `FileUsageRec`, sent in batches of 2,000 through `put_usage`.
  - Attributes: `kMDItemPath`, `kMDItemFSName`, `kMDItemLastUsedDate`, `kMDItemUseCount`, `kMDItemUsedDates`, `kMDItemDateAdded`, `kMDItemWhereFroms`, `kMDItemContentType`, `kMDItemIsScreenCapture`, `kMDItemUserTags`.
  - `FileKeyRec` comes from `lstat`. `dataless` comes from `st_flags & SF_DATALESS`. `icloud` = the path is under `~/Library/Mobile Documents`, or under Desktop/Documents when `~/Library/Mobile Documents/com~apple~CloudDocs/Desktop` exists.
  - Screenshot dir from `UserDefaults(suiteName: "com.apple.screencapture")?.string(forKey: "location")`, default `~/Desktop`. Download dirs: `~/Downloads`, plus Safari's `DownloadsPath` default when set.
- [ ] **Step 1: Write the failing tests** with a fake `MetadataQuery`: `mapsAttributesIntoUsage`, `batchesOf2000`, `noResultsWithIndexingOffReportsSpotlightOff` (the fake throws or returns an empty set for an indexed probe path), `screenshotDirFallsBackToDesktop`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter SpotlightCollectorTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same, plus a `GRAIN_REAL_DISK=1` check that the real query over this Mac's home finishes ≤ 30 s (print the count and seconds). Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): Spotlight usage collector`.

### Task 10: Pass 2: the content reader

**Files:**
- Create: `app/Sources/Grain/Relevance/ContentReader.swift`, `app/Sources/Grain/Relevance/VisionReader.swift`, `app/Tests/GrainTests/ContentReaderTests.swift`, fixtures under `app/Tests/GrainTests/Fixtures/relevance/` (generated in test setup where possible: a PDF with a fake card number, an `.rtf` CV, an image of a document drawn with CoreGraphics, a password-protected PDF, a zip containing `id_ed25519`)

**Interfaces:**
- Consumes: `needs_content`, `text_hits`, `put_content`.
- Produces: `ContentReader(engine:vision:)`. `func read(_ req: ContentRequest) async -> ContentRec`:
  - **PDF:** PDFKit text of the first 20 pages. No text layer → Vision on page 1. Encrypted → `readable = false`.
  - **`.rtf`, `.doc`, `.docx`, `.odt`:** `NSAttributedString(url:options:documentAttributes:)`.
  - **`.txt`, `.csv`, `.json`, `.md`:** the first 1 MB.
  - **Images:** ImageIO properties (`kCGImagePropertyExifDictionary` / TIFF `Make`, IPTC `DigitalSourceType` containing `trainedAlgorithmicMedia`, a C2PA `jumb` box present) plus Vision.
  - **Videos:** metadata only (`AVURLAsset` common metadata make).
  - **`.zip`:** central-directory names.
  - **Anything else:** `readable = false`.
  - Text goes to `engine.textHits(text)` and is dropped right after.
- `VisionReader`: `VNDetectDocumentSegmentationRequest`, `VNDetectFaceRectanglesRequest`, `VNRecognizeTextRequest` (`.accurate`, languages `["en-US", "hi-IN"]`). The image is downscaled to ≤ 2,048 px on the long side first.
- [ ] **Step 1: Write the failing tests:** `pdfCardNumberIsFound`, `rtfCVIsFound`, `encryptedPDFIsUnreadable`, `documentImageIsDocumentWithText`, `zipListsNames`, `hugeTextIsCappedAt1MB` (a 50 MB file reads in < 1 s), `videoIsMetadataOnly`, `textIsNotRetained` (the reader holds no string property after `read`).
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter ContentReaderTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): content reader with on-device text and Vision`.

### Task 11: The relevance scheduler

**Files:**
- Create: `app/Sources/Grain/Relevance/RelevanceScheduler.swift`, `app/Tests/GrainTests/RelevanceSchedulerTests.swift`
- Modify: the app's launch / after-scan hook (where `ReclaimModel` reloads on content change)

**Interfaces:**
- Produces:
  - `protocol PowerSource: Sendable { func onBatteryBelow20() -> Bool; func changes() -> AsyncStream<Void> }`; `SystemPowerSource` uses `IOPSCopyPowerSourcesInfo`.
  - `@MainActor final class RelevanceScheduler`: `start()` runs pass 1 after a scan or snapshot load, then loops pass 2 over `needs_content(limit: 50)` until empty, reloading `ReclaimModel` after each batch.
  - It pauses while on battery below 20 % or while a scan runs, and resumes on change.
  - `pendingImages: Int` feeds "Still reading N images". Work runs at `.utility`.
- [ ] **Step 1: Write the failing tests:** `pass2FollowsPass1`, `pausesOnLowBatteryAndResumes`, `pausesDuringAScan`, `reloadsSuggestionsAfterEachBatch`, `stopsWhenNothingIsLeft`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter RelevanceSchedulerTests`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): background relevance scheduling`.

### Task 12: Smart rows in Suggestions, the protected list, detail additions and Settings

**Files:**
- Create: `app/Sources/Grain/Reclaim/ProtectedListView.swift` (the "Probably important to you" page, opened in place from Suggestions)
- Modify:
  - `SuggestionsView.swift`: the quiet "N files kept out because they look personal ›" line at the end of the list (after 3a's admin-only note), the Spotlight-off note and "Still reading N images". No new sidebar item (user, 2026-11-14).
  - `SuggestionsInspector.swift`: "How suggestions work" gains "How Grain decides" (copy from §6.2–§6.4, one short paragraph each).
  - `SuggestionDetailView.swift`: a "Times opened" column for smart rules, "never opened", and Quick Look on Space via `QLPreviewPanel`.
  - `CleanupSettingsView.swift`: the "Learn from my choices" toggle and "Reset what Grain learned" with a confirm.
  - Tests: `ReclaimRenderTests.swift`, `CleanupSettingsTests.swift`, `SidebarModelTests.swift`.

Visuals follow the 3a screens. Smart groups are ordinary Suggestions rows, ranked with the packs. The "Probably important to you" page: categories (count, first 50, "Show more", per-row reason and "Not sensitive"), with a breadcrumb back to Suggestions like the detail view. When `spotlight_off`: a quiet note in Suggestions with how to turn Spotlight on. When `pending_images > 0`: "Still reading N images".

- [ ] **Step 1: Write the failing tests:** `suggestionsEndsWithTheProtectedLine`, `sidebarHasNoNewItem`, `protectedCategoriesPageFifty`, `notSensitiveCallsTheEngine`, `spotlightOffShowsTheNote`, `detailShowsTimesOpenedAndNeverOpened`, `learningToggleAndResetCallTheEngine`.
- [ ] **Step 2: Run** `scripts/swift-test.sh --package-path app --filter 'ReclaimRenderTests|CleanupSettingsTests|SidebarModelTests'`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the same. Expected: PASS.
- [ ] **Step 5: Commit** `feat(app): smart rows and the protected list in Suggestions, learning settings`.

### Task 13: Audit, acceptance and results

**Files:**
- Modify: `app/Sources/Grain/Debug/AuditScene.swift` (states `suggestionsSmart`, `suggestionsSpotlightOff`, `protectedList`, `smartDetail`, `settings(.cleanup)` with learning), `app/Tests/GrainTests/UIAuditTests.swift`
- Create: `docs/m3b-results.md`
- Modify: `docs/next-session-prompt.md`

- [ ] **Step 1:** Add the audit states at 1000 / 1280 / 1728 pt, light → dark → light. Run `scripts/ui-audit.sh` until it reports `0 issues`.
- [ ] **Step 2:** `make lint && perl -e 'alarm 2700; exec @ARGV' make test`. Expected: exit 0.
- [ ] **Step 3: Real disk, read-only:** `make app`, then run Grain on this Mac with the user's OK for ~2 minutes of screen. Confirm:
  - The screenshots in `~/Documents` and the AI images show as smart groups with baseline reasons.
  - Any CV, result or ID scan present shows only under "Probably important to you".
  - iPhone backups and AI chat histories appear nowhere.
  - Record `smart_ms`, the Spotlight query time, and the number of images read by pass 2.
- [ ] **Step 4:** Write `docs/m3b-results.md`.
- [ ] **Step 5: Commit** `docs: stage 3b results`.

---

## Final review (after Task 13)

One opus reviewer over the branch against the spec and this plan, with the anti-goals as the first lens. One fix pass. Then push `m3b-smart-suggestions` and ask before touching `main`.
