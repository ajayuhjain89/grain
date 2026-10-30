# Grain Milestone 1: Engine + CLI Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A read-only Rust engine and `grain` CLI that account for every byte on the Mac's disk, classify it into Grain's taxonomy, lay it out as a treemap, search it, and meet the spec's performance targets.

**Architecture:**
- **Workspace:** a Cargo workspace with two crates: `grain-core` (library, all logic) and `grain-cli` (thin binary).
- **The scan:** walks the APFS Data volume (`/System/Volumes/Data`) with `getattrlistbulk` in parallel into a flat arena index.
- **Volume sizes:** measured from `diskutil apfs list -plist`, plus purgeable space from Foundation.
- **Layout and search** are pure functions over the index, so the SwiftUI app in milestone 2 can call them through UniFFI unchanged.

**Tech Stack:**

| Purpose | Crates |
|---|---|
| Parallel walking and output | `rayon` 1.10, `serde` 1 / `serde_json` 1 |
| Snapshots | `bincode` 1.3, `zstd` 0.13 |
| CLI and errors | `clap` 4.5 (derive), `thiserror` 1 |
| macOS calls | `libc` 0.2, `plist` 1.7, `objc2` 0.5 + `objc2-foundation` 0.2 |
| Tests only | `tempfile` 3 |

**Spec:**
- `docs/superpowers/specs/2026-10-30-grain-storage-manager-design.md` (§2.1 modules, §2.4 CLI, §3 data flow, §4 errors, §5 targets, §6 tests, §7 milestone 1).
- UI behaviour that affects the engine is in `docs/design/2026-10-30-grain-ui-design-plan.md` §14 (taxonomy), §22 (whole-disk accounting) and §26 (layout rules).

## Global Constraints

- **Read-only:** milestone 1 never writes, moves or deletes user files. The only writes allowed are Grain's own files under `~/Library/Application Support/Grain/` and temp dirs in tests.
- **No network:** no network access, and no crate that opens sockets.
- **macOS floor:** `MACOSX_DEPLOYMENT_TARGET=15.0`. Builds for `aarch64-apple-darwin` and `x86_64-apple-darwin`; `make universal` produces a `lipo` universal `grain` binary.
- **Rust:** stable toolchain, edition 2021, `#![deny(unsafe_op_in_unsafe_fn)]`. All `unsafe` lives in `core/src/scan/attrs.rs`, `core/src/index/fsevents.rs` and `core/src/accounting/purgeable.rs` only.
- **No panics in the public API:** every public fallible function returns `Result<_, GrainError>`.
- **Errors:** `GrainError` variants are exactly `PermissionDenied`, `NotFound`, `Changed`, `Protected`, `Cancelled`, `Io` (spec §2.2).
- **Units:** decimal, like Finder: 1 GB = 1,000,000,000 bytes. The human formatter shows `≥100 GB` as an integer, `10–100 GB` as an integer, `1–10 GB` with one decimal, and below 1 GB in MB as an integer.
- **Sizes:** "size" always means **allocated** bytes (on-disk), unless the name says `logical`.
- **Performance:**
  - cold scan of 1M files < 10 s
  - snapshot load < 3 s
  - 5M nodes < 400 MB
    - Revised to ≈ 500 MB (spec §5, 2026-10-31).
  - search keystroke < 16 ms at 5M names
  - layout of 2,000 blocks < 4 ms
  - `size_of::<Node>() <= 80`
