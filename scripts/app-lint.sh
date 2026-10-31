#!/bin/bash
# Fails on what Grain's app must never do:
# - delete a file itself (it only moves files to the Trash, through
#   FileManager.trashItem); the DEBUG fixture builder is the one exception
# - touch the network, or depend on a Swift package
# - ship Swift Testing in the app's sources
set -uo pipefail
cd "$(dirname "$0")/.."

failures=0
report() { # <message> <hits>
  if [ -n "$2" ]; then
    echo "app-lint: $1:" >&2
    echo "$2" >&2
    failures=$((failures + 1))
  fi
}

report "delete calls in app/Sources (only FileManager.trashItem may remove a file)" \
  "$(grep -rnE 'removeItem\(|unlink\(|rmdir\(|recycle\(' app/Sources --include='*.swift' \
    | grep -v '^app/Sources/Grain/Debug/FixtureBuilder\.swift:' || true)"

report "network APIs in app/" \
  "$(grep -rnE 'URLSession|URLRequest|NWConnection|import Network' app/Sources app/Tests app/Package.swift || true)"

report "import Testing in app/Sources (tests live in app/Tests)" \
  "$(grep -rnE '^\s*import Testing' app/Sources || true)"

# A package dependency is a top-level `dependencies:` argument of Package(…),
# or any `.package(` reference; a target's `dependencies:` is fine.
report "package dependencies in app/Package.swift" \
  "$(grep -nE '^ {0,4}dependencies:|\.package\(' app/Package.swift || true)"

if [ "$failures" -gt 0 ]; then
  exit 1
fi
echo "app-lint: ok"
