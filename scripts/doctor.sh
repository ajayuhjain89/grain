#!/bin/bash
# Checks that this Mac can build Grain with the Command Line Tools alone (no
# Xcode), and records the SDK every later build uses in build.noindex/sdkroot.
# Prints one PASS or FAIL line per check; exits 0 only when every check passes.
set -uo pipefail
cd "$(dirname "$0")/.."

# The checks pick the SDK themselves; one exported by `make` from an earlier
# run would hide whether the default SDK works.
unset SDKROOT

if ! command -v rustup >/dev/null 2>&1 && [ -f "$HOME/.cargo/env" ]; then
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
fi

BUILD_DIR=build.noindex
PROBE=scripts/sdk-probe
FALLBACK_SDK=/Library/Developer/CommandLineTools/SDKs/MacOSX26.5.sdk
CLT_TESTING_PLUGINS=/Library/Developer/CommandLineTools/usr/lib/swift/host/plugins/testing
LOG_DIR="$BUILD_DIR/doctor"
mkdir -p "$LOG_DIR"

failures=0
pass() { echo "PASS $1${2:+ — $2}"; }
fail() { echo "FAIL $1 — $2"; failures=$((failures + 1)); }

# Command Line Tools
clt="$(xcode-select -p 2>/dev/null || true)"
if [ -n "$clt" ] && [ -d "$clt" ]; then
  pass "Command Line Tools" "$clt"
else
  fail "Command Line Tools" "Run: xcode-select --install"
fi

# Swift 6 or later
swift_version="$(swift --version 2>&1 | grep -Eo 'Apple Swift version [0-9]+(\.[0-9]+)*' | head -n1 || true)"
swift_major="$(echo "$swift_version" | grep -Eo '[0-9]+' | head -n1 || true)"
if [ -n "$swift_major" ] && [ "$swift_major" -ge 6 ]; then
  pass "Swift" "${swift_version#Apple Swift version }"
else
  fail "Swift" "Update the Command Line Tools (Software Update)"
fi

# macOS SDK 15.0 or later
sdk_version="$(xcrun --sdk macosx --show-sdk-version 2>/dev/null || true)"
sdk_major="$(echo "$sdk_version" | cut -d. -f1)"
if [ -n "$sdk_major" ] && [ "$sdk_major" -ge 15 ] 2>/dev/null; then
  pass "macOS SDK" "$sdk_version"
else
  fail "macOS SDK" "Update the Command Line Tools (Software Update)"
fi

# SwiftUI macros: the default SDK, else the 26.5 one. Each SDK builds in its
# own scratch folder so one attempt's build products can't mask another's.
probe_build() { # <sdk path>
  local sdk="$1" name
  name="$(basename "$sdk")"
  SDKROOT="$sdk" swift build --package-path "$PROBE" \
    --scratch-path "$BUILD_DIR/sdk-probe/$name" >"$LOG_DIR/probe-$name.log" 2>&1
}
default_sdk="$(xcrun --sdk macosx --show-sdk-path 2>/dev/null || true)"
default_sdk="$(cd "$default_sdk" 2>/dev/null && pwd -P || echo "$default_sdk")"
sdkroot=""
if [ -n "$default_sdk" ] && probe_build "$default_sdk"; then
  sdkroot="$default_sdk"
elif [ -d "$FALLBACK_SDK" ] && probe_build "$FALLBACK_SDK"; then
  sdkroot="$FALLBACK_SDK"
fi
if [ -n "$sdkroot" ]; then
  echo "$sdkroot" >"$BUILD_DIR/sdkroot"
  pass "SwiftUI macros" "$sdkroot"
else
  rm -f "$BUILD_DIR/sdkroot"
  fail "SwiftUI macros" "No SDK builds SwiftUI with @State; install a newer Command Line Tools (logs in $LOG_DIR)"
fi

# Swift Testing: the probe's one test runs.
testing_failed="The CLT Testing plugin is missing at $CLT_TESTING_PLUGINS"
if [ -z "$sdkroot" ]; then
  fail "Swift Testing" "$testing_failed (no working SDK to test with)"
elif [ ! -x scripts/swift-test.sh ]; then
  fail "Swift Testing" "$testing_failed (scripts/swift-test.sh is missing)"
elif SDKROOT="$sdkroot" scripts/swift-test.sh --package-path "$PROBE" \
    --scratch-path "$BUILD_DIR/sdk-probe/$(basename "$sdkroot")" >"$LOG_DIR/probe-test.log" 2>&1 \
    && grep -q 'Test run with 1 test' "$LOG_DIR/probe-test.log"; then
  pass "Swift Testing"
else
  fail "Swift Testing" "$testing_failed (log in $LOG_DIR/probe-test.log)"
fi

# Packaging tools
missing=""
for tool in codesign lipo hdiutil; do
  command -v "$tool" >/dev/null 2>&1 || missing="$missing $tool"
done
[ -x /usr/libexec/PlistBuddy ] || missing="$missing PlistBuddy"
if [ -z "$missing" ]; then
  pass "Packaging tools" "codesign, lipo, hdiutil, PlistBuddy"
else
  fail "Packaging tools" "Reinstall the Command Line Tools (missing:$missing)"
fi

# Rust targets
installed="$(rustup target list --installed 2>/dev/null || true)"
missing=""
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  echo "$installed" | grep -qx "$target" || missing="$missing $target"
done
if [ -z "$missing" ]; then
  pass "Rust targets" "aarch64-apple-darwin, x86_64-apple-darwin"
else
  fail "Rust targets" "rustup target add$missing"
fi

# Disk space
avail_gb="$(df -g / | awk 'NR == 2 { print $4 }')"
if [ -n "$avail_gb" ] && [ "$avail_gb" -ge 5 ]; then
  pass "Disk space" "$avail_gb GB available"
else
  fail "Disk space" "Free at least 5 GB: the two Rust targets need about 3 GB and the two Swift builds about 1 GB"
fi

if [ "$failures" -gt 0 ]; then
  exit 1
fi