- **iCloud placeholders:** never open, read or descend into a dataless object (`SF_DATALESS = 0x40000000`). Doing so triggers an iCloud download.
- **Commit trailer:** every commit message ends with the line `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Not in this milestone

These are deliberately left for later, so nobody builds them early:
- smart groups ("Unavailable simulators", "Not opened in a year"): milestone 3, together with junk rules
- duplicate hashing: milestone 3
- relevance signals: milestone 5
- shrink: milestone 6
- any action that changes the disk: milestone 2 onwards
- local snapshot sizes: an open question, recorded in Task 13

## Review Focus

These are the five inputs most likely to hurt a real user that no ordinary test exercises. Each has a pinned test in the task that owns the code.

1. **iCloud placeholder directories** (dataless dirs in `~/Library/Mobile Documents` and `~/Library/CloudStorage`): the scan must not descend into them, and they're reported as cloud-only with size 0. Test in Task 5: `skips_dataless_directories_without_opening`.
2. **No Full Disk Access:** hundreds of `EPERM`s under `~/Library`. The scan completes, `skipped` lists them, and the CLI prints "Couldn't read N folders. Grant Full Disk Access for a complete scan." Test in Task 5: `permission_denied_is_skipped_not_fatal`; Task 12: `cli_reports_unreadable_folders`.
3. **Huge single directories** (`node_modules/.pnpm`, Mail, `/private/var/folders`, 50k+ entries): every entry is read across multiple `getattrlistbulk` buffer fills. Test in Task 3: `reads_all_entries_of_a_50k_directory`.
4. **Hostile file names** (emoji, combining characters, embedded newline, 255-byte names): names round-trip exactly through the index, snapshot and JSON output. Test in Task 4: `names_round_trip_exactly`; Task 12: `json_escapes_newlines_in_names`.
5. **Files vanishing or mount points mid-scan** (deleted temp files, `/Volumes/*` external drives, Time Machine local mounts): `ENOENT` is silently skipped, and directories on another device are never crossed. Test in Task 5: `vanished_entries_are_skipped` and `does_not_cross_devices`.

---

## File Structure

```
grain/
  Cargo.toml                    workspace: members core, cli; shared [workspace.dependencies]
  rust-toolchain.toml           stable; targets aarch64-apple-darwin, x86_64-apple-darwin
  Makefile                      build, test, universal, bench
  .gitignore                    /target, .DS_Store
  core/
    Cargo.toml                  feature `testkit` exposes core::testkit to cli/bench
    src/lib.rs                  module wiring + re-exports
    src/error.rs                GrainError
    src/units.rs                fmt_bytes (decimal GB)
    src/testkit.rs              fixture tree builder + large-tree generator (feature testkit)
    src/scan/mod.rs             scan(): public entry, options, progress, cancellation
    src/scan/attrs.rs           getattrlistbulk FFI → RawEntry (all unsafe here)
    src/scan/walk.rs            parallel traversal into IndexBuilder
    src/index/mod.rs            Index, Node, NodeId, queries, rollup
    src/index/names.rs          NameArena (interned names)
    src/index/snapshot.rs       save/load (bincode + zstd, versioned)
    src/index/fsevents.rs       current FSEvents event id (CoreServices FFI)
    src/classify/mod.rs         Category, Classification, classify(), apply_to_index()
    src/classify/rules.rs       static rule tables (paths, extensions, project markers, owners)
    src/safety.rs               Safety, is_protected(), safety_for(), Plan, plan_cleanup(), recheck()
    src/accounting/mod.rs       Accounting, container parsing, settings mapping, unattributed
    src/accounting/snapshots.rs local snapshot listing (tmutil)
    src/accounting/purgeable.rs Foundation NSURL resource values (unsafe objc2)
    src/layout.rs               treemap layout (squarify + binary split + fit)
    src/search.rs               SearchIndex + query parsing
    tests/scan_integration.rs   end-to-end scans of fixture trees
  cli/
    Cargo.toml
    src/main.rs                 clap definition + dispatch
    src/output.rs               human tables and JSON
    src/bench.rs                `grain bench`
    tests/cli.rs                runs the built binary against fixtures
  docs/m1-results.md            acceptance results (created in Task 13)
```

---

### Task 1: Workspace, toolchain, error type, units

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml`, `Makefile`, `.gitignore`, `core/Cargo.toml`, `core/src/lib.rs`, `core/src/error.rs`, `core/src/units.rs`, `cli/Cargo.toml`, `cli/src/main.rs`

**Interfaces:**
- Produces:
  - `grain_core::GrainError` (thiserror enum: `PermissionDenied(PathBuf)`, `NotFound(PathBuf)`, `Changed(PathBuf)`, `Protected(PathBuf)`, `Cancelled`, `Io { path: PathBuf, source: std::io::Error }`)
  - `pub type Result<T> = std::result::Result<T, GrainError>`
  - `grain_core::units::fmt_bytes(bytes: u64) -> String`

- [ ] **Step 1: Install the toolchain and initialise git**

Run: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && source ~/.cargo/env && rustup target add aarch64-apple-darwin x86_64-apple-darwin && git -C /Users/ayushjain/grain init`
Expected: `rustc --version` prints a stable version, and `git status` works.

- [ ] **Step 2: Write the failing units test** in `core/src/units.rs`

```rust
#[test]
fn formats_like_finder() {
    assert_eq!(fmt_bytes(216_700_000_000), "217 GB");
    assert_eq!(fmt_bytes(15_400_000_000), "15 GB");
    assert_eq!(fmt_bytes(4_800_000_000), "4.8 GB");
    assert_eq!(fmt_bytes(600_000_000), "600 MB");
    assert_eq!(fmt_bytes(0), "0 MB");
}
```

- [ ] **Step 3: Run it and confirm it fails**

Run: `cargo test -p grain-core units`
Expected: FAIL (does not compile; `fmt_bytes` is not defined)

- [ ] **Step 4: Create the workspace files, `GrainError` and `fmt_bytes`**

- **Toolchain:** `rust-toolchain.toml` pins `channel = "stable"` with both targets.
- **Makefile targets:**
  - `build`: `cargo build --release`.
  - `test`: `cargo test --workspace`.
  - `universal`: build both targets with `MACOSX_DEPLOYMENT_TARGET=15.0`, then `lipo -create` into `target/universal/grain`.
  - `bench`: `cargo run --release -p grain-cli -- bench`.
- **CLI stub:** `cli/src/main.rs` prints `grain 0.1.0` for `--version` via clap.

- [ ] **Step 5: Run the tests and the universal build**

Run: `cargo test --workspace && make universal && lipo -archs target/universal/grain`
Expected: tests PASS, and `lipo` prints `x86_64 arm64`.

- [ ] **Step 6: Commit**

```bash
git add -A && git commit -m "chore: workspace, toolchain, error type and units" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
```

---

### Task 2: Testkit fixture builder

**Files:**
- Create: `core/src/testkit.rs` (compiled under `#[cfg(any(test, feature = "testkit"))]`)

**Interfaces:**
- Produces:
  - `Fixture::new() -> Fixture` (owns a `tempfile::TempDir`)
  - `.root() -> &Path`
  - `.file(rel: &str, bytes: u64) -> &mut Self`: writes real data (`bytes` of `0xA5`)
  - `.hardlink(src_rel, dst_rel)`
  - `.symlink(target, link_rel)`
  - `.clone_file(src_rel, dst_rel)`: `libc::clonefile`
  - `.dir(rel)`
  - `.unreadable_dir(rel)`: chmod 000, restored on Drop
  - `.many_files(rel_dir, count: usize, bytes_each: u64)`
  - `generate_tree(root: &Path, files: usize, fanout: usize) -> u64`: deterministic nested tree, returns total logical bytes; used by the bench
- **Dependencies:** `tempfile` is an optional *normal* dependency enabled by the `testkit` feature, because the bench in the release binary uses it. `grain-cli` depends on `grain-core` with `features = ["testkit"]`.

- [ ] **Step 1: Write the failing tests** in `core/src/testkit.rs`

```rust
#[test]
fn fixture_creates_links_and_clones() {
    let mut f = Fixture::new();
    f.file("a/big.bin", 1_000_000).hardlink("a/big.bin", "b/big-link.bin")
     .symlink("a/big.bin", "c/link").clone_file("a/big.bin", "d/clone.bin");
    let m = std::fs::metadata(f.root().join("b/big-link.bin")).unwrap();
    assert_eq!(std::os::unix::fs::MetadataExt::nlink(&m), 2);
    assert!(std::fs::symlink_metadata(f.root().join("c/link")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::metadata(f.root().join("d/clone.bin")).unwrap().len(), 1_000_000);
}
#[test]
fn generate_tree_is_deterministic() {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    assert_eq!(generate_tree(a.path(), 2_000, 16), generate_tree(b.path(), 2_000, 16));
}
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core testkit`
Expected: FAIL (does not compile)

- [ ] **Step 3: Implement `Fixture` and `generate_tree`**

`generate_tree` file sizes come from a fixed LCG seeded with 42, ranging from 1 KB to 4 MB. Directory depth is `log_fanout(files)`.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core testkit`
Expected: PASS

- [ ] **Step 5: Commit**

`git add core/src/testkit.rs core/Cargo.toml && git commit -m "test: fixture builder and tree generator" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 3: `getattrlistbulk` reader

**Files:**
- Create: `core/src/scan/attrs.rs`

**Interfaces:**
- Produces:
  - `pub enum ObjType { File, Dir, Symlink, Other }`
  - `pub struct RawEntry { name: Vec<u8>, kind: ObjType, dev: i32, inode: u64, link_count: u32, logical: u64, allocated: u64, private_size: Option<u64>, clone_id: Option<u64>, mtime: i64, flags: u32 }`
  - `pub fn read_dir(dir: &Path) -> std::io::Result<Vec<RawEntry>>`
  - `pub fn is_dataless(flags: u32) -> bool`

**Constants**, verified against this Mac's SDK `sys/attr.h` and `sys/stat.h`. Use these values, not guesses:

| Constant | Value |
|---|---|
| `ATTR_BIT_MAP_COUNT` | 5 |
| `ATTR_CMN_RETURNED_ATTRS` | 0x80000000 |
| `ATTR_CMN_NAME` | 0x00000001 |
| `ATTR_CMN_DEVID` | 0x00000002 |
| `ATTR_CMN_OBJTYPE` | 0x00000008 |
| `ATTR_CMN_MODTIME` | 0x00000400 |
| `ATTR_CMN_FLAGS` | 0x00040000 |
| `ATTR_CMN_FILEID` | 0x02000000 |
| `ATTR_CMN_ERROR` | 0x20000000 |
| `ATTR_FILE_LINKCOUNT` | 0x00000001 |
| `ATTR_FILE_ALLOCSIZE` | 0x00000004 |
| `ATTR_FILE_DATALENGTH` | 0x00000200 |
| `ATTR_CMNEXT_PRIVATESIZE` | 0x00000008 |
| `ATTR_CMNEXT_CLONEID` | 0x00000100 |
| `FSOPT_NOFOLLOW` | 0x00000001 |
| `FSOPT_PACK_INVAL_ATTRS` | 0x00000008 |
| `FSOPT_ATTR_CMN_EXTENDED` | 0x00000020 |
| `SF_DATALESS` | 0x40000000 |

- [ ] **Step 1: Write the failing tests** in `core/src/scan/attrs.rs`

```rust
#[test] fn reads_files_dirs_and_symlinks() { /* fixture: 3 files (10 KB, 1 MB, 0 B), 1 dir, 1 symlink;
    assert kinds, logical sizes 10_000/1_000_000/0, allocated >= logical for non-empty, symlink kind == Symlink */ }
