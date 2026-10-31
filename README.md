# Grain

**A fast, native storage manager for macOS.** Grain accounts for every byte on your disk, including the parts System Settings hides behind "macOS" and "System Data". It shows them as a calm, zoomable map and helps you get space back safely.

> **Status: in development.** Milestone 1 (the Rust engine and the `grain` CLI) is done. Milestone 2 (the app and its disk map) is in progress on the `m2-app-map` branch: Tasks 1–30 of 42 are done. There are no releases yet.

---

## Contents

- [Why Grain](#why-grain)
- [Principles](#principles)
- [Features](#features)
- [Architecture](#architecture)
- [Repository layout](#repository-layout)
- [Requirements](#requirements)
- [Building](#building)
- [The `grain` CLI](#the-grain-cli)
- [Running the app](#running-the-app)
- [Testing](#testing)
- [Performance](#performance)
- [Where Grain keeps its data](#where-grain-keeps-its-data)
- [Roadmap](#roadmap)
- [Documentation](#documentation)
- [License](#license)

---

## Why Grain

The Storage page in macOS System Settings shows a few coloured bars. Two of them, **macOS** and **System Data**, are often the largest, and you can't look inside either one. Grain:

- **accounts for every byte** on the disk: the APFS container, its volumes, local snapshots, purgeable space, and anything Grain can't attribute, which it shows as unattributed instead of hiding;
- **maps it** as a zoomable treemap grouped into useful categories: Apps, Documents, Photos, Videos, Developer, Caches, System Data and so on;
- **maps its numbers onto System Settings' labels** (macOS / System Data / everything else), so you can compare the two directly;
- **helps you reclaim space safely**: clean what's rebuildable, find what no longer matters to you, and shrink, move or exclude files without deleting them (later milestones).

## Principles

| | |
|---|---|
| **No accidental data loss** | Grain only ever **moves items to the Trash**, through Finder's own API, so Finder's *Put Back* works. Every trash is recorded in a cleanup history and offers **Undo**. Grain never empties the Trash and never deletes a file outright. |
| **Fully offline** | No network use at all: no telemetry, no update checks, no accounts. All analysis happens on the Mac. |
| **Native and fast** | A Rust engine does the heavy work. The interface is SwiftUI. A full scan of a 2.3-million-file disk takes about 25 s. |
| **Honest numbers** | When Grain's totals differ from System Settings, it shows the difference and explains it. |
| **Universal** | Runs on Apple Silicon and Intel. Needs macOS 15 or later and is designed for macOS 26 Tahoe. |

## Features

### Available now (milestone 1: engine and CLI)

- A parallel whole-disk scan that saves a compressed **snapshot**, so the next launch is instant.
- **Disk accounting**: APFS container, volumes, snapshots, purgeable space, unattributed bytes, and the System Settings mapping. These totals were checked against System Settings on a real Mac.
- **Classification**: a full category taxonomy, plus which app owns each file.
- **Treemap layout** with a minimum block size, and a **search index**.
- A **safety** model that marks protected and risky locations, so the app can refuse or warn before trashing them.
- An action log (`history.jsonl`) that records every trash and Put Back.

### Being built (milestone 2: the app)

Done so far:
- Onboarding with Full Disk Access detection.
- The sidebar.
- The disk map: three lenses (Type, App, Age), colour modes, hover, zoom, breadcrumbs, and a "settling grains" scan animation.
- The inspector.

Still to come:
- Filters, list view and a file gallery with multi-select.
- Quick Look.
- ⌘K search that flies to the result.
- Keyboard navigation and a right-click menu.
- Move to Trash with Undo, Cleanup history with Put Back.
- Settings.
- An accessibility and contrast audit in light and dark.

### Planned

System Data and macOS breakdowns, junk rules, suggestions and duplicates (M3). Live FSEvents updates, growth alerts and a menu bar extra (M4). Relevance scoring, "Files to review", organize tools and Time Machine exclusions (M5). Shrink with verification, Shortcuts, a Finder action, signing, notarization and a Homebrew cask (M6). See the [roadmap](#roadmap).

## Architecture

```
┌──────────────────────────── Grain.app (SwiftUI) ────────────────────────────┐
│  Onboarding · Sidebar · Map (CoreText renderer, hit grid) · Inspector · …   │
│  EngineClient / ScanBridge  ── async Swift wrappers over the FFI ──         │
│  Trash via FileManager.trashItem · Quick Look · Settings                    │
└──────────────────────────────────┬──────────────────────────────────────────┘
                                   │  UniFFI 0.28.3 (generated Swift bindings,
                                   │  C module `grain_ffiFFI`, universal .a)
┌──────────────────────────────────┴──────────────────────────────────────────┐
│  grain-ffi   Engine object · generation-checked refs · FfiError · panic guard│
├─────────────────────────────────────────────────────────────────────────────┤
│  grain-core  scan · index (snapshot, search) · accounting · classify ·      │
│              layout · lens (Type/App/Age, filters, inspect) · safety ·      │
│              store · actions (history)                                      │
└─────────────────────────────────────────────────────────────────────────────┘
        ▲
        └── grain-cli (`grain`): the same core, JSON output, used for tests and benchmarks
```

- **Rust (`core/`)** does anything that touches many files or needs speed: walking, indexing, sizing, classification, treemap layout, search and change tracking.
- **Swift (`app/`)** does anything that needs Apple frameworks: moving to Trash (so Put Back works), Quick Look, thumbnails, and the interface itself.
- **The bridge (`ffi/`)** is a UniFFI crate. `make ffi` builds it for arm64 and x86_64, joins the two with `lipo` into one static library, and generates the Swift bindings. The SwiftPM app links it through a C module target, so no Xcode project or XCFramework is needed.

## Repository layout

```
grain/
├── core/            Rust library: scan, index, accounting, classify, layout, lens, safety, store, actions
├── ffi/             UniFFI crate (grain-ffi) exposing core to Swift; uniffi-bindgen binary
├── cli/             The `grain` command-line tool on the same core
├── app/             SwiftPM app: Package.swift, build.sh, Info.plist
│   ├── Sources/Grain/        App, Design, Engine, Map, Inspector, Sidebar, Toolbar, Onboarding, Perf, Debug
│   ├── Sources/GrainFFI/     Generated Swift bindings (from `make ffi`)
│   ├── Sources/grain_ffiFFI/ C module: generated header + modulemap
│   └── Tests/GrainTests/     Swift Testing suites
├── scripts/         doctor.sh, swift-test.sh, check-ffi.sh, ffi-lint.sh, SDK probe
├── docs/            Spec, UI design plan, mockups, milestone plans, results and notes
├── Makefile
└── build.noindex/   Build output (git-ignored; Spotlight skips *.noindex)
```

## Requirements

- macOS 15 or later. Development is done on macOS 26/27.
- **Command Line Tools** (`xcode-select --install`). **Xcode isn't needed**: the app builds with SwiftPM and a shell script.
- Swift 6 or later. It comes with the Command Line Tools.
- **Rust** (stable) via [rustup](https://rustup.rs), with both macOS targets:
  ```bash
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  ```
- About **5 GB free disk space** for the two Rust targets and the two Swift builds.

Check everything at once:

```bash
make doctor
```

It prints one `PASS`/`FAIL` line per check. It also picks a macOS SDK that can build SwiftUI's macros and writes its path to `build.noindex/sdkroot`, which every later build uses. On some Command Line Tools versions the newest SDK lacks the SwiftUI macro plugins, and the doctor falls back to an older one.

## Building

| Command | What it does |
|---|---|
| `make build` | Release build of the Rust workspace |
| `make universal` | Universal (arm64 + x86_64) `grain` CLI binary |
| `make ffi` | Universal `libgrain_ffi.a`, Swift bindings and C module, copied into `app/` |
| `make app` | `make ffi`, then `app/build.sh`, which writes `build.noindex/Grain.app` (universal, release, hardened runtime, signed) |
| `make dmg` | Same as `make app`, plus `build.noindex/Grain-local.dmg` |
| `make clean-rust` | `cargo clean`, to reclaim disk space |

### Code signing

`app/build.sh` signs with a code-signing identity named **"Grain Development"** if your keychain has one, and with an ad-hoc signature (`-s -`) if not. A stable self-signed identity is recommended for development. Full Disk Access is granted to a code signature, so with an ad-hoc signature, which changes on every build, you'd have to grant it again after each rebuild. To create one: Keychain Access → Certificate Assistant → Create a Certificate…, choose Identity Type *Self Signed Root* and Certificate Type *Code Signing*. It doesn't need to be trusted.

```bash
app/build.sh --identity "Some Other Identity"   # override
```

## The `grain` CLI

```bash
cargo run --release -p grain-cli -- <command>
# or, after `make build`:
target/release/grain <command>
```

| Command | Description |
|---|---|
| `grain scan [PATH]` | Scan a folder, or the whole Data volume by default, and save a snapshot |
| `grain accounting` | Reconcile the scan with the disk, the way System Settings shows it |
| `grain categories [PATH]` | Size of each category, largest first. Uses the latest snapshot by default |
| `grain large [PATH]` | The largest files, with a minimum size (e.g. `500M`, `1.5G`) and a limit |
| `grain bench` | Measure the performance targets on a generated tree |

Run `grain <command> --help` for every option. Grant **Full Disk Access** to your terminal (System Settings → Privacy & Security → Full Disk Access) for a complete scan. Without it, protected folders such as Mail, Messages and Safari data show up as unreadable.

## Running the app

```bash
make app
open build.noindex/Grain.app
```

On first launch Grain shows onboarding and asks for **Full Disk Access**. Click **Open Settings**, turn Grain on, and the scan starts by itself within a couple of seconds. Later launches open the last snapshot right away and show its age, with a **Rescan** link.

## Testing

| Command | What it runs |
|---|---|
| `make test` | Every Rust test (core, CLI, FFI with its `test-hooks` feature), then `make ffi`, then every Swift test |
| `make test-swift` | Swift tests only, in parallel, then `make perf` |
| `make test-swift FILTER=LaunchFlowTests` | One Swift suite (or a regex like `"A\|B"`) |
| `make perf` | The timing-budget tests, alone and in an optimized build, so machine load can't skew them |
| `make lint` | `cargo fmt --check`, `clippy -D warnings` (all targets, all features), and the FFI lint |
| `scripts/check-ffi.sh` | Checks the universal library, the bindings and the C module, and that every native library Rust needs is linked in `Package.swift` |

- Swift tests use **Swift Testing** (`@Test`), run through `scripts/swift-test.sh`. That script sets `SDKROOT` and the Command Line Tools' testing plugin path.
- UI checks render views offscreen in light and dark and check text contrast (≥ 4.5:1) and layout.
- Steps that need a person (granting Full Disk Access for real, judging motion and feel, VoiceOver) are listed in [`docs/m2-unverified.md`](docs/m2-unverified.md).

## Performance

Measured on an Apple M1 with 8 GB of RAM, macOS 27, internal SSD (see [`docs/m1-results.md`](docs/m1-results.md)):

| | Result |
|---|---|
| Whole Data volume scan, with Full Disk Access | **2.28 M files, 190 GB in ~24 s** |
| Peak memory during that scan | ~281 MB (about 100 bytes per index node) |
| Snapshot on disk | ~57 MB. Loading it and printing categories takes 1.35 s |
| Map render, 2,000 blocks (optimized build) | ~2.3–3.0 ms (budget 6 ms) |
| Inspector detail on a large folder (2.5 M-node index) | ≤ 31 ms (budget 60 ms) |

The memory target is about 500 MB for a 5-million-node index plus its search index.

## Where Grain keeps its data

| What | Where |
|---|---|
| Snapshots | `~/Library/Application Support/Grain/snapshots/` |
| Cleanup history | `~/Library/Application Support/Grain/history.jsonl` |
| Bench tree (`grain bench --keep`) | `~/Library/Caches/Grain/bench-tree` |
| Build output | `build.noindex/` in the repository |

Nothing leaves your Mac.

## Roadmap

| Milestone | Scope | Status |
|---|---|---|
| **1. Engine + CLI** | Scan, index, accounting, classify, layout, safety; the `grain` CLI | ✅ Done |
| **2. App v1: the map** | UniFFI bridge, the SwiftPM app, onboarding, sidebar, map with lenses and motion, list and gallery, inspector, filters, ⌘K search, Quick Look, keyboard, Trash with Undo, history with Put Back, Settings, light and dark | 🚧 In progress (30 / 42 tasks) |
| **3. System and reclaim** | macOS and System Data screens, junk rules, Suggestions, Duplicates | Planned |
| **4. Live** | FSEvents updates, growth alerts, forecast, menu bar extra, admin helper | Planned |
| **5. Relevance and organize** | Files to review, Tidy Downloads, offload, iCloud cloud-only, uninstall, Time Machine exclusions | Planned |
| **6. Shrink and release** | Verified shrink, Shortcuts, Finder action, scheduled cleanups, notarized release, Homebrew cask | Planned |

**Out of scope:** a Mac App Store version (its sandbox restrictions rule out this kind of tool), any cloud or network feature, stripping app languages or architectures, editing inside the Photos library, and Windows or Linux.

## Documentation

- [Design spec](docs/superpowers/specs/2026-10-30-grain-storage-manager-design.md): what Grain does and how it's built.
- [UI design plan](docs/design/2026-10-30-grain-ui-design-plan.md): how every screen looks and moves.
- [Interactive mockup](docs/mockups/grain-disk-map.html)
- Milestone plans: [M1](docs/superpowers/plans/2026-10-30-m1-engine-cli.md), [M2](docs/superpowers/plans/2026-10-31-m2-app-map.md)
- Results and notes: [M1 results](docs/m1-results.md), [M1 engine notes](docs/m1-engine-notes.md), [M2 Rust notes](docs/m2-rust-notes.md), [M2 unverified steps](docs/m2-unverified.md)

## License

Not chosen yet. MIT or Apache-2.0 will be decided before the first public release (milestone 6). Until then, all rights reserved.
