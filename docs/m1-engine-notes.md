# SDD ledger — plan: docs/superpowers/plans/2026-10-30-m1-engine-cli.md

Spec: docs/superpowers/specs/2026-10-30-grain-storage-manager-design.md (reachable).
Branch: m1-engine-cli (local, tracks origin). main untouched.

## History
Tasks 1–3 were implemented by a cloud (Linux) session that the user stopped; its ledger was lost.
Its rulings (from its final report) are adopted here as-is:
- Ruling (cloud): permission tests drop root's override privileges on Linux — irrelevant on macOS — cost if wrong: none here.
- Ruling (cloud): `unsafe` denied by lint everywhere except attrs.rs / fsevents.rs / purgeable.rs; `clonefile` wrapper lives in attrs.rs — matches Global Constraints.
- Ruling (cloud): portable `std::fs` fallback `read_dir` on non-macOS — lets Linux run tests — cost if wrong: extra code to delete later.
- Ruling (cloud): `generate_tree` creates sparse files with set lengths (1M real files ≈ 2 TB) — cost if wrong: bench allocated sizes ~0, scan timing unaffected.
- Ruling (cloud, Task 4/7): Node gains `group: u8` and `part: u8`; size stays ≤ 80 (64) — needed by safety + settings mapping.
- Ruling (cloud, Task 4): IndexBuilder derives clone sharing from private size; Index derives serde from the start.
- Ruling (cloud, Task 6): `current_fsevents_id` returns 0 off macOS; its test is macOS-only.
- Ruling (cloud, Task 7): `~` rules match $HOME and any /Users/<name>; Other accounts decided in `apply`, not path check; app owner name from a helper.
- Ruling (cloud, Task 8): Final Cut render/proxy = Safe, but plans still refuse IN_PACKAGE targets (spec wins).
- Ruling (cloud, Task 8): clone test builds data in memory.
- Ruling (cloud, Task 9): fixture plist was to be synthetic — OVERRIDDEN below: on macOS use real `diskutil apfs list -plist` as the plan says.
- Ruling (cloud, Task 10): 17 mockup categories total 994 GB with 103 GB free.
- Ruling (cloud, Task 11): 5M-name search test builds the index in memory.
- Ruling (cloud, Task 12): `categories`/`large` take optional PATH; snapshot saved only for full-volume scans; `ctrlc` + `nix` crates instead of raw unsafe; "4.8 GB" test is a unit test.

## Local rulings
- Ruling: work continues on branch m1-engine-cli in place (fresh repo, no worktree) — user asked to continue here — cost if wrong: none, main is untouched.
- Ruling: Task 9 fixture is the real output of `diskutil apfs list -plist` on this Mac (plan text), not synthetic — repo is private — cost if wrong: volume UUIDs in git history.
- Ruling: rustup installed with default profile edit (~/.zshenv, ~/.profile) per plan Task 1 Step 1.

## Pre-flight scan (Tasks 4–13; 1–3 already committed)
| Pair / task | Produces → consumes | Finding |
|---|---|---|
| 3→4 | RawEntry/ObjType → IndexBuilder.add | consistent |
| 3→5 | read_dir/is_dataless → scan | consistent; hooks count read_dir calls |
| 4→5 | IndexBuilder → scan builder thread | consistent; (dev,inode) set lives in scan, Node has no dev — fine |
| 4→6 | Index → snapshot (serde) | Task 4 must derive serde (cloud ruling) |
| 4→7 | Node.category → classify::apply | plan's Node lacks group/part; settings mapping (9) and safety (8) need group → cloud ruling adds group/part u8 |
| 7→8 | Classification → safety_for | consistent |
| 7→9 | category_totals + group → settings.system_data | needs per-node group (same ruling) |
| 7→11 | Category labels → kind: token | consistent |
| 4→12/13 | largest_files, snapshot, layout, SearchIndex → CLI/bench | 12's `scan` must run classify+safety before save so `accounting`/`categories` from snapshot are classified — carry into Task 12 dispatch |
| 10→13 | layout → bench | consistent |
| Task 4 self | rollup excludes HARDLINK_DUP | Task 7 `totals_sum_to_root` must also exclude HARDLINK_DUP files — carry into Task 7 dispatch |
| Task 5 self | 10 tests, hooks behind `testkit` | consistent |
| Task 6 self | save_is_atomic uses read-only dir | consistent on macOS (not root) |
| Task 7 self | consistent |
| Task 8 self | Plan.refused holds GrainError (not Clone) | fine, Vec owns it |
| Task 9 self | macos = System+Preboot+Recovery+VM+Update | consistent with spec §2.1 |
| Task 10 self | thresholds 100×58 pre-gutter, test checks 92×50 post-gutter (gutter 8) | consistent |
| Task 11 self | consistent |
| Task 12 self | human_output test can't write 4.8 GB → unit test (cloud ruling) |
| Task 13 self | Step 5 needs user's System Settings numbers | ask user at that step |

