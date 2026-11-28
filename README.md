<h1 align="center">Grain</h1>

<p align="center">
  <strong>See what's really filling your Mac, and get the space back safely.</strong><br>
  A fast, native storage manager for macOS. It runs entirely offline.
</p>

<p align="center">
  <img src="docs/images/disk-map.png" alt="Grain's disk map: the whole disk as zoomable blocks by category, with free space and a summary panel" width="900">
</p>

---

macOS's Storage settings show a few coloured bars. Two of them, **macOS** and **System Data**, are often the largest, and you can't look inside either one. Grain accounts for every byte on the disk and lays it out as a calm, zoomable map. It tells you what each thing is, and helps you clean up without the risk of losing something you needed.

- **Every byte accounted for:** the APFS container and its volumes, local snapshots, purgeable space, and anything Grain can't attribute. The totals are matched against System Settings' own labels, and any difference is shown, not hidden.
- **Safe by design:** Grain only ever moves items to the Trash, through Finder, so *Put Back* works. Every cleanup is kept in a history with Undo. Grain never empties the Trash and never deletes a file outright.
- **Private:** no network use at all: no telemetry, no update checks, no accounts. Grain never reads the contents of your files to watch them.
- **Native and fast:** a Rust engine scans a 2.3-million-file disk in about 25 seconds. The interface is SwiftUI, in light and dark.

## Features

### The disk map
- A zoomable treemap of the whole disk with three lenses: by **type** (Apps, Documents, Photos, Developer, Caches…), by **app** (each app with its data, caches and leftovers) and by **age**.
- Colour modes, filters, breadcrumbs, a list view and a file gallery with Quick Look.
- **⌘K search** across every file, flying the map to the result.
- An inspector for whatever you're pointing at: its size, what it is, who owns it, and what's safe to do with it.

### Free up space
- **Suggestions:** ranked, explained recommendations ("Xcode's build data, 21 GB, rebuilds itself"), each with the evidence, how sure Grain is, what happens if you remove it, and whether it comes back. Keep or Not now teach it what matters to you.
- **Junk files:** caches, logs, package-manager stores, old simulators and leftovers from apps you've deleted, found by a set of [readable rules](rules/) grouped by how safe they are to remove.
- **Duplicates:** identical files and folders, similar projects, and APFS clones. One copy is always kept.
- **macOS and System Data, explained:** each item that makes up these totals, with an explanation and what you can do about it.

### Over time
- **Live updates:** while Grain runs, new and deleted files show up within seconds, with no rescan.
- **Storage Health:** Grain learns how your disk usually grows and flags what's unusual, with the evidence: a sudden jump, caches that keep coming back, build artifacts piling up, free space falling faster than usual, background writers.
- **Growth:** used space day by day, what grew by app, folder or category, and a forecast ("Full in about 4 months").
- **Live activity:** what is growing right now, which apps write in the background, and alerts when something grows fast.

<p align="center">
  <img src="docs/images/storage-health.png" alt="Storage Health flagging a sudden 16 GB jump against a usual week of about 1 GB, with the weekly chart and evidence" width="820">
</p>

### Menu bar
- A small gauge in the menu bar, with an amber dot when space runs low or Storage Health finds something.
- A popover with free space, this week's change, the top suggestions, and Open Grain. Closing the window keeps Grain there. It can also launch at login.
- Optional notifications for fast growth, low space, health findings and a weekly summary. Grain asks for permission once, never at launch.