#[test] fn reports_hardlink_count() { /* hardlinked file has link_count == 2 and the same inode in both dirs */ }
#[test] fn reads_all_entries_of_a_50k_directory() { /* many_files("big", 50_000, 1); assert read_dir(..).len() == 50_000 */ }
#[test] fn empty_directory_returns_empty() {}
#[test] fn dataless_flag_detection() { assert!(is_dataless(0x40000000)); assert!(!is_dataless(0x20)); }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core scan::attrs`
Expected: FAIL (does not compile)

- [ ] **Step 3: Implement `read_dir`**

- Open the dir with `O_RDONLY | O_DIRECTORY | O_NOFOLLOW`.
- Call `getattrlistbulk` in a loop with a 256 KiB buffer until it returns 0.
- Parse each record by walking the returned-attributes bitmap in the documented order: common, then file, then extended. Per-entry `ATTR_CMN_ERROR` entries are skipped.
- `private_size` and `clone_id` are `None` when not returned.
- `allocated` is 0 for directories.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core scan::attrs`
Expected: PASS (all 5)

- [ ] **Step 5: Commit**

`git commit -am "feat(scan): getattrlistbulk directory reader" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 4: Index arena and names

**Files:**
- Create: `core/src/index/mod.rs`, `core/src/index/names.rs`

**Interfaces:**
- Consumes: `RawEntry`, `ObjType` (Task 3).
- Produces:
  - `pub struct NodeId(pub u32)`
  - `pub struct Node { parent: u32, first_child: u32, next_sibling: u32, name: u32, allocated: u64, logical: u64, private: u64, mtime: i64, inode: u64, kind: u8, category: u8, safety: u8, flags: u16 }` with flag bits `PACKAGE=1, IN_PACKAGE=2, DATALESS=4, HARDLINK_DUP=8, CLONE=16, PROTECTED=32, SKIPPED=64`
  - `IndexBuilder::new(root_path: &Path) -> Self`
  - `.add(parent: NodeId, e: &RawEntry, flags: u16) -> NodeId`
  - `.finish() -> Index`: rolls up folder totals bottom-up
  - `Index::root() -> NodeId`, `.node(id) -> &Node`, `.name(id) -> &[u8]`, `.path(id) -> PathBuf`, `.children(id) -> impl Iterator<Item=NodeId>`
  - `.children_sorted(id, SortKey, limit) -> Vec<NodeId>`, with `enum SortKey { Size, Name, Modified }`
  - `.largest_files(n) -> Vec<NodeId>`, `.find(path) -> Option<NodeId>`, `.len() -> usize`
  - `.display_path(id) -> String`: strips the `/System/Volumes/Data` prefix, so paths read as Finder shows them

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn node_fits_in_80_bytes() { assert!(std::mem::size_of::<Node>() <= 80); }
#[test] fn rollup_sums_children() { /* root/a(10), root/b/c(5), root/b/d(7) → b.allocated == 12, root == 22 */ }
#[test] fn children_sorted_by_size_desc_then_name() {}
#[test] fn largest_files_excludes_dirs_and_hardlink_dups() {}
#[test] fn names_round_trip_exactly() { /* names "émoji 🚀", "a\nb", 255-byte "x"*255, "e\u{301}" round-trip via name() and path() */ }
#[test] fn display_path_strips_data_volume_prefix() { /* "/System/Volumes/Data/Users/me" → "/Users/me" */ }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core index`
Expected: FAIL

- [ ] **Step 3: Implement**

- `NameArena` is one `Vec<u8>` plus a `Vec<u32>` of offsets. Names are stored as raw bytes (no lossy UTF-8).
- `u32::MAX` means "none" for the link fields.
- `HARDLINK_DUP` nodes contribute 0 to the rollup.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core index`
Expected: PASS

- [ ] **Step 5: Commit**

`git commit -am "feat(index): arena index with rollup and queries" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 5: Parallel scan

