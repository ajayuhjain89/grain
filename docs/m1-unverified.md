# Milestone 1: steps not verified on Linux

Steps from the plan that could not run in the Linux development environment
(Grain targets macOS only), and macOS-only tests compiled out on Linux.

## Task 1

- Step 1 (macOS install): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && source ~/.cargo/env && rustup target add aarch64-apple-darwin x86_64-apple-darwin && git -C /Users/ayushjain/grain init`
  Not run: the toolchain and repository already existed on the Linux host; the apple-darwin rust-std targets were already installed.
- Step 5 (universal build): `make universal && lipo -archs target/universal/grain`
  Not run: linking the apple-darwin targets needs the macOS SDK linker, and `lipo` is a macOS tool. Expected output on macOS: `x86_64 arm64`.
  **Resolved (Task 13, on the Mac):** `make universal && lipo -archs target/universal/grain` printed `x86_64 arm64`.
- macOS-only tests compiled out on Linux: none in this task.

## Task 2

- Step 2/4 real clonefile path: `cargo test -p grain-core testkit`
  On Linux `Fixture::clone_file` falls back to `std::fs::copy`, so `fixture_creates_links_and_clones` ran without a real APFS clone (it only asserts the clone's length). On the Mac this test exercises `libc::clonefile` via `scan::attrs::clonefile`; it must be run there.
- Compile-check only: the macOS `clonefile` wrapper passed `cargo check -p grain-core --all-features --target aarch64-apple-darwin` (and `--tests` on x86_64-apple-darwin) but was never executed.
- **Resolved (Task 13, on the Mac):** `fixture_creates_links_and_clones` passes in `cargo test --workspace --all-features`, through the real `clonefile(2)`.
- macOS-only tests compiled out on Linux: none in this task.

## Task 3

- Verified on the Mac (APFS, macOS 27, arm64): `cargo test -p grain-core --all-features scan::attrs`
  runs the real `getattrlistbulk(2)` path, including `reads_all_entries_of_a_50k_directory`
  (multiple 256 KiB refills) and `reads_files_dirs_and_symlinks`.
- The earlier fixed-layout assumption (file attributes zero-filled for directories) was
  disproved: the kernel omits the file group for directories. The parser now walks each
  record's returned-attributes bitmap, and `FSOPT_PACK_INVAL_ATTRS` is no longer passed
  (it makes non-APFS volumes report default zeros as valid). Parser unit tests include
  verbatim records captured from the kernel.
- Still unverified: per-entry `ATTR_CMN_ERROR` records and dataless (`SF_DATALESS`)
  entries could not be produced on the Mac and are covered by hand-built records only;
  non-APFS volumes were checked by the reviewer with a C probe, not through `read_dir`.
  Without `FSOPT_PACK_INVAL_ATTRS` it is not confirmed that the kernel still emits
  per-entry error records.

## Task 7 (cloud session, branch `m1-pure`)

- `classify::tests::project_parts` scans a real fixture. On Linux the temp dir is `/tmp/...`; on macOS it is `/private/var/folders/...`, which the "Temporary files" folder rule covers, so the project inside must still be detected through ruling R7.12/R7.17 (`docs/m1-pure-notes.md`). Only the Linux path was run: run `cargo test -p grain-core classify` on the Mac.
- Rules assume the display paths of a real Data-volume scan (`/private/var/...`, `/Users/<name>/...`). These were tested with in-memory indexes only.
- **Resolved (Task 13, on the Mac):** `classify::tests::project_parts` passes on macOS, with the fixture under `target/` (commit 4bc09f0). The rules ran on a real Data-volume scan (2.5M nodes). Display paths match, but some folders are clearly misclassified (46.8 GB of Other): see "Open findings" in `docs/m1-results.md`.

## Task 8 (cloud session, branch `m1-pure`)

- `recheck` compares the `symlink_metadata` inode, mtime (seconds) and length with what the scan stored. On Linux the scan uses the same std calls; on macOS the scan values come from `getattrlistbulk`. Run `cargo test -p grain-core safety` on the Mac to confirm both sources agree (`recheck_*` tests scan a real fixture).
- `symlink_target_is_never_planned` asserts `bytes == the link's allocated && < 1 MB` (ruling R8.6). On Linux that is 0; APFS may give a symlink an allocation block.
- R8.11 (protect the running app): `current_exe()` under App Translocation points into `/private/var/folders/.../AppTranslocation/...`, not `/Applications/Grain.app`. Check with the signed app in milestone 2.
- Real `.app`, `.fcpbundle` and `.photoslibrary` trees: PACKAGE/IN_PACKAGE flags come from the scan's extension list. Tested with Linux fixtures and in-memory indexes only.
- **Resolved (Task 13, on the Mac):** `cargo test -p grain-core safety` passes, including the `recheck_*` tests, so the `getattrlistbulk` values agree with `symlink_metadata`. `symlink_target_is_never_planned` passes on APFS too. A real Data-volume scan ran `safety::apply` over real `.app` bundles (Apps 42 GB). R8.11 (App Translocation) is still open for milestone 2.

## Task 10 (cloud session, branch `m1-pure`)

- `layout_2000_blocks_under_4ms` was timed on a 4-core Linux container (best of 20: 0.8 ms for 1,934 blocks, 1.1 ms for 2,000). Re-run on the Mac in Task 13: `cargo test --release -p grain-core layout -- --ignored --nocapture`.
- **Resolved (Task 13, on the Mac, M1):** best of 20 was 0.85 ms for 1,934 blocks and 0.88 ms for 2,000. `grain bench` measured 0.24 ms (median) for 2,000 blocks.

## Task 11 (cloud session, branch `m1-pure`)

- The 5M-name gate (`search_5m_names_under_16ms`) ran on a generated in-memory tree on a 4-core Linux container: SearchIndex 146 MB (29 B/node), build 2.45 s, max query 11 ms. Per-node memory depends on the name mix, and the cost constants were tuned there. Re-run on the Mac in Task 13 (`cargo test --release -p grain-core --features testkit search -- --ignored --nocapture`), and measure the SearchIndex on a real Data-volume scan.
- Total memory at 5M nodes is about 470–480 MB with the Index arena (320 MB). See R11.12 in `docs/m1-pure-notes.md`: the user decides whether spec §5's 400 MB target includes the search index.
- **Resolved (Task 13, on the Mac, M1):** `search_5m_names_under_16ms` passes: build 1.05 s on 8 threads, 146.1 MB heap (29.2 B/node), max query 8.59 ms, p95 3.26 ms. On a real Data-volume scan (2,501,945 nodes) the SearchIndex is 100.6 MB (40.2 B/node), builds in 0.57 s, and 48 timed queries had a max of 2.60 ms. The memory question (R11.12) is still open, with real numbers now in `docs/m1-results.md`: the index alone is 80 B/node on the bench and process peaks are 97–103 B/node on the real disk.