## Progress
Task 1: complete (commits d36526e..2187780, reviewed by cloud session; macOS verified: make universal → `x86_64 arm64`)
Task 2: complete (commits 2187780..1161565, reviewed by cloud session; macOS verified: testkit 3/3 with real clonefile)
Task 3: committed 4ea4d04, NOT reviewed. macOS run: 4/5 brief tests pass (50k dir OK); reads_files_dirs_and_symlinks FAILS — InvalidData "record shorter than its fixed attributes" (directory records omit file attrs; parser assumes fixed layout instead of walking returned-attrs bitmap).
Task 3: fix round 0 — fresh implementer (sonnet) dispatched for macOS parser failure; BASE 4ea4d04
Task 3: fix round 0 done — cf1f4ed (13/13 attrs tests on macOS); full Task 3 review dispatched over 1161565..cf1f4ed
Task 3: review (opus) — Needs fixes: I1 FSOPT_PACK_INVAL_ATTRS makes returned bitmap meaningless (non-APFS → Some(0) clone/private; verified on HFS+/FAT images); I2 per-entry ATTR_CMN_ERROR records dropped silently (plan-mandated "skipped").
- Ruling: I1 — drop FSOPT_PACK_INVAL_ATTRS from options; treat clone_id 0 as None — spec clone accounting needs truthful "not returned"; plan only lists the constant, step 3 never mandates passing it — cost if wrong: parser must handle variable layouts (it already walks the bitmap).
- Ruling: I2 — keep plan's `read_dir -> io::Result<Vec<RawEntry>>`; add `read_dir_detailed(dir) -> io::Result<DirListing { entries, errored: Vec<(Vec<u8>, i32)> }>` that read_dir wraps; Task 5 uses it to put errored entries in `skipped` (spec §2.1) — cost if wrong: one extra pub fn.
- Folded minors into fix: M1 refresh docs/m1-unverified.md Task 3; M5 derive NAME_AT from encoder.
Task 3: minor (deferred): M2 one malformed record fails whole dir with InvalidData (no errno) — Task 5 must treat as skipped dir.
Task 3: minor (deferred): M3 FAT/ExFAT return no ALLOCSIZE → allocated 0; consider rounding logical up.
Task 3: minor (deferred): M4 non-macOS fallback truncates dev to i32.
Task 3: minor (deferred): ⚠️ read_dir has no dataless guard — Task 5 must check is_dataless before descending (carry into Task 5).
Task 3: fix round 1/5 implemented — 434f88e (16/16 attrs tests); scoped re-review dispatched (sonnet). Deferred minor: FAT allocated=0 (no ALLOCSIZE) — no logical fallback.
Task 3: re-review round 1 — 4/4 addressed, no new breakage
Task 3: complete (commits 1161565..434f88e, review clean after 1 fix round)
Task 4: dispatched — BASE 434f88e
Task 4: implemented 6a475f5 (7 tests, Node=64B); review dispatched
Task 4: review (sonnet) — Approved, spec ✅, no Critical/Important.
Task 4: complete (commits 434f88e..6a475f5, review clean)
Task 4: minor (deferred): finish() never shrink_to_fit nodes/names — 5M×64B=320MB + names presses the 400MB budget; measure in Task 13 bench.
Task 4: minor (deferred): size test asserts ==64 (stricter than <=80).
Task 4: minor (deferred): root_name returns "/" for "." / ".."; scanner should canonicalize root.
Task 4: minor (deferred): Node literal duplicated twice (no Node::new).
Task 4: minor (deferred): largest_files collects all file ids before select (bounded heap would be leaner).
Task 4: minor (deferred): tests miss SortKey::Modified, children() order, HARDLINK_DUP logical/private.
Task 4: carry → Task 6: validate parent/next_sibling/first_child links and names offsets on snapshot load (corrupt snapshot must be Err, never panic/loop).
Task 5: dispatched (opus) — BASE 6a475f5
Task 5: implemented 650681f (12/12 integration); smoke ~/Library 332k files 4.2–4.7s warm, 623 skipped, 57MB. Concern: kernel-bound (sys 8.2s), ~13s/1M projected vs 10s target — measure in Task 13. Review dispatched (opus).
Task 5: review (opus) — Needs fixes: C1 one_device misses real mount points (getattrlistbulk reports covered vnode dev; verified on /Volumes/iType & /System/Volumes/*); I1 hard-link attribution nondeterministic per-dir; I2 excludes never match on default root (firmlinks: /Users vs /System/Volumes/Data/Users).
- Ruling: C1 — request ATTR_DIR_MOUNTSTATUS in attrs.rs, add `RawEntry.mount_point: bool` (dir only), walker never descends a mount point (keep dev check as backup); real-kernel test on /System/Volumes children — cross-task edit of Task 3 file is required because unsafe/FFI lives only there — cost if wrong: RawEntry gains a field.
- Ruling: I1 — buffer link_count>1 files, after drain pick smallest path per (dev,inode) as counted, flag rest HARDLINK_DUP — spec wants stable folder totals — cost: memory for multi-link files only.
- Ruling: I2 — when root is under /System/Volumes/Data, map excluded paths not under it by prefixing it (after canonicalize) — cost if wrong: none.
- Ruling: fold M1 (stop descending on send Err; collector drops work after cancel), M2 (bounded sync_channel), M3 (catch_unwind around rayon scope → Io, honours no-panics), M4 tests (mid-scan cancel, errored→skipped).
Task 5: carry → Task 12: `skipped` can hold errored files as well as folders; CLI wording "Couldn't read N folders" counts skipped.len() — plan text mandates the wording; keep it.
Task 5: minor (deferred): node order / NodeIds depend on message arrival order (snapshots not byte-identical).
Task 5: fix round 1/5 implemented — c4da031 (attrs 18/18, integration 16/16 ×20); re-review dispatched
Task 5: re-review round 1 — 7/7 addressed, no new Critical/Important
Task 5: complete (commits 6a475f5..c4da031, review clean after 1 fix round)
Task 5: minor (deferred): links Vec allocates a path per multi-link sighting.
Task 5: minor (deferred): cancel_mid_scan test doesn't prove early stop (M1), only the Cancelled contract.
Task 5: minor (deferred): cold-scan speed — ~333k files in 4.8–5.7s warm (kernel-bound); 1M may exceed 10s — measure in Task 13.
Split: cloud session grain-m1-pure doing Tasks 7,8,10,11 on branch m1-pure (from c4da031); local does 6,9,12,13 on m1-engine-cli; merge origin/m1-pure before Task 9.
Task 6: dispatched (sonnet) — BASE c4da031
Task 6: implemented 95914b3 (6 snapshot + 1 fsevents; ~/Library 370k nodes → 14.9MB, save 215ms, load+validate 101ms); review dispatched
Task 6: review (sonnet) — Approved, spec ✅; ⚠️ workspace deps bincode/zstd confirmed present in root Cargo.toml.
Task 6: complete (commits c4da031..95914b3, review clean)
Task 6: minor (deferred): snapshot_path falls back to a relative path when no home dir → save would write under CWD (violates write rule in edge case); Task 12 CLI should refuse a relative snapshot path.
Task 6: minor (deferred): names.rs offsets-validation branches untested.
Task 6: minor (deferred): all decode-stage io errors map to InvalidData (EIO included).
Task 6: minor (deferred): no parent-dir fsync after rename; fixed .tmp name collides on concurrent saves.
- Ruling: split Task 9 into 9a (Volume/Container/parse_container/read_container/data_volume, snapshots::parse/local_snapshots, purgeable_bytes + their tests; no Index dependency) now, and 9b (Accounting/SettingsView/account + settings tests) after merging m1-pure (needs classify::group_totals) — avoids idling while cloud runs Task 7 — cost if wrong: two commits for one plan task.
Task 9a: dispatched (sonnet) — BASE 95914b3
Task 9a: implemented 870d55b (8 + 2 live ignored pass). Live: capacity 245.11, free 16.25; System 13.66 Preboot 10.84 Recovery 1.54 Update 0.02 VM 7.52 → macos 33.58 GB (Settings 33.99 at plan time); Data 195.14; purgeable 3.25 GB; 0 local snapshots. No RED run (tests+impl written together). Review dispatched.
Task 9a: review STOPPED at usage limit — RESUME HERE: re-run Task 9a review over 95914b3..870d55b (package review-95914b3..870d55b.diff exists), then merge origin/m1-pure once it has Task 7, then Task 9b, 12, 13, final review, M2 plan.
Cloud m1-pure finished Tasks 7, 8, 10, 11 (reviewed + fix rounds + final review there; ledger docs/m1-pure-notes.md). Merged into m1-engine-cli as ea5752c (lib.rs pub-mod conflict resolved).
Mac run after merge: 179/180 pass; classify::tests::project_parts fails — fixture root under /private/var/folders is classified Caches and temp on macOS (correct behaviour, test assumption Linux-only).
- Ruling: fix the test (Fixture::new_in outside system temp), not the rule — rule is correct per plan table — cost if wrong: none.
Task 9a: review re-dispatched (sonnet) after usage-limit stop.
Open user decision (cloud R11.12): 5M nodes ≈ 470–480 MB incl. SearchIndex (146 MB) vs spec §5 "< 400 MB for a 5M-node index" — does the target include the search index?
Task 9a: review (sonnet) — Approved w/ Important: I1 no RED evidence; I2 first-System-container selection silently wrong on multi-install Macs.
- Ruling: I1 — accept without retroactive RED; tests are behavioural — cost if wrong: none to code.
- Ruling: I2 — read_container resolves the booted container via `diskutil info -plist /System/Volumes/Data` → APFSContainerReference and selects Containers[].ContainerReference == it; parse_container keeps first-System as fallback; add parse_container_ref(plist, Option<&str>) + two-System test; fold minors (SAFETY comment wording, assert in nonexistent-path test, parses_system_container asserts fixture capacity) — cost if wrong: one extra diskutil call.
Task 9a: minor (deferred): no timeout on diskutil; stderr discarded; tmutil parse lenient; non-UTF-8 path → None.
Merge fix: 4bc09f0 test(classify) project_parts fixture outside system temp — Mac: 180 pass, 4 ignored, 16 integration.
Task 9a: fix round 1/5 dispatched (resume implementer) — container ref selection + minors; FIX_BASE 4bc09f0 (accounting files unchanged since 870d55b)
Mac perf gates: search 5M names p95 2.32ms max 3.81ms (budget 16ms), index 146MB build 1.0s; layout_2000_blocks ignored test PASS (<4ms).
Task 9a: fix round 1 implemented — 53ef329 (accounting 10+2 live pass; disk3 resolved)
Task 9a: re-review round 1 — 3/3 addressed, no new breakage
Task 9a: complete (commits 95914b3..870d55b + 4bc09f0..53ef329, review clean after 1 fix round)
Task 9b: dispatched (resume 9a implementer) — BASE 53ef329
Task 9b: sonnet implementer stopped on user request ('use opus everywhere'); re-dispatching on opus. Ruling (user): all subagents on opus from here.
Task 9b: implemented c86a544 (opus; accounting 13+3 live; live macos 32.50 GB — VM volume varies); review dispatched (opus)
- Ruling (user, 2026-10-31): skip per-task reviews from here; implement Tasks 12 and 13 on opus, then ONE final whole-branch review on opus. Task 9b review stopped unfinished — final review must cover 9b (53ef329..c86a544) explicitly.
Task 9b: complete (commit c86a544, NOT task-reviewed — covered by final review)
Tasks 12+13: dispatched together to one opus implementer — BASE c86a544
System Settings (user screenshot, 2026-10-31, macOS 27.0.1 26A434): Macintosh HD 224.28 of 245.11 GB used.
  Applications 26.77 GB; Developer 1.42 GB; Documents 47.13 GB; (unlabelled rows) 11.4 MB, 818.9 MB, 171.9 MB, 2.38 GB; Photos 23.2 MB; Podcasts 10.3 MB;
  macOS 35.06 GB (detail: includes "Apple Intelligence 13.94 GB"); System Data 110.48 GB.
  NOTE: Settings counts Apple Intelligence (13.94 GB) inside macOS; Grain's classify puts /System/Library/AssetsV2 ("Apple Intelligence and speech") in System internals → system_data. Reconcile in m1-results.
Tasks 12+13: complete (0d98d8c cli, 95f3c5f bench+results; opus; not task-reviewed per user ruling). Bench 1M: scan 5.52s PASS, load 305ms PASS, peak RSS 141MB FAIL (target 82.6MB), search p95 0.37ms PASS, layout 0.24ms PASS. Real disk: 2,193,425 files, 175GB, 22.4s, 933 unreadable (no FDA). accounting: macos 32.50, system_data 54.76, else 141.30, unattributed 20.85.
- Ruling: SettingsView mapping corrected after same-day reconciliation — macos = System+Preboot+Recovery+Update + "Apple Intelligence and speech" group; system_data = current − AI group + VM volume + Other category. Result: macOS 33.86 vs 35.06 (−1.20, PASS); System Data 100.18 vs 110.48 (−10.30, explained: Grain Apps 42.4 vs Settings 26.77). Implement in final fix wave; update account() doc + tests. Cost if wrong: mapping tuned on one Mac.
Open user decision: memory — index alone 80 B/node (=400MB@5M); real-disk peaks ~97–103 B/node (~500MB@5M) + search index ~40 B/node real. Ask user.
Final review: dispatched (opus) over d36526e..3fb5764
FDA granted (Claude app). Re-scan: 2,320,968 files, 188.68GB, 236 unreadable (0 in ~/Library), unattributed 8.34GB, 25.5s, 284MB RSS. Corrected mapping w/ FDA: macOS 33.86 vs 35.06 (−1.20 PASS); System Data 98.22 vs 110.48 (−12.26, reconciled: Apps +15.4, docs +2.3, Settings used −5.4). Committed b/ docs.
Final review (opus): Ready to merge after fixes; no Critical. Important: I1 testkit (hooks incl. remove_dir_all) compiled into release CLI; I2 data_volume/macos pick first Data / all System volumes (multi-install); I3 SettingsView ruling not implemented. Full report text summarized in fix dispatch.
- Ruling: fix wave = SettingsView edit list (all 10 items) + I1 (bench-tree feature; testkit dev-only) + I2 (booted Data/System by VolumeUUID) + M1 reclassify after load + M2 sudo (SUDO_USER home or refuse save) + M3 files count excludes HARDLINK_DUP + M6/M7/M8 CLI wording + group-name existence test + setiopolicy_np dataless materialization OFF in attrs.rs + bench measures snapshot load peak in a fresh child process + m1-results docs refresh (FDA numbers, new mapping, close finding 4) + plan Task 9 "superseded" note.
- Ruling: spec §2.1 magic-bytes step and container/bundle-id owner attribution are deferred to M3 classify work (with the 57 GB Other) — cost if wrong: M1 "full taxonomy and owners" only partly met.
- Ruling: deferred-minor triage accepted as the final reviewer listed (M2+ items carried into the M2 plan).
Fix wave: dispatched (opus) — FIX_BASE 08d7daf
- Ruling (user, 2026-10-31): accept ~500 MB at 5M nodes for the index (real ~100 B/node) + search index extra (~40 B/node); spec §5 target updated; node shrink only if the app ever feels heavy.
Fix wave: done c3c220c..7e3a23f (A–F; 225 tests). Live FDA: macOS 33.88 vs 35.06 (−1.18 PASS); System Data 98.25 vs 110.48 (−12.23, Apps). Fresh-load memory 95.1MB @1M (92 B/node ≈461MB@5M). B used listVolumeGroups (diskutil info / returns sealed snapshot uuid). Spec memory target committed. Follow-up fixer: bench memory target → 100 B/node; m1-results findings 2/3 closed per user decision.
Fix wave follow-up: 6f77cb7 bench memory target 100 B/node → fresh load 95.2MB < 103.2MB PASS; all 5 bench lines PASS. Re-review of fix wave dispatched (opus) 08d7daf..6f77cb7.
Fix wave re-review (opus): 10/10 addressed, no new Critical/Important. Minors: 3 doc inconsistencies (fixed by controller in docs), disable_dataless_materialization returns io::Result (parked — matches attrs pattern, caller ignores).
Final: minor (parked → M2): `grain categories /` and `large /` don't map / to Data volume; `make test` skips scan_integration (no --features testkit).
- Ruling: finding 3 (real-disk scan ~10.7 s per 1M files) reopened as an M2 watch item rather than closed — honest reading of the target.
- Ruling (user, 2026-10-31): M2 builds WITHOUT Xcode, like ~/lucid-macos (SwiftPM executableTarget + build.sh bundling + codesign/notarytool + Swift Testing). Plan writer redirected. XcodeGen (installed via brew) is unused.