**Files:**
- Create: `core/src/scan/mod.rs`, `core/src/scan/walk.rs`, `core/tests/scan_integration.rs`

**Interfaces:**
- Consumes: `read_dir`, `is_dataless` (Task 3); `IndexBuilder` (Task 4).
- Produces:
  - `pub struct ScanOptions { pub root: PathBuf, pub one_device: bool /*default true*/, pub excluded: Vec<PathBuf> }`
  - `pub struct ScanProgress { pub files: u64, pub bytes: u64, pub current: String, pub top_level_done: u32, pub top_level_total: u32 }`
  - `pub trait ProgressSink: Send + Sync { fn progress(&self, p: &ScanProgress); }`, called at most every 100 ms
  - `pub struct CancelToken(Arc<AtomicBool>)` with `new()`, `cancel()`, `is_cancelled()`
  - `pub struct ScanResult { pub index: Index, pub skipped: Vec<PathBuf>, pub dataless_dirs: u64, pub elapsed: Duration }`
  - `pub fn scan(opts: &ScanOptions, sink: &dyn ProgressSink, cancel: &CancelToken) -> Result<ScanResult>`
  - `pub fn default_root() -> PathBuf`: returns `/System/Volumes/Data`
  - `pub const PACKAGE_EXTS: &[&str]`: `app, photoslibrary, fcpbundle, logicx, band, bundle, framework, plugin, kext, xcarchive, rtfd, pages, numbers, key, musiclibrary, tvlibrary, imovielibrary, photoboothlibrary, sparsebundle, playground, xcodeproj, xcworkspace`

- [ ] **Step 1: Write the failing integration tests** in `core/tests/scan_integration.rs`

```rust
#[test] fn totals_match_fixture() { /* 3 files of 1 MB in nested dirs → root.allocated within 4 KiB × 3 of 3_000_000 */ }
#[test] fn hardlink_counted_once() { /* 1 MB file + hardlink → root.logical == 1_000_000 */ }
#[test] fn symlink_not_followed() { /* symlink to a 1 MB file outside the root adds 0 */ }
#[test] fn package_is_flagged_and_contents_marked_in_package() { /* Foo.app/Contents/MacOS/bin → Foo.app has PACKAGE, bin has IN_PACKAGE */ }
#[test] fn permission_denied_is_skipped_not_fatal() { /* unreadable_dir("locked") → scan Ok, skipped contains it */ }
#[test] fn vanished_entries_are_skipped() { /* remove a dir between listing and descent via a test hook; scan Ok, no error */ }
#[test] fn does_not_cross_devices() { /* use a fake dev id via test hook: child dir with a different dev is not descended */ }
#[test] fn skips_dataless_directories_without_opening() { /* test hook marks dir "cloud" dataless; read_dir never called on it (hook counter == 0); dataless_dirs == 1 */ }
#[test] fn cancel_stops_with_cancelled() { /* cancel before start → Err(GrainError::Cancelled) */ }
#[test] fn excluded_paths_are_not_scanned() {}
```

- **Test hooks:** `#[cfg(feature = "testkit")] pub struct ScanHooks { pub fake_dev: Option<(PathBuf, i32)>, pub fake_dataless: Vec<PathBuf>, pub remove_before_descend: Option<PathBuf>, pub read_dir_calls: AtomicU64 }` is passed via `scan_with_hooks`. The test hooks are the only way to simulate `SF_DATALESS` and other devices without root.

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core --features testkit --test scan_integration`
Expected: FAIL

- [ ] **Step 3: Implement `scan`**

- **Traversal:** a rayon scope with one task per directory. Each task calls `read_dir`, sends the entries to a single builder thread over a crossbeam-free `std::sync::mpsc` channel, and spawns subtasks for child dirs.
- **Skip rules:**
  - other `dev` when `one_device`
  - dataless entries: never descend; count dirs in `dataless_dirs`
  - `EACCES`/`EPERM`: recorded in `skipped`
  - `ENOENT`: ignored
  - paths listed in `excluded`
- **Hard links:** an `(dev, inode)` set marks the second and later sightings as `HARDLINK_DUP`.
- **Packages:** dirs whose extension is in `PACKAGE_EXTS` get `PACKAGE`, and their descendants get `IN_PACKAGE`.
- **Progress** is throttled to 100 ms. `cancel` is checked at every directory.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core --features testkit --test scan_integration`
Expected: PASS (all 10)

- [ ] **Step 5: Commit**

`git commit -am "feat(scan): parallel whole-volume scan with safety skips" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 6: Snapshot save and load

**Files:**
- Create: `core/src/index/snapshot.rs`, `core/src/index/fsevents.rs`

**Interfaces:**
- Consumes: `Index` (Task 4), which must derive `serde::{Serialize, Deserialize}`.
- Produces:
  - `pub fn save(index: &Index, fsevents_id: u64, path: &Path) -> Result<()>`
  - `pub fn load(path: &Path) -> Result<(Index, u64)>`
  - `pub fn snapshot_path(volume_uuid: &str) -> PathBuf` → `~/Library/Application Support/Grain/snapshots/<uuid>.bin`
  - **File format:** magic `b"GRNS"`, `u16` format version `1`, then zstd(level 3) of bincode.
  - `pub fn current_fsevents_id() -> u64` in `fsevents.rs`: `extern "C" { fn FSEventsGetCurrentEventId() -> u64; }`, linked with `#[link(name = "CoreServices", kind = "framework")]`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn round_trip_preserves_everything() { /* scan fixture → save → load → same len, same root size, same names */ }
#[test] fn corrupt_file_is_an_error_not_a_panic() { /* write random bytes → load returns Err(Io) */ }
#[test] fn wrong_version_is_rejected() { /* magic ok, version 99 → Err */ }
#[test] fn current_fsevents_id_is_nonzero_and_monotonic() { let a = current_fsevents_id(); std::fs::write(tmp.join("x"), b"1").unwrap(); std::thread::sleep(Duration::from_millis(200)); assert!(a > 0 && current_fsevents_id() >= a); }
#[test] fn save_is_atomic() { /* save writes <path>.tmp then renames; a pre-existing snapshot survives a failed save into a read-only dir */ }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core snapshot`
Expected: FAIL

