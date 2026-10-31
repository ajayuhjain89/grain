# Milestone 2 (Rust half): final review of Tasks 2–13

Kept from the cloud session (its workspace is git-ignored). Part 1: the whole-range review of 2728f28..4d455db. Part 2: the scoped re-review of the fix pass 4d455db..f736658.

---

## Final review: m2-app-map, Tasks 2–13 (2728f28..4d455db)

Reviewer scope: the whole range, against task-2..13 briefs, common.md constraints, spec §2.1/§4/§5/§6,
and the ledger. Read-only on the checkout. I ran three experiments on a `git archive` copy of HEAD in
the session scratchpad (outside the repo, separate target dir); they are quoted where they back a finding.

### Strengths

- **Plan alignment is close to exact.** Every brief's interface exists with the brief's names and
  signatures (`Category` discriminants/`index()`, `HARDLINKED`/`REMOVED`, `root_dev`, `load_with_meta`,
  `RULES_VERSION`, `try_*`/`is_live`, `detach`/`replace_children`/`apply_subtree`, `Derived`, `Verified`,
  `run_with_timeout`, `MIN_LABEL_W/H`, `BUILD_WAVE`, `store::*`, `actions::History`). Where the plan's
  tests could not go red (Task 10), the implementer added a sweep test that can.
- **Mutation evidence in the ledger.** Most tests were shown to fail with the fix reverted (symlinked
  parent, concurrent saves, PLAN_VISITS 2,001,000 → 2,001, torn-line guard, wave invariance, removed-node
  search). The tests check behaviour, not just coverage.
- **`recheck` (Task 7)** is a clean no-follow walk: `openat(O_NOFOLLOW|O_DIRECTORY)` per component,
  `fstatat(AT_SYMLINK_NOFOLLOW)` on the last one, and the dev, inode, type, mtime and size compare. It
  covers all three cases in Review Focus 1: a parent swapped for a symlink, a file replaced or edited, and
  another device. It needs no `unsafe`, and each fd is closed as the walk moves on.
- **`plan_cleanup` (Task 8)** is linear in practice and keeps its safety. I tried to break the shared
  memo by mixing protected targets with their ancestors (library + Pictures, PROTECTED file + its
  folder, in both orders); every ancestor was refused. The memo is sound because `refusal` only calls
  `contains_protected` for a target that already passed every check `walk_protects` makes. The hard-link
  rule for `reclaimable` and the `finish` rollup agree, and `detach` matches them.
- **Id stability (Review Focus 2).** Ids are never reused. Removed nodes stay in the arena, flagged and
  unlinked. `is_live` gates every public entry point that takes an id (`try_path`, `recheck`,
  `plan_cleanup`, `detach`, `replace_children`, both `apply_subtree`s, search output, `Derived` reads).
  Search can't panic on a foreign, shrunk or grown index. A stale ref is refused with
  NotFound/Changed and never read wrongly.
- **Snapshot saves:** each save gets its own `create_new` temp file, is synced, renamed, then the folder
  is synced. A failed write removes only this save's own temp file. Name-table validation closes the last
  path to a panic from an untrusted snapshot.
- **`history.jsonl`:** one `write_all` per call on an `O_APPEND` file, then `sync_data`. Non-UTF-8 paths
  round-trip exactly (`{"hex":…}`). The pread torn-line guard is a neat fix for a writer that crashed.
  Lines of other versions or kinds are skipped, so the spec's later kinds (shrink, exclude, move) can be
  added without breaking old readers.
- **`run_with_timeout`** drains both pipes on their own threads and bounds even the drain by the
  deadline, so a grandchild that keeps a pipe open can't hang the engine. It kills and reaps the child on
  a timeout.
- **Constraints hold:** no network crates (`serde_json` and nix `fs` only; `peak_alloc` is a
  dev-dependency); no new `unsafe` (only the three allowed files have any); `GrainError` variants
  unchanged; decimal units untouched; `testkit` is still only a dev-dependency of the CLI; the engine
  still writes only snapshots and `history.jsonl`.

### Issues

#### Critical (must fix)

