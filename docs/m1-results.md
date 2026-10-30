# Milestone 1: acceptance results

Measured on 2026-10-31 on this Mac: Apple M1 (8 cores), 8 GB RAM, macOS 27.0.1
(26A434), internal SSD, 245 GB APFS container. Binary: `cargo run --release -p grain-cli`
at the Task 13 commit on `m1-engine-cli`. Every run was read-only except Grain's own
files: the snapshot in `~/Library/Application Support/Grain/snapshots/` and the bench tree
in `~/Library/Caches/Grain/bench-tree`. The bench tree was deleted before the real-disk
scan, so its 1M files are not in the numbers below.

**Fix wave (2026-10-31, commits c3c220c..d4522ba):** the accounting, categories, System
Data composition and bench sections below were re-measured with the fixed release binary
(`cargo build --release -p grain-cli`), with Full Disk Access. The first real-disk scan and
the "With the plan's pinned mapping" table are kept as history.

## Real-disk scan

`grain scan` (the whole Data volume, `/System/Volumes/Data`):

```
Couldn't read 933 folders. Grant Full Disk Access for a complete scan.
Scanned        /System/Volumes/Data
Files          2,193,425
Size           175 GB
Elapsed        22.4 s
Unreadable     933 folders
Snapshot       /Users/ayushjain/Library/Application Support/Grain/snapshots/46C61F5D-221C-435C-9EE9-FFB6FD84EEF1.bin
```

