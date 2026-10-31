# Milestone 2 (Rust half): steps not verified on Linux

Steps from Tasks 2–20 of the M2 plan that couldn't run in the Linux cloud
session, with the exact command to run on the Mac. The Mac runs
`cargo test --workspace --all-features` before building on this branch anyway;
the items below are the ones that need more than that, or whose Linux run
proves less than it seems to.

Every macOS `cfg` path was compile-checked on Linux with
`cargo check` and `cargo clippy -D warnings` for `aarch64-apple-darwin` and
`x86_64-apple-darwin`, but never executed.

## Always

- Full suite on macOS, as a normal user: `cargo test --workspace --all-features`
- Clippy and fmt on macOS: `cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo fmt --all --check`


## Task 9

`run_with_timeout` itself is tested on Linux (`/bin/sleep`, `/bin/sh`, `/bin/echo`);
the real `diskutil` and `tmutil` calls routed through it are not.

- The live accounting tests: `cargo test -p grain-core accounting -- --ignored --nocapture`
  (`live_read_container_has_data_volume`, `live_accounting_of_home_library`; the second scans `~/Library`).
  Expect both to pass and print the container, the booted Data/System volumes and the snapshot list as in M1.
- The CLI end to end: `cargo run --release -p grain-cli -- accounting` and `... -- accounting --json`.
  Expect the same totals as before the change.
- Timing: each `diskutil` call (`apfs list`, `info`, `apfs listVolumeGroups`) and `tmutil listlocalsnapshots /`
  normally takes well under 1 s; `read_container` makes three `diskutil` calls in turn. A hung tool now ends
  its call after 10 s (`DISKUTIL_TIMEOUT`, `TMUTIL_TIMEOUT`), so accounting's worst case is about 40 s,
  not forever. With `time`, the CLI run should take about as long as before (a second or two plus the scan).

## Task 11

The bounded build's peak and its 5M time were measured on the 4-thread Linux container only.

- Peak on the Mac's core count: `cargo test --release -p grain-core --test search_peak -- --nocapture`.
  Expect both tests to pass and `build peak … : ~2.05x` (≤ 2.5x). The chunk phase doesn't depend on the
  core count (2 chunks in flight); the group phase holds one group per thread in flight, so a 10–12 thread
  Mac may read a little higher.
- 5M build time: `cargo test --release -p grain-core --features testkit search -- --ignored --nocapture`.
  Expect `search index built in` ≤ 2 s (M1's Mac figure was 1.05 s; on Linux the bounded build is about
  1.18× the old one, so roughly 1.2–1.3 s), and the query classes under 16 ms as before.
