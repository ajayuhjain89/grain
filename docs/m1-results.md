# Milestone 1: acceptance results

Measured on 2026-10-31 on this Mac: Apple M1 (8 cores), 8 GB RAM, macOS 27.0.1
(26A434), internal SSD, 245 GB APFS container. Binary: `cargo run --release -p grain-cli`
at the Task 13 commit on `m1-engine-cli`. Every run was read-only except Grain's own
files: the snapshot in `~/Library/Application Support/Grain/snapshots/` and the bench tree
in `~/Library/Caches/Grain/bench-tree`. The bench tree was deleted before the real-disk
scan, so its 1M files are not in the numbers below.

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

| | Without Full Disk Access | With Full Disk Access |
|---|---|---|
| Files | 2,193,425 | **2,320,968** |
| Scanned | 175.07 GB | **188.68 GB** |
| Unreadable folders | 933 | **236** (0 under `~/Library`; the rest are root-only system folders) |
| Unattributed | 20.85 GB | **8.34 GB** |
| Elapsed | 22.4 s | 25.5 s |
| Peak RSS (`/usr/bin/time -l`) | 257 MB | 284 MB |
| `settings.macos` (plan mapping) | 32.50 GB | 32.50 GB |
| `settings.system_data` (plan mapping) | 54.76 GB | 42.47 GB |
| Other | 46.78 GB | 57.11 GB |
| Messages | 0 | 0.98 GB |

Full Disk Access moves about 12.5 GB from Unattributed into categories: mostly Other
(+10.3 GB), plus Messages, Documents, Photos and Videos.

## Accounting

`grain accounting` (from the snapshot above):

```
Container      245 GB, 17 GB free
Volumes
  Macintosh HD  System       14 GB
  Preboot       Preboot      11 GB
  Recovery      Recovery    1.5 GB
  Update        Update       22 MB
  Data          Data        196 GB
  VM            VM          6.4 GB
Scanned        175 GB
Unattributed   21 GB
Purgeable      3.3 GB

System Settings view
  macOS               33 GB
  System Data         55 GB
  Everything else    141 GB
```

Exact bytes (`grain accounting --json`):

| Field | Bytes | GB |
|---|---|---|
| Container capacity | 245,107,195,904 | 245.11 |
| Container free | 16,546,492,416 | 16.55 |
| System (Macintosh HD) | 13,658,357,760 | 13.66 |
| Preboot | 10,842,562,560 | 10.84 |
| Recovery | 1,537,318,912 | 1.54 |
| Update | 21,954,560 | 0.02 |
| VM | 6,442,741,760 | 6.44 |
| Data | 195,920,486,400 | 195.92 |
| Scanned | 175,074,131,968 | 175.07 |
| Unattributed | 20,846,354,432 | 20.85 |
| Purgeable | 3,304,112,777 | 3.30 |
| Local snapshots | none (`tmutil listlocalsnapshots /` lists none) | |
| `settings.macos` | 32,502,935,552 | 32.50 |
| `settings.system_data` | 54,762,725,376 | 54.76 |
| `settings.everything_else` | 141,295,042,560 | 141.30 |

## Categories

`grain categories`:

```
Category              Size   Share
Other                47 GB   26.7%
Apps                 42 GB   24.1%
Projects             22 GB   12.7%
Videos               16 GB    9.4%
Developer            12 GB    6.8%
Caches and temp      12 GB    6.8%
System internals     10 GB    5.8%
Archives            5.3 GB    3.0%
Photos              4.3 GB    2.4%
Documents           3.3 GB    1.9%
Audio               677 MB    0.4%
Messages              0 MB    0.0%
Cloud                 0 MB    0.0%
Total               175 GB  100.0%
```

Messages is 45 KB because the Messages data is TCC-protected and was not read (see Full
Disk Access above).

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

### With the plan's pinned mapping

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

Apple Intelligence's 13.94 GB is the 7.80 GB of `AssetsV2` on the Data volume plus about
6.14 GB of model cryptexes inside Preboot, which is already counted in full. That explains
why only the Data-volume part has to move.

The remaining −1.20 GB on macOS is within day-to-day movement of Preboot and Update (staged
updates and cryptex churn).

The remaining −10.30 GB on System Data is space that Grain assigns to a user-facing
category while System Settings puts it in System Data:
- **Apps:** Grain counts 42.4 GB, against System Settings' 26.77 GB, so +15.6 GB on
  Grain's side.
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

`system_data` = System internals + Caches and temp (without the Trash) + the Developer
groups Docker, AI models, Package managers, Toolchains, Simulators, Editors and tools +
Other accounts + Unattributed. From `classify::group_totals` on the snapshot:

| Component | GB |
|---|---|
| **System internals** | **10.13** |
|   Apple Intelligence and speech | 7.80 |
|   Swap and sleep image | 2.15 |
|   Logs and diagnostics | 0.19 |
| **Caches and temp** (Trash: 0) | **11.88** |
|   App caches | 8.17 |
|   Temporary files | 3.69 |
|   System caches | 0.02 |
| **Developer groups** | **11.90** |
|   Docker | 4.50 |
|   Package managers | 2.93 |
|   Toolchains | 2.78 |
|   Editors and tools | 1.68 |
|   AI models | 0.00 (49 KB) |
|   Simulators | 0 |
| **Other accounts** | **0** |
| **Unattributed** (Data in use 195.92 − scanned 175.07) | **20.85** |
| **Total** | **54.76** |

### Explaining the difference

