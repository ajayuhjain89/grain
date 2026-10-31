#!/bin/bash
# Runs a package's Swift Testing tests (`--package-path app`, or the doctor's
# SDK probe) with the SDK `make doctor` recorded in build.noindex/sdkroot.
#
# With only the Command Line Tools installed (no Xcode), SwiftPM doesn't find
# the Swift Testing macro plugin, which the CLT ship in a "testing" subfolder;
# pass its path explicitly. Extra arguments are forwarded to `swift test`
# (e.g. --filter SmokeTests).
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ -z "${SDKROOT:-}" ]]; then
  if [[ ! -f build.noindex/sdkroot ]]; then
    echo "swift-test: build.noindex/sdkroot is missing; run: make doctor" >&2
    exit 1
  fi
  SDKROOT="$(cat build.noindex/sdkroot)"
fi
export SDKROOT

args=()
CLT_TESTING_PLUGINS=/Library/Developer/CommandLineTools/usr/lib/swift/host/plugins/testing
if [[ "$(xcode-select -p 2>/dev/null)" == /Library/Developer/CommandLineTools* && -d "$CLT_TESTING_PLUGINS" ]]; then
  args=(-Xswiftc -plugin-path -Xswiftc "$CLT_TESTING_PLUGINS")
fi

swift test ${args[@]+"${args[@]}"} "$@"
