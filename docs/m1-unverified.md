# Milestone 1: steps not verified on Linux

Steps from the plan that could not run in the Linux development environment
(Grain targets macOS only), and macOS-only tests compiled out on Linux.

## Task 1

- Step 1 (macOS install): `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && source ~/.cargo/env && rustup target add aarch64-apple-darwin x86_64-apple-darwin && git -C /Users/ayushjain/grain init`
  Not run: the toolchain and repository already existed on the Linux host; the apple-darwin rust-std targets were already installed.
- Step 5 (universal build): `make universal && lipo -archs target/universal/grain`
  Not run: linking the apple-darwin targets needs the macOS SDK linker, and `lipo` is a macOS tool. Expected output on macOS: `x86_64 arm64`.
- macOS-only tests compiled out on Linux: none in this task.
