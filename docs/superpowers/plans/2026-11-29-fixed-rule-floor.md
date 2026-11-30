# Fixed-rule floor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Smart Suggestions for AI images, screenshots, installers and old downloads work with Spotlight off, through fixed waits that the user's Keep and Trash clicks can stretch.

**Architecture:** A new pure module `relevance/floor.rs` decides each file's floor (days) and how learning stretches it. `baseline::candidates` uses the floor in place of "twice the 180-day fallback" when a group has no learned window, and words the reason as what Grain saw. `smart::evaluate` and the FFI learning layer drop floor items under their stretched floor; `annotate` quotes the stretched number.

**Tech Stack:** Rust (grain-core, grain-ffi), Swift (one copy change), `cargo test`.

**Spec:** `docs/superpowers/specs/2026-11-29-fixed-rule-floor-design.md`

## Global Constraints

- Floors: `AiImages` 60 days, `Screenshots` 30, installers (`.dmg`/`.pkg` directly in a download folder) 30, other files directly in a download folder never opened 90, files there of 100 MB (`100_000_000` bytes, the app's decimal MB) or more that were opened 90. Videos outside Downloads and screen recordings get no floor.
- A floor applies only when the group has no learned window (`Window::fallback`). A learned window keeps today's behaviour exactly.
- Floor candidates are at most `Confidence::Medium`.
- Idle time counts from the last real open, else from arrival (as today: an open within `ARRIVAL_STAMP` of arrival is no open).
- Stretch: `stretched(days, m) = min(round(days / m), 365)` when `m < 1.0`, else `days`. Never below the floor, never above 365.
- Nothing that excludes a file today stops excluding it: scope, filed, tags, renamed, dataless, `OFTEN`, Keep / Not now, `claimed`, off-limits, the sensitive judge, hidden groups, rules turned off.
- No UI layout change. Copy: plain, no em or en dashes.
- Commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Work on branch `m5-fixed-floor`, not `main`.

## Review Focus

1. A file Spotlight counts as opened 3+ times, in a floor group with no learned window: still never suggested (`OFTEN`). Test in Task 2.
2. A screenshot reopened yesterday, added a year ago: idle counts from the open, not the arrival, so it is not suggested. Test in Task 2.
3. A floor item whose group the user hid by four Keeps: still hidden (hidden wins over stretch). Test in Task 4.
4. A cached FFI result built with neutral learning, then a Keep: the item drops on the next build without a recompute. Test in Task 4 (ffi).
5. An installer with no download source: still Unknown and never suggested (ruling F9). Test in Task 3.

---

### Task 1: The floor module

**Files:**
- Create: `core/src/relevance/floor.rs` (with `#[cfg(test)] mod tests`)
- Modify: `core/src/relevance/mod.rs` (add `pub mod floor;`)

**Interfaces:**
- Produces:
  - `pub const LARGE_DOWNLOAD: u64 = 100_000_000;`
  - `pub const MAX_DAYS: u32 = 365;`
  - `pub fn is_installer_name(name: &str) -> bool` (extension `dmg` or `pkg`, case-insensitive, non-empty stem)
  - `pub fn floor_for(kind: KindGroup, name: &str, size: u64, in_downloads: bool, never_opened: bool) -> Option<u32>`
  - `pub fn stretched(days: u32, multiplier: f64) -> u32`

- [ ] **Step 1: Write the failing tests** in `floor.rs`:

```rust
#[test] fn floors_by_group() {
    assert_eq!(floor_for(KindGroup::AiImages, "ChatGPT Image x.png", 1, false, false), Some(60));
    assert_eq!(floor_for(KindGroup::Screenshots, "Screenshot x.png", 1, false, true), Some(30));
    assert_eq!(floor_for(KindGroup::Installers, "Tool.dmg", 1, true, false), Some(30));
    assert_eq!(floor_for(KindGroup::Installers, "Tool.dmg", 1, false, false), None);
    assert_eq!(floor_for(KindGroup::Documents, "a.pdf", 1, true, true), Some(90));
    assert_eq!(floor_for(KindGroup::Documents, "a.pdf", 1, true, false), None);
    assert_eq!(floor_for(KindGroup::Videos, "m.mkv", LARGE_DOWNLOAD, true, false), Some(90));
    assert_eq!(floor_for(KindGroup::Videos, "m.mkv", LARGE_DOWNLOAD - 1, true, false), None);
    assert_eq!(floor_for(KindGroup::Videos, "m.mkv", LARGE_DOWNLOAD, false, true), None);
    assert_eq!(floor_for(KindGroup::ScreenRecordings, "Screen Recording.mov", LARGE_DOWNLOAD, true, true), None);
    assert_eq!(floor_for(KindGroup::Documents, "a.pdf", 1, false, true), None);
}
#[test] fn stretch() {
    assert_eq!(stretched(60, 1.0), 60);
    assert_eq!(stretched(60, 0.8), 75);
    assert_eq!(stretched(60, 0.512), 117);
    assert_eq!(stretched(60, 1.6), 60);   // Trash never shortens
    assert_eq!(stretched(90, 0.25), 360);
    assert_eq!(stretched(120, 0.25), 365); // cap
}
#[test] fn installer_names() {
    assert!(is_installer_name("Tool.DMG") && is_installer_name("a.pkg"));
    assert!(!is_installer_name(".dmg") && !is_installer_name("a.zip"));
}
```

- [ ] **Step 2:** `cargo test -p grain-core floor::` — FAIL (module missing).
- [ ] **Step 3:** Implement the three functions and constants. In `smart.rs`, replace the private `extension` check in `group_of` with `floor::is_installer_name` (delete `extension` if unused).
- [ ] **Step 4:** `cargo test -p grain-core` — all PASS.
- [ ] **Step 5:** Commit `feat(core): fixed-rule floors for throwaway kinds`.

### Task 2: Candidates use the floor

**Files:**
- Modify: `core/src/relevance/baseline.rs` (`Candidate`, `candidates`, `reason`, new `floor_reason`)
- Test: `core/src/relevance/baseline.rs` tests

**Interfaces:**
- Consumes: `floor::floor_for`, `Scope::in_download_dir(&str) -> bool`.
- Produces: `Candidate.floor: Option<u32>` (the plain floor used, `None` when a learned window decided). `pub fn floor_line(kind: KindGroup, days: u32) -> String`.

Behaviour in `candidates`, after `clean` and the window lookup:
- `floor = if w.fallback { floor_for(kind, &f.name, f.key.size, scope.in_download_dir(&f.path), never_opened) } else { None }`, where `never_opened` is `c.last_use.is_none()`.
- With a floor: `past = floor * DAY`; skip the "fallback usage in a fallback window" `continue`; skip the `PROOF` check; confidence `Medium`; `reason = floor_reason(...)`. The `recorded(kind)` gate stays, except for `KindGroup::Installers` (an installer's job is done once used; its reason never claims an open it didn't see). This means the gate must move after the floor is known.
- Without a floor: unchanged.

Floor reasons (exact copy; `{age}` is `age_words(idle)`):
- opened: `Grain hasn't seen this opened in {age}.`
- never opened: `Grain hasn't seen this opened since it arrived {age} ago.`
- installer opened: `You opened this installer {age} ago.`
- installer never opened: `Downloaded {age} ago. Grain hasn't seen it opened.`
- `floor_line(kind, days)`: `Grain suggests {kind.plural()} it hasn't seen opened in {days} days.`

- [ ] **Step 1: Write the failing tests** (use the module's `shot` helper; add a `file(rel, kind-meta, size, usage)` helper as needed, all with `fallback: true` usage unless stated):
  - `floor_suggests_ai_image_at_60_days`: AI-named PNG in Downloads, never opened, added 61 days ago → one candidate, `floor == Some(60)`, `confidence == Medium`, reason starts `Grain hasn't seen this opened since it arrived`. Added 59 days ago → none.
  - `floor_screenshot_counts_from_last_open`: screenshot added 400 days ago, opened 29 days ago → none; opened 31 days ago → candidate with reason `Grain hasn't seen this opened in 1 month.`
  - `floor_installer_ignores_recorded_gate`: one `.dmg` in Downloads, added 31 days ago, no other installers → candidate.
  - `floor_large_opened_download`: 100 MB `.mkv` in Downloads opened 91 days ago → candidate; 99,999,999 bytes → none.
  - `learned_window_beats_floor`: 20 screenshots with a learned 18-day window (the existing history pattern) plus one opened 31 days ago → `floor == None`, reason quotes "You usually stop opening screenshots after".
  - `often_opened_never_floor` (Review Focus 1): Spotlight usage (`fallback: false`), `use_count: Some(3)`, AI image idle 200 days → none.
- [ ] **Step 2:** `cargo test -p grain-core baseline::` — new tests FAIL.
- [ ] **Step 3:** Implement as described.
- [ ] **Step 4:** `cargo test -p grain-core` — PASS. Existing tests that change because of the floor are updated only where the floor is the reason, each with a one-line comment naming this spec.
- [ ] **Step 5:** Commit `feat(core): Suggestions use fixed floors when no habit is learned`.

### Task 3: Smart groups, facts and evidence

**Files:**
- Modify: `core/src/relevance/smart.rs` (`group_of`, `ItemFacts`, `evidence`, `group_reason`, `evaluate`)
- Test: `core/tests/smart.rs`

**Interfaces:**
- Consumes: `Candidate.floor`, `floor::LARGE_DOWNLOAD`, `baseline::floor_line`.
- Produces: `ItemFacts.floor: Option<u32>`.

Changes:
- `group_of`: the `DownloadsUnopened` arm becomes `in_downloads && (c.never_opened || (c.floor.is_some() && f.key.size >= LARGE_DOWNLOAD))`.
- `evaluate` fills `ItemFacts.floor` from `c.floor`.
- `evidence` for a floor candidate: claim `Grain hasn't learned how long you keep {plural}, so it uses a fixed wait.` (no number, because learning can stretch it), same source and `observed_at` as today.
- `group_reason`: when every item has `floor: Some(_)` with the same kind and days, lead with `floor_line(kind, days)` and tail `This one hasn't been seen opened since it arrived {newest} ago.` / `These {n} haven't been seen opened since they arrived, the newest {newest} ago.` / `This one hasn't been seen opened in that time.` / `These {n} haven't been seen opened in that time.` Mixed floor and learned items fall through to today's mixed wording.

- [ ] **Step 1: Write the failing tests** in `core/tests/smart.rs`, Spotlight off (`from_disk`) and no learned windows:
  - `spotlight_off_ai_images_row`: 6 AI images in `Downloads` added 61 to 280 days ago, plus 5 other images with real opens (so the kind records use) → row `smart.ai_images` with all 6, `Medium`, reason starts `Grain suggests AI images it hasn't seen opened in 60 days.`
  - `spotlight_off_screenshots_row`: screenshots in `Documents` idle 31+ days → `smart.screenshots` row.
  - `spotlight_off_installers_row`: `Tool.dmg` (download source set) added 31 days ago, never opened → `smart.installers_used`, item reason `Downloaded 1 month ago. Grain hasn't seen it opened.`; `Mine.dmg` with no source → not suggested, `o.needs("Downloads/Mine.dmg")` (Review Focus 5).
  - `spotlight_off_large_download_joins_downloads_row`: a 100 MB `.zip` opened 91 days ago → in `smart.downloads_unopened`.
  - `floor_keeps_every_exclusion`: renamed, tagged, filed-folder, Keep-ed and Aadhaar-text AI images idle 200 days → none suggested; the Aadhaar one is in `smart.protected`.
- [ ] **Step 2:** `cargo test -p grain-core --test smart` — new tests FAIL.
- [ ] **Step 3:** Implement. Update `installers_used_replaces_installers_old` where the floor now suggests (four installers past 30 days are suggested without the recorded gate; `Fresh.pkg` opened 10 days ago is not); keep its title and F9 assertions.
- [ ] **Step 4:** `cargo test -p grain-core` — PASS.
- [ ] **Step 5:** Commit `feat(core): floor items get honest rows and reasons`.

### Task 4: Keep and Trash stretch the floor

**Files:**
- Modify: `core/src/relevance/smart.rs` (`evaluate`, `annotate`), `ffi/src/relevance.rs` (`Smart::findings`, new `Smart::multipliers`), `ffi/src/reclaim.rs:505-553`
- Test: `core/tests/smart.rs`, `ffi/tests/relevance.rs`

**Interfaces:**
- Consumes: `floor::stretched`, `Learning::multiplier`, `ItemFacts.floor`.
- Produces: `pub fn annotate(suggestions: &mut [Suggestion], out: &SmartOutput, multipliers: &HashMap<GroupKey, f64>)` (missing group: 1.0). `Smart::multipliers(&self, learning: &Learning) -> HashMap<GroupKey, f64>` over `self.out.groups` values.

Changes:
- `evaluate`: after `hidden`, a floor candidate is skipped when `c.idle < stretched(floor, i.learning.multiplier(&c.group)) as i64 * DAY`.
- `Smart::findings`: same check with the real learning, next to `learning.hidden(g)`, using `self.out.facts`.
- `reclaim.rs`: inside the existing learning lock block, also take `smart.multipliers(&learning)`; pass it to `annotate` (the learning lock is released before the overrides lock, keeping lock order).
- `group_reason` (via `annotate`) quotes `stretched(floor, m)` days.

- [ ] **Step 1: Write the failing tests:**
  - core `keep_stretches_the_floor`: AI images idle 70 and 130 days. Neutral learning → both. After one `Decision::Keep` on their group (m 0.8, floor 75) → both; after three Keeps (m 0.512, floor 117) → only the 130-day one, row reason quotes `117 days`.
  - core `trash_never_shortens_the_floor`: three Trash decisions, an AI image idle 50 days → none.
  - core `hidden_beats_stretch` (Review Focus 3): four Keeps → no AI images row.
  - ffi `cached_floor_items_drop_after_keep` (Review Focus 4, following the existing learning tests in `ffi/tests/relevance.rs`): build Suggestions with an AI image idle 70 days, record three Keeps on its group, build again without a rescan → the item is gone.
- [ ] **Step 2:** `cargo test -p grain-core --test smart` and `cargo test -p grain-ffi --test relevance` — new tests FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test --workspace` — PASS.
- [ ] **Step 5:** Commit `feat: Keep and Trash stretch the fixed floors`.

### Task 5: Spotlight-off note copy

**Files:**
- Modify: `app/Sources/Grain/Reclaim/SuggestionsView.swift:521-529` (`SpotlightNote` detail text only)

- [ ] **Step 1:** Show the user the current and proposed detail text and get a yes before editing (standing preference). Proposed, fallback case: `Some suggestions use fixed waits instead of your habits, and go no higher than “Fairly sure”. With Spotlight on, Grain learns your habits sooner.` The headline and "Show how" stay.
- [ ] **Step 2:** Edit, then `cd app && swift build` and `swift test --filter Suggestions` — PASS.
- [ ] **Step 3:** Commit `fix(app): the Spotlight-off note matches what Suggestions now does`.

### Task 6: Verify on real data and in the app

- [ ] **Step 1:** Rerun the read-only diagnostic (scratchpad `aidiag`, which loads `~/Library/Application Support/Grain`) against the new core; record before/after counts per kind (before: AI images 0, screenshots 2, installers 0) in `docs/m5a-results.md`.
- [ ] **Step 2:** `./app/build.sh`, launch the app, open Suggestions with Spotlight off: AI images, screenshots, installers and downloads rows appear, detail reasons use the "hasn't seen" wording, Trash then Undo works on one AI image. Screenshot as proof.
- [ ] **Step 3:** `cargo test --workspace`, `cargo clippy --workspace -- -D warnings`, `cd app && swift test` — all PASS.
- [ ] **Step 4:** Commit results; ask the user before any push.