**C1. Rescanning a folder inside a package drops `IN_PACKAGE` from the new nodes, so `plan_cleanup`
accepts files inside app bundles and other packages.**
`core/src/index/mod.rs:639-695` (`replace_children`), with `core/src/scan/walk.rs:553`.
- **What's wrong:** a scan sets `IN_PACKAGE` on children only when the scan root's own name is a package
  (`root_in_package = is_package(root)`). Rescan `/Applications/Foo.app/Contents/Frameworks` and the fresh
  nodes have no `IN_PACKAGE`. `replace_children` copies their flags as they are; only the parent keeps its
  own. Then `safety::apply_subtree` gives them Review, and `plan_cleanup` accepts them.
- **Experiment** (fixture `Foo.app/Contents/Frameworks/big.dylib`): before the refresh, flags `0x2`
  (IN_PACKAGE) and the plan is refused. After `replace_children` + both `apply_subtree`s, flags `0x0`,
  safety 2 (Review), and `plan targets [NodeId(6)] refused []`.
- **Why it matters:** spec §2.1 says packages are "never acted on individually", and the safety
  rules say "never acts inside a package". Task 20's `refresh_folder` (and the spec's launch flow:
  "replays FSEvents … rescans only the changed directories") rescans the deepest changed folder. These
  are often inside packages: app bundles during updates, `.fcpbundle`, `.logicx`. Photos libraries are
  still saved by their path check, but no other package is. The engine would offer and plan trashing
  individual files inside an app.
- **Fix:** in `replace_children`, when `parent` has `PACKAGE` or `IN_PACKAGE`, OR `IN_PACKAGE` into
  every appended node. Alternatively, add an `in_package` hint to `ScanOptions` that the walk uses for
  the root's children. Add a test: replace_children inside `X.app/Contents` must leave every new node
  `IN_PACKAGE`, and `plan_cleanup` must refuse them.

#### Important (should fix)

**I1. `replace_children` keeps the old inode on the refreshed folder and never compares devices. A
folder that was replaced on disk then fails `recheck` for good, and a mount point can be grafted in.**
`core/src/index/mod.rs:671-676`.
- **What's wrong:** the parent takes `fresh`'s mtime and totals but keeps its old `inode` (the ledger
  ruling says so). But the scan writes the real root inode and mtime into `fresh.nodes[0]`
  (`walk.rs:583-584`). So after `rm -rf build && mkdir build` (common for `node_modules`, `target`,
  `DerivedData`), the refresh writes the new mtime with the stale inode.
- **Experiment:** "parent recheck after refresh: Err(Changed(".../x"))". Its new children recheck fine.
- **Why it matters:** the user sees a freshly refreshed folder, and trashing it says "Changed since the
  scan" until a full rescan. Separately, `fresh.root_dev()` is ignored. A refresh whose nearest live
  ancestor is a SKIPPED mount point (another volume) grafts that volume's tree into the Data-volume
  index, so totals inflate. `recheck` still refuses those nodes on the device compare, so it's not a
  safety hole.
- **Fix:** take `fr.inode` along with `fr.mtime`. Return `Err(Changed)` when
  `fresh.root_dev() != self.root_dev()`, and refuse a parent flagged SKIPPED for another volume. Extend
  `replace_children_matches_a_fresh_full_scan` to assert `recheck(parent)` is Ok, both after an in-place
  change and after the folder is replaced.

**I2. `recheck` can open a folder inside a dataless (evicted) folder, and the process may not have
materialization turned off.**
`core/src/safety.rs:716-745` (`stat_nofollow`).
- **What's wrong:** the walk `openat`s every ancestor folder and never checks `SF_DATALESS` on them.
  Only `scan::run` calls `attrs::disable_dataless_materialization()` (`walk.rs:538`).
- **Why it matters:** the app can load a snapshot and trash without scanning in that process (Task 18
  `load_snapshot` → Task 20 `verify_target`). If iCloud has evicted an ancestor folder since the scan, the
  lookup `openat(dataless_dir, child)` asks the File Provider to download the listing. That breaks the
  binding "never open or descend into dataless objects". M1's `lstat` had the same exposure, but nothing
  reached it before Task 20.
