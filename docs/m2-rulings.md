# Milestone 2: rulings

Every `Ruling:` line the controller and the build agents recorded during milestone 2 (2026-10-31 to 2026-11-09), copied from the plan workspace before it was deleted. Each one names the choice, why, and the cost if it is wrong. Grouped by the report it came from, in build order.

## progress (12)

- Ruling: [GUI] steps needing a human (real FDA grant in System Settings, visual checks) are not done by subagents; implementers do the automated/offscreen equivalent and list the manual step in docs/m2-unverified.md; I present them to the user at Task 42 — subagents cannot click System Settings or judge visuals reliably — cost if wrong: a GUI-only defect surfaces late, at acceptance. Tasks 23+24 dispatched opus — BASE 91c29b3
- Ruling: RESCAN_NEEDED matched by error text is fragile → carry into Tasks 25–26: give it a typed signal from Rust (dedicated FfiError variant or outcome enum) — cost if wrong: a small FFI change mid-UI batch.
- Task 36: Ruling: the design doc says both "inspector locks on single-click" (line 79) and "click zooms" (line 97); Task 30 locks on leaf clicks and zooms on folders → keep that, and the right-click menu gets "Lock Inspector" for zoomable blocks so a folder can also be locked — cost if wrong: one menu item to remove.
- Ruling: secondary label lines and muted ink3 UI text must reach ≥4.5:1 — the spec's accessibility rule beats the design doc's pinned hex/opacity — cost if wrong: slightly heavier secondary text; revert tokens.
- Ruling: S-tier never truncates the size; the name gives way first.
- Tasks 34–36: complete (67cd011 Quick Look, 77585c5 ⌘K search, 525032e keyboard+menu; make test exit 0 at 525032e: Swift 150+5+2 perf). Lock Inspector carry-in done. Ruling: folder fly-to lands at parent level with pulse (design §9.4) — kept. Fix batch 3 (list fly-to scroll, focusable map, gutter menu, dup test) dispatched opus — BASE 525032e
- Ruling: map Free grows after Trash in Rust (engine is the one source of truth; Swift locallyFreed dropped if it double counts) — user asked the map to agree — cost if wrong: a few Rust lines to revert.
- Ruling: final review range = 0e2676a..5aaf877 (Tasks 14–42 + fix batches; Tasks 2–13 already reviewed in the cloud, docs/m2-rust-review.md); one opus reviewer reviewing in passes by area (1.4 MB diff), deletion path first — user wants ONE final review — cost if wrong: a less-read area gets a lighter look. Final review dispatched opus.
- 2026-11-07 15:30: user asked for 'Other' (31% real disk) to be categorised; design approved in chat (app data → Apps under owning app; dev tools → Developer; system dbs → System internals; /private/tmp → temp; Logic → Audio; target Other <5%). Ruling: run it in a separate worktree in parallel with the hand-check fix agent (core-only vs app/ffi) — cost if wrong: a merge conflict. Re-categorise agent dispatched opus (worktree).
- Ruling: reuse ScanRingView; the hero number moves into the ring centre — mockup scan ring has the number in the centre — cost if wrong: move the number back above.
- User (chat, screenshot of mockup Suggestions page): rest of design is good; only the stacked line bar + 'Every byte accounted for' line look bad. Ruling: match mockup P.donut (140 pt ring, legend on the right); sidebar line bars and single-value bars (Biggest wins) stay — user said the screenshot (with sidebar lines) is good, which narrows 'ring everywhere' — cost if wrong: convert the sidebar too. Sent to disk-ring agent.
- Ruling: close the fix round without a second wave; the two new minors go to milestone 3 backlog — cost if wrong: small App-lens clutter / duplicate cache entry until then.

## app-dispatch-common (1)

- Report: write to the report-file path in your dispatch, with a "Rulings" section (`Ruling: <what> — <why> — <cost if wrong>`) for every decision where a brief was ambiguous or wrong. You do not dispatch subagents. Return only the short status contract (under 15 lines).

## task-1-21-22-report (16)

