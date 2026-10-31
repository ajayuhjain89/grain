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