- **Fix:** call `disable_dataless_materialization()` at the top of `recheck` (it is idempotent and
  cheap). Also `fstat` each opened folder and return `Changed` if `st_flags & SF_DATALESS` (the scan saw
  it non-dataless). Add the Mac check below.

#### Minor (nice to have)

- **M1. Temp snapshots from crashed saves are never removed** (`core/src/index/snapshot.rs:93`). Each save
  now has its own `<path>.<pid>.<nanos>.tmp`. A kill during the ~1 s save leaves a file the size of a
  snapshot (≈100+ MB at 2.5M nodes), forever. It sits in Grain's own folder, which Grain refuses to
  clean (`DATA_DIR` is protected). M1's fixed `.tmp` was overwritten by the next save. Fix: before
  saving, remove `<name>.*.tmp` siblings whose pid is not alive, or that are older than an hour.
- **M2. `load_classified` trusts stored classification on two assumptions it doesn't check**
  (`core/src/store.rs:129`). (a) `snapshot::save` stamps `RULES_VERSION` even on an index that was never
  classified. The CLI classifies before saving, but nothing enforces it for the FFI's background saves. A
  cheap guard: also reclassify when `node(root).category == 0`. (b) The pin
  (`classify/mod.rs:65`) hashes only `rules.rs`, not `decide` in `classify/mod.rs` or safety.rs's tables,
  which the `RULES_VERSION` doc also names. Before this range a missed bump cost nothing (the CLI always
  reclassified). Now it shows stale levels until the next scan. Consider hashing all three files.
- **M3. The `plan_cleanup` memo's soundness rests on the `||` order in `refusal`**
  (`safety.rs:536-545`). `contains_protected` writes `memo[target] = false` without checking the target
  itself. That is only correct because every `walk_protects` check runs earlier in `refusal`. Move
  `contains_protected` earlier, or drop one of the earlier checks, and an ancestor target could carry a
  protected target away. Add a comment or a `debug_assert!(!walk_protects(target))`, or seed the memo
  with the target's own `walk_protects`.
- **M4. The memos are `HashMap<NodeId, bool>`** (`safety.rs:417`). Planning a folder of ~1M nodes builds a
  ~40 MB map. A dense `Vec<u8>` (0 unknown, 1 false, 2 true) indexed by id costs 1 B/node and is faster.
- **M5. `detach` finds the previous sibling by walking the parent's child list**
  (`index/mod.rs:605`). Trashing k siblings of one folder one by one is O(k²) in the worst order: 100k
  files in one folder is ~5·10⁹ hops. Fine for M2; note it for Task 20's batch `record_trashed` (it could
  rebuild the child list once per parent).
- **M6. `SearchIndex::build` indexes REMOVED nodes** (`search.rs:1235`). Only `HARDLINK_DUP` is sorted to
  `u128::MAX` and cut. After Task 20's rebuild on refresh, every dead node keeps its postings and columns.
  The results are still correct, since `node_ok` rejects them. Treat `REMOVED` like `HARDLINK_DUP` there.
- **M7. `run_with_timeout` gives the drains no grace** (`accounting/mod.rs:80`). A child that exits just
  before the deadline can be reported `TimedOut` because `recv_timeout` gets ~0 s. Give the drains, say,
  `max(remaining, 250 ms)`.
- **M8. `reclaimable` is 0 for a `HARDLINKED` file even when every link is inside the plan**, for
  example a folder holding both links. That under-reports. It's conservative and documented, but say
  "at least" in the UI copy, or count a `(dev, inode)` group as freed when all of its sightings are
  covered.
- **M9. `History` has no sudo guard**, though `store::save_snapshot` has one. A future CLI command that
  trashes under `sudo` would create a root-owned `history.jsonl` in the user's Library, and then the
  app's appends fail with PermissionDenied. Mirror `SaveOutcome::SkippedUnderSudo`, or document it.
- **M10. After trashing the counted link of a hard-linked pair, the other sighting stays `HARDLINK_DUP`**,
  so the data, still on disk, drops out of the map totals until the next full scan (it shows up as
  Unattributed). Cosmetic. Worth one line in the ledger next to Task 5's deferred hard-link note.