- [ ] **Step 3: Implement** with write-to-temp plus `std::fs::rename`. Create parent dirs on save.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core snapshot`
Expected: PASS

- [ ] **Step 5: Commit**

`git commit -am "feat(index): versioned zstd snapshots" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 7: Classification

**Files:**
- Create: `core/src/classify/mod.rs`, `core/src/classify/rules.rs`

**Interfaces:**
- Consumes: `Index`, `Node.category` (Task 4).
- Produces:
  - `#[repr(u8)] pub enum Category { Videos, Developer, Photos, SystemInternals, Projects, Apps, Backups, CachesTemp, Archives, MacOS, Documents, Audio, Messages, Cloud, Other, OtherAccounts, Unattributed }`, with `Category::label(&self) -> &'static str` returning the exact UI names: "Videos", "Developer", "Photos", "System internals", "Projects", "Apps", "Backups", "Caches and temp", "Archives", "macOS", "Documents", "Audio", "Messages", "Cloud", "Other", "Other accounts", "Unattributed"
  - `pub enum ProjectPart { Source, Dependencies, BuildOutput, GitHistory }`
  - `pub struct Classification { pub category: Category, pub group: Option<&'static str>, pub owner: Option<&'static str>, pub project_part: Option<ProjectPart> }`
  - `pub fn classify_path(display_path: &str, is_dir: bool, has_project_marker: bool) -> Option<Classification>`: path rules only
  - `pub fn classify_ext(name: &[u8]) -> Category`
  - `pub fn apply(index: &mut Index)`: one pre-order pass. A node takes the path rule if one matches, otherwise inherits its parent's classification if the parent's rule was a folder rule, otherwise `classify_ext`.
  - `pub fn category_totals(index: &Index) -> Vec<(Category, u64)>`: sums file nodes only, sorted descending

