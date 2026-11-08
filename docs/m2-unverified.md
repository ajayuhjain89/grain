# Milestone 2 (Rust half): steps not verified on Linux

Steps from Tasks 2–20 of the M2 plan that couldn't run in the Linux cloud
session, with the exact command to run on the Mac. The Mac runs
`cargo test --workspace --all-features` before building on this branch anyway;
the items below are the ones that need more than that, or whose Linux run
proves less than it seems to.

Every macOS `cfg` path was compile-checked on Linux with
`cargo check` and `cargo clippy -D warnings` for `aarch64-apple-darwin` and
`x86_64-apple-darwin`, but never executed.

## Always

- Full suite on macOS, as a normal user: `cargo test --workspace --all-features`
- Clippy and fmt on macOS: `cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo fmt --all --check`


## Task 2

`HARDLINKED` comes from getattrlistbulk's link count and `root_dev` from
`MetadataExt::dev`; on Linux both come from the `std::fs` fallback.

- On APFS: `cargo test -p grain-core --features testkit --test scan_integration`.
  Expect `scan_records_root_dev` and `hardlinked_flag_on_every_link` to pass.

## Task 3

- The directory `sync_all` after the rename is `F_FULLFSYNC` on a folder fd on macOS, never run here.
  Run `cargo test -p grain-core snapshot -- --nocapture`. Expect every snapshot test to pass (none
  reports ENOTSUP from the folder sync); time `concurrent_saves_to_one_path_all_succeed` (40 full syncs),
  which should stay within a few seconds.
- Final review fix (M1): stale temp files are found with `kill(pid, 0)`; the same run covers
  `stale_temp_files_of_dead_saves_are_removed` on macOS.

## Task 5

`replace_children` compares `fresh.root_path()` with the node's path byte for byte, and `fresh` comes
from a scan, whose root is `fs::canonicalize`d. On macOS that form differs from the user's: `/var` →
`/private/var`, firmlinks (`/Users/...` vs `/System/Volumes/Data/Users/...`), and case on a
case-insensitive APFS volume.

- `cargo test -p grain-core --features testkit replace_children` (includes the final review's
  `replace_children_takes_the_folders_new_identity` and `replace_children_refuses_another_device`),
  and `cargo test -p grain-core --features testkit refresh_inside_a_package`.
  Expect all to pass; the fixture lives under `$TMPDIR` (`/var/folders/...` → `/private/var/...`).
- Task 20's `refresh_folder` must pass the index's real-path form (the scan root's canonical prefix plus
  the stored names), not a path the user typed; check it there.

## Task 6