### Deferred-line triage

| Task | Deferred line | Triage |
|---|---|---|
| 4 | Grown index: folders walked by children can offer appended nodes, unranked | Accept. They are live, correct nodes, and Task 20 rebuilds the search index. |
| 5 | `HARDLINK_DUP` decided within a folder rescan → possible double count | Accept until the next full scan. It's cosmetic: reclaimable is 0 for both sightings, so it frees nothing it shouldn't. See also M10. |
| 5 | Removed nodes and names stay in the arenas until a full scan | **Must be designed in Task 20, not left open.** With FSEvents-driven `refresh_folder`, a long-running app re-appends busy folders (e.g. `~/Library/Caches`) without bound. Nodes and names grow until `Io("the index is full")` or the u32 name-offset cap (4 GiB; past it `NameArena::push` stores empty names). Task 20 needs a policy: a full rescan or compaction once removed nodes pass some share, and a fallback on `Io("the index is full")`. |
| 7 | Folders opened `O_RDONLY` need read permission | Accept. A folder the scan couldn't list has nothing scanned below it. But see I2 (dataless), which this deferral doesn't cover. |
| 8 | `refusal` builds each display path from the root (O(depth) per target) | Accept. |
| 8 | Brief's step-4 command syntax | Accept (doc only). |
| 9 | Real diskutil/tmutil only on the Mac | Listed in m2-unverified; accept. |
| 11 | 5M test reports RSS, not allocator bytes | Accept. The 300k test measures the ratio. |
| 12 | Stored safety levels come from the saving process (CLI exe vs Grain.app) | **Fix before Task 16 builds `can_trash` on `Node.safety`.** When the CLI saved last, Grain.app shows Review with a trash button, and `plan_cleanup` then refuses it. It's safe but contradicts itself. Cheapest fix: `load_classified` always re-runs `safety::apply` (env-dependent and cheap next to classify), or re-runs it on the old and new app units. |
| 13 | `entries()` reads the whole file | Accept for M2. |

Nothing on the Deferred list has to be fixed before Tasks 14–19 build on this branch. Two must be
settled before Task 20: the arena-growth policy, and the stored-safety re-derive (or before Task 16).
C1, I1 and I2 are not Deferred lines. Fix them before Task 20.

### Ruling judgments

I agree with every Ruling line except the one below. Two need a note:

- **Disagree — Task 5: "`parent` keeps id, name, inode and flags except SKIPPED/DATALESS".** The fresh
  scan records the folder's real inode, so keeping the stale one is wrong. I1 shows the cost: a replaced
  folder fails `recheck` until a full rescan. The inode should come from `fresh`. A package-context rule
  is also missing from the same ruling (C1).
- **Note — Task 12: "the CLI no longer reclassifies a snapshot saved with the current RULES_VERSION".**
  Agree with the intent, but it makes the `RULES_VERSION` discipline load-bearing for the first time. See
  M2(b): the pin should cover what the doc says.
- **Note — Task 3: "a failed directory fsync is returned as an error after the rename".** Acceptable. On
  macOS `File::sync_all` is `F_FULLFSYNC`, and on a directory fd that is unverified (listed below). If it
  ever returned ENOTSUP, every save would report failure even though the file is in place.

### Missing m2-unverified items

`docs/m2-unverified.md` has only Tasks 9 and 11. These Mac-only behaviours in the range have no entry:

- **Task 7 (`recheck`):**
  - `st_dev` round-trip: dev_t is i32 on macOS, `walk.rs` uses `as i32`, safety.rs uses `as u64 as i32`.
  - The no-follow walk under `/System/Volumes/Data/Users/<me>/…`, and under a TCC-protected folder
    without Full Disk Access (expect PermissionDenied).
  - An index rooted at `/`: firmlinked `/Users` is on another device, so expect every recheck there to
    be Changed.
  - A dataless ancestor (I2): evict a folder with `brctl evict`, then recheck a file below it. Expect
    Changed and no download.
  - Command: `cargo test -p grain-core --features testkit recheck`, plus a manual `brctl evict` case.
