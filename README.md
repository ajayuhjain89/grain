<div align="center">

# Grain

### Your Mac's disk, explained.

See what's really filling your Mac, and get the space back safely.<br>
A native disk space analyzer and cleaner for macOS: free, open source and fully offline.

[![macOS 15+](https://img.shields.io/badge/macOS-15%2B-000000?logo=apple&logoColor=white)](#requirements)
[![Apple Silicon and Intel](https://img.shields.io/badge/Apple%20Silicon%20%2B%20Intel-universal-555555)](#requirements)
[![Rust](https://img.shields.io/badge/engine-Rust-B7410E?logo=rust&logoColor=white)](core/)
[![SwiftUI](https://img.shields.io/badge/app-SwiftUI-F05138?logo=swift&logoColor=white)](app/)
[![License: MIT](https://img.shields.io/badge/license-MIT-2E7D32)](LICENSE)
[![No network](https://img.shields.io/badge/network-none-1565C0)](#privacy)

[Features](#features) ·
[Install](#install) ·
[Command line](#command-line) ·
[How it works](#how-it-works) ·
[Privacy](#privacy) ·
[FAQ](#faq) ·
[Contributing](#contributing)

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/disk-map-dark.png">
  <img src="docs/images/disk-map-light.png" alt="Grain's disk map: the whole disk as zoomable blocks by category, with free space and a summary of the disk" width="920">
</picture>

</div>

---

## Why Grain

Open **System Settings › General › Storage** and you get a few coloured bars. Two of them, **macOS** and **System Data**, are often the biggest, and you can't look inside either. The cleanup apps that promise to fix it ask you to trust a big "Clean" button.

Grain takes the opposite approach:

- **It shows everything.** Every byte on the disk is accounted for: the APFS container and its volumes, local snapshots, purgeable space, and anything Grain can't attribute, which is shown as such instead of hidden. Its totals are matched against System Settings' own labels, and any difference is explained.
- **It explains before it suggests.** Every suggestion says what the item is, what removing it does, whether it comes back, and how sure Grain is. Nothing is marked safe just because it's old.
- **It never deletes.** Removing anything means moving it to the Trash through Finder, so *Put Back* works. Every cleanup is recorded in a history with Undo. Grain never empties your Trash.
- **It stays on your Mac.** No network connections at all: no telemetry, no update checks, no accounts.

## Features

### 🗺️ A map of the whole disk

A calm, zoomable treemap of everything on the disk, grouped into categories that make sense: Apps, Documents, Photos, Videos, Developer, Caches, macOS, System Data and more.

- **Three lenses.** *Type* groups by what files are. *App* puts each app together with its data, caches and leftovers. *Age* shows how long since things were used.
- **Find anything.** ⌘K searches every file name and flies the map to the result. There are also filters, a sortable list view, and a gallery for photos and videos with Quick Look.
- **An inspector for everything.** Point at a block to see its size, what it is, which app owns it, and what's safe to do with it.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/inspector-dark.png">
    <img src="docs/images/inspector-light.png" alt="The map zoomed into Projects, with the inspector showing the Website folder's size, contents and what's safe to do with it" width="820">
  </picture>
</p>

### ✨ Free up space, with reasons

- **Suggestions.** A short, ranked list of what you could remove ("Xcode DerivedData · 27 GB · rebuilt on the next build"), split into *Safe to clean* and *Review first*. Each item opens with its evidence, how sure Grain is, what stays and what happens next. *Keep* and *Not now* teach Grain what matters to you.
- **Junk files.** Caches, logs, package-manager stores, old simulators and leftovers from apps you've deleted. They're found by [readable rules](rules/) grouped by how safe they are to remove.
- **Duplicates.** Identical files and folders, similar projects and APFS clones. One copy is always kept, and personal files start unticked.
- **macOS and System Data, opened up.** Each item that makes up these totals, with what it is and what you can do about it.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/suggestions-dark.png">
    <img src="docs/images/suggestions-light.png" alt="Suggestions: 48 GB you could free, split into Safe to clean and Review first, each with a reason" width="820">
  </picture>
</p>

<table>
  <tr>
    <td width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/junk-files-dark.png">
        <img src="docs/images/junk-files-light.png" alt="Junk files grouped by how safe they are to remove">
      </picture>
    </td>
    <td width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/duplicates-dark.png">
        <img src="docs/images/duplicates-light.png" alt="Duplicates: identical files and folders, keeping one copy of each">
      </picture>
    </td>
    <td width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/system-data-dark.png">
        <img src="docs/images/system-data-light.png" alt="System Data broken down into its parts, each with an explanation">
      </picture>
    </td>
  </tr>
  <tr>
    <td align="center"><sub><b>Junk files</b>: by how safe they are</sub></td>
    <td align="center"><sub><b>Duplicates</b>: one copy always kept</sub></td>
    <td align="center"><sub><b>System Data</b>: finally explained</sub></td>
  </tr>
</table>

### 📈 Your disk over time

- **Live updates.** While Grain runs, new and deleted files show up within seconds, with no rescan. At launch, it catches up on what changed while it was closed.
- **Storage Health.** Grain learns how your disk usually grows, then points out what's unusual, with the evidence: a sudden jump, caches that keep coming back, build artifacts piling up, free space falling faster than usual, and apps writing heavily in the background.
- **Growth.** Used space day by day, with cleanups marked; what grew by app, folder or category; and a forecast ("Full in about 4 months").
- **Live activity.** What's growing right now, which apps write in the background, and an alert when something grows fast.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/storage-health-dark.png">
    <img src="docs/images/storage-health-light.png" alt="Storage Health flagging that Docker grew 14 GB this week against a usual week of about 1 GB, with a weekly chart" width="820">
  </picture>
</p>

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/growth-dark.png">
        <img src="docs/images/growth-light.png" alt="Growth: used space per day with cleanup markers and what grew">
      </picture>
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/live-activity-dark.png">
        <img src="docs/images/live-activity-light.png" alt="Live activity: folders growing now with rates and sparklines">
      </picture>
    </td>
  </tr>
  <tr>
    <td align="center"><sub><b>Growth</b>: what grew, day by day</sub></td>
    <td align="center"><sub><b>Live activity</b>: what's growing right now</sub></td>
  </tr>
</table>

### 🔘 In the menu bar

A small gauge in the menu bar shows how full the disk is, with an amber dot when space runs low or Storage Health finds something. Its popover shows free space, this week's change, the top suggestions and *Open Grain*. Closing the window keeps Grain there. It can launch at login and send notifications if you ask it to: Grain asks once, through a card, never at launch.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/menu-bar-dark.png">
    <img src="docs/images/menu-bar-light.png" alt="The menu bar popover with free space, this week, Storage Health and top suggestions" width="340">
  </picture>
</p>

### ⌨️ A command line too

Everything the app knows is also available as `grain`, with JSON output for scripts. See [Command line](#command-line).

## Install

Download the latest `.dmg` from [Releases](https://github.com/ajayuhjain89/grain/releases/latest) or the [website](https://grain-eight-jet.vercel.app/install), which walks through the first launch screen by screen.

> [!NOTE]
> Grain isn't notarized by Apple yet. It's made by a student, and the Apple Developer account that notarization needs costs $99 a year, which isn't in the budget yet. So the first time you open it, macOS asks you to confirm once in **System Settings › Privacy & Security**. All the code is here, so you can read it, check the release's SHA-256, or build it yourself, as below. If Grain helps you, you can [buy me a coffee](https://buymeacoffee.com/ayushjjainn) toward the $99; once it's covered, the warning goes away for everyone. Grain will stay free, with no paid version: support goes to notarization first, then to keeping Grain maintained as macOS changes. It takes a few minutes, and Xcode isn't needed.

### Requirements

- macOS 15 or later, on Apple Silicon or Intel.
- The **Command Line Tools**: `xcode-select --install`.
- **Rust** (stable) from [rustup.rs](https://rustup.rs), with both macOS targets.
- About 5 GB of free disk space for the builds.

### Build and run

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
git clone https://github.com/ajayuhjain89/grain.git
cd grain
make doctor      # checks your setup and picks a macOS SDK
make app         # builds build.noindex/Grain.app (universal, release, signed)
open build.noindex/Grain.app
```

On first launch, Grain asks for **Full Disk Access** so it can see the whole disk. Click **Open Settings**, turn Grain on, and the first scan starts by itself. After that, launches open the saved snapshot straight away and catch up on what changed.

<details>
<summary><b>Code signing for development</b></summary>
<br>

`app/build.sh` signs with a code-signing identity named **"Grain Development"** if your keychain has one, and ad hoc otherwise. macOS ties Full Disk Access to the signature, and an ad-hoc signature changes with every build, so you'd have to grant access again each time.

To create a stable identity, open Keychain Access and choose Certificate Assistant › Create a Certificate…. Pick Identity Type *Self Signed Root* and Certificate Type *Code Signing*. It doesn't need to be trusted. To use a different identity:

```bash
app/build.sh --identity "Some Other Identity"
```
</details>

<details>
<summary><b>All build targets</b></summary>
<br>

| Command | What it does |
|---|---|
| `make doctor` | Check the toolchain and pick a macOS SDK that can build SwiftUI's macros |
| `make build` | Release build of the Rust workspace |
| `make universal` | A universal `grain` CLI binary |
| `make ffi` | The universal engine library, Swift bindings and C module, copied into `app/` |
| `make app` | `make ffi`, then `app/build.sh` → `build.noindex/Grain.app` |
| `make dmg` | `make app`, plus `build.noindex/Grain-local.dmg` |
| `make clean-rust` | `cargo clean` |
</details>

## Command line

The `grain` tool runs the same engine as the app.

```bash
make build
target/release/grain <command>        # or: cargo run --release -p grain-cli -- <command>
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

Every command takes `--json`. Run `grain <command> --help` for all options. To scan the whole disk, give your terminal Full Disk Access first (System Settings › Privacy & Security › Full Disk Access).

```console
$ grain health
1 thing looks unusual

Docker grew 16 GB since Wednesday
  It usually grows about 1 GB a week.
  Grew: 16 GB (since Wednesday)
  Usually: 1 GB a week (over 6 weeks)

Not filling up soon
```

## How it works

```
┌──────────────────────────── Grain.app (SwiftUI) ─────────────────────────────┐
│  Map · Inspector · Suggestions · Junk · Duplicates · System Data · Health ·  │
│  Growth · Live activity · Menu bar · Settings                                │
│  FSEvents watcher · Trash via Finder · Quick Look · Vision · Notifications   │
└───────────────────────────────────┬──────────────────────────────────────────┘
                                    │  UniFFI: generated Swift bindings over
                                    │  one universal static library
┌───────────────────────────────────┴──────────────────────────────────────────┐
│  grain-ffi   the Engine: generations, locks, background work, panic guard    │
├──────────────────────────────────────────────────────────────────────────────┤
│  grain-core  scan · index · live updates · accounting · classify · layout ·  │
│              lenses · junk rules · duplicates · relevance · history ·        │
│              activity · Storage Health · safety · snapshots                  │
└──────────────────────────────────────────────────────────────────────────────┘
        ▲
        └── grain-cli (`grain`): the same core, with JSON output
```

- **Rust (`core/`)** does anything that touches many files or needs speed: a parallel disk walk, the index and its compressed snapshot, sizing and accounting, classification, the treemap layout, name search, applying live changes, and the history and health maths.
- **Swift (`app/`)** does anything that needs Apple's frameworks: the interface, FSEvents, the Trash (so *Put Back* works), Quick Look, Vision and notifications.
- **The bridge (`ffi/`)** is a [UniFFI](https://github.com/mozilla/uniffi-rs) crate. `make ffi` builds it for arm64 and x86_64 and joins the two into one static library. The SwiftPM app links it through a C module, so no Xcode project is involved.
- **Cleanup rules** are TOML files in [`rules/`](rules/). Each rule says what it matches, how safe it is, what removing it does, whether it comes back and what stays. Every rule has a fixture test.

<details>
<summary><b>Repository layout</b></summary>
<br>

```
grain/
├── core/       Rust engine (grain-core)
├── ffi/        UniFFI bridge (grain-ffi)
├── cli/        The `grain` command-line tool
├── app/        SwiftPM app: Sources/Grain, Tests/GrainTests, build.sh, Info.plist
├── rules/      Cleanup rules, one TOML file per family
├── scripts/    doctor, test runner, FFI checks, lints, UI audit
├── docs/       Design, plans, mockups, measured results, images
└── Makefile
```
</details>

## Performance

Measured on an Apple M1 Mac with 8 GB of RAM:

| | |
|---|---|
| Whole-disk scan | **2.28 M files, 190 GB in about 24 s**, with a peak of about 281 MB of memory |
| Next launch | Opens the saved snapshot straight away, then catches up on changes in seconds |
| A burst of changes across 1,000 folders | Applied in **36 ms** |
| Idle CPU, in the menu bar | **About 1.8 %** on average, 0 % most of the time |
| Idle CPU, window open | About 8 % on average |
| Map render, 2,000 blocks | About 3 ms |

The full measurements are in [`docs/`](docs/) (`m1-results.md` to `m4-results.md`).

## Privacy

Grain makes **no network connections**. There's no telemetry, crash reporting, update check or account. Everything it knows stays in `~/Library/Application Support/Grain/`:

| What | Where |
|---|---|
| The last scan, so launches are instant | `snapshots/` |
| Cleanup history: every trash and Put Back | `history.jsonl` |
| Disk history for Growth and Storage Health | `history-<volume>.v1.log` (readable only by you) |
| What you kept and dismissed | `learning.v1.json`, `overrides.json` |
| Your category rules | `category-rules.json` |
| Duplicate-check and relevance caches | `dupes-hashes.v2.bin`, `relevance.v1.bin` |

To watch for changes, Grain uses folder-level file system events and never opens your files. File contents are read in only two places, both on your Mac: the duplicate check, to compare identical files, and relevance, which reads text and images with Apple's Vision framework. Delete the folder above and Grain forgets everything.

## FAQ

<details>
<summary><b>Is it safe to let Grain clean things?</b></summary>
<br>

Grain only moves items to the Trash, using Finder's own mechanism, so *Put Back* works and nothing is gone until you empty the Trash yourself. Every cleanup is in *Cleanup history* with Undo. Personal files are never ticked for you. Locations Grain protects, like your Documents, Photos library and Mail, are refused or warned about.
</details>

<details>
<summary><b>Why does it need Full Disk Access?</b></summary>
<br>

Without it, macOS hides folders like Mail, Messages and parts of `~/Library` from every app. Grain would then show them as unreadable, and its totals wouldn't add up. Full Disk Access lets it see everything. It still never sends anything anywhere.
</details>

<details>
<summary><b>Why don't Grain's numbers match System Settings exactly?</b></summary>
<br>

They're close, and Grain shows where they differ and why: purgeable space, local snapshots, files shared by APFS clones, and space Grain couldn't attribute. Grain never hides a difference.
</details>

<details>
<summary><b>Why isn't it on the Mac App Store?</b></summary>
<br>

The App Store sandbox doesn't allow an app to see the whole disk, which is the point of Grain. It will be distributed as a notarized download and through Homebrew.
</details>

<details>
<summary><b>Does it run on Intel Macs?</b></summary>
<br>

Yes. The app and the CLI are universal binaries for Apple Silicon and Intel, on macOS 15 or later.
</details>

## Roadmap

- [x] Disk map with lenses, search, inspector and Trash with Put Back
- [x] Suggestions, Junk files, Duplicates, and the macOS and System Data screens
- [x] Live updates, Storage Health, Growth, Live activity and the menu bar
- [ ] **Files to review:** screenshots and downloads you probably don't need, sorted by relevance
- [ ] **Organize:** tidy Downloads, offload to another disk, make iCloud files cloud-only, uninstall unused apps
- [ ] Time Machine exclusions and external disks
- [ ] Verified shrink, Shortcuts and a Finder "Analyze with Grain" action
- [ ] A notarized release and a Homebrew cask

**Out of scope:** a Mac App Store version, any cloud feature, stripping languages or architectures from apps, editing inside the Photos library, and Windows or Linux.

## Contributing

Contributions are welcome, from a better cleanup rule to a whole feature. Start with [CONTRIBUTING.md](CONTRIBUTING.md), which covers setup, the tests to run and the few rules that keep Grain trustworthy. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md). To report a security problem, see [SECURITY.md](SECURITY.md). Changes are listed in the [CHANGELOG](CHANGELOG.md).

### Running the tests

| Command | What it runs |
|---|---|
| `make test` | Every Rust test, then every Swift test, then the performance budgets |
| `make lint` | `cargo fmt --check`, `clippy -D warnings`, and the FFI lint |
| `make perf` | The timing budgets, in an optimized build |
| `scripts/app-lint.sh` | Checks on the Swift sources |
| `scripts/ui-audit.sh` | Opens a real window and checks every screen in light and dark for clipping, contrast and layout |

## Acknowledgements

Grain is built on [Rust](https://www.rust-lang.org) and [SwiftUI](https://developer.apple.com/xcode/swiftui/), with [UniFFI](https://github.com/mozilla/uniffi-rs), [rayon](https://github.com/rayon-rs/rayon), [serde](https://serde.rs), [bincode](https://github.com/bincode-org/bincode), [zstd](https://github.com/gyscos/zstd-rs), [BLAKE3](https://github.com/BLAKE3-team/BLAKE3), [globset](https://github.com/BurntSushi/ripgrep/tree/master/crates/globset), [clap](https://github.com/clap-rs/clap) and [objc2](https://github.com/madsmtm/objc2).

## License

Grain is released under the [MIT License](LICENSE).