- Ruling: `check-ffi.sh` accepts `open class Engine` as well as `public class Engine` — UniFFI 0.28.3 generates `open class Engine:` (subclassable, so public), and the brief's literal `public class Engine` never matches — cost if wrong: none for correctness; the check is only slightly looser.
- Ruling: `make test`'s first command is `cargo test --workspace --exclude grain-ffi --features grain-core/testkit` instead of the brief's `--workspace --features grain-core/testkit` — `ffi/tests/engine.rs` calls the `debug_*` hooks, which exist only with `test-hooks`, so the brief's command fails to compile (E0599); the second command (`cargo test -p grain-ffi --features test-hooks`) runs those tests anyway — cost if wrong: none; the alternative fix (`[[test]] required-features` in `ffi/Cargo.toml`) is out of these tasks' scope.
- Ruling: `build.sh` gives each architecture its own `--scratch-path build.noindex/swift-<arch>` (the brief's command has no scratch path) — SwiftPM 6.4 here uses the swift-build backend (`out/Products/Release`), so two archs in one scratch folder would share a products folder and rebuild each other from scratch; separate folders keep both incremental and the binaries apart — cost if wrong: about 1 GB more disk in `build.noindex/`.
- Ruling: default signing identity is "Grain Development" when `security find-identity -p codesigning` (without `-v`, since the certificate is untrusted) lists it, else ad-hoc; `--identity` overrides both — user decision relayed by the controller; the brief says `${IDENTITY:--}` — cost if wrong: dev builds get a stable FDA identity instead of an ad-hoc one; nothing modifies the certificate.
- Ruling: the probe has a test target `Tests/ProbeTests/ProbeTests.swift`, a file the brief's list doesn't name — `@Test` needs a test target; `@testable import Probe` checks the `@Observable` class — cost if wrong: one extra small file.
- Ruling: the doctor builds the probe with `--scratch-path build.noindex/sdk-probe/<sdk name>` and runs its test in the winner's folder — no `scripts/sdk-probe/.build` to ignore, and a failed 27.2 attempt can't leave products that mask the 26.5 one — cost if wrong: the failing 27.2 probe is rebuilt on every `make doctor` (about 1.5 min a run).
- Ruling: the doctor's "Swift Testing" passes only when `swift test` exits 0 and its output contains `Test run with 1 test` — "runs the probe's one test" needs proof the test ran, not just a zero exit — cost if wrong: a future Swift Testing output change would make the check fail falsely (easy to adjust).
- Ruling: the doctor records the SDK path resolved through symlinks (`MacOSX26.5.sdk`, not `MacOSX26.sdk`) — a fixed path is what every build exports — cost if wrong: none.
- Ruling: `Makefile` exports `SDKROOT ?=` from `build.noindex/sdkroot` (only when the file exists; a caller's `SDKROOT` wins), and the doctor `unset`s it — the constraint says `make` exports it — cost if wrong: before the first `make doctor` nothing is exported and `build.sh`/`swift-test.sh` stop with "run: make doctor".
- Ruling: `make ffi` also sets `MACOSX_DEPLOYMENT_TARGET=15.0` on the host cdylib build and the `cargo rustc` print — constraint "MACOSX_DEPLOYMENT_TARGET=15.0 for the Rust builds" — cost if wrong: `cargo build --release` (no env) and `make ffi` alternate fingerprints for the host release build.
- Ruling: `app-lint.sh`'s "dependencies:" check matches a top-level `dependencies:` (≤ 4 spaces of indent) or any `.package(` — every target declares `dependencies:`, so a plain grep for `dependencies:` would always fail — cost if wrong: a package dependency written with unusual indentation and no `.package(` call isn't possible in a valid manifest, so none in practice.
- Ruling: `app-lint.sh` greps network APIs in `app/Sources`, `app/Tests` and `app/Package.swift`, not all of `app/` — `app/.build` holds SwiftPM's and the SDK's own files — cost if wrong: none.
- Ruling: the shell creates no `Engine` at launch and `GrainTheme`/`GrainReduceMotion`/`GrainFixture`/… are parsed but not acted on — the brief's shell is an empty window; `EngineClient` is Task 24 and appearance is Task 23 — cost if wrong: the next tasks wire them up.
- Ruling: `LaunchArgs` accepts `YES`, `yes`, `1`, `true` (or a Bool) for the boolean keys — the brief says `YES`; UserDefaults' own `bool(forKey:)` is similarly lenient — cost if wrong: none.
- Ruling: `build.sh` unregisters a stale `build.noindex/Grain.app` from Launch Services and removes it before building — the brief's step 6 says "first"; Lucid only unregisters its old repository-root bundle — cost if wrong: none.
- Ruling: two extra tests in `SmokeTests.swift` (LaunchArgs' Release filtering through the injectable `release:` flag; `Perf.p95` nearest rank) — cheap coverage of the only logic in the shell — cost if wrong: the p95 test sleeps ~0.2 s and has a generous upper bound (35 ms) that could still flake on a heavily loaded machine.

## task-19-20-report (23)

- Ruling: carry-in 1 is met by a per-index cache of each virtual level's safety (plus the (category, group) and (age, category) sums and the per-node category masks), not by a larger projection LRU — the root safety filter needs each category's level, not its 20 MB projection; 17 projections would be 340 MB at 2.5M nodes — cost if wrong: a third scope's projection is recomputed (~7 ms) when laid out.
- Ruling: the interactive budget for `inspect` is the plan's first-page budget (60 ms); the plan names none for `inspect` itself — cost if wrong: if the budget is one frame (16 ms), Root(Type), Folder(root) and `inspect_node(~)` are over it on a first, uncached call (prefetch hides the top blocks).
- Ruling: the chip filter's folder categories are those of files with bytes at or below the folder (one cached bottom-up pass), within the folder's scope's categories when it has one; zero-byte files count for nothing — carry-in 3 says "contains bytes of the chip's category" — cost if wrong: one rule.
- Ruling: the name index starts building only after `on_finished` (scan) or after the swap (`load_snapshot`), and the snapshot is saved after `on_finished` on the scan's own thread — the brief's order — cost if wrong: none.
- Ruling: file block key = `2^40 + node id`, `More` key = its view id, live-layout "N more" key = 3 — the brief gives keys only for root categories, Free and views; files have no view id — cost if wrong: Swift animation identity only.
- Ruling: tone 2 also for Unattributed — the mockup's `colorOf` greys `n.unat` — cost if wrong: one tone.
- Ruling: prefetch fills the level-entries cache (what `layout` reads on zoom) and the detail cache, for the level, its 6 largest zoomable blocks and the Type root — the sorted list depends on a sort and filter the prefetch can't know — cost if wrong: the list's first page isn't prefetched (≤ 30 ms at 200k rows).
- Ruling: in fixture mode `ScanRequest.root: None` scans the fixture; only a scan of the Data volume itself (by canonical path), outside fixture mode and not under `sudo`, is saved — the brief skips saves in fixture mode — cost if wrong: none.
- Ruling: dropping the `Engine` cancels a running scan; background threads hold `Arc<Shared>`/`Arc<Loaded>` and end on their own — Review Focus 3 — cost if wrong: none.
- Ruling: `record_trashed` uses one `Index::detach_all` (each parent relinked once) — parked M5, O(k²) one by one — cost if wrong: none (pinned to one-by-one results).
- Ruling: a ref from an older generation (a rescan finished between verify and record) is matched in the current index by original path and inode — else the new scan's copy of a trashed item stays on the map — cost if wrong: none; no match is skipped.
- Ruling: items leave the index even if `history.jsonl` can't be written; the append error is returned after — the files are already in the Trash — cost if wrong: an item missing from Cleanup history (Swift's Undo toast still has the URL).
- Ruling: after a trash the container isn't re-read; the trashed bytes (still on disk, in the Trash) read as Unattributed until the next scan — keeps the map summing to used space without a `diskutil` call per trash — cost if wrong: free and Unattributed are stale by the trashed bytes until a rescan.
- Ruling: refusal codes and messages:
- Ruling: `TrashItem.path` and `VerifiedTarget.path` are the index's real path (`/System/Volumes/Data/…`); `display_path` is Finder's form without `~` — `trashItem` needs the real path — cost if wrong: none.
- Ruling: FFI `HistoryEntry` paths are lossy strings — only another tool could write a non-UTF-8 entry (the parked Task 13 question) — cost if wrong: a Put back of such an entry fails NotFound.
- Ruling: `freed_since` sums `bytes` (not `reclaimable`) of entries not put back, over the whole log — the brief says "trashed bytes"; there is no `since` parameter — cost if wrong: the history header shows allocated, not "Frees".
- Ruling: `refresh_folder(path)` refreshes the nearest live folder at or above `path` (itself, if it is a live folder):
- Ruling: arena growth. `refresh_folder` refuses with `Io { message: "the index is full: a full rescan is needed" }` when removed nodes are ≥ 100,000 and over 1/4 of the arena, or when `replace_children` reports the index full; the app then starts a full rescan — a refresh can't compact without new ids (a new generation the app wouldn't hear about); the floor keeps small indexes from tripping it — cost if wrong: one rescan after very heavy use, or (if Swift ignores the message) a stale folder.
- Ruling: the name index isn't rebuilt after a trash (search already rejects removed nodes), but is rebuilt after a refresh, in the background, while the old one keeps answering — the brief — cost if wrong: none.
- Ruling: the snapshot save is debounced 10 s on its own thread and only for a whole-volume index; a quit within 10 s loses it, and the older snapshot's trashed items then fail recheck (Review Focus 2) — no flush API in the brief — cost if wrong: one stale snapshot per early quit.
- Ruling: a folder or App-owner view whose node is gone answers `NotFound` (layout, children, inspect, search `within`), never an empty level — so the app zooms out instead of showing a blank map — cost if wrong: none.
- Ruling: the saved snapshot keeps removed nodes in the arena (flagged, unlinked) until the next full scan — `snapshot::save` writes the arena as is, and the round-trip test shows it loads and validates — cost if wrong: a larger snapshot after heavy trashing.

## task-23-24-report (18)

- Ruling: `RGBA`, `ThemeID` live in `Contrast.swift` — the brief lists no file for them; they are what contrast is computed on — cost if wrong: a file move.
- Ruling: tokens are addressed as `Tokens.Name` cases (`Tokens.color(.ink)`, `Tokens.rgba(.ink, theme:)`) plus static `Color` shorthands — the brief names `Tokens.color(_:)`/`rgba(_:theme:)` but not the argument type — cost if wrong: renaming at call sites.
- Ruling: `Tokens.rgba(.accent, theme:)` resolves `controlAccentColor` under that theme's appearance via `performAsCurrentDrawingAppearance`; the dynamic `.accent` colour is `controlAccentColor` itself, so a change of accent in System Settings also follows — the brief says "NSColor.controlAccentColor, the same" — cost if wrong: none.
- Ruling: `Palette.fill(.unattributed, tone:)` ignores `tone` and always returns grey tone 2 — the brief's table says "gray, tone 2" (Rust's `tone()` already returns 2 for it, so this only guards other callers) — cost if wrong: Unattributed never shows tones 0/1, which nothing asks for.
- Ruling: added `Ramp` (an enum, with `GrainCategory.ramp`) and `Palette.fill/ink(_ ramp:…)` overloads — safety and other non-category colours are defined by ramp (teal, sky, gray, amber ink), and the test needs the mapping — cost if wrong: small extra API.
- Ruling: the tone index wraps modulo 3, and `Palette.age` clamps the bucket to 0…4 — Rust sends 0…2 and 0…4; out-of-range values shouldn't trap in a renderer — cost if wrong: a bad value shows a plausible colour instead of crashing.
- Ruling: `hoverBrightenedFillStillMeets4_5` covers every category tone and every safety fill, but **not** the age scale — light age bucket 3 (`#9A5E0D` with ink `#FAEEDA`) is 4.60:1 at rest but 4.32:1 when brightened 4 %, so the brief's age values fail under hover; I did not change the brief's values — cost if wrong: a hovered "1–2 years" block in the Age colour mode (light theme) dips below 4.5:1. Flagged in Concerns for whoever owns the hover rendering / Task 40 audit.
- Ruling: `AppearanceStore` is not yet created by `AppModel` nor fed `LaunchArgs.theme` — the brief only defines the type; Settings › Appearance (Task 39) and the app wiring own it — cost if wrong: `-GrainTheme` still has no effect until a later task wires it.
- Ruling: `EngineClient` wraps `any EngineProtocol` (the UniFFI-generated protocol `Engine` conforms to), with `convenience init(config:)` for the real `Engine` — the brief's `engineCallsRunOffMain` needs FakeEngine's calls to go "through EngineClient's queue wrapper", which only works if EngineClient can wrap the fake — cost if wrong: none; production always passes `Engine`.
- Ruling: `FakeEngine` conforms to `EngineProtocol`, not `EngineAPI`; tests get an `EngineAPI` as `EngineClient(engine: FakeEngine())` — same reason; the plan's "tests use FakeEngine" holds through the client — cost if wrong: later tasks wanting a direct `EngineAPI` fake would add one.
- Ruling: `pageSync(_:)` added to the `EngineAPI` protocol — Task 32's paged rows call `pageSync` and models hold `any EngineAPI` — cost if wrong: one extra protocol requirement.
- Ruling: `pageSync` uses `assert` (debug-only), not `precondition` — the brief says "asserts"; the 500-row limit is a performance rule, and a release build shouldn't crash over it — cost if wrong: an oversized page in release is just slow.
- Ruling: every method not named in the brief (snapshot, disk, startScan, liveLayout, rootView, pathTo, memoryReport, history, record*, refreshFolder, freedSince) runs on `interactive` — the brief assigns only search to the `search` queue — cost if wrong: a long `loadSnapshot` holds layout calls behind it (only at launch).
- Ruling: `refreshFolder` now returns `RefreshOutcome` (`.refreshed` / `.rescanNeeded`) instead of `Void`, matching `FfiError.Io` whose message is exactly Rust's `RESCAN_NEEDED` text (`EngineClient.rescanNeededMessage`; the Rust doc comment points at it) — dispatch carry-in: surface the outcome for later UI — cost if wrong: if the Rust text changes without the Swift constant, a rescan-needed refresh would surface as a thrown `Io` error instead (the test pins the Swift side only; a cross-language test needs 100 000 removed nodes).
- Ruling: `ScanBridge` drops late events with a `Mutex<Bool>` checked on the calling (scan) thread, not on main — FIFO main-queue delivery means everything Rust sent before the end arrives before it, so checking at send time suffices and costs no main-thread work for dropped events — cost if wrong: none for a single-threaded sender (Rust's scan thread).
- Ruling: "the closures capture their model weakly" is the caller's contract (documented on `ScanBridge`, demonstrated in the tests' `bridge(_:)` helper and `aReleasedModelIsNotKeptAlive`) — the bridge can't enforce what its closures capture — cost if wrong: none.
- Ruling: `ffi/src/scan.rs` gates `ScanTask.thread` and `Forwarder.cancel` (and their initialisers, plus the `JoinHandle` import) with `#[cfg(feature = "test-hooks")]`; without the feature `start_scan` drops the handle explicitly — both are read only by test-hooks code (`debug_finished`, the `hold` loop); dropping a `JoinHandle` detaches the thread, which is all an unread handle did — cost if wrong: none at runtime.
- Ruling: `Makefile`'s `test-swift` now quotes the filter (`--filter '$(FILTER)'`) — the brief's own `make test-swift FILTER="ByteFormatTests|EngineClientTests"` otherwise runs `EngineClientTests` as a shell command (`/bin/sh: EngineClientTests: command not found`, exit 127) — cost if wrong: a filter containing a single quote would break (none do).