- **Task 2:** `scan_records_root_dev` and `hardlinked_flag_on_every_link` on APFS.
  `HARDLINKED` comes from getattrlistbulk's link count, and `root_dev` from `MetadataExt::dev`. Command:
  `cargo test -p grain-core --features testkit --test scan_integration`.
- **Task 3:** the directory `sync_all` (`F_FULLFSYNC` on a dir fd) on APFS, and the run time of
  `concurrent_saves_to_one_path_all_succeed` (40 full syncs). Command:
  `cargo test -p grain-core snapshot -- --nocapture`.
- **Task 5:** the `replace_children` path equality against `fs::canonicalize` on macOS: `/var` →
  `/private/var`, firmlinks (`/Users/...` vs `/System/Volumes/Data/Users/...`), and case on case-insensitive
  APFS. Task 20's `refresh_folder` must pass the index's real-path form. Command:
  `cargo test -p grain-core --features testkit replace_children`.
- **Task 8:** `hardlinked_files_reclaim_nothing`. Check that the APFS private size of a hard-linked file
  behaves as on Linux.
- **Task 12:** `sudo grain scan` on a Mac. Expect the snapshot skipped with the warning, and `sudo grain
  categories` reading the user's own snapshot (`SUDO_USER` home via `getpwnam`).
- **Task 13:**
  - O_APPEND atomicity between two *processes* (the test uses threads) on APFS.
  - `sync_data` is `F_FULLFSYNC` on macOS, so `two_writers_never_interleave` does 1,000 full syncs; time it.
  - Command: `cargo test -p grain-core actions -- --nocapture`.
- **Task 9 (addition):** time `diskutil apfs list -plist` with an external disk attached and asleep. The
  10 s `DISKUTIL_TIMEOUT` must not fail accounting on a normal Mac.
- **Task 6:** the `Derived::build` time at 2.66M nodes on the Mac. The doc says ~20 ms; Linux measured
  61 ms.

### Declined to judge

- The Swift-side gap between `recheck` and `FileManager.trashItem` (re-verifying dev/inode after the move):
  Task 20 / Swift, out of range.
- Generation refs, `guard_ffi`, `FfiError` mapping and the ffi-lint script: Tasks 18–20, not in range.
- Whether `refresh_folder` passes the user's exclusions and the right `one_device` options to its rescan:
  Task 20's call site.
- The debounced snapshot save after trash and which FSEvents id it records: Task 20.
- The spec's "never removes the last copy in a duplicate group": the dupes module, not in range.
- Absolute performance on Mac hardware: only Linux numbers exist, and I couldn't measure on a Mac.
- `peak_alloc`'s own internal `unsafe`: a dev-only third-party dependency, outside the "our code" rule.
- bincode's allocation behaviour on hostile snapshot length prefixes: unchanged from M1, not in this diff.
- Spec §4's "Logging uses `tracing`": nothing in range logs, and it was not introduced here.
- The commit-trailer ruling (Claude-Session line): process, not code.
- The layout constants' visual result (90 × 56 vs spec's 100 × 58): the ruling defers to design plan §26,
  which I didn't review.

### Assessment

**Ready to merge: With fixes.** The range is careful, faithful to the plan and well tested, and its
recheck, plan and snapshot core is sound. But `replace_children` is the base Task 20 builds refresh and
Put back on, and it loses package context (C1, a real safety-rule violation) and folder identity (I1).
`recheck` also needs the dataless guard (I2) before the app can trash without scanning first. Fix C1,
I1 and I2 with their tests. Then Tasks 14–20 can build on this branch.

---

## Re-review of the fix pass (4d455db..f736658)

## Final review fix pass: re-review (4d455db..f736658)

Scope: the 10 items in `fix-brief.md`, checked against `final-review.md`, and the fix diff
`review-4d455db..f736658.diff`. Read-only on the checkout. HEAD is still f736658 and the tree is clean.
I ran one focused run as root, 5 times:
`cargo test -p grain-core --features testkit -- output_finished_just_after grandchild_holding refresh_inside replace_children recheck_refuses_a_dataless`.
All 5 runs gave 8 passed, so the timing-based M7 test did not flake here.