**Rule tables** (in `rules.rs`; `~` is the user's home):
- **Developer:**

| Path | Group | Owner |
|---|---|---|
| `~/Library/Containers/com.docker.docker` | Docker | Docker |
| `~/Library/Developer/Xcode` | Xcode | Xcode |
| `~/Library/Developer/CoreSimulator` | Simulators | Xcode |
| `~/.ollama`, `~/.cache/huggingface`, `~/.lmstudio` | AI models | — |
| `~/.npm`, `~/.cargo/registry`, `~/Library/Caches/Homebrew`, `~/Library/Caches/pip`, `~/.pnpm-store`, `~/go/pkg/mod`, `~/Library/Caches/CocoaPods`, `~/.gradle/caches` | Package managers | — |
| `~/.rustup`, `~/.nvm`, `~/.pyenv`, `~/Library/Java/JavaVirtualMachines` | Toolchains | — |
| `~/.vscode/extensions`, `~/Library/Caches/JetBrains` | Editors and tools | — |

- **System internals:** `/private/var/vm` (group "Swap and sleep image"), `/.Spotlight-V100` ("Spotlight index"), `/.fseventsd` ("FSEvents history"), `/System/Library/AssetsV2` ("Apple Intelligence and speech"), `/private/var/log`, `~/Library/Logs` ("Logs and diagnostics").
- **Caches and temp:** `~/Library/Caches` ("App caches"), `/Library/Caches` ("System caches"), `/private/var/folders` ("Temporary files"), `~/.Trash` ("Trash").
- **Backups:** `~/Library/Application Support/MobileSync/Backup` ("iPhone and iPad backups"), `~/Library/iTunes/iPhone Software Updates` ("iOS software updates").
- **Messages:** `~/Library/Messages/Attachments`, `~/Library/Mail`, `~/Library/Containers/net.whatsapp.WhatsApp`.
- **Cloud:** `~/Library/Mobile Documents` ("iCloud Drive"), `~/Library/CloudStorage`.
- **Apps:** `/Applications`, `~/Applications`, with the owner equal to the app name.
- **Photos:** `*.photoslibrary` ("Photos Library").
- **Other accounts:** `/Users/<other user>`.
- **Projects:** any dir with a marker (`.git`, `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml`, `requirements.txt`, `Gemfile`, `pom.xml`, `build.gradle`, `Package.swift`, `CMakeLists.txt`, `*.xcodeproj`) → Projects, owner "Your projects".
  - **Dependencies:** child `node_modules`, `.venv`, `venv`, `Pods`, `vendor`.
  - **Build output:** `target`, `build`, `dist`, `.next`, `DerivedData`, `__pycache__`, `.gradle`.
  - **Git history:** `.git`.
  - **Source:** everything else in the project.
- **Extensions:**

| Category | Extensions |
|---|---|
| Videos | mov mp4 m4v mkv avi webm mts braw r3d |
| Photos | jpg jpeg heic heif png gif tiff webp raw cr2 cr3 nef arw dng raf orf psd sketch afphoto |
| Audio | mp3 m4a aac wav aiff aif flac alac ogg logicx band |
| Documents | pdf doc docx pages key numbers xls xlsx ppt pptx txt md rtf epub csv |
| Archives | zip 7z rar tar gz tgz xz bz2 dmg pkg iso ipsw xip |

  Anything else → Other.

- [ ] **Step 1: Write the failing table-driven tests**

```rust
#[test] fn path_rules() { for (path, cat, group) in [
  ("/Users/me/Library/Containers/com.docker.docker/Data/vms/0/Docker.raw", Category::Developer, Some("Docker")),
  ("/Users/me/Library/Developer/Xcode/DerivedData/App-abc", Category::Developer, Some("Xcode")),
  ("/private/var/vm/sleepimage", Category::SystemInternals, Some("Swap and sleep image")),
  ("/private/var/folders/zz/abc", Category::CachesTemp, Some("Temporary files")),
  ("/Users/me/Library/Application Support/MobileSync/Backup/0001", Category::Backups, Some("iPhone and iPad backups")),
  ("/Users/me/.ollama/models/blobs/sha256-1", Category::Developer, Some("AI models")),
] { let c = classify_path(path, false, false).unwrap(); assert_eq!((c.category, c.group), (cat, group)); } }
#[test] fn extensions() { assert_eq!(classify_ext(b"Clip.MOV"), Category::Videos); assert_eq!(classify_ext(b"x.unknown"), Category::Other); }
#[test] fn project_parts() { /* fixture project with Cargo.toml, src/, target/, .git/ → parts Source/BuildOutput/GitHistory and category Projects */ }
#[test] fn folder_rule_wins_over_extension() { /* a .mov inside the Docker container is Developer, not Videos */ }
#[test] fn totals_sum_to_root() { /* category_totals sum == root allocated minus dirs' own size (0) */ }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core classify`
Expected: FAIL

- [ ] **Step 3: Implement.** Expand `~` from `$HOME` once at the start of `apply`. Path rules match on byte prefixes of `display_path`.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core classify`
Expected: PASS

- [ ] **Step 5: Commit**

`git commit -am "feat(classify): Grain taxonomy, projects and owners" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 8: Safety levels and cleanup planning

**Files:**
- Create: `core/src/safety.rs`

**Interfaces:**
- Consumes: `Index`, `Classification` (Tasks 4 and 7).
- Produces:
  - `#[repr(u8)] pub enum Safety { Safe, Review, Managed, Protected }`
  - `pub fn is_protected(display_path: &str) -> bool`
  - `pub fn safety_for(c: &Classification, display_path: &str, flags: u16) -> Safety`
  - `pub fn apply(index: &mut Index)`
  - `pub struct Plan { pub targets: Vec<NodeId>, pub bytes: u64, pub reclaimable: u64, pub refused: Vec<(NodeId, GrainError)> }`
  - `pub fn plan_cleanup(index: &Index, targets: &[NodeId]) -> Plan`
  - `pub fn recheck(index: &Index, id: NodeId) -> Result<()>`: re-stats the path and returns `Err(Changed)` if the inode, logical size or mtime differ

**Protected exactly:**
- the path prefixes `/System`, `/bin`, `/sbin`, `/usr` (except `/usr/local`), `/private/etc`, `/private/var/db`, `/Library/Apple`
- these exact paths: `/`, `$HOME`, `$HOME/Library`, `$HOME/Library/Mobile Documents`
- Grain's own data dir
- anything `IN_PACKAGE`
- `*.photoslibrary` internals

**Safety table:**

| Level | Items |
|---|---|
| Safe | Xcode DerivedData; package manager caches; project Dependencies and Build output; App caches; Logs and diagnostics; iOS software updates; render, proxy and optimized media inside Final Cut bundles |
| Managed | Swap and sleep image; Spotlight index; FSEvents history; Apple Intelligence and speech assets |
| Protected | macOS volumes, protected paths, Other accounts |
| Review | everything else |

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn protected_paths() { assert!(is_protected("/System/Library/Kernels")); assert!(!is_protected("/usr/local/bin/x")); assert!(is_protected(&home())); }
#[test] fn plan_refuses_protected_and_in_package() { /* targets include a .app child → refused with Protected */ }
#[test] fn plan_counts_clone_private_size_as_reclaimable() { /* clone with private 0 → bytes 1_000_000, reclaimable 0 */ }
#[test] fn recheck_detects_modification() { /* scan, rewrite the file with a different size → Err(Changed) */ }
#[test] fn recheck_detects_replacement() { /* delete and recreate the same name → inode differs → Err(Changed) */ }
#[test] fn symlink_target_is_never_planned() { /* planning a symlink plans the link itself (bytes 0), not its target */ }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core safety`
Expected: FAIL

- [ ] **Step 3: Implement**

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core safety`
Expected: PASS

- [ ] **Step 5: Commit**

`git commit -am "feat(safety): four safety levels, protected paths, cleanup plans" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 9: Whole-disk accounting

**Files:**
- Create: `core/src/accounting/mod.rs`, `core/src/accounting/snapshots.rs`, `core/src/accounting/purgeable.rs`

**Interfaces:**
- Consumes: `Index`, `category_totals`, `Classification.group` (Tasks 4 and 7).
- Produces:
  - `pub struct Volume { pub name: String, pub uuid: String, pub roles: Vec<String>, pub in_use: u64 }` (`uuid` from `APFSVolumeUUID`)
  - `impl Container { pub fn data_volume(&self) -> Option<&Volume> }`: the volume with the `Data` role
  - `pub struct Container { pub capacity: u64, pub free: u64, pub volumes: Vec<Volume> }`
  - `pub fn parse_container(plist_bytes: &[u8]) -> Result<Container>`: picks the container that has a `System` role. Keys: `Containers[].CapacityCeiling`, `CapacityFree`, `Volumes[].Name`, `Roles`, `CapacityInUse`.
  - `pub fn read_container() -> Result<Container>`: runs `/usr/sbin/diskutil apfs list -plist`
  - `pub fn local_snapshots() -> Vec<String>`: parses `tmutil listlocalsnapshots /`, one name per line after the header
  - `pub fn purgeable_bytes(path: &Path) -> Option<u64>`: `NSURLVolumeAvailableCapacityForImportantUsageKey` minus `NSURLVolumeAvailableCapacityKey` via `objc2-foundation`; `None` on any failure
  - `pub struct Accounting { pub container: Container, pub scanned: u64, pub unattributed: u64, pub purgeable: Option<u64>, pub snapshots: Vec<String>, pub settings: SettingsView }`
  - `pub struct SettingsView { pub macos: u64, pub system_data: u64, pub everything_else: u64 }`
  - `pub fn account(index: &Index, c: Container, purgeable: Option<u64>, snapshots: Vec<String>) -> Accounting`

**Pinned arithmetic:**

> **Note:** Superseded by the reconciliation in docs/m1-results.md (2026-10-31): Apple Intelligence counts as macOS; VM and Other count as System Data.

- `unattributed = Data.in_use.saturating_sub(index.root.allocated)`
- **`settings.macos`** = the sum of `in_use` over the volumes with roles System, Preboot, Recovery, VM and Update. This matches System Settings on this Mac: 13.7 + 10.8 + 1.5 + 6.4 = 32.4 GB against 33.99 GB.
- **`settings.system_data`** = the sum of:
  - the System internals and Caches and temp totals (excluding the Trash group)
  - Developer groups Docker, AI models, Package managers, Toolchains, Simulators, Editors and tools
  - Other accounts
  - `unattributed`
- **`settings.everything_else`** = `capacity − free − macos − system_data`.
- **Local snapshots:** their space is part of `unattributed` in milestone 1, and the CLI labels it "includes N local snapshots". A per-snapshot size API is an open question; see Task 13.

- [ ] **Step 1: Write the failing tests**, using a checked-in fixture copy of this Mac's `diskutil apfs list -plist` at `core/tests/data/apfs-list.plist`, created in this step with `diskutil apfs list -plist > core/tests/data/apfs-list.plist`

```rust
#[test] fn parses_system_container() { let c = parse_container(include_bytes!("../../tests/data/apfs-list.plist")).unwrap();
  assert!(c.volumes.iter().any(|v| v.roles.contains(&"System".into())));
  assert!(c.volumes.iter().any(|v| v.roles.contains(&"Data".into()))); assert!(c.capacity > c.free); }
#[test] fn settings_macos_is_system_preboot_recovery_vm_update() { /* synthetic container: 13.7/10.8/1.5/6.4/0.0 GB → macos == 32.4 GB */ }
#[test] fn unattributed_never_negative() { /* scanned > Data.in_use → 0 */ }
#[test] fn parses_tmutil_output() { assert_eq!(snapshots::parse("Snapshots for disk /:\ncom.apple.TimeMachine.2026-10-30-091200.local\n"), vec!["com.apple.TimeMachine.2026-10-30-091200.local"]); }
#[test] fn parses_tmutil_no_snapshots() { assert!(snapshots::parse("Snapshots for disk /:\n").is_empty()); }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core accounting`
Expected: FAIL

- [ ] **Step 3: Implement**

- [ ] **Step 4: Run them and confirm they pass**, then sanity-check live: `cargo test -p grain-core accounting -- --ignored live_purgeable_is_some`. That ignored test asserts `purgeable_bytes(Path::new("/")).is_some()`.
Expected: PASS

- [ ] **Step 5: Commit**

`git add -A && git commit -m "feat(accounting): APFS container, snapshots, purgeable, System Settings view" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 10: Treemap layout

**Files:**
- Create: `core/src/layout.rs`

**Interfaces:**
- Consumes: none (pure).
- Produces:
  - `pub struct Item { pub key: u32, pub value: u64 }`
  - `pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }`
  - `pub enum BlockKind { Item(u32), More { keys: Vec<u32>, value: u64 }, Free }`
  - `pub struct Block { pub kind: BlockKind, pub rect: Rect, pub real_value: u64 }`
  - `pub struct LayoutOptions { pub w: f32, pub h: f32, pub free: Option<u64>, pub total: u64, pub gutter: f32 /*8*/ }`
  - `pub fn layout(items: &[Item], o: &LayoutOptions) -> Vec<Block>`

**Algorithm.** The signature doesn't determine it, so these rules are pinned from design plan §26:
1. Sort items by value, descending.
2. **Free strip:** if `free` is `Some`, reserve a right-hand strip of width `max(112, w × free/total)`. It's emitted as `Free`, and items are laid out in the remaining width.
3. **Merging:** items at index ≥ 3 whose natural area `value/Σ × W×H` is under `7000` are merged into one `More` block, but only when there are ≥ 3 of them.
4. **Floor:** every layout value becomes `max(value, Σ × 7000 / (W×H))`. `real_value` keeps the true value.
5. **Two candidates:** compute a squarified layout and a balanced binary-split layout. The binary split divides the sorted list at the index whose cumulative sum is closest to half, along the longer side, recursively.
6. **Scoring:** `score(R) = Σ (10 if w<100 or h<58) + max(0, aspect − 2.5)`. Keep the lower-scoring layout.
7. **Fitting:** up to 8 passes. Multiply the value of every block with `w<100 || h<58 || aspect>3.6` by 1.4 and redo step 6.
8. **Gutter:** inset every rect by `gutter/2`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn areas_are_proportional_for_large_items() { /* 3 items 60/30/10 in 1000×600 without free → areas within 2% of 60/30/10% */ }
#[test] fn free_strip_is_right_edge_with_min_width() { /* free 1% → Free rect x == w − 112, h == full */ }
#[test] fn tiny_items_merge_into_more() { /* 3 big + 5 tiny → exactly one More block holding the 5 keys */ }
#[test] fn no_block_below_readable_minimum() { /* the 17 mockup categories (Videos 151 … Unattributed 1.2 GB, from the mockup data) in 704×700 with free 103 → every non-Free block has w ≥ 92, h ≥ 50 after the gutter */ }
#[test] fn real_value_is_preserved() { /* a floored item's real_value == its input value */ }
#[test] fn deterministic() { /* same input → identical output */ }
#[test] #[ignore] fn layout_2000_blocks_under_4ms() { /* release build: best of 20 runs < 4 ms */ }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core layout`
Expected: FAIL