| | |
|---|---|
| Scan time | 22.4 s (first run); 19.7 s on a repeat run (both with the file cache warm from earlier work) |
| Files | 2,193,425 non-directory entries; 308,520 folders; 2,501,945 index nodes |
| Unreadable | 933 folders |
| Full Disk Access | **Not granted** to the process that ran the scan (Claude Code's shell). 624 of the 933 folders are TCC-protected folders under `~/Library` (AddressBook, CallHistoryDB, Mail and Messages data, FaceTime, Knowledge, ...). Most of the other 309 are root-only system folders (`/private/var/folders` of other users: 186, `/private/var/db`: 60, `/private/var/spool`: 15, ...), which Full Disk Access may not open either |
| Scan with Full Disk Access | Measured later the same day, after the user granted Full Disk Access to Claude. See "With Full Disk Access" below |
| Cloud-only folders | 0 |
| Peak RSS | `scan`: 257 MB (103 B/node); `categories` from the snapshot: 242 MB (97 B/node) |
| Snapshot | 57 MB on disk; `grain categories` (load + totals) runs in 1.35 s |

Real-disk scan time is about 9–10 s per million files, against 5.5 s on the synthetic
bench tree: real folders are smaller (7 files per folder against 31) and names are longer.
The scan is kernel-bound (`/usr/bin/time`: 3 s user, 70 s sys for 20.6 s wall).
Rayon thread counts (`RAYON_NUM_THREADS`, same scan, `--no-snapshot`):

| Threads | Wall | sys |
|---|---|---|
| 4 | 24.4 s | 41 s |
| **8 (default, = cores)** | **19.7 s** | 70 s |
| 16 | 23.0 s | 124 s |
| 24 | 25.6 s | 124 s |

The default is already the best of these, so the thread count was not changed.

### With Full Disk Access

The same release binary, re-run after Full Disk Access was granted. `/bin/ls ~/Library/Messages` succeeds:

| | Without Full Disk Access | With Full Disk Access | Fix wave, with Full Disk Access |
|---|---|---|---|
| Files | 2,193,425 | **2,320,968** | **2,275,343** (hard links now counted once, like `allocated`) |
| Index nodes | 2,501,945 | | 2,659,393 |
| Scanned | 175.07 GB | **188.68 GB** | 189.88 GB |
| Unreadable folders | 933 | **236** (0 under `~/Library`; the rest are root-only system folders) | 236 |
| Unattributed | 20.85 GB | **8.34 GB** | 8.37 GB |
| Elapsed | 22.4 s | 25.5 s | 24.3 s (28.2 s wall with `/usr/bin/time`) |
| Peak RSS (`/usr/bin/time -l`) | 257 MB | 284 MB | 281 MB |
| `settings.macos` | 32.50 GB (plan mapping) | 32.50 GB (plan mapping) | **33.88 GB** (reconciled mapping) |
| `settings.system_data` | 54.76 GB (plan mapping) | 42.47 GB (plan mapping) | **98.25 GB** (reconciled mapping) |
| Other | 46.78 GB | 57.11 GB | 57.12 GB |
| Messages | 0 | 0.98 GB | 0.98 GB |

Full Disk Access moves about 12.5 GB from Unattributed into categories: mostly Other
(+10.3 GB), plus Messages, Documents, Photos and Videos.

## Accounting

`grain accounting` after the fix wave (from the fix-wave snapshot, with Full Disk Access;
2.19 s and 260 MB peak RSS, including the re-classification of the loaded snapshot):

```
Container      245 GB, 14 GB free
Volumes
  Macintosh HD  System       14 GB
  Preboot       Preboot      11 GB
  Recovery      Recovery    1.5 GB
  Update        Update       22 MB
  Data          Data        198 GB
  VM            VM          6.4 GB
Scanned        190 GB
Unattributed   8.4 GB
Purgeable      3.3 GB

System Settings view
  macOS               34 GB
  System Data         98 GB
  Everything else     99 GB
```

Exact bytes (`grain accounting --json`). The JSON now also names the booted volumes:
`booted_data_uuid` 46C61F5D-221C-435C-9EE9-FFB6FD84EEF1 (Data) and `booted_system_uuid`
20ED1671-4214-4105-A80A-D284A2C2C4D0 (Macintosh HD).

| Field | Bytes | GB |
|---|---|---|
| Container capacity | 245,107,195,904 | 245.11 |
| Container free | 14,216,507,392 | 14.22 |
| System (Macintosh HD) | 13,658,357,760 | 13.66 |
| Preboot | 10,842,562,560 | 10.84 |
| Recovery | 1,537,318,912 | 1.54 |
| Update | 22,020,096 | 0.02 |
| VM | 6,442,745,856 | 6.44 |
| Data | 198,250,401,792 | 198.25 |
| Scanned | 189,875,425,280 | 189.88 |
| Unattributed | 8,374,976,512 | 8.37 |
| Purgeable | 3,266,306,697 | 3.27 |
| Local snapshots | none (`tmutil listlocalsnapshots /` lists none) | |
| `settings.macos` | 33,883,459,584 | 33.88 |
| `settings.system_data` | 98,245,939,200 | 98.25 |
| `settings.everything_else` | 98,761,289,728 | 98.76 |

Before the fix wave (plan mapping, no Full Disk Access, 17 GB free), the same command gave
macOS 32,502,935,552, System Data 54,762,725,376 and everything else 141,295,042,560 bytes.

## Categories

`grain categories` after the fix wave (with Full Disk Access; 2.08 s and 256 MB peak RSS,
including the re-classification of the loaded snapshot):

```
Category              Size   Share
Other                57 GB   30.1%
Apps                 42 GB   22.2%
Projects             24 GB   12.5%
Videos               17 GB    8.8%
Caches and temp      12 GB    6.4%
Developer            12 GB    6.3%
System internals     10 GB    5.4%
Archives            5.3 GB    2.8%
Photos              4.9 GB    2.6%
Documents           4.2 GB    2.2%
Messages            981 MB    0.5%
Audio               677 MB    0.4%
Cloud                 0 MB    0.0%
Total               190 GB  100.0%
```

Without Full Disk Access, Messages was 45 KB, because the Messages data is TCC-protected.

**Re-classifying a loaded snapshot** (the CLI now runs `classify::apply` and
`safety::apply` after every snapshot load) costs 0.84 s at 2,659,393 nodes (2.28M files):
classify 0.34 s and safety 0.50 s, best of three in a release build. The snapshot load
itself takes 0.66 s.

## System Settings comparison

System Settings › General › Storage, read by the user on 2026-10-31, the same day as the
scan (macOS 27.0.1, 26A434): **224.28 of 245.11 GB used**.

| System Settings row | GB |
|---|---|
| macOS (its detail sheet: "Apple Intelligence 13.94 GB") | 35.06 |
| System Data | 110.48 |
| Documents | 47.13 |
| Applications | 26.77 |
| Developer | 1.42 |
| Six small rows (Photos, Podcasts and four others) | 3.42 |
| **Sum** | **224.28** |

System Settings' 224.28 GB used is 4.28 GB below APFS's own used space (245.11 − 16.55 =
228.56 GB). Most of that is the 3.30 GB of purgeable space, which System Settings shows as
available.

### With the plan's pinned mapping (historical, pre-fix)

| | Grain | System Settings | Difference | Acceptance |
|---|---|---|---|---|
| macOS (System + Preboot + Recovery + VM + Update) | 32.50 GB | 35.06 GB | −2.56 GB | **fails** (limit 2.5 GB) |
| System Data | 54.76 GB | 110.48 GB | −55.72 GB | explained below |

### Corrected mapping (reconciled on this Mac)

The detail sheet shows that System Settings counts **Apple Intelligence inside macOS**.
Apple's System Data description includes swap and the sleep image, so the **VM volume
belongs to System Data**. The plan's mapping had both the other way round. Corrected:

- `macos` = System + Preboot + Recovery + Update volumes + the "Apple Intelligence and
  speech" group (`/System/Library/AssetsV2` on the Data volume).
- `system_data` = the current composition − "Apple Intelligence and speech" + the VM
  volume + Grain's **Other** category. System Settings has no "other": anything it can't
  put under Applications, Documents, Photos, Messages, iCloud or Developer is System Data.

| | Grain (corrected) | System Settings | Difference | Acceptance |
|---|---|---|---|---|
| macOS | 13.66 + 10.84 + 1.54 + 0.02 + 7.80 = **33.86 GB** | 35.06 GB | **−1.20 GB** | **passes** (limit 2.5 GB) |
| System Data | 54.76 − 7.80 + 6.44 + 46.78 = **100.18 GB** | 110.48 GB | **−10.30 GB** | explained below |

**The code now implements this mapping** (commit c3c220c). Live `grain accounting` with
Full Disk Access after the fix wave: **macOS 33.88 GB** (System Settings 35.06 GB:
−1.18 GB, passes) and **System Data 98.25 GB** (System Settings 110.48 GB: −12.23 GB,
explained below). These match the hand-computed "with Full Disk Access" table below to
within 0.03 GB.

Apple Intelligence's 13.94 GB is the 7.80 GB of `AssetsV2` on the Data volume plus about
6.14 GB of model cryptexes inside Preboot, which is already counted in full. That explains
why only the Data-volume part has to move.

The remaining −1.20 GB on macOS is within day-to-day movement of Preboot and Update (staged
updates and cryptex churn).

The remaining −10.30 GB on System Data is space that Grain assigns to a user-facing
category while System Settings puts it in System Data:
- **Apps:** Grain counts 42.4 GB (scan without Full Disk Access; 42.18 GB with it),
  against System Settings' 26.77 GB, so about +15.5 GB on Grain's side.
- **Documents-like:** Grain's Videos + Projects + Archives + Photos + Documents + Audio
  come to 51.6 GB, against Documents + Developer + the small rows at 51.97 GB, which
  matches closely.

**With Full Disk Access:** "Apple Intelligence and speech" stays at about 7.80 GB, since
System internals moved by only 0.03 GB.

| | Grain, corrected, with Full Disk Access | System Settings | Difference |
|---|---|---|---|
| macOS | 13.66 + 10.84 + 1.54 + 0.02 + 7.80 = **33.86 GB** | 35.06 GB | **−1.20 GB: passes** |
| System Data | 42.47 − 7.80 + 6.44 + 57.11 = **98.22 GB** | 110.48 GB | **−12.26 GB** |

The −12.26 GB reconciles to within 0.1 GB:
- Apps: +15.4 GB on Grain's side (42.18 against 26.77).
- Documents-like: +2.3 GB (54.29 against 51.97).
- Used space: System Settings shows 5.38 GB less than APFS (224.28 against 229.66 GB),
  mostly purgeable space and some movement between the two readings.

15.4 + 2.3 − 5.4 ≈ 12.3 GB.

So the System Data gap is the Apps difference: System Settings sizes apps more tightly
than Grain, for example by not counting app-adjacent data or cloned bytes. That is a
Milestone 3 refinement of the Apps category, not an accounting error. Every byte is still
placed: Grain's three buckets add up to APFS used space.

**Ruling:** `SettingsView` is changed to the corrected mapping in the Milestone 1 fix
wave. The plan's pinned arithmetic was an estimate made before the real reconciliation
that the spec asks for in Milestone 1 (spec §2.1 "Mapping to System Settings").

### What Grain counts as System Data

After the fix wave, `system_data` = System internals without "Apple Intelligence and
speech" + Caches and temp (without the Trash) + the Developer groups Docker, AI models,
Package managers, Toolchains, Simulators, Editors and tools + **Other** + Other accounts +
the **VM volume** + Unattributed. From `classify::group_totals` and `category_totals` on
the fix-wave snapshot (with Full Disk Access):

| Component | GB |
|---|---|
| **System internals without Apple Intelligence** (10.16 − 7.82) | **2.34** |
|   Swap and sleep image | 2.15 |
|   Logs and diagnostics | 0.19 |
| **Caches and temp** (Trash: 0) | **12.07** |
|   App caches | 8.31 |
|   Temporary files | 3.73 |
|   System caches | 0.02 |
| **Developer groups** | **11.90** |
|   Docker | 4.50 |
|   Package managers | 2.93 |
|   Toolchains | 2.78 |
|   Editors and tools | 1.68 |
|   AI models | 0.00 (49 KB) |
|   Simulators | 0 |
| **Other** | **57.12** |
| **Other accounts** | **0** |
| **VM volume** | **6.44** |
| **Unattributed** (Data in use 198.25 − scanned 189.88) | **8.37** |
| **Total** (= `settings.system_data`, 98,245,939,200 bytes) | **98.25** |

And `macos` = System 13.66 + Preboot 10.84 + Recovery 1.54 + Update 0.02 + Apple
Intelligence and speech 7.82 = **33.88 GB**.

### Explaining the difference

The remaining −12.23 GB on System Data is the Apps difference (Grain 42.18 GB against
System Settings' 26.77 GB), plus the Documents-like rows, less the used space System
Settings leaves out (purgeable space); see "With Full Disk Access" above. Every byte is
still placed: Grain's three buckets add up to APFS used space.

The unreadable folders are inside Unattributed (8.37 GB, which also holds APFS metadata).
The numbers move by a few GB between days (caches, swap, Docker), so only a same-day
comparison is meaningful.

## Bench

After the fix wave, the bench measures the memory target in a **fresh child process**
(`grain __bench-load <snapshot>`) that only loads the snapshot, because peak RSS is a
lifetime high-water mark and the in-process figure included the scan's transient builder.
The scan's own peak is a separate line, and `--json` adds `scan_peak_rss_bytes`.

**Memory target revised** (user decision, 2026-10-31; spec §5 "Memory for a 5M-node
index"): about 500 MB peak at 5M nodes for the index, so the bench now checks the
fresh-load peak against 100 B/node scaled to the tree (103.2 MB at 1,032,259 nodes). The
search index (about 40 B/node) comes on top of that. A smaller `Node` is only a fallback.

`cargo run --release -p grain-cli -- bench --files 1000000 --keep` (tree generated on this
run, scan warm):

```
Generating 1,000,000 sparse files in /Users/ayushjain/Library/Caches/Grain/bench-tree
Generated in 66.7 s
Bench tree  /Users/ayushjain/Library/Caches/Grain/bench-tree (1,000,000 files, 1,032,259 nodes, generated)

Measure                   Value      Target  Result
Scan (warm)              5.10 s   < 10.00 s  PASS
Snapshot load            328 ms    < 3.00 s  PASS
Peak RSS, fresh load    95.2 MB  < 103.2 MB  PASS
Search p95              0.41 ms     < 16 ms  PASS
Layout, 2,000 blocks    0.24 ms   < 4.00 ms  PASS

Index in memory: 82.3 MB, 80 B per node, about 398.6 MB at 5M nodes.
Scan peak RSS: 101.0 MB, 98 B per node, about 489.3 MB at 5M nodes (scan only: 89.4 MB).
Load peak RSS (fresh process, snapshot load only): 95.2 MB, 92 B per node, about 460.9 MB at 5M nodes.
Fresh load with the search index (21.0 MB, built in 147 ms): 207.0 MB, 201 B per node, about 1002.7 MB at 5M nodes.
Snapshot 17.3 MB saved in 247 ms. Search: 49 queries x 3 runs. Layout: the 2,000 largest files by logical size, median of 21 runs.
The scan is warm: `purge` needs root to drop the file cache.
```

Exit status 0: all five measurements pass. A second run on the reused tree also passed:
scan 7.24 s, load 346 ms, fresh-load peak 90.7 MB (88 B/node), scan peak 95.6 MB, search
p95 0.94 ms, layout 0.27 ms. The tree was deleted afterwards.

Earlier the same day, against the old 80 B/node target (82.6 MB), the fresh-load peak of
95.1 MB was a FAIL on three runs. The measurement did not change, only the target.

**M2 item, not a failure:** building the search index peaks at about 5 times its final
heap (about 207 MB of RSS for a 21 MB index at 1M nodes). The spec budgets the search
index at about 40 B/node on top of the index; milestone 2 should bound that transient
peak when it builds the search index in the app.

### Memory at 1M nodes, and at 5M

| What | 1M-node bench | B/node | At 5M nodes |
|---|---|---|---|
| Index itself (nodes 64 B + names + offsets) | 82.3 MB | 80 | 399 MB |
| Peak RSS, scan only | 92–97 MB | 89–94 | 445–470 MB |
| Peak RSS, scan + classify + safety + save (the bench's scan peak) | 97–107 MB | 94–104 | 470–520 MB |
| **Peak RSS, snapshot load only (fresh process: the bench's memory figure)** | **95.1 MB** | **92** | **461 MB** |
| Peak RSS, fresh load + search index build | 208 MB | 202 | 1,009 MB |
| Search index heap | 21.0 MB | 20 | 102 MB |
| Before the fix wave: scan then load in one process | 139–177 MB | 135–171 | 680–860 MB |
| **Real disk** (2.66M nodes, fix wave): `scan` peak | 281 MB | 106 | 528 MB |
| **Real disk**: `accounting` peak (load + re-classify + totals) | 260 MB | 98 | 489 MB |
| **Real disk**: search index heap (2.5M nodes, before the fix wave) | 100.6 MB | 40 | 201 MB |

The index alone is right at the target, 80 B/node on the bench's short names
(`f0123456.bin`). Every real process peak goes over it: loading adds allocator and
decompression overhead (a fresh load peaks at 92 B/node), classification adds about 10 MB
per 1M nodes, and real names are longer. Building the search index briefly needs about
5 times its final heap (208 MB peak for a 21 MB index), which matters if the target counts
the search index. No bounded fix gets under 80 B/node, because the node array alone is
64 B/node. Meeting the original 400 MB at 5M would need a smaller `Node` or an index that
is not fully resident. **Resolved:** the user revised the target to about 500 MB at 5M,
plus the search index (spec §5, 2026-10-31; see open finding 2). A smaller `Node` is the
fallback only if the app ever feels heavy.

### Other timings re-run on the Mac

- `cargo test --release -p grain-core layout -- --ignored --nocapture`: 5000x4000 gives 1,934 blocks, best of 20 0.85 ms; 5000x4400 gives 2,000 blocks, 0.88 ms. Target < 4 ms: PASS.
- `cargo test --release -p grain-core --features testkit search -- --ignored --nocapture`: 5M generated nodes, build 1.05 s on 8 threads, 146.1 MB heap (29.2 B/node). All 342 runs: p50 0.45 ms, p95 3.26 ms, max 8.59 ms (`s/ older:9y kind:messages`). Target < 16 ms: PASS.
- Search on the real snapshot (2,501,945 nodes): build 0.57 s, heap 100.6 MB (40.2 B/node), 16 queries x 3 runs: p50 0.02 ms, p95 2.03 ms, max 2.60 ms (`s/`).

## Open findings

1. **Local snapshot sizes.** There is no public API for the size of one local APFS snapshot. Their space is part of Unattributed, and `grain accounting` says "includes N local snapshots" when N > 0. This Mac has none right now, so the 8.37 GB Unattributed (with Full Disk Access) is the unreadable root-only folders plus APFS overhead. Still open.
2. ~~**Peak RSS over the 80 B/node target.**~~ **Closed** by the user's decision (2026-10-31, spec §5 "Memory for a 5M-node index"): about 500 MB peak at 5M nodes (about 100 B/node) for the index, plus the search index (about 40 B/node). Measured: fresh-load peak 88–92 B/node on the bench (about 440–461 MB at 5M), and on the real disk 98 B/node (`accounting`) and 106 B/node (`scan`). The bench now passes. The search-index build's transient peak (about 5x its heap) is an M2 item.
3. **Real-disk scan time. Open, watch in M2.**
   - The spec target, 1M files in under 10 s, is met on the bench (5.1–7.2 s).
   - It is slightly over on this real disk: 24.3 s for 2.28M files is about 10.7 s per
     1M files, or about 9.1 s per 1M index nodes (2.66M nodes). The scan is kernel-bound.
   - Candidates for M2:
     - a per-thread `getattrlistbulk` buffer instead of a fresh 256 KiB one per folder
     - pre-sizing the index builder
   - The app shows the snapshot instantly on launch, so a full rescan is never on the
     launch path.
   - The real disk's memory is covered by the revised target: 98–106 B/node, about
     490–530 MB at 5M nodes.
4. ~~**System Data mapping:** the 46.78 GB of Other is the likely reason for most of the difference from System Settings.~~ **Closed** in the fix wave: confirmed against the user's System Settings numbers, and `SettingsView` now counts Other (and the VM volume) as System Data and Apple Intelligence as macOS. Live result: macOS 33.88 GB against 35.06 GB, System Data 98.25 GB against 110.48 GB (see "System Settings comparison").
5. **Clearly misclassified on the real disk.** The top 10 "Other" folders by size, as a hint (allocated bytes of Other-category files, grouped by their 5-component display path):

   | Other bytes | Folder | Should probably be |
   |---|---|---|
   | 13.11 GB | `~/Library/Application Support/Claude` (11 GB `vm_bundles/claudevm.bundle/rootfs.img`, 1.2 GB `rootfs.img.zst`) | an app's VM disk image: Apps (Claude) or Developer › Docker-like VMs |
   | 4.22 GB | `~/.cache/lattice/models` (ONNX embedding models) | Developer › AI models (only 49 KB is classified there now) |
   | 3.03 GB | `~/Library/pnpm/store` | Developer › Package managers |
   | 2.24 GB | `~/Library/Application Support/Code` | Developer › Editors and tools |
   | 1.30 GB | `~/Library/Application Support/Zed` | Developer › Editors and tools |
   | 1.25 GB | `~/.cache/codex-runtimes/codex-primary-runtime` | Developer › Toolchains |
   | 1.25 GB | `~/.cache/codex-runtimes/codex-runtime-install-…` | Developer › Toolchains |
   | 0.91 GB | `/private/var/db/diagnostics/Special` | System internals › Logs and diagnostics |
   | 0.83 GB | `/opt/homebrew/Caskroom/miniconda/base` | Developer › Package managers / Toolchains |
   | 0.77 GB | `~/Library/Application Support/Google` | App data (Chrome, GoogleUpdater `crx_cache`): Apps or Caches |

   Also in Other: `/private/var/db/uuidtext` (0.75 GB, logs), `~/.cache/uv` (0.70 GB,
   package manager), `/Library/Developer/CommandLineTools` (1.31 GB, toolchain),
   `/opt/homebrew/share/google-cloud-sdk` (0.72 GB), `~/.claude/projects` (0.93 GB).
   Grouped by 4 components, Other is led by `~/Library/Application Support` (20.06 GB),
   `~/.cache/lattice` (4.24 GB), `~/Library/pnpm` (3.09 GB), `~/.cache/codex-runtimes`
   (2.50 GB) and `/private/var/db/diagnostics` (1.60 GB). Most of these are in System
   Data for System Settings, which supports finding 4.

   No other category looks clearly wrong in `grain large --top 20`. Of those 20 files: the
   videos, archives and PDF in `~/Downloads` are Videos, Archives and Documents; the
   Docker disk image is Developer; `/private/var/vm/sleepimage` and the Siri `AssetsV2`
   cryptexes are System internals; the app bundles' files are Apps. The rest are Other,
   and appear in the list above.