- `Derived::build` at 2.66M nodes: the doc says about 20 ms on the Mac; Linux measured 61 ms (random
  parents). Time it on a real scan of the Data volume (a throwaway timing around `Derived::build` after
  `grain scan`, or Task 18's `load_snapshot` once it exists). Expect tens of milliseconds.

## Task 7

`recheck` is tested on Linux only (ext4/tmpfs, `dev_t` = `u64`).

- `cargo test -p grain-core --features testkit recheck`. Expect all to pass: this checks the `st_dev`
  round trip (`dev_t` is `i32` on macOS; `walk.rs` records `meta.dev() as i32`, `safety.rs` compares
  `st_dev as u64 as i32`). If every recheck reads `Changed`, the two truncations disagree.
- The no-follow walk on the real tree (no CLI command rechecks; run it through Task 20's
  `verify_target` once it exists, or a throwaway test that scans and calls `safety::recheck`): an index
  of the Data volume, recheck a file under `/System/Volumes/Data/Users/<me>/…`, and one under a
  TCC-protected folder (`~/Library/Mail`) without Full Disk Access. Expect Ok, and `PermissionDenied`
  for the TCC folder.
- An index rooted at `/`: the firmlinked `/Users` is on the Data volume, another device than `/`, so
  expect every recheck below `/Users` to be `Changed` (the app scans the Data volume, not `/`).
- Dataless ancestor (final review I2). The walk now `fstatat`s every folder before opening it and
  refuses one with `SF_DATALESS` (`Changed`), and `recheck` turns dataless materialization off first.
  On Linux only the plumbing is tested, through a test hook (`recheck_refuses_a_dataless_ancestor_or_target`).
  On the Mac:
  1. An evicted file: in iCloud Drive make `grain-evict/f.bin`, let it upload, run
     `brctl evict ~/Library/Mobile\ Documents/com~apple~CloudDocs/grain-evict/f.bin`, check
     `ls -lO` shows `dataless`, then
     `GRAIN_EVICTED_FILE=~/Library/Mobile\ Documents/com~apple~CloudDocs/grain-evict/f.bin cargo test -p grain-core --features testkit recheck_refuses_an_evicted_file -- --ignored`.
     Expect it to pass (the recheck is `Changed` and the file is still dataless afterwards).
  2. A dataless ancestor, by hand: scan `grain-evict` while it is downloaded, keep the index (a
     throwaway test or Task 20's app), `brctl evict` the folder `grain-evict/sub`, then recheck a file
     in `sub`.
     Expect `Changed` and no download (`brctl log --wait --shorten` shows no materialization; `ls -lO`
     still shows `dataless`).

## Task 8

- `cargo test -p grain-core --features testkit hardlinked_files_reclaim_nothing`. Expect it to pass:
  the APFS private size of a hard-linked file must behave as on Linux (the scan reports it, and
  `reclaimable` leaves it out).

## Task 9

`run_with_timeout` itself is tested on Linux (`/bin/sleep`, `/bin/sh`, `/bin/echo`);
the real `diskutil` and `tmutil` calls routed through it are not.

- The live accounting tests: `cargo test -p grain-core accounting -- --ignored --nocapture`
  (`live_read_container_has_data_volume`, `live_accounting_of_home_library`; the second scans `~/Library`).
  Expect both to pass and print the container, the booted Data/System volumes and the snapshot list as in M1.
- The CLI end to end: `cargo run --release -p grain-cli -- accounting` and `... -- accounting --json`.
  Expect the same totals as before the change.
- Timing: each `diskutil` call (`apfs list`, `info`, `apfs listVolumeGroups`) and `tmutil listlocalsnapshots /`
  normally takes well under 1 s; `read_container` makes three `diskutil` calls in turn. A hung tool now ends
  its call after 10 s (`DISKUTIL_TIMEOUT`, `TMUTIL_TIMEOUT`), so accounting's worst case is about 40 s,
  not forever. With `time`, the CLI run should take about as long as before (a second or two plus the scan).
- With an external disk attached and asleep, time `diskutil apfs list -plist`
  (`time /usr/sbin/diskutil apfs list -plist > /dev/null`). It must stay well under the 10 s
  `DISKUTIL_TIMEOUT`, or accounting fails on a normal Mac.
- Final review fix (M7): the drains get `max(rest of the timeout, 250 ms)` after the child exits;
  `cargo test -p grain-core accounting` runs `output_finished_just_after_the_deadline_is_kept` and
  `grandchild_holding_a_pipe_times_out` with `/bin/sh` on macOS.

## Task 11

The bounded build's peak and its 5M time were measured on the 4-thread Linux container only.

- Peak on the Mac's core count: `cargo test --release -p grain-core --test search_peak -- --nocapture`.
  Expect both tests to pass and `build peak … : ~2.05x` (≤ 2.5x). The chunk phase doesn't depend on the
  core count (2 chunks in flight); the group phase holds one group per thread in flight, so a 10–12 thread
  Mac may read a little higher.
- 5M build time: `cargo test --release -p grain-core --features testkit search -- --ignored --nocapture`.
  Expect `search index built in` ≤ 2 s (M1's Mac figure was 1.05 s; on Linux the bounded build is about
  1.18× the old one, so roughly 1.2–1.3 s), and the query classes under 16 ms as before.

## Task 12

- `cargo build --release -p grain-cli`, then `sudo ./target/release/grain scan` (the whole Data volume,
  the only scan that saves a snapshot). Expect the warning "running as root under sudo; the snapshot is
  not saved …" and no root-owned file in `~/Library/Application Support/Grain/snapshots`.
- Then `./target/release/grain scan` as yourself, and `sudo ./target/release/grain categories`: expect
  "Using the snapshot from …", i.e. your own snapshot (`SUDO_USER`'s home through `getpwnam`), not root's.
- Final review fix (item 4): `load_classified` always re-derives safety levels. With a snapshot saved by
  the CLI, the app (Task 18's `load_snapshot`) must show its own bundle as Protected, not the CLI binary.

## Task 13

- O_APPEND atomicity between two processes (the test uses threads): run
  `cargo test -p grain-core actions -- --nocapture` on APFS; once Task 20's trash path exists, trash from
  the app and a second process into one `history.jsonl` at once. Expect every line whole.
- `sync_data` is `F_FULLFSYNC` on macOS, so `two_writers_never_interleave` does 1,000 full syncs: time
  it in the same run (`cargo test -p grain-core two_writers -- --nocapture`); it should finish in seconds,
  not minutes.

## Task 19

- Real snapshot timings (this Mac's `grain scan` snapshot, copied, never touched):
  `cargo test --release -p grain-ffi --features test-hooks --test real_disk -- --ignored --nocapture`.
  Recorded 2026-10-31 in `docs/m2-rust-notes.md` § Task 19; re-run after any lens change.
- A whole-volume scan through the FFI (`start_scan` with `root: None` outside fixture mode) saves the
  snapshot after `on_finished`; it is only exercised by the app (Task 24 onward). Expect
  `ScanSummary.snapshot_saved == true` and a fresh file in `~/Library/Application Support/Grain/snapshots`.

## Task 20

- `refresh_folder` on the Data volume: the scan root is the index's own path form
  (`/System/Volumes/Data/Users/…`), which `replace_children` compares byte for byte with the scan's
  canonicalized root. Only the fixture (no firmlinks) is tested. In the app, trash a file under `~`, Put it
  back, and expect the refresh to succeed (not `Changed`) and the file to reappear in the map.
- The debounced (10 s) snapshot save after a trash or a refresh runs only outside fixture mode: trash a
  file in the app, wait 10 s, and expect the snapshot's mtime to move; relaunch and expect the file gone
  from the map.

## Task 25

Full Disk Access detection is tested with a fake probe (`LaunchFlowTests`): a grant turns the
phase to `.scanning(firstScan: true)` within 2.5 s. The built app was launched with an empty
`GrainDataDir` and shows onboarding (its window's accessibility tree has the note and both buttons);
`build.noindex/renders/onboarding-{light,dark}.png` are offscreen renders of the screen. The real
TCC grant was not exercised.

1. `make app`, and make sure Grain is **not** in System Settings › Privacy & Security › Full Disk
   Access (remove it with "−" if a previous build is listed).
2. `open -n build.noindex/Grain.app --args -GrainDataDir "$(mktemp -d)"`. Expect the onboarding screen:
   the empty outline, "Scan Macintosh HD", the Full Disk Access note and "Open Settings".
3. Click "Open Settings". Expect System Settings to open at Full Disk Access.
4. Add `build.noindex/Grain.app` with "+" (or switch it on). Expect the scan to start by itself
   within about 2 s, without clicking anything (the window leaves onboarding).
5. Ad-hoc signatures change on every build, so after a rebuild the grant may have to be removed and
   given again before repeating step 4.
6. Partial access: without Full Disk Access, click "Scan Macintosh HD" and let the scan finish.
   Expect the banner "Some folders couldn't be read. Grant Full Disk Access" above the map area,
   whose "Open Settings" button opens the same pane.
7. Snapshot age: with a snapshot older than an hour (scan, quit, wait over an hour, or relaunch the
   next day), expect "Last scanned {n} hours/days ago" with a "Rescan" link at the top of the map area.

## Task 27

The renderer is tested offscreen: `MapRendererTests` draws the mockup's root (laid out by the real
`Engine.liveLayout`) and the fixture's real root (FixtureBuilder, real engine scan) into flipped
bitmaps, and the mockup through the SwiftUI `MapCanvas` in an `NSHostingView`, light and dark, to
`build.noindex/renders/map-{mockup,fixture,canvas}-{light,dark}.png`. Those were looked at by eye:
no overlapping or clipped labels, legible ink in both themes, 8 pt gutters, Free hatched, the hover
arrow and focus ring where expected. The map isn't in the window until Task 28; its by-eye checks
(sharpness on a Retina screen, VoiceOver) are listed there.

Finding: CoreGraphics on this macOS (27 beta) mixes antialiasing coverage between bitmap contexts
that rasterize at the same time on different threads: plain AA fills on one thread tint the edges
of plain fills or strokes on another (11–15k off-colour pixels in 60 frames; none with AA off on
the other thread). `MapRenderer.draw` therefore takes a process-wide lock
(`concurrentDrawsDoNotMixColours` pins it). Other offscreen renders in the test process (SwiftUI
views via `NSHostingView`) are not covered by that lock; a pixel-exact check there (Task 40) may
see stray edge pixels when it runs beside another test that draws.

- To confirm on a release OS: `make test-swift FILTER=concurrentDrawsDoNotMixColours` with the
  `drawLock` lines in `MapRenderer.draw` commented out. Expect it to fail on the beta; if it
  passes on a release macOS, the lock can stay (it is free on the main thread) but the note can go.

## Task 28

Tested headlessly: `MapViewModelTests`/`MapAnimatorTests` drive the model against `FakeEngine` and the
real engine, and evaluate the animator at chosen times. `rendersTheToolbarAndAZoom` writes
`build.noindex/renders/toolbar-{root,level}-{light,dark}.png`, `arrange-menu-{light,dark}.png` and five
frames of a real zoom into the fixture's Videos (`zoom-{0..4}-{ms}ms.png`: lift, growth, reveal,
settled), all looked at by eye. `make app` builds; the bundle launched with `-GrainFixture` ran with no
errors. What needs a person at the screen:

1. `make app && open -n build.noindex/Grain.app --args -GrainFixture "$(mktemp -d)/fx" -GrainDataDir "$(mktemp -d)"`.
   After the fixture scan, expect the Type root map under a toolbar with "Macintosh HD", the centred
   "Type · App · Age" control and "Colour: Type ⌄". Blocks look sharp on a Retina screen.
2. Move the pointer over the blocks: the block under it brightens slightly and an ↗ appears bottom-right
   on large blocks, with no lag. Free shows no arrow.
3. Click Videos: it lifts (a slight rise and shadow), grows to fill the canvas while the others fade and
   drift away, then the children fade and scale in, one after another. It should feel smooth (60 fps on
   ProMotion: 120) with no flicker, and the crumb becomes "Macintosh HD › Videos".
4. ⌘[ (or Esc, or the back button, or clicking "Macintosh HD"): the canvas shrinks back into the Videos
   block at exactly its old place while the root fades in. Back is dimmed at the root.
5. Switch Type → App → Age: Free (the only block shared between lenses) slides; the others crossfade.
   The colour menu goes back to Type. The lens control disappears inside a level.
6. "Colour: Type ⌄": the menu lists Type / Age / Safety with their one-line explanations and the
   footer; choosing Age or Safety recolours the blocks in place. In the Age lens the root is always in
   age colours.
7. Resize the window: the map re-lays out once the resize pauses (blocks spring to their new rects).
8. System Settings › Accessibility › Display › Reduce motion on (or `--args -GrainReduceMotion YES`):
   zooming, back and lens changes become a short crossfade with no movement or scaling.
9. VoiceOver (⌘F5): moving into the map reads each block as "Videos, … gigabytes, … percent of disk,
   button"; Free reads "Free space, …". VO-Space on a block zooms into it.
10. During a rescan (⌘R is Task 36; use the sidebar's Rescan), the toolbar's bottom edge shows a thin
    grey progress line that grows.

## Task 29

Tested headlessly: `ScanAnimationTests` drives `ScanAnimationModel` at chosen times (fractions with and
without a snapshot, the settle, the count-up, the 150 ms timer, the ring's arcs, the first-scan click)
and the finish morph through `MapViewModel.seed`. `rendersTheScanKeyFrames` writes
`build.noindex/renders/scan-{1-grow,2-mid,3-late,4-settle}-{light,dark}.png` (the live map through the
real `Engine.liveLayout`), `scan-view-{outline,blocks}-{light,dark}.png` (the SwiftUI map with the
outline and the counter) and `scan-inspector-{light,dark}.png`, all looked at by eye. What needs a
person at the screen (the feel of the motion):

1. First scan: `make app && open -n build.noindex/Grain.app --args -GrainFixture "$(mktemp -d)/fx"
   -GrainDataDir "$(mktemp -d)"` (the fixture scan is short; for a longer look, run the real first scan
   with an empty `-GrainDataDir` and Full Disk Access). Expect, before any bytes, one empty rounded
   outline filling the canvas with the file counter in its centre ("{n} files" large, "{GB} read"
   small and grey), and the right panel's ring.
2. As bytes arrive, the category blocks scale up out of the outline while the hatched "Scanning… not
   yet read" strip shrinks from the full outline to the right edge. Every 150 ms the blocks spring to
   their new rects: it should read as steady growth, never a jump or a flicker, and the numbers in the
   blocks, the counter and the ring centre should count up smoothly with steady (tabular) digits.
3. A block still being read shows a faint line along its bottom edge in its own ink colour, as wide
   as its progress. When a category finishes, the line goes and the block gives one small (2 %)
   "settle" pulse, once. Nothing blinks or sweeps.
4. Click a block mid-scan: no zoom; a toast at the bottom says "Grain can open this when the scan
   finishes" and leaves after about 2.6 s.
5. On finish: the counter fades out (about 0.3 s), the blocks spring to the final map, the strip fades
   and Free draws in last, the toolbar's grey progress line fades out over half a second.
6. The right panel during a scan: "Reading the whole disk", the ring (arcs per category, filling with
   a soft spring, never jumping), "{GB} of {capacity} read" in its centre, "{files} files · {done} of
   {total} categories", the folder being read cut from the left so its name stays visible, and the
   categories list (rows not started dimmed, "{pct}%" while reading, the size once done).
7. Rescan (sidebar Rescan): the map stays on the last scan and still zooms; the context bar reads
   "Showing the last scan until this one finishes"; the sidebar bar fills by category without the
   segments trading places, and its subtitle reads "Scanning · {pct}%".
8. Reduce Motion (System Settings › Accessibility › Display, or `--args -GrainReduceMotion YES`): the
   blocks take their new rects at once each tick (new ones crossfade in 150 ms), no settle pulse, no
   bottom line, numbers jump to their values, the ring's arcs don't spring.

## Task 30

Tested headlessly: `InspectorModelTests` covers the disk summary's rows and bar, the synchronous
header with the detail filling in from the engine (off the main thread, cached, prefetched one at a
time), the protected detail without "Modified", the empty state hiding the panel and toggle, the width
breakpoints and the click lock with Esc. `rendersTheInspector` writes
`build.noindex/renders/inspector-{summary,detail,header,protected}-{light,dark}.png`, looked at by eye.
What needs a person at the screen:

1. `make app && open -n build.noindex/Grain.app --args -GrainFixture "$(mktemp -d)/fx" -GrainDataDir
   "$(mktemp -d)"`. During the scan the right panel shows the ring; when it finishes, the disk summary
   slides in from the right: "{disk} · whole disk", the used size, "used of … · … free", the bar with
   free space hatched, "Every byte accounted for · … unattributed" with a green check, and "How System
   Settings sees it" (macOS, System Data, Your files and apps).
2. Move the pointer over blocks: the panel switches at once to each block's name, icon tile, size and
   "{pct}% of disk"; within a moment the items count, safety tag and line, "What's inside", "Biggest
   items" and "Modified" fill in without the panel jumping about. Crossing the gaps between blocks
   keeps the last block; leaving the map shows the disk summary (or, inside a level, that level).
3. Zoom into Videos: the panel shows Videos at rest, and its children on hover. Open (on a hovered
   child's detail) zooms into it.
4. A file block (inside a folder of files): a click locks the panel to it (hovering others doesn't
   change it); Esc releases it (and only a second Esc goes back up); clicking it again releases it.
5. Reveal in Finder on an item opens a Finder window with it selected, and a toast says "Revealed
   {name} in Finder". Categories have no Reveal (they aren't one folder).
6. The toolbar's inspector button (⌥⌘I, right end, accent-tinted while shown) hides and shows the
   panel with a short spring; the map re-lays out to the new width.
7. Window widths: drag the window to about 1600 pt wide (panel 340 pt), 1280 (300 pt), then under
   1100: the panel floats over the map's right edge on the popover background with a soft shadow, and
   the map keeps its full width.
8. A protected item (the fixture's Photos library): lock icon, "protected" tag, no "Modified".
9. Dark mode and a theme switch with the panel open: every colour follows (Task 40 audits this).

## Fix batch 1

By eye, with the app launched as in Task 28 step 1 (fixture) or on the real disk, light and dark:

1. Free and "Scanning… not yet read" labels are `ink2` now (darker than before in light, a little
   lighter in dark) and read clearly over the hatching. Renders: `build.noindex/renders/map-mockup-*.png`,
   `scan-*-*.png`.
2. Narrow blocks never split a word across lines ("Develop" / "er"). A block too narrow for its name
   shows a smaller tier, down to the size alone (`scan-1-grow-*.png`: the 74 pt Developer block shows
   "19 GB"); the name is in the inspector and the VoiceOver label.
3. Reveal in Finder still selects the item; after deleting the item in Finder, Reveal shows "Couldn't
   find {name}. It may have changed since the scan." (it now reads the path from the index with
   `Engine.nodePath` and checks the item exists).
4. `make dmg`: the DMG is built with `diskutil image create from` on macOS 26+ (APFS, UDZO); it mounts
   with Grain.app and the Applications link (checked by script; drag-install by hand).

## Fix batch 2

By eye, with the app launched as in Task 28 step 1 (fixture) or on the real disk, light and dark:

1. Secondary block lines (a category's "{n}% of disk", a folder's context line, Free's "available ·
   +21 GB purgeable") are still visibly lighter and smaller than the name and the size, but solid
   enough to read (each ≥ 4.5:1, `secondaryLinesMeet4_5OnEveryFill`). Renders:
   `build.noindex/renders/map-{mockup,states}-{light,dark}.png`.
2. Muted text (sidebar section headers, the context line, inspector headings, "⌥⌘F clears") is a
   little darker in light (`#6A6862`) and a touch lighter in dark (`#94918A`), and still reads as
   muted next to `ink2` text.
3. A short, wide block whose name doesn't fit beside its size ("Application Support  31 GB" in a
   ~120 pt block) shows the size alone, never a cut-off size.

## Task 31

Tested headlessly: `FilterModelTests` (choices to `FilterSpec`, chips and count, clear, per-kind memory
in UserDefaults, the kind following zooms, and the real engine's map keeping every rect while only
`matches` changes). `rendersTheFilterUI` writes `build.noindex/renders/filter-{toolbar,popover,map}-
{light,dark}.png`, looked at by eye. What needs a person at the screen (app launched as in Task 28):

1. The filter button (right of "Colour: Type") opens the popover under it. Picking "1 GB" dims every
   smaller block to 18 % in place (nothing moves); the button turns accent-tinted with a count badge,
   and a chip "Size ≥ 1 GB" appears under the toolbar with "Items that don't match are dimmed, not
   moved".
2. The chip's × removes that one condition; "Clear all" and ⌥⌘F clear everything (⌥⌘F also with the
   popover closed).
3. Type chips list only the categories at the current level; choosing one dims the others.
4. Memory per level kind: set "Size ≥ 1 GB" at the root, zoom into Videos (no filter there), set
   "3 months", go back (the root's filter returns). Quit and relaunch: both are still set.
5. Dark mode with the popover open: every colour follows.

## Task 32

Tested headlessly: `PagedChildrenTests` (pages fetched only when read, at most 8 resident, sort, filter
and index changes making a new list, expansion with "Show all", the real engine's 2,000-file folder
reaching its last row, and the real `Table` drawn in an offscreen window fetching only page 0).
Renders, looked at by eye: `build.noindex/renders/list-{light,dark}.png` (200,000 synthetic rows),
`list-fixture-{light,dark}.png` (the fixture's root with a category expanded, and the toolbar in list
mode), `sort-menu-{light,dark}.png`, `list-empty-light.png`. What needs a person at the screen (app
launched as in Task 28):

1. ⌘2 (or the list icon in the view switch) shows the level as a list; ⌘1 goes back to the map at the
   same level. The Arrange button reads "Sort: Size ⌄" in the list and "Colour: Type ⌄" on the map.
2. Click the Size header: it reverses (smallest first); click Name: A to Z; click it again: Z to A.
   The header arrow follows.
3. Drag a column edge (resizes), drag a header (reorders), right-click the header row to hide a column;
   quit and relaunch: the columns stay as set.
4. Click the triangle of a folder (or select it and press →): its first 200 children appear below,
   indented; a folder with more ends with "Show all {n} in {name}", which opens it. ← collapses.
5. Double-click or Return on a folder opens it (the breadcrumbs follow; ⌘1 shows the map there).
6. Scroll a huge folder (on the real disk, e.g. a `node_modules/.pnpm` or `~/Library/Caches`): it
   scrolls without stalls.
7. Turn on a filter nothing passes: "Nothing matches these filters." in the middle.
8. Space (Quick Look) is Task 34's.

## Task 33

Tested headlessly: `SelectionModelTests` (click, ⌘-click, ⇧-click ranges, the selection rectangle, the
bar's text from the real plan's reclaimable, protected cards refusing selection and showing why, the
inspector's "Add to selection", the default grid for Videos/Photos/Messages, the gallery's cap and
grouping), `ThumbnailCacheTests` (key, limits, cost, cache hit, cancellation) and the Rust
`lock_reasons_cover_protected_items_inside_a_photos_library`. Renders, looked at by eye:
`build.noindex/renders/gallery-{light,dark}.png` (the fixture's 2,000 screenshots, three selected, the
bar) and `gallery-protected-{light,dark}.png` (the Photos library's file and its reason). What needs a
person at the screen (app launched as in Task 28):

1. Zoom into Photos › Screenshots › 2025 (or any Videos/Photos/Messages folder of files): the gallery
   shows ("2,000 items in 2025 · showing the 1,000 largest"), with real Quick Look thumbnails filling in
   as you scroll; scrolling fast doesn't stall, and cards scrolled past stop loading. ⌘2 shows the list,
   ⌘1 the grid again (remembered for that folder). A Documents folder of files opens as a list.
2. Click a card: the check pops in and the bar rises from the bottom: "1 selected · frees {size}". Click
   again: it clears and the bar sinks away. ⌘-click adds; ⇧-click selects the range from the last
   clicked card; drag on the background between cards: a blue rectangle selects what it crosses (⌘ or
   ⇧ held adds to the selection). A click on the background clears it.
3. Hover a card: it tints, and the Reveal button (magnifying glass) on the thumbnail opens Finder at the
   file. (Quick Look's button and Space are Task 34's; "Move to Trash" in the bar is Task 37's and stays
   hidden until then.)
4. Inside the fixture's Photos Library › originals: the card shows a lock; clicking it selects nothing
   and shows "This is a Photos library. Manage it in Photos; Grain never removes items inside it."
5. Hover a card, then in the inspector click "Add to selection": the card gets its check; the button
   now reads "Remove from selection".
6. "Group: Type" and "Group: Year" split the grid under small headers; "Sort: Name" reorders with a
   short move; a filter that hides cards fades them out.

## Task 34

Tested headlessly: `QuickLookControllerTests` (Space's target: the hovered file, else the first
selected, else the first; ← and → wrapping around at both ends through the panel delegate; the 500-file
window centred on the current file). The system panel itself can't be driven without a screen. What
needs a person at the screen (`make app`, then launch with `-GrainFixture <dir>` as in Task 28):

1. Zoom into Videos › Screen recordings (a gallery of `.mov` files). Hover a card and press Space: the
   system Quick Look panel opens on that file with a real video preview (a play control). Press → and
   ← to browse the folder's files; at the last file → wraps to the first. Press Space: the panel closes.
2. With nothing hovered (pointer outside the grid), select a card and press Space: the panel opens on
   the selected file. Clear the selection and press Space: it opens on the first card.
3. Zoom into Documents (a list of files): select a `.pdf` row and press Space: the panel shows the PDF's
   pages. Esc closes it. Double-click the row: it opens again.
4. Double-click a card in the gallery: Quick Look opens on it (the card stays selected). Hover a card:
   the eye button on the thumbnail opens Quick Look too, next to Reveal.
5. In a folder level of the map that has file blocks next to folders, hover a file block and press
   Space: it previews that file; double-click a file block: the same.
6. Space typed into a text field (⌘K's search field, once Task 35 lands) types a space and opens nothing.

## Task 35

Tested headlessly: `SearchModelTests` (stale answers dropped by `seq`, the empty query's "Large and not
modified in a year" (files only, top 4), grouping, ↑↓, token chips, "No matches…", "Preparing search…",
⌘F's `within`), `FlyToTests` (a 4-view path gives 3 zooms then the pulse, in order, at the fly-to pace;
carrying on from part of the way down; through an "N more" block; Reduce Motion's single crossfade; a
file of a gallery pulses its card; the real engine: search "screen", fly to the first folder hit → the
map is at the level that lists it with its block ringed). Render, looked at by eye:
`build.noindex/renders/search-palette-{light,dark}.png`. What needs a person at the screen (app
launched with `-GrainFixture` as in Task 28):

1. Press ⌘K anywhere on the map: the veil dims the window and the palette drops in 110 pt from the top
   with the caret in the field; with an empty field, "Large and not modified in a year" lists four files.
2. Type "screen": results update on every keystroke, grouped Categories / Folders / Files; the footer
   reads "{n} results in {ms} ms". ↑↓ move the accent row (the list scrolls to keep it visible). Click
   the `>1gb` chip: it is appended to the query.
3. Return on a folder: the palette closes and the map zooms level by level (about a fifth of a second
   each) from the disk down to the level that lists the folder, then two accent rings pulse around its
   block. ⌘Return on a hit reveals it in Finder instead.
4. Return on a file inside a gallery folder (e.g. a screenshot): the map flies there, the gallery scrolls
   the card into view and rings it twice. (In the list style the list doesn't scroll to the row yet; see
   the Task 34–36 report's concerns.)
5. Zoom into a folder and press ⌘F: the field shows an "In {folder}" chip and only hits below that folder
   appear. Esc, or a click on the veil, closes the palette.
6. With Reduce Motion on (System Settings › Accessibility › Display, or `-GrainReduceMotion YES`), Return
   on a hit crossfades once straight to the final level, then pulses.
7. Right after a scan finishes, ⌘K shows "Preparing search…" for a moment, then the hits fill in without
   another keystroke.

## Task 36

Tested headlessly: `KeyboardTests` (reading-order focus with its bounds, Free skipped, the inspector
following the focus, Return zooms, back goes up; the shortcut table has every action once and no key
twice; the command router), `ContextMenuTests` (items for a safe folder, a file, protected, managed and
virtual levels, the "{name} · {size}" header; Lock Inspector locks a folder; Exclude from scans adds the
path to the settings and Undo removes it; excluded folders go into the next `ScanRequest`; Copy path).
`make app` builds and the bundle passes the `-GrainSmoke` launch. Real key routing, focus rings and menu
presentation need a person (this list feeds the Task 40 checklist; app launched with `-GrainFixture`):

1. The menu bar has a "Go" menu: Search ⌘K, Search This Level ⌘F, Map or Grid ⌘1, List ⌘2, Settings…
   ⌘, (greyed until Task 39), Inspector ⌥⌘I, Clear Filters ⌥⌘F, Rescan ⌘R, Quick Look (Space), Move to
   Trash ⌘⌫ (greyed until Task 37), Back ⌘[, Close, Unlock or Back (Esc). Each enabled item works from
   the menu and from its key.
2. Click once on the map (or anywhere in the window outside a text field), then press →: an accent focus
   ring appears on the first block in reading order (top-left), and the inspector shows it. → / ↓ move
   on, ← / ↑ back; the ring stops at the first and last blocks and never lands on Free.
3. Return zooms into the focused block; Esc goes back up; ⌘[ also goes back.
4. Esc order: with the ⌘K palette open, Esc closes it; with the inspector locked (click a file block),
   Esc unlocks it first, then a second Esc goes up a level; at the root with nothing locked, Esc does
   nothing.
5. ⌘1 / ⌘2 switch Map and List (Grid and List at a level of files); ⌥⌘I hides and shows the inspector;
   ⌥⌘F clears the filters; ⌘R starts a rescan.
6. In the List view, ↑↓ move the table's selection (the map's arrows don't take them); → expands a
   folder, ← collapses it; Space opens Quick Look on the selected file.
7. Right-click a folder block on the map: the menu starts with the greyed "{name} · {size}", then Open,
   Show as list, Lock Inspector, —, Reveal in Finder, Copy path, Exclude from scans, —, Move to Trash
   (greyed until Task 37). Right-click a category block at the root: only Open, Show as list and Lock
   Inspector. Right-click the Photos Library: the last entry is the greyed "Protected"; a macOS-managed
   item shows "Managed by macOS". Right-click Free: no menu.
8. "Lock Inspector" on a folder: the inspector pins that folder's detail while you hover other blocks;
   Esc releases it. "Show as list" zooms in and switches to the list. "Open" on a file opens it in its
   app.
9. "Copy path": the toast "Path copied", and the path pastes into TextEdit. "Exclude from scans" on a
   folder: the toast "{name} won't be scanned again" with Undo (it stays 5 s); click Undo and the toast
   goes; exclude it again and run ⌘R: the folder's bytes no longer show after the scan.
10. The same menu on a list row and on a gallery card.

## Fix batch 3 (list fly-to scroll, focusable map, gutter menu)

Automated: Rust `index_in_level_matches_the_sorted_filtered_list`; Swift `listFlyToLandsOnTheRowAndItsPage`,
`keysReachTheMapOnlyWhileItHasFocus`, `gutterRightClickUsesTheNearestBlock`. By hand (app launched with
`-GrainFixture`):

1. Launch: without clicking anything, press →: the focus ring lands on the first block (the map has the
   keyboard focus at launch). No blue system focus ring is drawn around the whole map.
2. Click a sidebar row, then press ↑ / ↓: the sidebar's selection moves and the map's focus ring does not.
   Click the map again, press →: the map's ring moves again.
3. Switch to the List view (⌘2): ↑↓ move the table's selection only; back to the map (⌘1), → moves the
   map's ring without another click.
4. ⌘K, type a name with a space in it ("old zip"): the space goes into the field and Quick Look does not
   open; Esc closes the palette. Outside the field, Space still toggles Quick Look.
5. At a level of files, switch it to List, then ⌘K a file of that level far down the list (e.g. in a
   folder of 2,000 files, one near the end by size) and press Return: the table scrolls to the row,
   selects it and two accent rings pulse around its name. (The ring may be clipped at the cell's edge —
   check it reads as a pulse.)
6. Right-click in the 8 pt gutter between two blocks: the menu of the nearer block shows (its header
   names it). In the gutter next to Free, the other block's menu shows; on Free itself, no menu.

## Task 37 (Move to Trash, confirmation, Undo, ToastCenter)

Automated: `TrashServiceTests` (fake engine and fake mover), `scanExploreTrashUndoThenPutBackFromHistory`
(real engine and real `FileManager` on the test's own temporary fixture; it ends with the file put back
and the fixture removed), and `rendersTheToastAndTheConfirmation` (PNGs in build.noindex/renders/
`trash-confirm-light.png`, `trash-confirm-dark.png`, `toast-info-light.png`). By hand, with the app
launched with `-GrainFixture <empty folder>` (never on real files):

1. Right-click a .mov block in the fixture's Videos › … level › Move to Trash: the block disappears and
   the others move into its space; the toast "Moved {name} to Trash" with the size as a grey detail,
   a trash icon, Undo and ×, and a thin accent line that shrinks over 5 s. Finder's Trash holds the file.
2. Hover the toast: the line stops shrinking until the pointer leaves. Click Undo: the file is back in
   its folder (Finder), the block comes back on the map, and "Put back where it was" shows for 2.6 s.
3. The sidebar's "{free} free" grows by the trashed size after step 1 and shrinks back after Undo.
4. ⌘⌫ with a block focused by the arrow keys trashes it; in a gallery, select three cards and click
   "Move to Trash" in the selection bar (or ⌘⌫): "Moved 3 items to Trash · {size}".
5. The confirmation: with `defaults write dev.grain.Grain confirmAboveBytes -int 1` (reset with
   `defaults delete dev.grain.Grain confirmAboveBytes` afterwards), trash anything: the centred card
   "Move {size} to the Trash?" over a dimmed content area, up to three names then "…", the note, Cancel
   and a blue, focused "Move to Trash" (the offscreen render can't show the accent of a key window).
   Return moves; Esc or Cancel or a click on the dimmed area leaves everything as it was.
6. Toasts show above the confirmation card and above the ⌘K palette; "Copy path", "Reveal in Finder"
   and "Exclude from scans" toasts use the new card (with their own icons); Exclude's Undo still works.

## Task 38 (Cleanup history with Put back)

Automated: `HistoryModelTests` (days, row states, by month and by source), the integration test's history
step (`HistoryModel` over the real log), and `rendersCleanupHistory` (build.noindex/renders/`history-light.png`,
`history-dark.png`, `history-hover-light.png`, `history-empty-light.png`). By hand, with `-GrainFixture`:

1. Before any trash, Over time › Cleanup history shows "0 MB", "freed since you started using Grain" and
   "Nothing cleaned yet. Everything Grain moves to the Trash shows up here."
2. Trash two fixture files from the map, open Cleanup history: "Today" with both rows, the time, "from
   Disk map", sizes, and a "Put back" button each; the inspector's total, "{n} cleanups", the November
   column in full green and earlier months faint, "By source" bars, and a collapsed "How it works" that
   opens to its one sentence.
3. Hover a row: the inspector shows the item's name, "Today, 14:05", its size, share bar, the original
   path in monospace and "In the Trash. Put back returns it exactly where it was."; leaving the list
   returns to the summary.
4. Click Put back: the file is back in Finder, the toast "Put back where it was", the row dims to 50 % with
   "Put back" and no button, and the map (Storage › Macintosh HD) shows the file again.
5. Move the other file out of the Trash in Finder (drag it to the Desktop), reopen Cleanup history: its row
   says "Emptied from the Trash" with no button. Move it back where it came from afterwards.

## Task 39 (Settings: General, Scanning, Appearance)

Automated: `SettingsStoreTests` (defaults and persistence, Reduce Motion, excluded folders into
`ScanRequest.excluded` with the Settings toasts' Undo, launch-at-login failure reported inline) and
`rendersTheSettingsTabs` (build.noindex/renders/`settings-{general,scanning,appearance}-{light,dark}.png`).
`make app` + `scripts/smoke-launch.sh`: ok (the Settings scene builds at launch). By hand:

1. ⌘, (from the app menu and from Go › Settings…, also while Cleanup history shows) opens a Settings window
   with three toolbar tabs: General (gearshape), Scanning (dot.radiowaves.left.and.right), Appearance
   (paintpalette). Rows sit in rounded boxes with a hairline ring.
2. General › Launch at login: turn it on; System Settings › General › Login Items lists Grain. With an
   unsigned/ad-hoc build it may fail: the row then shows "Couldn't turn on launch at login: {reason}" and
   the switch stays off. Turn it off again afterwards.
3. General › Size units › Binary (GiB): the map's labels, the inspector, the sidebar's "free of" line, the
   toasts and Cleanup history switch to GiB/MiB at once; back to Decimal.
4. General › Open at › Last place: open Cleanup history, quit (⌘Q) and relaunch: Cleanup history shows.
   With Disk map, the map shows whatever was last open.
5. Scanning: "Scan the whole disk" is on and greyed. "Include purgeable space" off: Free's purgeable line
   disappears from the map and the inspector. Excluded folders: "Add folder…" opens a folder picker; the
   chosen path appears in monospace and a toast "Excluded {path} from scans" with Undo shows **inside the
   Settings window**; − removes it with "{path} will be scanned again" and Undo. "Changes apply from the
   next scan." ⌘R, and the excluded folder's bytes are gone from the map.
6. Appearance › Theme: Light / Dark / System switch the whole app at once (map blocks, labels, sidebar,
   inspector, toasts) with no stale colours; repeat a few times (Task 40's stale-colour check).
7. "Show free space in map" off: the Free block leaves the root and the other blocks move into its space;
   on: it comes back. Animations › Reduced: zooms become 150 ms crossfades; Full: springs even with the
   system's Reduce Motion on; Follow system: follows it.

## Task 40 (UI audit in both themes)

Automated: `UIAuditTests` (offscreen; every state of `AuditState.all`, light → dark → light on one
window; PNGs in build.noindex/renders/audit/) and `scripts/ui-audit.sh` (the DEBUG app walks the same
states in real windows with the app's own theme switch and must print `audit-done … 0 issues`).
Keyboard, focus, VoiceOver and the right-click menu need real events, so by hand, on the fixture
(`build.noindex/Grain-Audit.app/Contents/MacOS/Grain -GrainFixture "$PWD/build.noindex/audit-fixture"
-GrainDataDir /tmp/grain-check`, after `scripts/ui-audit.sh` built it), once in Light and once in Dark
(Settings › Appearance › Theme), and record each result in docs/m2-results.md:

1. Click the map once. Arrow keys move a visible accent focus ring through the blocks in reading order
   (top to bottom, then left to right; Free is skipped), and the inspector follows the ring. Return zooms
   into the focused block; Esc goes back; ⌘[ goes back.
2. ⌘1 / ⌘2 switch Map and List at a folder level, and Grid and List at a level of files (zoom into
   Photos › Screenshots › 2025). ⌘K opens search; ↑ / ↓ move the selection; Return flies to the hit (it
   ends with the pulse); Esc closes. ⌘, opens Settings. ⌥⌘I hides and shows the inspector. With a filter
   on (the filter button › Size at least › 1 GB), ⌥⌘F clears it.
3. In the list (⌘2): Space opens Quick Look on the selected file; → expands a folder row, ← collapses it;
   Return zooms into the selected folder.
4. Tab moves the keyboard focus through the toolbar controls (back, crumbs, lens switch, view switch,
   Arrange, filter, inspector toggle) with a visible focus ring on each. With VoiceOver (⌘F5), a map block
   reads as "Videos, … gigabytes, … percent of disk, button". Turn VoiceOver off again (⌘F5).
5. Right-click a folder block, a file row in the list, a protected item (Photos › Photos Library) and a
   category block at the root: the menu items match Task 36 (Open, Show as List, Lock Inspector, Reveal in
   Finder, Copy Path, Exclude from Scans, Move to Trash), and a protected or macOS-managed item shows the
   disabled "Protected" / "Managed by macOS" entry instead of Move to Trash. Reveal, Copy Path and Exclude
   each show their toast; Undo on the "Exclude from scans" toast takes the folder out of Settings ›
   Scanning › Excluded folders again. Do not move anything to the Trash here except fixture files.
6. With the mouse untouched: from launch, reach a fixture file by keyboard (arrows, Return, ⌘2, arrows),
   ⌘⌫ to move it to the Trash (a fixture file only), then Undo from the toast with the keyboard (Tab to the
   toast's Undo, Space). The file is back in the fixture folder.

## Task 42 (milestone acceptance, by hand)

Automated part: `make lint && make test && scripts/app-lint.sh && make dmg && lipo … && codesign --verify …
&& scripts/smoke-launch.sh && scripts/ui-audit.sh` (results in docs/m2-results.md). By hand, on
`build.noindex/Grain.app` with Full Disk Access granted to it (System Settings › Privacy & Security › Full Disk
Access › + › build.noindex/Grain.app; re-grant after an ad-hoc rebuild), against the real disk. Record each
result in docs/m2-results.md (the "pending — human check" rows):

1. First launch with no snapshot: quit Grain, move `~/Library/Application Support/Grain/snapshots/` aside
   (rename it to `snapshots-keep`; put it back at the end), open the app. Onboarding shows; click
   "Scan Macintosh HD". The scan animation plays: the ring in the inspector, blocks growing out of the empty
   outline, the 3 pt bottom lines on blocks being read, then the settle into the real map. Note the scan time
   (the inspector's elapsed time, or a stopwatch).
2. Explore: zoom 3 levels in each lens (Type, App, Age); switch each colour mode (Arrange › Type, Age,
   Safety); turn on a filter (Size at least 1 GB): blocks that fail dim in place, nothing moves; ⌘2 on a big
   folder (`~/Library` or a `node_modules`): the list scrolls smoothly; open a gallery (Photos or Videos level
   of files); Space opens Quick Look, ←/→ move through files; ⌘K, type a file name, Return: the map flies to
   it and ends with the pulse ring.
3. In Terminal: `mkfile 50m ~/Downloads/grain-m2-test.bin`. Rescan (⌘R), find it (⌘K "grain-m2-test"),
   right-click its block › Move to Trash. It is in Finder's Trash, and Finder's own "Put Back" is offered on it
   (right-click it in the Trash). Only this file.
4. Click Undo in the toast: the file is back in ~/Downloads. Move it to the Trash again, then Over time ›
   Cleanup history › Put back on its row: it is back in ~/Downloads, and
   `~/Library/Application Support/Grain/history.jsonl` has four lines for it (trash, put back, trash, put
   back). Then delete the test file yourself (`rm ~/Downloads/grain-m2-test.bin`).
5. A selection over the confirmation threshold shows the confirmation sheet, and Cancel leaves everything in
   place. On the fixture, not real data (its sizes are scaled down, so lower the threshold from 10 GB to 1 MB
   for this run only): `build.noindex/Grain-Audit.app/Contents/MacOS/Grain -GrainFixture
   "$PWD/build.noindex/audit-fixture" -GrainDataDir /tmp/grain-confirm -confirmAboveBytes 1000000`. Zoom into
   Videos, select two folders' worth of files in a gallery (⌘-click), press ⌘⌫: the sheet "Move … to the
   Trash?" shows; click Cancel: no toast, nothing moved (the files are still in build.noindex/audit-fixture).
6. Quit (⌘Q) and relaunch with `build.noindex/Grain.app/Contents/MacOS/Grain -GrainPerfReport
   /tmp/grain-perf.json`: the map is usable from the snapshot at once and the context line shows its age
   ("Last scanned …" once it is over an hour old); `launch_ms` in /tmp/grain-perf.json < 3000.
7. Settings › Appearance › Theme: Dark, then Light, both during a scan (⌘R) and at rest: no stale colours
   anywhere (map blocks, labels, sidebar, inspector, toolbar, toasts).
8. The Task 40 keyboard, focus and right-click checklist (this file, "Task 40"), in both themes.

Put `snapshots-keep` back as `snapshots` if step 1's scan should not replace it (the new scan's snapshot is
equivalent; either is fine).

## Final-review fixes (C1, I1, I2, I4)

Run on the audit fixture (`build.noindex/Grain-Audit.app/Contents/MacOS/Grain -GrainFixture
"$PWD/build.noindex/audit-fixture" -GrainDataDir /tmp/grain-final`), never on real data.

1. C1: zoom into a level of files, select two files in the gallery, press ⌘K, type a few letters, press ⌘⌫:
   the typed text is deleted to the start of the line, nothing moves to the Trash and no toast shows.
   Esc closes the palette; the two files are still selected and on disk.
2. C1: with a map block focused (arrow keys), open Settings (⌘,), click into a text field there (or none)
   and press ⌘⌫: nothing is trashed. Open Quick Look (Space) on a file and press ⌘⌫ while the panel is
   key: nothing is trashed.
3. C1: with the map focused and a block focused by the arrows, ⌘⌫ still trashes that block (and Undo in the
   toast puts it back). Go › Move to Trash is greyed out while the ⌘K palette is open.
4. I1: rest the pointer over a block without arrowing to it and with nothing selected, press ⌘⌫: nothing is
   trashed, a toast says "Select an item first".
5. I2: trash a file directly in a folder with many entries, then Undo: the map stays responsive (zoom and
   hover work at once) and the file is back in its place.
6. I4: (needs a race, so only by reading the code or the TrashService tests) the skipped toast names the real
   reason; e.g. trash a Photos library's contents: "Couldn't move … · Grain never touches this".

## Hand-check fixes (2026-11-07)

Automated: `realArrowAndReturnEventsReachTheFocusedMap` (real AppKit key events to the map once it has
focus), `confirmThresholdAcceptsALaunchArgumentString`, `indexChangedRefreshesThePathsSizes`,
`everyListColumnFitsAt1280WithTheInspector`, Rust `virtual_rows_count_their_files_like_the_inspector`,
`openingANestedListRowKeepsItsParentOnThePath`, `nestedRowsKnowTheirExpandedParent`,
`inspectorActionsNeverWrapAtTheInspectorsWidth`, `firstScanRowsShowEachCategorysOwnBytes`,
`flyToEndsOnAFileFoldedIntoAMoreBlock` + Rust `more_contains_node_finds_a_folded_file`, Rust
`exact_places_protect_only_themselves` / `locks_skip_folders_protected_only_as_themselves`,
`capacityBarSegmentsStandOutOnTheSidebar`, `layoutTimingsTellReLayoutsFromFirstLoads`,
`reloadFindsTheSelectedRowAgainByName`. A test can't send a click to an inactive app's window, so by hand
(macOS Keyboard navigation **off**, the default), on the audit fixture
(`build.noindex/Grain-Audit.app/Contents/MacOS/Grain -GrainFixture "$PWD/build.noindex/audit-fixture"
-GrainDataDir /tmp/grain-handfix`):

1. Click the Free block (or any gutter), press ↓: an accent focus ring lands on the first block; → moves it;
   Return zooms. Click a sidebar row, then the map again: → moves the map's ring again. Repeat the Task 40
   item 1 and item 6 flows.
2. Zoom into Videos › Screen recordings (gallery), trash 2 of its 3 files: the header reads the remaining
   file's size and "1 item". Undo: size and count go back.
3. Root list at 1280 pt with the inspector: every column header shows whole (Name … Safety); category rows
   show an item count ("2K"). Sort by Items orders the categories by that count.
4. Root list: expand Videos, select "Final Cut libraries" under it, Return: the crumbs read
   "Macintosh HD › Videos › Final Cut libraries"; ⌘[ goes to Videos.
5. Inspector on a file of a gallery (selected, at 1280 pt): "Reveal in Finder" and "Remove from selection"
   each on one line (side by side or stacked), never wrapped.
6. `-confirmAboveBytes 1000000` (Task 42 step 5's command, unchanged) now lowers the threshold for that run.
7. First real scan (empty `-GrainDataDir`): the scan inspector's Categories rows show each category's own
   size counting up (e.g. "12.4 GB", "3.1 GB"), not one shared percentage; a rescan still shows "{pct}%".
8. Real disk: ⌘K a file folded into an "N more" block (e.g. a small file in a big folder), Return: the fly-to
   zooms through the "N more" block and ends on the file with the pulse.
9. Real disk: the home folder (Users › you) shows no lock in the list or inspector; the inspector reads
   "protected · Only items inside can be removed"; its right-click menu still has the disabled "Protected"
   entry. `/System` and Photos libraries keep their lock.
10. Sidebar: with Cleanup history selected (the disk row unselected), every capacity bar segment, the greys
    included, is clearly visible in Light and Dark.
11. In the list, ⌘⌫ a fixture file then Undo: the selection comes back to the restored file (not the first
    row).
12. `-GrainPerfReport /tmp/grain-perf.json` on the real disk: the file appears at the first frame with
    `launch_ms`, and is rewritten with `ui_bytes` a few seconds later, once the engine's name index is built
    (wait for the `ui_bytes` key before reading it; expect well under 150 MB). `relayout_p95_ms` is the
    re-layout of already-listed levels (resize, filter) and the scan's live layout; `level_load_p95_ms`
    (new) is each level's first load (~120–140 ms cold on a real disk, not budgeted). After a resize or two,
    `relayout_p95_ms` should be a few ms.

## Whole-disk summary and "What's inside" rings (2026-11-08)

1. By eye, Light and Dark: the inspector at the disk root shows the 140 pt donut (used size and "used of …"
   in the centre, the 3 largest categories and "N more" to its right), then "{free} free · {n} unattributed",
   then "How System Settings sees it". No green tick, no "Every byte accounted for" line.
2. Hover a category with several parts (e.g. System internals): "What's inside" is the same donut, the part
   count in the centre, the legend beside it. The sidebar's disk bar is still a line.
3. VoiceOver on the donut: one element reading the used size, free space and the largest categories (or, for
   "What's inside", each part with its size).