This table is the plan's mapping. The same-day reconciliation above confirms that System
Settings counts Grain's Other category (46.78 GB, mostly `~/Library/Application Support`
and dot-folders) as System Data, and moves Apple Intelligence and the VM volume as
described there.

The unreadable folders are already inside Unattributed (20.85 GB, which also holds APFS
metadata). The numbers move by a few GB between days (caches, swap, Docker), so only a
same-day comparison is meaningful.

## Bench

`cargo run --release -p grain-cli -- bench --files 1000000 --keep` (tree reused from an
earlier run, so the scan is warm):

```
Reusing the bench tree in /Users/ayushjain/Library/Caches/Grain/bench-tree
Bench tree  /Users/ayushjain/Library/Caches/Grain/bench-tree (1,000,000 files, 1,032,259 nodes, reused)

Measure                   Value      Target  Result
Scan (warm)              5.52 s   < 10.00 s  PASS
Snapshot load            305 ms    < 3.00 s  PASS
Peak RSS               141.0 MB   < 82.6 MB  FAIL
Search p95              0.37 ms     < 16 ms  PASS
Layout, 2,000 blocks    0.24 ms   < 4.00 ms  PASS

Index in memory: 82.3 MB, 80 B per node, about 398.6 MB at 5M nodes.
Peak RSS after the scan: 76.5 MB, 74 B per node, about 370.4 MB at 5M nodes.
Peak RSS after scan and snapshot load: 141.0 MB, 137 B per node, about 682.7 MB at 5M nodes.
With the search index (21.0 MB, built in 269 ms): 222.3 MB, 215 B per node, about 1076.8 MB at 5M nodes.
Snapshot 17.3 MB saved in 304 ms. Search: 49 queries x 3 runs. Layout: the 2,000 largest files by logical size, median of 21 runs.
The scan is warm: `purge` needs root to drop the file cache.
grain: 1 of 5 measurements missed their target
```

Exit status 1 (one FAIL). Generating the tree took 79.8 s on the first run. Over five runs
the scan took 4.8–6.0 s (warm) and the in-process peak RSS was 139–177 MB.

The peak RSS target is 80 B per node (400 MB at 5M), scaled to the tree's 1,032,259
nodes: 82.6 MB.

### Memory at 1M nodes, and at 5M

| What | 1M-node bench | B/node | At 5M nodes |
|---|---|---|---|
| Index itself (nodes 64 B + names + offsets) | 82.3 MB | 80 | 399 MB |
| Peak RSS, scan only | 76–92 MB | 74–89 | 370–445 MB |
| Peak RSS, scan + classify + safety + save (separate process) | 103.6 MB | 100 | 502 MB |
| Peak RSS, snapshot load only (fresh process) | 94.5 MB | 92 | 458 MB |
| Peak RSS, scan then load in one process (the bench's figure) | 139–177 MB | 135–171 | 680–860 MB |
| Search index heap | 21.0 MB | 20 | 102 MB |
| **Real disk** (2.5M nodes): scan peak | 257 MB | 103 | 513 MB |
| **Real disk**: snapshot load peak (`categories`) | 242 MB | 97 | 484 MB |
| **Real disk**: search index heap | 100.6 MB | 40 | 201 MB |

The index alone is right at the target, 80 B/node on the bench's short names
(`f0123456.bin`). Every real process peak goes over it: classification adds about 10 MB
per 1M nodes, and real names are longer. The bench's in-process figure is the worst case.
After the scanned index is dropped, its freed pages are apparently not all returned to
the OS before the snapshot loads (a fresh process loads the same snapshot at 94.5 MB),
so this models a rescan that keeps the old index alive, not a cold launch. No bounded fix
gets under 80 B/node, because the node array alone is 64 B/node. Meeting 400 MB at 5M
means a smaller `Node` or an index that is not fully resident. That needs a decision for
milestone 2 (see R11.12 in `docs/m1-pure-notes.md`, which also asks whether the search
index counts).

### Other timings re-run on the Mac

- `cargo test --release -p grain-core layout -- --ignored --nocapture`: 5000x4000 gives 1,934 blocks, best of 20 0.85 ms; 5000x4400 gives 2,000 blocks, 0.88 ms. Target < 4 ms: PASS.
- `cargo test --release -p grain-core --features testkit search -- --ignored --nocapture`: 5M generated nodes, build 1.05 s on 8 threads, 146.1 MB heap (29.2 B/node). All 342 runs: p50 0.45 ms, p95 3.26 ms, max 8.59 ms (`s/ older:9y kind:messages`). Target < 16 ms: PASS.
- Search on the real snapshot (2,501,945 nodes): build 0.57 s, heap 100.6 MB (40.2 B/node), 16 queries x 3 runs: p50 0.02 ms, p95 2.03 ms, max 2.60 ms (`s/`).

## Open findings

1. **Local snapshot sizes.** There is no public API for the size of one local APFS snapshot. Their space is part of Unattributed, and `grain accounting` says "includes N local snapshots" when N > 0. This Mac has none right now, so the 20.85 GB Unattributed is the unreadable folders plus APFS overhead. Still open.
2. **Peak RSS over the 80 B/node target** (see Bench). Needs a decision.
3. **Real-disk scan time** is about 9–10 s per million files, against 5.5 s on the bench tree. The spec target (1M files < 10 s) is met on the bench, and only just on this real disk.
4. **System Data mapping:** the 46.78 GB of Other is the likely reason for most of the difference from System Settings (see above). To be confirmed against the user's numbers.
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
