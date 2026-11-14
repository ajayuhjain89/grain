#!/bin/sh
# Fails on `unsafe` code outside the four allowed files: the three
# milestone 1 allows (constraints, "Rust"), `core/src/scan/attrs.rs`,
# `core/src/accounting/purgeable.rs` and `core/src/index/fsevents.rs`, and
# milestone 3a's Spotlight reader, `core/src/usage/spotlight.rs`.
# Anywhere else in the workspace's own sources and tests, no
# `allow(unsafe_code)`, `unsafe` block or fn, or `extern "C"` block.
set -eu
cd "$(dirname "$0")/.."
allowed='^(core/src/scan/attrs\.rs|core/src/accounting/purgeable\.rs|core/src/index/fsevents\.rs|core/src/usage/spotlight\.rs):'
hits=$(grep -rnE 'allow\(unsafe_code\)|unsafe *\{|unsafe +fn|unsafe +impl|extern +"C"' \
    core ffi cli --include='*.rs' | grep -vE "$allowed" | grep -v '/target/' || true)
if [ -n "$hits" ]; then
    echo "unsafe-lint: unsafe code outside the four allowed files:" >&2
    echo "$hits" >&2
    exit 1
fi
echo "unsafe-lint: ok"