### Finding Verdicts

**C1: `replace_children` drops `IN_PACKAGE`. ADDRESSED.**
- `core/src/index/mod.rs:686-690` computes `inherited`, which is `IN_PACKAGE` when the parent has
  `PACKAGE | IN_PACKAGE`.
- `:700` ORs it into every appended node (`flags: n.flags | inherited`). `:684` keeps the parent's own
  `IN_PACKAGE`.
- A refresh rooted at `Foo.app` is covered too: the scan sets `PACKAGE` on a package root
  (`scan/walk.rs` `finished`, `root_in_package`) and gives its children `IN_PACKAGE`.
- Test `safety::tests::refresh_inside_a_package_keeps_its_nodes_in_the_package` (`safety.rs:2520`)
  refreshes `Foo.app/Contents/Frameworks` and checks four things:
  - every appended node is `IN_PACKAGE` and Protected after both `apply_subtree`s;
  - `plan_cleanup` refuses fresh `big.dylib`, `new.dylib`, `Lib` and `Lib/x.so`;
  - each of them is asserted to be a fresh id;
  - a refresh of a plain folder gets no `IN_PACKAGE`.
- Without `inherited`, the appended nodes have no `IN_PACKAGE`. That matches the review's experiment, so
  the test fails without the fix.

**I1: stale inode, device ignored. ADDRESSED.**
- `mod.rs:650` adds `fresh.root_dev() != self.root_dev()` to the first guard, so the call returns
  `Err(Changed(fresh_root))` with nothing changed.
- `:680-684` take `inode`, `mtime`, `kind` and `flags` from `fresh`'s root, plus the totals.
- The parent keeps its id, name, links, classification fields (`apply_subtree` re-derives these) and
  `IN_PACKAGE`.
- The doc comment and the ledger reverse the Task 5 ruling. Keeping `IN_PACKAGE` goes past "id and name
  only", but C1 needs it and it is justified.