### Command line
The same engine as a `grain` CLI, with JSON output: scan, accounting, categories, large files, junk, duplicates, suggestions, history, health and live activity. See [Command line](#command-line) below.

## Install

There's no signed release yet. Build from source as shown below. A notarized download and a Homebrew cask are planned.

## Building from source

**Requirements**

- macOS 15 or later, on Apple Silicon or Intel.
- **Command Line Tools** (`xcode-select --install`). Xcode isn't needed: the app builds with SwiftPM and a script.
- **Rust** (stable) via [rustup](https://rustup.rs), with both macOS targets:
  ```bash
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  ```
- About 5 GB of free disk space for the builds.

**Build and run**

```bash
git clone https://github.com/ajayuhjain89/grain.git
cd grain
make doctor      # checks your setup and picks a macOS SDK
make app         # builds build.noindex/Grain.app (universal, release, signed)
open build.noindex/Grain.app
```

On first launch, Grain asks for **Full Disk Access**. Click **Open Settings**, turn Grain on, and the scan starts by itself. Later launches open the last snapshot straight away and catch up on what changed since.

<details>
<summary><strong>Code signing</strong></summary>

`app/build.sh` signs with a code-signing identity named **"Grain Development"** if your keychain has one, and ad hoc otherwise. Full Disk Access is tied to the signature, and an ad-hoc signature changes with every build. So for development, create a stable self-signed identity: open Keychain Access, choose Certificate Assistant › Create a Certificate…, then pick Identity Type *Self Signed Root* and Certificate Type *Code Signing*. To use a different identity:

```bash
app/build.sh --identity "Some Other Identity"
```
</details>

<details>
<summary><strong>All build targets</strong></summary>

| Command | What it does |
|---|---|
| `make build` | Release build of the Rust workspace |
| `make universal` | Universal `grain` CLI binary |
| `make ffi` | Universal `libgrain_ffi.a`, Swift bindings and C module, copied into `app/` |
| `make app` | `make ffi`, then `app/build.sh` → `build.noindex/Grain.app` |
| `make dmg` | `make app`, plus `build.noindex/Grain-local.dmg` |
| `make clean-rust` | `cargo clean` |
</details>

## Command line

```bash
cargo run --release -p grain-cli -- <command>
# or, after `make build`:
target/release/grain <command>
```

| Command | What it does |
|---|---|
| `grain scan [PATH]` | Scan a folder, or the whole Data volume, and save a snapshot |
| `grain accounting` | Reconcile the scan with the disk, the way System Settings shows it |
| `grain categories [PATH]` | Size of each category, largest first |
| `grain large [PATH]` | The largest files (`--min 500M`, `--top 50`) |
| `grain junk [PATH]` | Files the cleanup rules found, by safety and rule |
| `grain dupes [PATH]` | Identical files and folders, and similar projects |
| `grain suggestions [PATH]` | What Grain suggests removing, ranked, with how sure it is |
| `grain history` | One line per recorded day: used, free, freed, top grower |
| `grain health` | Storage Health: what looks unusual, with evidence, and the forecast |
| `grain activity` | Growth per folder in the last hour |
| `grain bench` | Measure the performance targets on a generated tree |

Every command takes `--json`. Run `grain <command> --help` for every option. To scan the whole disk, give your terminal Full Disk Access (System Settings › Privacy & Security › Full Disk Access).

## How it works

```
┌──────────────────────────── Grain.app (SwiftUI) ─────────────────────────────┐
│  Map · Sidebar · Inspector · Suggestions · Junk · Duplicates · Health ·      │
│  Growth · Live activity · Menu bar · Settings                                │
│  FSEvents watcher · Trash via Finder · Quick Look · Vision · Notifications   │
└───────────────────────────────────┬──────────────────────────────────────────┘
                                    │  UniFFI (generated Swift bindings,
                                    │  one universal static library)
┌───────────────────────────────────┴──────────────────────────────────────────┐
│  grain-ffi   the Engine: generations, locks, background work, panic guard    │
├──────────────────────────────────────────────────────────────────────────────┤
│  grain-core  scan · index · live (incremental updates) · accounting ·        │
│              classify · layout · lens · junk · dupes · relevance ·           │
│              history · activity · health · safety · store                    │
└──────────────────────────────────────────────────────────────────────────────┘
        ▲
        └── grain-cli (`grain`): the same core, with JSON output
```

- **Rust (`core/`)** does anything that touches many files or needs speed. That means walking the disk, indexing, sizing, classifying, treemap layout, search, applying live changes, and the history and health maths.
- **Swift (`app/`)** does anything that needs Apple's frameworks: the interface, FSEvents, moving to the Trash (so Put Back works), Quick Look, Vision and notifications.
- **The bridge (`ffi/`)** is a UniFFI crate. `make ffi` builds it for arm64 and x86_64 and joins the two into one static library. The SwiftPM app links it through a C module, so no Xcode project is involved.
- **Cleanup rules** live in [`rules/`](rules/) as TOML. Each rule says what it matches, how safe it is, what removing it does, and whether it comes back. Every rule has a fixture test.

<details>
<summary><strong>Repository layout</strong></summary>

```
grain/
├── core/       Rust engine
├── ffi/        UniFFI bridge (grain-ffi)
├── cli/        The `grain` command-line tool
├── app/        SwiftPM app (Sources/Grain, Tests/GrainTests, build.sh)
├── rules/      Cleanup rules (TOML)
├── scripts/    doctor, test runner, FFI checks, lints, UI audit
├── docs/       Design, plans, mockups, results
└── Makefile
```
</details>

## Performance

Measured on an Apple M1 with 8 GB of RAM:

| | |
|---|---|
| Whole-disk scan | 2.28 M files, 190 GB in about 24 s, with a peak of about 281 MB of memory |
| Next launch | Opens the saved snapshot straight away, then catches up on changes in seconds |
| A burst of changes across 1,000 folders | Applied in 36 ms |
| Idle CPU, menu bar only | About 1.8 % on average, 0 % most of the time |
| Idle CPU, window open | About 8 % on average |
| Map render, 2,000 blocks | About 3 ms |

## Privacy

Grain makes **no network connections**: no telemetry, no crash reporting, no update checks, no accounts. Everything it knows stays in `~/Library/Application Support/Grain/`:

| What | File |
|---|---|
| The last scan, so launches are instant | `snapshots/` |
| Cleanup history (every trash and Put Back) | `history.jsonl` |
| Disk history for Growth and Storage Health | `history-<volume>.v1.log` (mode 0600) |
| What you kept and dismissed | `learning.v1.json`, `overrides.json` |
| Your category rules | `category-rules.json` |
| Duplicate-check and relevance caches | `dupes-hashes.v2.bin`, `relevance.v1.bin` |

To watch for changes, Grain uses folder-level file system events and never opens your files. It reads file contents only for the duplicate check (to compare identical files) and for relevance (text and images, on device, with Vision).

## Testing

| Command | What it runs |
|---|---|
| `make test` | Every Rust test, then every Swift test, then the performance budgets |
| `make lint` | `cargo fmt --check`, `clippy -D warnings`, and the FFI lint |
| `make perf` | The timing budgets, in an optimized build |
| `scripts/app-lint.sh` | Checks on the Swift sources |
| `scripts/ui-audit.sh` | Opens a real window and checks every screen in light and dark for clipping, contrast and layout |

Swift tests use Swift Testing. Views are also rendered offscreen in both themes and checked for text contrast (at least 4.5:1).

## Roadmap

- **Relevance and organize:** "Files to review" for screenshots and downloads, tidying Downloads, offloading to another disk, making iCloud files cloud-only, uninstalling unused apps, Time Machine exclusions, external disks.
- **Shrink and release:** verified shrink, Shortcuts, a Finder "Analyze with Grain" action, scheduled safe cleanups, a notarized release and a Homebrew cask.

Out of scope: a Mac App Store version (the sandbox rules out this kind of tool), any cloud feature, stripping app languages or architectures, editing inside the Photos library, and Windows or Linux.

## Documentation

- [Design](docs/superpowers/specs/2026-10-30-grain-storage-manager-design.md): what Grain does and how it's built.
- [UI design plan](docs/design/2026-10-30-grain-ui-design-plan.md): how every screen looks and moves.
- [Live design](docs/superpowers/specs/2026-11-26-m4-live-design.md): live updates, history, Storage Health and the menu bar.
- Results and measurements: [`docs/`](docs/) (`m1-results.md` … `m4-results.md`).

## License

No license has been chosen yet, so all rights are reserved for now. An open-source license (MIT or Apache-2.0) will be added before the first release.
