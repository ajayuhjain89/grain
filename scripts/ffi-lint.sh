#!/bin/sh
# Fails when an `ffi` module other than `ffi/src/checked.rs` calls one of the
# index accessors that panic on a bad id (`node`, `name`, `path`,
# `display_path`). Code reachable from Swift goes through `checked.rs`, which
# uses the `try_` variants.
set -eu
cd "$(dirname "$0")/.."
hits=$(grep -rnE '\.(node|name|path|display_path)\(' ffi/src --include='*.rs' \
    | grep -v '^ffi/src/checked\.rs:' || true)
if [ -n "$hits" ]; then
    echo "ffi-lint: panicking index accessors outside ffi/src/checked.rs:" >&2
    echo "$hits" >&2
    exit 1
fi
echo "ffi-lint: ok"
