# Milestone 1: steps not verified on Linux

Steps from the plan that could not run in the Linux development environment
(Grain targets macOS only), and macOS-only tests compiled out on Linux.

## Task 1

- Step 1 (macOS install): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && source ~/.cargo/env && rustup target add aarch64-apple-darwin x86_64-apple-darwin && git -C /Users/ayushjain/grain init`
  Not run: the toolchain and repository already existed on the Linux host; the apple-darwin rust-std targets were already installed.
- Step 5 (universal build): `make universal && lipo -archs target/universal/grain`
  Not run: linking the apple-darwin targets needs the macOS SDK linker, and `lipo` is a macOS tool. Expected output on macOS: `x86_64 arm64`.
- macOS-only tests compiled out on Linux: none in this task.

## Task 2

- Step 2/4 real clonefile path: `cargo test -p grain-core testkit`
  On Linux `Fixture::clone_file` falls back to `std::fs::copy`, so `fixture_creates_links_and_clones` ran without a real APFS clone (it only asserts the clone's length). On the Mac this test exercises `libc::clonefile` via `scan::attrs::clonefile`; it must be run there.
- Compile-check only: the macOS `clonefile` wrapper passed `cargo check -p grain-core --all-features --target aarch64-apple-darwin` (and `--tests` on x86_64-apple-darwin) but was never executed.
- macOS-only tests compiled out on Linux: none in this task.