- [ ] **Step 3: Implement**

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core layout && cargo test --release -p grain-core layout -- --ignored`
Expected: PASS, with the timing test under 4 ms

- [ ] **Step 5: Commit**

`git commit -am "feat(layout): readable treemap with free strip and merging" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 11: Search index

**Files:**
- Create: `core/src/search.rs`

**Interfaces:**
- Consumes: `Index`, `Category` (Tasks 4 and 7).
- Produces:
  - `pub struct Query { pub text: String, pub min_bytes: u64, pub older_than_months: u32, pub category: Option<Category>, pub ext: Option<String> }`
  - `pub fn parse_query(s: &str) -> Query`: tokens `>Ngb`, `>Nmb`, `older:Ny`, `older:Nm`, `kind:<category label prefix, case-insensitive>`, `ext:<ext>`; the rest becomes `text`
  - `pub struct SearchIndex`
  - `SearchIndex::build(index: &Index) -> SearchIndex`: lowercased trigram → sorted `Vec<u32>` node ids
  - `.search(&self, index: &Index, q: &Query, limit: usize) -> Vec<NodeId>`: text matches name or display path; ranked categories, then folders, then files, then size descending

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn parses_tokens() { let q = parse_query("docker >1gb older:1y ext:raw");
  assert_eq!((q.text.as_str(), q.min_bytes, q.older_than_months, q.ext.as_deref()), ("docker", 1_000_000_000, 12, Some("raw"))); }
