#!/bin/bash
# swift test with the SDK make doctor recorded and the CLT Swift Testing plugin.
set -euo pipefail
cd "$(dirname "$0")/.."
export SDKROOT="${SDKROOT:-$(cat build.noindex/sdkroot)}"
swift test -Xswiftc -plugin-path -Xswiftc /Library/Developer/CommandLineTools/usr/lib/swift/host/plugins/testing "$@"
