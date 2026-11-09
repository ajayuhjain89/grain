# Milestone 2: acceptance results

Measured on 2026-11-07 on this Mac: Apple M1 (8 cores), 8 GB RAM, macOS 27.0.1 (26A434), branch
`m2-app-map` at the Task 41 commit (2546914) plus the Task 42 fixes. The automated runs only read the real disk;
every trash test used fixture folders. The steps marked **pending — human check** need a person at the Mac
(Full Disk Access in System Settings, judging the screen, real keyboard and VoiceOver); their exact steps are in
docs/m2-unverified.md, "Task 40" and "Task 42".

## Automated suite and packaging

`make lint && make test && scripts/app-lint.sh && make dmg && lipo -archs … && codesign --verify --deep --strict …
&& scripts/smoke-launch.sh && scripts/ui-audit.sh`:

| Step | Result |
|---|---|
| `make lint` (rustfmt, clippy `-D warnings` all features, ffi-lint) | PASS |
| `make test`: Rust | PASS, 375 passed, 0 failed |
| `make test`: Swift, parallel | PASS, 168 tests |
| `make test`: WindowRenderTests (alone) | PASS, 9 tests |
| `make test`: UIAuditTests (alone; 178 states × 3 themes) | PASS, 6 tests, 534 views, 0 issues (≈ 6 min) |
| `make test`: `make perf` (optimized budgets) | PASS, 11 tests |
| `scripts/app-lint.sh` | PASS |
| `make dmg` | PASS, `build.noindex/Grain-local.dmg` (6.0 MB) |
| `lipo -archs build.noindex/Grain.app/Contents/MacOS/Grain` | `x86_64 arm64` |
| `codesign --verify --deep --strict build.noindex/Grain.app` | PASS |
| `scripts/smoke-launch.sh` | PASS (`smoke-launch: ok`) |
| `scripts/ui-audit.sh` (DEBUG bundle, real windows) | PASS, `audit-done 534 views, 0 issues` (after the Task 42 sweep fixes; the chain's first run reported 5, see below) |

`codesign -dv build.noindex/Grain.app`:

```
Identifier=dev.grain.Grain
Format=app bundle with Mach-O universal (x86_64 arm64)
CodeDirectory v=20500 size=20048 flags=0x10000(runtime) hashes=620+3 location=embedded
Signature size=1677
TeamIdentifier=not set
Runtime Version=15.0.0
Sealed Resources version=2 rules=13 files=0
Internal requirements count=1 size=92
```

Signed with the self-signed "Grain Development" identity (hardened runtime), so its designated requirement pins
the certificate and Full Disk Access should survive rebuilds; `TeamIdentifier` is not set (no Apple team).

## Manual acceptance checklist

| # | Check | Result |
|---|---|---|
| 1 | No snapshot: onboarding, "Scan Macintosh HD", the scan animation (ring, growing blocks, bottom lines, settle); scan time | pending — human check (see docs/m2-unverified.md) |
| 2 | Explore: 3 levels per lens, each colour mode, a filter dims in place, list on a big folder scrolls smoothly, a gallery, Quick Look (Space, ←/→), ⌘K fly-to with the pulse | pending — human check (see docs/m2-unverified.md) |
| 3 | Trash `~/Downloads/grain-m2-test.bin` (50 MB, made for this) from the map's menu; it is in Finder's Trash with Put Back | pending — human check (see docs/m2-unverified.md) |
| 4 | Undo from the toast puts it back; trash again, Put back from Cleanup history; `history.jsonl` has all four lines | pending — human check (see docs/m2-unverified.md) |
| 5 | A selection over the threshold shows the confirmation; Cancel leaves everything (fixture) | pending — human check (see docs/m2-unverified.md) |
| 6 | Relaunch with `-GrainPerfReport`: usable from the snapshot with its age; `launch_ms` < 3000 | `launch_ms` automated: PASS, 2,123–2,696 ms over 4 launches of the Release bundle on the real snapshot; "usable, showing its age" by eye: pending — human check (see docs/m2-unverified.md) |
| 7 | Theme Dark ↔ Light mid-scan and at rest: no stale colours | automated part PASS (`themeSwitchMidScanLeavesNoStaleColours`, every audit state light → dark → light offscreen and in-app); by eye: pending — human check (see docs/m2-unverified.md) |
| 8 | Task 40 keyboard, focus and right-click checklist (6 items), both themes | pending — human check (see docs/m2-unverified.md) |

Automated stand-ins already passing for 2–5 (fixture, real engine and `FileManager`): Task 37
`scanExploreTrashUndoThenPutBackFromHistory` and the trash/undo/put-back suites (TrashServiceTests,
TrashFlowIntegrationTests, HistoryModelTests), the confirmation tests in TrashServiceTests.

## Performance (Task 41)

Optimized (`make perf`; the real checks with `GRAIN_PERF_REAL=1` against M1's real snapshot,
`~/Library/Application Support/Grain/snapshots/46C61F5D-….bin`, 61 MB, format v2, read-only):

| Measure | Target | Fixture | Real disk |
|---|---|---|---|
| Launch to usable with the snapshot (`AppModel.launch` → first map draw, median of 3) | < 3 s | — | **1,887 ms** |
| Launch in the app (process start → first map frame, `-GrainPerfReport` `launch_ms`, Release bundle) | < 3 s | — | **2,123–2,696 ms** (4 launches; the first one cold) |
| Hover (hit-test + hover + one draw of 2,000 blocks), p95 of 200 | < 8 ms | 4.0–6.1 ms | — |
| Zoom start, cached layout, p95 of 100 | < 16 ms | 3.6–5.4 ms | — |
| Zoom lift on a cache miss, p95 of 30 | < 16 ms | 0.23–0.35 ms | — |
| Re-layout, 2,000 blocks via the FFI, p95 of 50 | < 4 ms | 1.7–1.9 ms (14.1 ms before the reader fix) | — |
| Search keystroke (M1's 49 bench queries × 3, 40 hits), p95 | < 16 ms | 0.06–0.08 ms | 0.46 ms |
| UI memory (footprint growth − `memory_report` growth over the scripted session) | < 150 MB | 8–14 MB | 0 MB (footprint +11 MB, engine +41 MB) |
| Map render, 2,000 blocks, p95 (Task 27 budget) | < 6 ms | 2.3–3.7 ms | — |

The ranges are from the runs of the day (`make perf` three times, the Task 41 runs). Debug builds
(`make test-swift FILTER=PerfTests`) are 3–4× slower and miss hover, zoom and relayout; the budgets are held
optimized, as the app ships (the project's rule since fix batch 1).

**The reader fix:** UniFFI's generated Swift reader copied every field through the generic
`Data.copyBytes(to:from:)`; `scripts/patch-bindings.sh` (run by `make ffi`) loads straight from the buffer. A
2,000-block layout went from 11.2 ms to 1.5 ms through the FFI; Rust's own share was ~0.4 ms throughout.

## UI audit (Task 40)

| | States | Views (× light, dark, light) | Issues |
|---|---|---|---|
| Offscreen (`UIAuditTests`) | 178 | 534 | 0 |
| In-app (`scripts/ui-audit.sh`, real windows, `NSApp.appearance` switched) | 178 | 534 | 0 |

Checks per view: no clipped text (map labels and 110 probed SwiftUI texts), every block label line ≥ 4.5:1 on what
it sits on (hovered fills included), no hover arrow over glyphs, no empty inspector, no stale colours after a theme
switch (frame theme; sheet margin and Videos fill pixels within ±3; the inspector's ink). Issues found and fixed in
the owning views: map labels whose long context (a path) overflowed (the context now drops before the label is
cut), Cleanup history's "Moved to Trash at … · from …" line truncated at 1000 pt (it wraps).

The in-app pass checks every map frame after a switch: the new theme within 2 s and never the old one again.
Its first run in the acceptance chain reported 5 "dark frame while light" issues, at random states. They came
from the sweep, not the app: a closed state's hosting view went on drawing its map (in its last theme) until its
tasks ended, and a state that began already light waited for a redraw that no switch makes. The sweep now tears
each state's views down and checks a non-switch against the last frame — then 0 issues, with the stricter check.

In the app (`-GrainPerfReport`, Release, real snapshot): `ui_bytes` (footprint − `memory_report`) is ~200 MB
right at the launch's end, while the engine's prefetch runs, and **25 MB** once it has settled (written on quit
after 25 s). The first layout of the real disk's root (`relayout_p95_ms` in that report, 112–145 ms) builds the
Type lens's projection over 2.66M nodes; the 4 ms budget is for re-laying out a level already projected.

## Memory breakdown (`memory_report`, real snapshot, 2.66M nodes)

| | After load | After the root layout |
|---|---|---|
| Index | 352 MB | 352 MB |
| Search | 105 MB | 105 MB |
| Derived | 31 MB | 31 MB |
| Projections and cached lists | 0 MB | 41 MB |
| **Engine total (reported)** | **488 MB** | **530 MB** |
| Process footprint (`phys_footprint`, test process) | 447 MB | 657 MB during the prefetch, 437 MB once it settles (~12 s) |

## After acceptance (2026-11-07 to 2026-11-09)

Work on `m2-app-map` after the acceptance run above, from real-disk checks and product feedback.

| Commit | Change |
|---|---|
| b9f1815, 6e6607b | "Other" re-categorised: app data under its owning app, developer tools, system folders. "Other" is now 976 MB of 225 GB used |
| 54420d0, d8a21af | A level's first layout reads a per-index file table; level-load budget added to `make perf` |
| 7d61854, a2ee6d5, db01f59 | Apps level: one block per app, matched by bundle id |
| fb0ef1e | A click on the map gives it key focus; Full Disk Access banner only when access is missing |
| b2a30d7 | Inspector: whole-disk summary and "What's inside" are rings (donut and legend, as in the mockup) |
| 082a34e, 2a7e9fb | Spec and design amendments for milestones 3 and 4 (explainable suggestions, evidence-based safety, three numbers, Storage Health) |
| f507ca1 | Final review 2 fixes (I1–I5, M1–M6, M10); re-review: all 15 addressed, no new Critical or Important |
| 946289b | Unattributed is named, can't be drilled into, and has an honest inspector; app subtitle "App" |
| 92aaa15 | Text fits everywhere: Free block, one label rule per tier, 1-line legends, middle-truncated biggest items; the audit fails on mid-word breaks at 3 window sizes |
| f0d315f | A long single word in a narrow block shows in full (6 pt inset, then 1 pt smaller); compact donut so legend names of about 16 characters fit; sizes under 1 MB show their real value ("16 KB", "Zero KB"); a Swift test that hung the suite now fails instead |

At f0d315f: `make test` PASS in 1061 s (Rust 429; Swift 205 parallel, 12 window renders, 7 UI audit, 11 perf).
Before the hang fix, the parallel Swift run could wait forever. `scripts/ui-audit.sh` PASS, 543 views, 0 issues.

Real-disk checks (Release bundle with Full Disk Access, 1280×800 window):
- f507ca1: no FDA banner; the arrow keys move the selection after a click; per-app blocks; rings. Warm `launch_ms` 3007 and 2451 (4806 first after a rebuild).
- 92aaa15: Free block reads "20 GB available"; labels wrap only at word breaks; Unattributed not drillable.
- f0d315f: "Unattributed 9.4 GB" whole in its narrow root block; legend shows "MATLAB_R2026b" and "DaVinci Resolve" whole; list shows Cloud "16 KB".

Every ruling made during the milestone is in docs/m2-rulings.md.

Milestone 3 backlog from the re-review: Apple helper apps elsewhere in /Library show up as separate apps; a stale app id gives a second view of the same app; gallery cards aren't covered by the UI audit.

## Open findings

- **Full Disk Access across rebuilds:** the bundle is signed with the self-signed "Grain Development" certificate,
  whose designated requirement pins the certificate leaf, so the grant should persist across rebuilds; not yet
  confirmed by hand (Task 42 step 1 re-grant note in docs/m2-unverified.md). An ad-hoc fallback build
  (no identity in the keychain) would lose it on every build.
- **Engine prefetch peak:** after a layout of the real disk, Rust's prefetch holds up to ~210 MB of live memory
  for ~12 s that `memory_report` doesn't count (peak footprint 657 MB). Not UI memory; worth bounding in M3.
- **UI audit cost:** `make test` takes ~6 min longer (one offscreen window per audited state); the whole run is ~18 min.
- **Thumbnails** are not exercised by the memory check: the fixture's screenshots aren't real images.
- Deferred to later milestones, as planned: Sunburst map style (open question in the plan), notarization
  (M6), the admin helper (M4).