## task-25-26-report (21)

- Ruling: the typed signal is a new `FfiError::RescanNeeded { path }` rather than a refresh-outcome enum — it is the smallest change; Swift already maps it to its own `RefreshOutcome` — cost if wrong: one enum to swap later.
- Ruling: the Rust test checks `rescan_needed()` directly, not a whole `refresh_folder` — reaching the real condition needs ≥ 100,000 removed nodes (no test hook lowers the threshold) — cost if wrong: a third rescan-needed path that skipped the helper would not be covered.
- Ruling: `AppModel` takes an optional engine and creates the real one in `launch()` — in fixture mode the fixture must exist before `Engine::new` (which refuses a missing root), and tests inject `EngineClient(FakeEngine)` — cost if wrong: none.
- Ruling: `scanTapped()` returns once the scan has started; tests wait for `.ready` with a deadline — a UI action shouldn't block on a 10 s scan — cost if wrong: none.
- Ruling: Full Disk Access already granted when onboarding starts does not auto-scan; only a false→true change does (brief: "turns from false to true"). The first probe read is synchronous so a grant right after launch counts — cost if wrong: a user who already has FDA clicks the button once.
- Ruling: a failed or cancelled first scan returns to onboarding and polling resumes; a failed rescan returns to `.ready`. A non-cancel failure shows "The scan didn't finish." inline (design §10: errors inline, never modal) and logs the detail to stderr — cost if wrong: copy change.
- Ruling: in fixture mode `launch()` still calls `loadSnapshot` (a `fixture.bin`, if a test put one there, makes it a rescan), then scans at once — brief lists both — cost if wrong: none.
- Ruling: the snapshot age shows only in `.ready` (during a rescan the later "Showing the last scan…" line applies). Under 1 day it reads "{n} hours ago" — the brief gives only the days form; `ScanAge` counts whole minutes/hours/days, "just now" under a minute — cost if wrong: copy change.
- Ruling: the context bar doesn't exist yet (Task 27+), so the age line + Rescan link and the partial-access banner sit in `MapArea`, a stand-in detail view in GrainApp.swift — cost if wrong: the toolbar task moves two small views.
- Ruling: the banner text is the brief's sentence and its button reads "Open Settings" — the brief names a button but not its label — cost if wrong: a label change.
- Ruling: "Scan Macintosh HD" is fixed text (the disk name isn't known before a scan without a slow `diskutil` call) — cost if wrong: renamed disks still read "Macintosh HD" on onboarding.
- Ruling: `FixtureBuilder` maps mockup categories it can't reach by extension/marker (Developer, System internals, Apps, Backups, Caches, macOS, Messages, Cloud, Other accounts) to `.data` files (Other), skips Unattributed (no files), and adds one 40 KB file for the odd name — the plan lists exactly those reachable categories — cost if wrong: the fixture map is Other-heavy (about half the bytes).
- Ruling: the 2,000-file folder is `Photos/Screenshots/2025`, and each file allocates a 4 KB block whatever its length — so that folder is about 8 MB allocated, not the 104 KB its share would be — cost if wrong: Photos is larger in the fixture than in the mockup.
- Ruling: the fixture refuses a non-empty folder without its marker (`FixtureBuilder.Failure.notAFixture`) and never deletes — safest reading of "build the fixture there if missing"; a half-built folder must be removed by hand — cost if wrong: one manual `rm`.
- Ruling: test fixtures live under `build.noindex/test-fixtures/<uuid>` (removed after each test), not the system temp dir — the classifier makes everything below `/private/var/folders` "Temporary files", so no Videos block would exist — cost if wrong: none.
- Ruling: `SidebarModel` is an `@Observable` class that stores only `selection` and works out the rest from `AppModel` — no second copy of scan state to keep in sync — cost if wrong: none.
- Ruling: the scan percentage is bytes read / (used − macos) of the disk at scan start (the previous index's, or `engine.disk()` before the first scan), capped at 99 % until finished — the brief gives no formula; the mockup uses read/used; the macOS volumes are never scanned — cost if wrong: the percentage tops out below 99 %, or sits at 99 % near the end, when the estimate is off.
- Ruling: the first section header ("Storage") has 2 pt top padding, the others 20 — the mockup's `style="padding-top:2px"` on that header; the brief's 20/10/6 for the rest — cost if wrong: 18 pt.
- Ruling: Settings is a `SettingsLink` — no Settings scene exists until Task 39, so the gear does nothing until then — cost if wrong: one more dead button for a few tasks.
- Ruling: selecting "Cleanup history" only changes the selection; the detail still follows the phase — the History view is a later task — cost if wrong: the row looks selected but the map stays until History lands.
- Ruling: the bar uses tone 0 for every category (brief), whereas the mockup's `catTone` uses tone 1 for Other/Other accounts — the brief wins — cost if wrong: grey shade.

## task-27-28-report (27)

- Ruling: `RenderBlock` (undefined in the brief) carries canvas rect, texts, a theme-free `BlockPaint`, flags (locked/scanning/dimmed/hovered/focused) and animated opacity/scale/lift/labelSize; colours resolve per theme at draw time — so one block list draws correctly in either theme and the canvas only needs `.id(theme)` — cost if wrong: a field rename.
- Ruling: `MapRenderer.draw` gained `scale: CGFloat = 2` (backing scale for baseline snapping and symbol masks); `MapLabelLayout`'s `scale` means the same — the brief names the parameter without saying what it is — cost if wrong: none; labels are 1/scale pt off at worst.
- Ruling: `FrameRecord.labels` entries are `(label, rect, fill, ink, dimmed)` with block-local labels (origin at the block's top-left) — labels are cached per size, and the audit needs the rect to place them — cost if wrong: Task 40 adds `rect.origin`.
- Ruling: Added `LabelLine.role/alpha/origin/line/runs` and `BlockLabel.lock/lockPoints` — the renderer needs them; the brief's fields are all there — cost if wrong: none.
- Ruling: Numbers that are wider than the content shrink to fit, down to 75 % of their tier size (the line box stays) — the 104 pt Free strip can't hold "104 GB" at 24 pt; "numbers never wrap" + "no truncation inside blocks" (§28) leave shrinking as the only legible option — cost if wrong: a slightly smaller number in narrow blocks.
- Ruling: Free's second line (and the XL sub line) may wrap to 3 lines — "available · +21 GB purgeable" needs 3 at 76 pt; §28 allows 3 lines in narrow blocks — cost if wrong: copy tweak.
- Ruling: Free has no percentage line; it shows "Free / {size} / available · +{p} purgeable" (or "available" without purgeable) — the brief's "Free labels" row; the mockup's "{pct}% available…" would add a 4th line in a 104 pt strip — cost if wrong: one line.
- Ruling: The S and XS lines are centred vertically in the content rect — with the 0 pt vertical padding the mockup puts them on the top edge (it centres S with a line-height trick) — cost if wrong: a few points.
- Ruling: Name lines are drawn at full ink, not the mockup's `.lbl` 85 % — the brief doesn't pin 85 %, and 4.5:1 is measured on full ink — cost if wrong: slightly heavier names.
- Ruling: The hover brighten (×1.04) is skipped when it would drop the label under 4.5:1; the arrow still marks the hover — closes Task 23's concern (light age stop 3: 4.32:1 hovered) — cost if wrong: that one stop doesn't brighten.
- Ruling: Settled blocks under 24 pt on their short side are filled as plain rects without AA — a curved fill costs ≈3 µs and the 6 ms budget for 2,000 blocks can't be met otherwise; Rust's layouts never go below 90×56 pt, so the real map never shows one — cost if wrong: tiny tiles have square corners.
- Ruling: `MapRenderer.draw` takes a process-wide lock — the CoreGraphics cross-thread AA bug above — cost if wrong: none in the app (main thread only).
- Ruling: Timing tests use `Perf.p95(runs:attempts:pause:budget:)`: render2000 up to 8 attempts 0.5 s apart, hover up to 5 — under `make test` other suites' Rust scans take every core for seconds, and a single p95 measures them (the carry-in's lesson) — cost if wrong: a real regression only fails when every attempt misses.
- Ruling: The canvas size per window in `mockupLayoutsHaveNoClipsOrArrowOverlaps`: window − 228 sidebar − inspector (300; 340 above 1500; overlay below 1100) − margins, height − 56 toolbar − margins; the live-layout strip is relabelled Free — the brief gives window sizes only — cost if wrong: slightly different rects.
- Ruling: `blocks2000` is a binary-split treemap of a long-tailed distribution (33 labelled, 1,967 tiny) — 2,000 Rust-sized blocks can't fit 1024×700 — cost if wrong: a different stress mix.
- Ruling: Accessibility percent is always "of disk" (design §11), even inside a level; under 0.5 % reads "less than 1 percent" — cost if wrong: copy.
- Ruling: `MapAnimator.target` takes an `at:` time (default now), and decoration is a `decorate` closure the model sets — needed to test frames at chosen times and to restyle — cost if wrong: none.
- Ruling: Zoom-in timing not pinned by the brief: children reveal 0.32 s after the growth starts (lift 0.08 + 0.32 = `revealDelay`), the grown block fades over 0.22 s; zoom-out fades the level in over 0.38 s with the overlay fading on `easeIn` over the spring's settling time (the mockup's 380/420 ms) — cost if wrong: feel tuning.
- Ruling: `.move`'s non-shared blocks crossfade over 0.26 s (`Reveal.duration`) — "the rest crossfade" has no duration — cost if wrong: feel tuning.
- Ruling: A colour-mode change repaints instantly (no colour tween) — the brief only says "setColorMode"; `BlockPaint` isn't interpolable — cost if wrong: a 0.35 s crossfade later.
- Ruling: "Before the first suspension" is tested by one `Task.yield()` on the main actor: with a cached layout, `click` applies `.zoomIn` without ever suspending; with a miss, `liftedKey` is set and no transition yet while the gated layout call waits — the main executor is FIFO, so this is deterministic — cost if wrong: none.
- Ruling: Breadcrumb "{name} · {parent}" uses the last path component of Rust's `context`; without a context the name stays as is — Rust gives a path ("~/Library/Developer"), the mockup a parent node name — cost if wrong: two identical crumbs when Rust has no context.
- Ruling: `go(toCrumb:)` takes the crumb's index with 0 = the disk; Esc is a hidden `.cancelAction` button next to Back — Task 36 will route Esc through layers first — cost if wrong: Task 36 removes the hidden button.
- Ruling: The toolbar shows only controls whose features exist (back, crumbs, lens, Arrange, progress); the view segment, filter, search and inspector toggle join with Tasks 31/32/35/30 — design §30 "never dead buttons" — cost if wrong: they appear later.
- Ruling: The lens control is a custom segment (mockup `.seg`) rather than a `Picker(.segmented)` — per-segment help and the mockup's look — cost if wrong: none.
- Ruling: During the very first scan, `MapArea` shows no map or toolbar (the scan animation is Task 29); during a rescan the previous index's map shows with the progress line — cost if wrong: Task 29 fills it.
- Ruling: Layout requests use the integer-rounded layout size; the cache resets at 128 entries; live resize lays out after an 80 ms pause — cost if wrong: an extra layout call.

## task-29-30-report (33)

- Ruling: `ScanAnimationModel.init` has the brief's `(expected:capacity:)` first, plus defaulted
- Ruling: on the first scan (no snapshot) the ring's arcs are the live bytes' share of capacity,
- Ruling: a category settles only if it has bytes (snapshot or live). At finish the settled set is
- Ruling: a category the snapshot lacked reads 0.99 as soon as it has bytes (it can't be measured) —
- Ruling: the count-up is linear over each 150 ms tick, retargeted from the value shown — brief: "interpolates toward the live
- Ruling: under Reduce Motion the live re-layout uses a new `.cut` (shared keys jump; new and gone
- Ruling: "blocks grow out of it" is a new `.grow(from:)` transition. The unread strip shrinks out of
- Ruling: the scan map (live layout, outline, counter) is shown only on the first scan. A rescan
- Ruling: the counter stays for the whole first scan and fades on finish (brief). Once blocks cover
- Ruling: "Free draws in last" is a `.scanFinish` transition. The first real layout after the first
- Ruling: info toasts are a minimal `AppModel.toast` plus `InfoToastView` (bottom centre, 24 pt up,
- Ruling: `MapArea`/`MapView` moved to `Map/MapScreen.swift` (Task 27's report suggested it), and
- Ruling: the progress line was moved out of `ToolbarView` (its `progress` parameter is gone) to the
- Ruling: the first-scan toolbar shows only the disk's crumb (and the inspector toggle) — there is no
- Ruling: the sidebar bar during a rescan orders segments by the previous index's bytes, so they grow
- Ruling: in the Categories list, "—" marks a category not started (the mockup), next to "{pct}%"
- Ruling: file counts use the user's locale grouping (`formatted()`); the mockup uses en-US — cost
- Ruling: Task 29 shipped a temporary trailing scan panel. Task 30 replaced it with the real
- Ruling: a click only locks the inspector on a block that doesn't zoom (a file). A click on a
- Ruling: during a scan the inspector shows the ring whenever the map is at the root, ignoring hover
- Ruling: between blocks (gutters) the inspector keeps the last hovered block, and only leaving the
- Ruling: a `DetailHeader`'s path before the detail arrives is built from the crumbs (" › ", with
- Ruling: details are fetched one at a time, the hovered or locked one first, then up to 12 prefetched
- Ruling: Reveal in Finder gets the real path from `Engine.verifyTarget(node)`, a read-only recheck
- Ruling: "Add to selection" isn't shown yet: it needs the gallery's `SelectionModel` (Task 33), and
- Ruling: "Frees … if removed" shows only when reclaimable < size, the item can be trashed and it
- Ruling: Open shows for a zoomable block that isn't the current level. Reveal shows for anything
- Ruling: "What's inside" needs at least 2 children (the mockup's `ch.length>1`). "Biggest items"
- Ruling: the items count uses the mockup's `fnum` ("5K items", via `SidebarModel.fileCount`, now
- Ruling: the disk summary bar orders categories by size (as the sidebar does) and leaves out
- Ruling: the overlay panel (window < 1100 pt) is shown by default like the docked one and hides with
- Ruling: the toggle uses `sidebar.right` with "Inspector (⌥⌘I)" as its help text, and its on state
- Ruling: the hover, lock and Esc tests use the model directly. The map wiring (`MapView` sends hover

## task-34-36-report (15)

- Ruling: Space and the other bare keys go through a local NSEvent keyDown monitor (`QuickLookHost`), not a menu
- Ruling: Quick Look items at a level that isn't a gallery are the map's file blocks in reading order (folders are
- Ruling: file paths for the panel are resolved with one `nodePath` call per file of the ≤ 500 window, sequentially
- Ruling: a folder hit's fly-to ends at the level that lists the folder, its block pulsing, not inside it — design
- Ruling: the empty-query suggestion asks `older:1y` with limit 200 and keeps the 4 largest files — Rust orders
- Ruling: while the name index builds, `SearchModel` re-asks every 200 ms (only while its `seq` is current) — the
- Ruling: ⌘K / ⌘F in Task 35 are hidden-button shortcuts in MapArea; Task 36's command table replaces them — the
- Ruling: category hits (no node) fly to the Type root and pulse the category's block (`run(toCategoryView:)`) —
- Ruling: "Exclude from scans" needs `SettingsStore.excludedFolders`, which is Task 39's; a minimal
- Ruling: the "Exclude from scans" Undo extends the existing `InfoToast` with an optional `undo` (5 s, an Undo
- Ruling: "Move to Trash" in the menu and ⌘⌫ are present but greyed (`CommandRouter.unavailable`, and the menu's
- Ruling: Space and Esc are in the table but routed by the window's key monitor (`routedByWindow`), shown in the
- Ruling: ⌘[ ("Back") is a row of the table, moved from the toolbar's back button — the brief's table omits it but
- Ruling: "Show as list" and "Lock Inspector" are offered only for blocks/rows that zoom; "Exclude from scans" only
- Ruling: the menu's items are a pure function of a `Subject` (name, bytes, view, node, safety); MapBlock and

## task-37-39-report (19)

- Ruling: FFI `HistoryEntry` gains `dev`/`inode` (from the core log, which already stores them) — Put back
- Ruling: the freed space flows into Free **in Swift only** (`AppModel.locallyFreed`: the disk card,
- Ruling: the confirmation is an in-window overlay card over a veil (mockup `.csheet` draws it in the page),
- Ruling: toasts have a host (main window / Settings window); one `ToastCenter`, one toast at a time —
- Ruling: a sixth toast kind `.info` (`info.circle`) for notes and failures ("Couldn't find …") — the
- Ruling: "{k} items changed since the scan and were skipped" counts every item not moved (plan refusals,
- Ruling: a volume without a Trash stops the batch; with nothing moved the toast is the brief's
- Ruling: sources are "Disk map", "List", "Gallery" by the style showing; ⌘⌫ trashes the gallery
- Ruling: after a trash/Put back the map re-lays out the same level in place (`MapViewModel.indexChanged`,
- Ruling: Put back refusal order: original path occupied → "Already in its original place"; Trash item
- Ruling: `HistoryModel` isn't `@MainActor` (only `load` is) so the brief's plain `@Test`s compile; days keep
- Ruling: "{n} cleanups" counts trash actions (distinct time + source) not put back, not items — design
- Ruling: byMonth/bySource/freed count bytes not put back (an emptied item still counts as freed) — cost if
- Ruling: the hover box for an emptied item says "Emptied from the Trash. It can't be put back." — the
- Ruling: Open at › Last place restores the last **sidebar item** (disk map or Cleanup history) — the only
- Ruling: Include purgeable off hides Free's purgeable line in the map and inspector (Swift-side); the scan
- Ruling: ⌘, is both the Settings scene's own app-menu item and the Go menu's row (it stays in the table for
- Ruling: the integration test lives in the serialized `WindowRenderTests` suite (still in
- Ruling: `SettingsStore` doesn't ask `SMAppService` at init (`refreshLaunchAtLogin` when Settings opens) —

## task-40-42-report (24)

- Ruling: the state list and scene live in app sources (`Debug/AuditScene.swift`, DEBUG) and `UIAuditTests.states`
- Ruling: the in-app pass runs a separate DEBUG bundle (`build.noindex/Grain-Audit.app`) built by
- Ruling: the map screen's states drive the real `MapArea` through DEBUG `AuditHooks` instead of a copy of its
- Ruling: the window states render the sidebar + detail in an `HStack` (`AuditWindow`) rather than
- Ruling: inspector kinds the fixture can't produce (protected file, managed item, More, macOS volume,
- Ruling: the partial-access state uses a DEBUG `AppModel.auditSetSkipped(_:)` — a real unreadable folder would
- Ruling: pixel checks (sheet margin, Videos padding) run on the Type/Type root at the docked widths (1280, 1600;
- Ruling: the mid-scan test holds a fixture rescan with a forwarding engine (`HeldScanEngine`: the real engine,
- Ruling: map labels drop an optional context line rather than cut it (§28 "no truncation inside blocks") — cost
- Ruling: `UIAuditTests` runs as its own serialized step of `make test-swift` (~4.5 min) — it holds the main
- Ruling: determinism of the offscreen audit (it is in `make test`): a state is audited at rest — the map
- Ruling: the brief's `pixel(at:)` returns `RGBA8` (0–255 ints with `matches(_:within:)`), not `RGBA` — test-only.
- Ruling: `relayout2000ViaFFI` lays out the fixture's 2,000 equal screenshots on a 5,000 × 3,000 canvas — Rust keeps
- Ruling: the UniFFI reader is patched after generation (`scripts/patch-bindings.sh` in `make ffi`) rather than
- Ruling: the memory session's 200,000-row `PagedChildren` comes from a fake level (`longLevel`) — neither the
- Ruling: the gallery holds its app cap of 1,000 cards (`GalleryModel.cap`), and thumbnails are asked for all 2,000
- Ruling: UI memory is read once the footprint is steady (no 2 MB move for 10 s, freed pages handed back with
- Ruling: `GrainPerfReport` is read in Release too (Task 22 had Release read only GrainDataDir/GrainSmoke) — Task 42
- Ruling: the launch ends at the first non-empty frame of the index's map (`MapView`), not the first-scan live map —
- Ruling: the search checks wait for the engine's search index to be `ready` first (it builds in the background
- relayout 9.3 ms miss their budgets (search 0.16 ms, lift 0.7 ms, memory 13 MB pass). Ruling: the budgets are
- Ruling: the sweep fix goes in its own `fix(app)` commit before the brief's docs-only Task 42 commit — the
- Ruling: in-app `launch_ms` was measured here by launching the Release bundle on the real snapshot (read-only,
- Ruling: rows that are partly automated (6, 7) say what passed automatically and keep "pending — human check" for

## fix-batch-1-report (11)

- Ruling: Free and the unread area are inked with `ink2` in both themes — dark `ink3` passes on the bare sheet (4.74) but fails on a hatch line (3.85), and `ink3` itself is pinned by the design doc (§ Colour, "Muted text") — cost if wrong: the hatched labels are a shade darker than the mockup.
- Ruling: item 1's scope is labels drawn on the map's sheet. Muted UI text elsewhere (`ink3`, 4.16:1 on white: inspector headings, ages, the context bar) is untouched, because the design doc pins that value — cost if wrong: one token change (for example `#77746D` ≈ 4.6:1) or per-site `ink2`.
- Ruling: contrast is measured with the label's ink at full strength, as the block check and the mockup's audit do. Secondary lines draw at 60–62 % opacity and measure lower (see Concerns) — cost if wrong: a design change to those opacities.
- Ruling: a word wider than the content drops the label to the next tier the block allows; S only if its line fits whole; XS at worst. No "…" is added — design §28 forbids truncation in blocks, and S's `.end` truncation would cut the number — cost if wrong: a narrow block shows only its size where an ellipsized name might have been preferred.
- Ruling: a break next to punctuation (`com.apple.` / `Safari`, `node_` / `modules`) doesn't count as splitting a word — those are visible boundaries — cost if wrong: such names drop a tier too (`WordBreaks.splits` would also need to check `.byWords` alone).
- Ruling: timing budgets run alone and optimized (`make perf`, release with testability and `DEBUG`), best of 3 — debug timings moved 4→7 ms with machine load even alone, while optimized ones stay at 2.3–3 ms at load 14; the plan's budgets describe the shipped app. About 47 s extra per `make test` after a Swift change — cost if wrong: a slowdown that only shows in debug builds passes. The debug p95 still prints under `FILTER=`.
- Ruling: Reveal checks `FileManager.fileExists` after `node_path` and shows the "Couldn't find" toast when the item is gone. `node_path` itself never touches the disk — cost if wrong: none.
- Ruling: `LISTS_BUDGET` is 64 MiB: about two 200k-entry levels, or hundreds of ordinary ones — cost if wrong: one constant.
- Ruling: the entries cache is counted in the existing `projection_bytes`, not a new `MemoryReport` field — the field already covers "cached lists" — cost if wrong: a new field if the app wants it separately.
- Ruling: the `ld` "search path not found" warnings stay — Swift Build injects them for a CLT-only toolchain, `ld` can't silence them, and the native build system is deprecated — cost if wrong: two noise lines per link. They will go away with Xcode or a Swift Build fix.
- Ruling: `diskutil image create from` is used when available and `hdiutil` otherwise. The DMG is now APFS instead of HFS+ — fine for the macOS 15 minimum — cost if wrong: none for M2's local DMG.

## fix-batch-2-brief (3)

- 1. **Secondary label lines** (context, percent, sub) are drawn at 60–62 % opacity and measure below 4.5:1 (Free's sub line is 2.7:1 in light). Ruling: the spec's ≥ 4.5:1 label rule (spec §UI tests: "block label contrast ≥ 4.5:1") applies to every text line in a block. Keep the secondary lines visually secondary (smaller size or weight, or a solid ink2-like colour chosen per fill) but make each one ≥ 4.5:1 against its fill/sheet in both themes. Extend the contrast tests to cover the secondary lines.
- 2. **Muted `ink3` UI text** outside the map is 4.16:1 in light. Ruling: the spec's accessibility bar beats the design doc's pinned hex. Darken `ink3` in light (and check dark) to the nearest value that reaches ≥ 4.5:1 on every surface it's used on (sheet, sidebar, toolbar, inspector). Update the design doc's token table to match, with a one-line note on why. Add or extend the token contrast test.
- 3. **S-tier truncation** can cut off the size number for a long name. Ruling: the size is never truncated; the name gives way first (shorten or drop the name, per the design doc's tier rules). Add a test with a long name at S tier.

## fix-batch-3-report (6)

- Ruling: a gutter right-click opens the **nearest block's** menu (Free/Unscanned skipped), not the current
- Ruling: Free/Unscanned are skipped when choosing the nearest block (Free itself still gets no menu when
- Ruling: `index_in_level` returns `Option<u32>`, not `u64`, and takes a `RowIndexRequest` record — the
- Ruling: SwiftUI focus (`.focusable()` + `@FocusState` + `onKeyPress`), not an NSView first responder —
- Ruling: the list's pulse is the gallery's `PulseRing` over the Name cell plus the table selection — the
- Ruling: `.focusEffectDisabled()` on the map — the map draws its own accent focus ring on the focused

## fix-batch-4-brief (1)

- 2. **Map's Free block grows after a Trash.** Ruling: the map must agree with the sidebar/inspector — after `record_trashed` the engine's Free grows by the trashed bytes and Unattributed shrinks by the same (never below 0); `record_put_back` reverses it. Do it in Rust (`accounting.container.free` / the root's Free + Unattributed leaves, wherever the map's Free block reads from — find it), with Rust tests (trash → Free +n, Unattributed −n; put back → restored; clamping). Then remove Swift's separate `AppModel.locallyFreed` adjustment if it would now double count — one source of truth (the engine); keep the sidebar/inspector showing the same numbers as before. Update the Rust doc comment on `Content::changed` that said trashed bytes stay Unattributed. A Swift test that after a trash the map's root layout's Free block size grew.

## fix-batch-4-report (8)

- Ruling: the freed bytes are the items' `reclaimable` (what Swift's `locallyFreed` used), keyed by history id,
- Ruling: a Put back of a trash from before the current index changes Free not at all (it was never added);
- Ruling: clamping is at Unattributed ≥ 0 (brief), where Swift clamped at used ≥ 0; with normal accounting the
- Ruling: only items whose node was found in the index count as freed (their bytes left `scanned`, so they are
- Ruling: `record_put_back` rederives (drops projections/caches) even though the refresh right after does it
- Ruling: the fix for the flake is an injectable `Sleeper` (not a clock): what the tests claim is "the timer
- Ruling: `accessAlreadyGrantedWaitsForTheButton` and `snapshotGoesStraightToReadyWithAge` moved to the sleeper
- Ruling: the two "look by eye" render tests in these files (`rendersTheToastAndTheConfirmation`,

## leftovers-report (6)

- Ruling: bug 9's rule is a new public `safety::protects_only_itself` beside `is_protected`, defined as "an exact
- Ruling: the per-index work moves to load/change time (`lens::warm` in `install` and `after_change`) instead of
- Ruling: `Projection` changed type (per-folder sums + `get(index, id)` instead of `Vec<u64>` by node id) —
- Ruling: `FileTable` adds ~33 MB to the engine on the real snapshot (13 B per file, 8 per folder), counted in
- Ruling: `warm_safety` runs on scoped threads with the caller's QoS, not rayon — rayon's pool is busy with the
- Ruling: the "generated large tree" check is a Rust release test in `make perf`, not a Swift `PerfBudgetTests`

## hand-check-fix-report (9)

- Ruling: bug 1's click → focus step is fixed by Apple's documented `.edit` interaction, not reproduced
- Ruling: bug 7 shows bytes, not a percentage, on a first scan — there is no per-category whole to divide
- Ruling: bug 9's exact-place rule lives in `ffi/src/checked.rs`, mirroring the core's list of exact
- Ruling: bug 9 keeps "protected" as the tag and keeps refusing to trash the folder itself; only the claim
- Ruling: bug 10's threshold is 2:1 against the sidebar and sheet, not WCAG 1.4.11's 3:1 — the bar is
- Ruling: bug 3 counts virtual rows' items from cached details in the ffi rather than adding per-category
- Ruling: bug 11 fixes the measurements (relayout vs level load; ui_bytes once settled), not the cold
- Ruling: bug 11's `ui_bytes` keeps `memory_report`'s capacity-based engine figure (understating the UI
- Ruling: bug 12 restores the selection by name within the first page (500 rows) — names are unique within

## final-review (10)

- | Ruling: RESCAN_NEEDED matched by text → typed | Done (`FfiError::RescanNeeded`); the same pattern remains for "index is full" (Minor 3) | No |
- | Ruling: [GUI] steps deferred to human | Reasonable, but it makes I5 a merge gate | **Yes (I5)** |
- | Ruling: the map's Free grows after Trash (in Rust) | Implemented consistently; but History's "Freed" uses another number (Minor 1) | No |
- | Ruling: ld warnings stay | Accepted | No |
- | Ruling: ink3 / secondary text ≥ 4.5:1 beats the design hex | Accepted (spec wins) | No |
- | Ruling: S-tier never truncates the size | Accepted | No |
- | Ruling: leaf click locks the inspector, folder click zooms; Lock Inspector in the menu | Accepted | No |
- | Ruling: folder fly-to lands at the parent with a pulse | Accepted | No |
- | Ruling: gutter right-click → nearest block | Accepted | No |
- | Ruling: perf budgets held optimized (`make perf`), not debug | Accepted | No |

## final-fix-report (6)

- **Ruling:** the ⌘⌫ gate also applies to clicking Go › Move to Trash.
- **Ruling:** the main window counts as "focused" when it is key, no text is being edited, no palette or sheet is up, and (for the map's own target) the map has SwiftUI focus.
- **Ruling:** the list's selected folder row is a ⌘⌫ target, not only file rows.
- **Ruling:** a whole-folder refresh caps at 100,000 files and answers `RescanNeeded` above that.
- **Ruling:** I removed my own integration test of the "counted once in the Trash" case and kept the unit test.
- **Ruling:** `a_put_back_during_a_rescan_is_in_the_new_index_once` doesn't compare Free.

## focus-banner-report (6)

- Ruling: GUI fixture run used a DEBUG bundle (Grain-Audit.app) — the release Grain.app ignores -GrainFixture — cost if wrong: small; the focus code is the same in both configurations, and the real-disk release run exercised the same build path.
- Ruling: rescanned the real disk with ⌘R to see the post-scan banner state — skipped isn't persisted, so a snapshot launch can't show it; the scan is read-only — cost if wrong: Grain's own snapshot was replaced by a fresh one.
- Ruling: note wording "N folders weren't scanned: macOS doesn't let apps read them" rather than "system folders can't be read by any app" — skipped folders may include other users' homes, which aren't system folders, and "any app" overclaims for root tools — cost if wrong: copy tweak only.
- Ruling: CLI keeps the old "Couldn't read N folders. Grant Full Disk Access…" line verbatim (including "1 folders") when access is missing — minimal churn — cost if wrong: grammar nit.
- Ruling: `accessMissing` is sampled once when the scan finishes, not live — keeps the computed property pure — cost if wrong: granting FDA after a scan leaves the banner until the next scan, which is right anyway, since the skipped folders are only read on a rescan.
- Ruling: no automated test of the click itself — a synthetic mouse event sent to an offscreen window in the inactive test process doesn't reach SwiftUI's tap gesture (tried, failed, as the earlier agent noted) — covered by the GUI run instead.

## disk-ring-report (6)

- Ruling: Unattributed is an arc in the whole-disk ring (the bar left it out) — the ring's arcs are shares
- Ruling: the whole-disk summary uses the 140 pt donut, not the scan's 200 pt ring, so the scan → rest
- Ruling: "What's inside" centre shows the part count, not the size — the size is the hero number right
- Ruling: the "What's inside" legend replaces the old 4 rows (their folder context line is dropped) — the
- Ruling: purgeable is not shown — the old summary didn't show it and it is unclear whether it sits in free
- Ruling: the legend is hidden from accessibility; the ring's single element carries the numbers — avoids

## final-fix-2-report (1)

- **Ruling: the confirmation sheet shows the real size.**

## gui-pass-3-report (8)

- Ruling: Unattributed's name is fixed by a general M-tier rule (a name wider than the block shrinks to fit, down to 10 pt), not a special case — the brief says "same label fitting rules", and under the old rules any one-word name wider than about 66 pt ("Applications", "CoreSimulator") lost its name in a 90 pt block too — cost if wrong: M-tier names in narrow blocks can draw at 10–11.75 pt instead of 12 pt. A design pass might prefer a different floor (`mTitleMinPoints`) or tighter padding.
- Ruling: drillability goes through a new FFI field, `MapBlock.has_children`, shared with `ChildRow`'s computation, instead of Swift checking the category or zeroing `view` — the block still needs its view for the inspector, and the engine is the one that knows a level is empty — cost if wrong: one more record field (the generated bindings and the test constructors changed); empty folders stop zooming too (they show nothing), and right-click Open on one opens it in Finder.
- Ruling: Unattributed keeps `Safety::Managed` in the filter (`view_safety`) and on `MapBlock.safety` / `ChildRow.safety`. Only the inspector drops the tag, through core `Detail.safety = None` and a Swift header rule keyed on the Unattributed category — changing the filter level would move Unattributed out of "hide protected" and change the safety colour mode, which the brief didn't ask for — cost if wrong: the list's safety column and the Safety colour mode still treat Unattributed as "macOS manages". A follow-up could give it a level of its own.
- Ruling: "App" for every `Owner::App`, including the "macOS services" group, and the Swift header doesn't predict it — the same view stands at Type › Apps and at the App root, so Rust can't tell them apart, and Swift can't tell an app block from the Apps category block without more FFI data — cost if wrong: until a detail is cached (the 12 largest blocks are prefetched), an app block's subtitle shows "Apps" (Type › Apps) or "Category" (App root) for a few milliseconds, then "App".
- Ruling: app names stay the bundle's file stem; the brief's CFBundleDisplayName-first order is not adopted — Finder shows the file name (VS Code is "Visual Studio Code" in Finder, while both its plist keys say "Code"; WhatsApp's display name starts with an invisible U+200E), and MATLAB's plist has neither key, so the brief's order would also give "MATLAB_R2026b" — cost if wrong: none for MATLAB; an app whose file name differs from what the user expects keeps its file name, as in Finder.
- Ruling: the Unattributed line text lives twice, in Rust (`map::UNATTRIBUTED_LINE`) and Swift (`DetailHeader.unattributedLine`, for the header before the detail and for AuditScene) — the header needs it with no engine call, and the existing pattern (AuditScene's "engine's own wording") already copies strings — cost if wrong: if someone edits one copy and not the other, the text changes when the detail arrives. Each copy has a test that checks its prefix.
- Ruling: Unattributed's percentage line drops "· 0 items" — no file accounts for that space, so a count of 0 reads as a fact about nothing — cost if wrong: a small, deliberate difference from the macOS volume and swap leaves, which still say "0 items".
- Ruling: a double-click on a block that doesn't zoom keeps the lock its first click made, instead of the second click unlocking — the brief says a double-click should select it — cost if wrong: none known. Files still Quick Look on a double-click.

## ui-polish-report (13)

- Ruling: map names that don't fit end in "…" at the tier's size, replacing pass 3's shrink-to-fit — the brief asks for one label rule per tier, consistent sizes, tail truncation, and never a split word — cost if wrong: "Unattributed" in the narrowest (90 pt) block reads "Unattrib…" (whole in the tooltip, inspector and VoiceOver). Pass 3 showed it whole at 10.25 pt. Design §28's "no truncation inside blocks" is overridden.
- Ruling: at most 2 name lines at every tier (L used to allow 3, and M allowed 3 when taller than 66 pt) — the brief's rule — cost if wrong: tall narrow blocks cut a long name that 3 lines would have shown.
- Ruling: the M tier starts at h ≥ 54 pt and area > 4,800 (was h > 48, area > 6,000) — design §26 says every block (min 90 × 56) must fit a label, and the old area rule gave that block only its size — cost if wrong: more blocks carry a name and size; the 2,000-block render is a bit busier (it passed its 6 ms budget alone at 5.6 ms).
- Ruling: Free's notes are "available" and "+3.7 GB purgeable", shown whole or dropped, and joined on wide blocks; "available" is kept rather than the brief's example "free" — it matches the mockup's XL wording and doesn't repeat the "Free" heading — cost if wrong: one word.
- Ruling: purgeable moved into the disk summary's free line, and unattributed onto a second line — the brief allows dropping the note in the block "/ show it in the inspector"; the summary didn't show purgeable anywhere — cost if wrong: the summary has one more line.
- Ruling: legend names are 1 line, tail-truncated, not "2 lines at word boundaries" — SwiftUI can't stop a 2-line `Text` from splitting a long single word, and measuring per name needs the column width — cost if wrong: "Visual Studio C…" in a 300 pt inspector where two lines would have shown it whole.
- Ruling: the donut lays out at its drawn size (122 pt, `Ring.Style.frame`) while still drawing the 140 pt style's ring — the 140 pt box had 9 pt of empty margin on each side, which the legend needed — cost if wrong: the ring sits 18 pt narrower in layout than the mockup's box; it looks the same.
- Ruling: biggest items truncate (name at the tail, path in the middle), as the brief says, over design §28's "inspector rows wrap instead of using …" — the user's complaint was the wrapping — cost if wrong: long names need the tooltip.
- Ruling: Unattributed has no safety level, so "Hide items macOS protects or manages" no longer hides it — the brief calls counting it as managed in the filter untrue — cost if wrong: with that toggle on, Unattributed (which can't be trashed) stays visible.
- Ruling: `fixed_path` is on `MapBlock` only, not `ChildRow` — the brief names the app block; list rows go through the same detail fetch — cost if wrong: in the list, an app row's subtitle can still read "Apps" for a moment before "App".
- Ruling: the probe's word check needs `.font` applied after `.auditText()` (the environment's font); every call site already does this — the reflected `Text` doesn't expose its own font modifiers — cost if wrong: a future `Text(x).font(f).auditText()` would be measured in the body font (a false positive or a miss), as documented on the overload.
- Ruling: the history row's "Emptied from the Trash" became "Emptied" with the full text as a tooltip — it wrapped in its fixed 96 pt column, which keeps the sizes aligned — cost if wrong: less explicit wording at a glance.
- Ruling: the overlay inspector is made opaque (tint over sheet), but the confirm sheet, toasts and search palette are left as they are — those have `.regularMaterial` behind them, so the see-through look is only an offscreen artifact — cost if wrong: none expected; the controller's real-disk check will show it.

## text-nits-report (10)

- Ruling: a word too wide for its block first drops the side padding to 6 pt, then the name drops 1 pt, and then "…" — the brief asks for a defined fallback, not ad-hoc shrinking, and one general rule for single long words; one padding step and one size step cover "Unattributed", "Applications" and "CoreSimulator" in a 90 pt block — cost if wrong: these blocks sit 6 pt from their edge, unlike their 12 pt neighbours, and "CoreSimulator" is 11 pt beside 12 pt names.
- Ruling: the fallback also applies at L and XL, not only M — the brief asks for a general rule, and narrow L blocks (101 pt) cut "CoreSimulator" the same way — cost if wrong: a rare tall, narrow L block shows a 12 pt name.
- Ruling: the fallback measures words split at white space only, not at the "/" and "-" break points — this is conservative: it can trigger the 6 pt padding when CoreText could have broken the word, but it never misses a real overflow — cost if wrong: an occasional block takes the 6 pt inset when it didn't need to.
- Ruling: the S tier is left alone — it is one "{name}  {size}" line where the name is meant to give way first (ui-polish ruling) — cost if wrong: S blocks still cut long names.
- Ruling: the 300 pt inspector uses a smaller donut (radius 50, stroke 12, 112 pt) with a 12 pt gap, chosen by `ViewThatFits`; the mockup's 140 pt donut stays where the legend keeps 124 pt — the brief's first suggestion; it gives names 110 pt, enough for about 16 characters ("Logic Pro Sounds", and even "Visual Studio Code") — cost if wrong: the ring is a little smaller than the mockup at the default window size.
- Ruling: the compact ring draws arcs made for the regular style, so its gaps are 1.85 pt instead of 2 — this avoids passing the style through the summary and detail models — cost if wrong: an invisible gap difference.
- Ruling: the donut test now allows the legend to overhang the ring by up to 16 pt above and below (it was 12) — four legend rows (142 pt) are taller than the compact ring (112 pt); the pair is still centred — cost if wrong: the legend reaches a little further past the ring.
- Ruling: Rust `fmt_bytes` changes too, not only Swift — `ByteFormat` is documented to mirror it exactly, and the inspector's "safe to remove" line comes from Rust — cost if wrong: CLI output for sizes under 1 MB changes from "0 MB" to "12 KB" or "Zero KB" (no CLI test pinned "0 MB").
- Ruling: below 1 MB, sizes show whole KB, "N bytes" below 1 KB and "Zero KB" for 0, as Finder does; in binary mode, "Zero KiB" and KiB — the brief's wording; binary mode has no Finder equivalent, so it follows its own units — cost if wrong: one word in binary mode.
- Ruling: 500 KB to 999 KB now shows as KB, where it used to round to "1 MB" — the brief says sizes under 1 MB show their real value — cost if wrong: none expected.