#[test] fn kind_token_matches_label_prefix() { assert_eq!(parse_query("kind:dev").category, Some(Category::Developer)); }
#[test] fn finds_by_substring_case_insensitive() {}
#[test] fn ranks_folders_before_files_then_by_size() {}
#[test] fn short_text_under_3_chars_uses_prefix_scan() { /* "do" finds "Docker" */ }
#[test] #[ignore] fn search_5m_names_under_16ms() { /* generated 5M-node index; p95 of 50 queries < 16 ms in release */ }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-core search`
Expected: FAIL

- [ ] **Step 3: Implement.** Intersect the trigram posting lists, smallest first, then verify the substring on the candidates.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-core search && cargo test --release -p grain-core --features testkit search -- --ignored`
Expected: PASS

- [ ] **Step 5: Commit**

`git commit -am "feat(search): trigram index with query tokens" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 12: CLI commands

**Files:**
- Modify: `cli/src/main.rs`
- Create: `cli/src/output.rs`, `cli/tests/cli.rs`

**Interfaces:**
- Consumes: `scan`, `default_root`, `classify::apply`, `category_totals`, `safety::apply`, `accounting::{read_container, local_snapshots, purgeable_bytes, account}`, `Container::data_volume`, `snapshot::{save, load, snapshot_path}`, `current_fsevents_id`, `Index::largest_files`, `units::fmt_bytes`.
- Produces the commands below (all accept `--json`):

| Command | Behaviour |
|---|---|
| `grain scan [PATH] [--no-snapshot]` | Default PATH is the Data volume. Prints files, size, elapsed and unreadable count. Saves a snapshot unless `--no-snapshot`, to `snapshot_path(container.data_volume().uuid)` with `current_fsevents_id()` taken *before* the walk starts |
| `grain accounting` | Container, volumes, scanned, unattributed (with snapshot count), purgeable, and the System Settings view. Uses the latest snapshot, or scans first if none |
| `grain categories` | Category label, size and share, descending |
| `grain large [--min 1G] [--top 50]` | The largest files, with display path, size and category |

- **Exit codes:** 0 OK; 2 bad arguments; 3 `GrainError::PermissionDenied` on the root; 130 cancelled (Ctrl-C installs a `CancelToken`).
- **Progress:** in a terminal, a single updating line on stderr, at most 10 per second. None with `--json`.
- **Unreadable folders:** when `skipped.len() > 0`, print to stderr: `Couldn't read {n} folders. Grant Full Disk Access for a complete scan.`

- [ ] **Step 1: Write the failing CLI tests** in `cli/tests/cli.rs`. Run the binary built by cargo (`env!("CARGO_BIN_EXE_grain")`) against `Fixture` trees.

```rust
#[test] fn scan_json_has_totals() { /* `grain scan <fixture> --json --no-snapshot` → JSON {files, allocated, skipped:[]} with files == 3 */ }
#[test] fn categories_json_lists_videos() { /* fixture with clip.mov (2 MB) → categories contains {"category":"Videos"} */ }
#[test] fn large_respects_min_and_top() {}
#[test] fn json_escapes_newlines_in_names() { /* a file named "a\nb.mov" appears as "a\\nb.mov" in valid JSON */ }
#[test] fn cli_reports_unreadable_folders() { /* unreadable_dir → stderr contains "Couldn't read 1 folders" */ }
#[test] fn human_output_uses_finder_units() { /* a 4.8 GB sparse-free size line shows "4.8 GB" */ }
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test -p grain-cli`
Expected: FAIL

- [ ] **Step 3: Implement the commands** with `clap` derive, serde structs for the JSON, and aligned columns for human output.

- [ ] **Step 4: Run them and confirm they pass**

Run: `cargo test -p grain-cli`
Expected: PASS

- [ ] **Step 5: Commit**

`git commit -am "feat(cli): scan, accounting, categories, large" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`

---

### Task 13: Bench and milestone acceptance

**Files:**
- Create: `cli/src/bench.rs`, `docs/m1-results.md`
- Modify: `cli/src/main.rs` (add `bench`)

**Interfaces:**
- Consumes: `testkit::generate_tree`, `scan`, `snapshot::{save, load}`, `SearchIndex`, `layout`.
- Produces: `grain bench [--files 1000000] [--keep]`.
  - Generates a tree in a temp dir (or reuses `~/Library/Caches/Grain/bench-tree` with `--keep`).
  - Measures: cold scan time (after `purge` if it's available without sudo; otherwise it's labelled "warm"), snapshot load time, peak RSS (`getrusage(RUSAGE_SELF).ru_maxrss`, which is in bytes on macOS), search p95, and layout time for 2,000 blocks.
  - Prints each measurement against its spec target with PASS or FAIL, and exits 1 if any FAIL.

- [ ] **Step 1: Write the failing test**

`cli/tests/cli.rs::bench_small_tree_reports_all_metrics` runs `grain bench --files 20000 --json`. It asserts the keys `scan_ms`, `snapshot_load_ms`, `peak_rss_bytes`, `search_p95_ms` and `layout_ms` are present.

- [ ] **Step 2: Run it and confirm it fails**

Run: `cargo test -p grain-cli bench_small_tree`
Expected: FAIL

- [ ] **Step 3: Implement `bench`**

- [ ] **Step 4: Run it and confirm it passes, then run the full bench**

Run: `cargo test -p grain-cli bench_small_tree && cargo run --release -p grain-cli -- bench --files 1000000 --keep`
Expected: the test PASSes. The bench prints PASS for scan < 10 s, snapshot load < 3 s, search < 16 ms and layout < 4 ms. Peak RSS for 1M nodes is under 80 MB, which scales to under 400 MB at 5M.

- [ ] **Step 5: Run the real-disk acceptance and record the results**

Run: `cargo run --release -p grain-cli -- scan && cargo run --release -p grain-cli -- accounting`

Then record in `docs/m1-results.md`:
- scan time, file count and unreadable count (with and without Full Disk Access granted to Terminal)
- Grain's `macos` against System Settings › General › Storage "macOS" (33.99 GB on this Mac at plan time); acceptance is within 2.5 GB
- Grain's `system_data` against System Settings "System Data" (103.65 GB at plan time), with the difference explained line by line
- the bench table
- open findings: local snapshot sizes (no public API; currently inside Unattributed) and any category that's clearly misclassified on the real disk

Expected: `macos` within 2.5 GB, every bench line PASS, and the System Data difference explained.

- [ ] **Step 6: Commit**

`git add -A && git commit -m "feat(cli): bench and milestone 1 acceptance results" -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"`