- Tests:
  - `replace_children_takes_the_folders_new_identity` (`mod.rs:1019`) recreates the folder with a new
    inode (the old inode is held open by renaming, so the inode can't be reused). It asserts the inode and
    mtime equal `lstat`, and that `recheck(x)` and `recheck(x/new.bin)` are Ok. The old code keeps the
    stale inode, so the test fails without the fix.
  - `replace_children_refuses_another_device` (`:1053`) checks `Changed(x_path)` and that the live nodes
    and `len` are unchanged.
  - `replace_children_matches_a_fresh_full_scan` now rechecks the parent.

**I2: `recheck` and dataless ancestors. ADDRESSED.**
- In `safety.rs` `stat_nofollow` (`:771`):
  - when the target is the root, the root is lstat'ed and checked;
  - otherwise the root is stat'ed, following links like the `open` after it, and checked;
  - every component gets `fstatat(dir, comp, AT_SYMLINK_NOFOLLOW)` and is checked before its `openat`;
  - the target is checked last.
- `is_dataless_now` (`:739`) calls `attrs::is_dataless(st_flags(st))`. `st_flags` is cfg-gated: it
  returns `st.st_flags` on macOS (`:728`) and 0 elsewhere (`:733`).
- `WalkStop::Dataless` becomes `Changed(path)`.
- `recheck` (`:831-834`) first calls the existing safe `attrs::disable_dataless_materialization()`, which
  is process-scoped (`IOPOL_SCOPE_PROCESS`). No new `unsafe`: the diff adds none, and `lib.rs` keeps
  `deny(unsafe_code)`.
- On Linux this adds no new refusals. Every errno case maps as before: ENOENT gives NotFound, a symlink
  gives ELOOP and then Changed, a file in place of a folder gives ENOTDIR and then Changed, and EACCES
  gives PermissionDenied.
- Tests:
  - `recheck_refuses_a_dataless_ancestor_or_target` (`:1828`) uses a `#[cfg(test)]` thread-local name
    hook. It covers an evicted folder (the folder and everything below it refused, the entries above and
    beside it Ok), an evicted file, and the root. Without the checks `changed(b)` is false, so it fails.
  - `recheck_refuses_an_evicted_file_without_downloading_it` (`:1864`) is macOS-only and `#[ignore]`.
  - `docs/m2-unverified.md` § Task 7 has the `brctl evict` steps and the command.

**Task 12 deferral: stored safety levels. ADDRESSED.**
- `store.rs:137` always runs `safety::apply`. `classify::apply` runs only when `reclassified` is true
  (`:132-136`), and the `reclassified` doc still means "classify re-ran".
- Test `load_classified_derives_safety_for_this_process` (`store.rs:284`) saves levels marked Protected
  along `a/big.bin`'s lineage with the current rules. It then asserts `!reclassified` and that the levels
  equal this process's. The old code kept the stored 4s, so the test fails without the fix.

**M2(a): never-classified snapshot. ADDRESSED.**
- `store.rs:132-133` reads `|| index.node(index.root()).category == 0`. The `Category` discriminants
  start at 1, so 0 means "never classified".
- Test `load_classified_classifies_a_never_classified_snapshot` (`:307`) checks this.
- `load_classified_reapplies_only_on_rules_change` was adapted correctly: it now saves a classified index
  with one category set by hand, and that category survives the load.
- M2(b) is untouched.

**M1: stale temp snapshots. ADDRESSED.**
- `snapshot.rs:95` calls `remove_stale_temps(dir, path)`, defined at `:129`.
- Rules for what it deletes:
  - It deletes only a regular file (`DirEntry::metadata` doesn't follow links, plus `is_file`) in the
    snapshot's own folder.
  - The name must be exactly `<file name>.<digits>.<digits>.tmp`, with the pid a positive `i32`
    (`temp_pid`, `:157`).
  - The file must also be over an hour old, or `kill(pid, None)` must be `ESRCH`. EPERM counts as alive
    (`:177`).
- So it can only ever delete files in Grain's own `<snapshot name>.<pid>.<nanos>.tmp` form. All callers
  pass Grain's own snapshot paths (`store.rs:102`, and `cli/src/bench.rs:119` in a tempdir).
- nix's `signal` feature is a safe wrapper and `Cargo.lock` is unchanged, so no new crates.
- Test `stale_temp_files_of_dead_saves_are_removed` (`:554`) checks that a dead pid's file and a
  2-hour-old file are removed, that a live fresh file is kept, and that 7 near-miss names are kept.
  `foreign_tmp_file_is_left_alone` is unchanged.

**M3: `plan_cleanup` memo. ADDRESSED.**
- `contains_protected` (`safety.rs:470-473`) checks `walk_protects(id)` first and memoizes `true`. This
  seeds the memo as the brief allows, with a comment line saying why.
- It can't change behaviour: in `refusal` it is still the last `||` term, and the seed doesn't count as a
  visit.
- Test `contains_protected_counts_the_node_itself` (`:1888`) gets `false` without the seed, so it fails.

**M6: search build and REMOVED. ADDRESSED.**
- `search.rs:1235` cuts `HARDLINK_DUP | REMOVED` at `u128::MAX`. The oracle `brute` skips nodes that are
  not live.
- Test `build_leaves_removed_nodes_out` (`:3397`) checks that ranks equal the live indexed count, that
  every ranked id is live, that the heap is smaller, and that default, walk and scan equal brute force.
  The RED was 1432 vs 1019.

**M7: drain grace. ADDRESSED.**
- `accounting/mod.rs:36` adds `DRAIN_GRACE` = 250 ms, and `:86-88` sets
  `drained_by = deadline.max(now + DRAIN_GRACE)`. That equals `now + max(remaining, 250 ms)`, one shared
  bound for both drains.
- Test `output_finished_just_after_the_deadline_is_kept` (`:1006`) fails without the fix: the drains wait
  only to the 100 ms deadline, and the output ends at 150 ms.
- `grandchild_holding_a_pipe_times_out` pins the upper bound.
- The test has a 100 ms margin on each side and was stable over 5 runs.

**docs/m2-unverified.md additions. ADDRESSED.**
- Every item in the review's "Missing m2-unverified items" list is present: §§ Task 2 (`:19`), 3
  (`:27`), 5 (`:36`), 6 (`:50`), 7 (`:56`, which has the st_dev round trip, the real tree, TCC, the
  `/`-rooted index and I2's evict steps), 8 (`:85`), the Task 9 diskutil timing, 12 (`:124`) and 13
  (`:134`).
- Residual gap: three entries have no runnable command, because none exists without new code.
  - § Task 6: the `Derived::build` timing points to "a throwaway timing … or Task 18's `load_snapshot`".
  - § Task 7: the real-tree walk points to "Task 20's `verify_target` … or a throwaway test".
  - § Task 7: dataless-ancestor step 2 does the same.
- The review's own wording for these items named no command either. Not blocking, but an `#[ignore]`d
  timing test for Task 6 would have closed the first one.

Ledger: `docs/m2-rust-notes.md` § "Final review fix pass" has one line per item with its tests, plus
Ruling lines. That is present and accurate.

### New Breakage in the Fix Diff

No Critical or Important problems.

- **Minor: `recheck` now always refuses a target the scan itself recorded as `DATALESS`.**
  - Where: `safety.rs:771`, the target is `checked` at the end of `stat_nofollow`.
  - Before the fix, an evicted iCloud file that was dataless at scan time and is still dataless rechecked
    Ok. Now it is always `Changed`.
  - `plan_cleanup` doesn't refuse `DATALESS` nodes, so the app could offer a trash that recheck always
    refuses. This is the same kind of self-contradiction the Task 12 deferral was fixed for.
  - The brief asked for it literally ("refuse a target that is itself dataless now"). The review's intent
    was narrower: refuse only when the scan saw the entry as not dataless.
  - The implementer flagged it. Task 20 or Task 16 must choose:
    - relax the rule to "dataless now and not `DATALESS` at scan time"; or
    - make `plan_cleanup` / `can_trash` refuse `DATALESS` too.
- **Minor: `replace_children` now replaces the parent's `PROTECTED` with `fresh`'s, which never has it**
  (`index/mod.rs:684`).
  - Only tests set `PROTECTED` today, so this changes nothing yet.
  - If a later task sets it on folders, `replace_children` must keep it the way it keeps `IN_PACKAGE`.
  - The implementer flagged it. It is worth one ledger line, which it already has as a self-review
    concern in the report but not as a Ruling.
- **Minor: the stale-temp rule's "over an hour old" branch can unlink a temp file whose save is still
  running** (`snapshot.rs:129`).
  - Example: a Mac that sleeps mid-save for more than an hour, then another process saves.
  - The suspended writer's rename then fails with ENOENT and that save returns an error. The existing
    snapshot is untouched, so no data is lost.
  - This is the rule the brief and the review specified, so it is noted, not a defect.

### Out-of-Scope Observations

- The root's own path is resolved by `fstatat(AT_FDCWD, root, …)`, so the folders above the scan root
  are looked up but not checked for dataless.
  - With materialization off, such a lookup fails rather than downloads. On macOS that errno is probably
    not ENOENT/ELOOP, so it would surface as `Io` rather than `Changed`.
  - This only matters for a scan root inside iCloud Drive.
  - Mac-only and unverified. The Task 7 Mac steps could note which errno appears.
- The `kill(pid, 0)` liveness check treats a pid from another Linux pid namespace as dead. That is
  irrelevant on macOS, the only target platform.

### Verdict

All 10 items are ADDRESSED, each with a covering test that fails without its fix. The item 10 docs have
a small residual: three entries name no runnable command.

The binding constraints hold:
- `unsafe` appears only in the three allowed files.
- The engine writes or deletes only Grain's own snapshot temp files. The stale-temp cleanup is limited
  to regular files named exactly `<snapshot name>.<pid>.<nanos>.tmp` beside the snapshot.
- Nothing opens or descends into a dataless object; the fix strengthens this.
- No network crates and no new crates (`Cargo.lock` unchanged).
- The `GrainError` variants are unchanged.

No new Critical or Important breakage. There are three Minor notes for Task 16/20: the dataless-target
policy, `PROTECTED` on a refreshed parent, and the 1-hour temp age.
