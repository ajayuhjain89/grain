#!/bin/bash
# The in-app UI audit (Task 40): builds a DEBUG bundle of the app
# (build.noindex/Grain-Audit.app; the shipping bundle compiles the audit
# out), runs it on the fixture with -GrainUIAudit, and fails unless it
# reports `audit-done … 0 issues` and its JSON report lists no issue.
# The app walks every audited state in a real window, light, dark, light,
# then quits. Run `make ffi` first (or `make app`).
set -uo pipefail
cd "$(dirname "$0")/.."

if [ -z "${SDKROOT:-}" ]; then
  if [ ! -f build.noindex/sdkroot ]; then
    echo "ui-audit: build.noindex/sdkroot is missing; run: make doctor" >&2
    exit 1
  fi
  SDKROOT="$(cat build.noindex/sdkroot)"
fi
export SDKROOT

BUNDLE=build.noindex/Grain-Audit.app
SCRATCH=build.noindex/swift-audit
echo "==> Building the DEBUG app for the audit..."
swift build --package-path app --scratch-path "$SCRATCH" -c debug || exit 1
BIN="$(swift build --package-path app --scratch-path "$SCRATCH" -c debug --show-bin-path)/Grain"
rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS"
cp "$BIN" "$BUNDLE/Contents/MacOS/Grain"
# Its own bundle id, so it never shares defaults or privacy grants with
# the real app.
sed -e 's/<string>dev.grain.Grain<\/string>/<string>dev.grain.Grain.audit<\/string>/' app/Info.plist \
  >"$BUNDLE/Contents/Info.plist"
codesign --force -s - "$BUNDLE" >/dev/null 2>&1

tmp="$(mktemp -d "${TMPDIR:-/tmp}/grain-audit.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
fixture="build.noindex/audit-fixture"
report="build.noindex/ui-audit-report.json"
rm -f "$report"

echo "==> Running the audit (every state, light, dark, light)..."
out="$tmp/out.txt"
perl -e 'alarm 900; exec @ARGV' "$BUNDLE/Contents/MacOS/Grain" -GrainFixture "$PWD/$fixture" \
  -GrainDataDir "$tmp/data" -GrainUIAudit "$PWD/$report" -ApplePersistenceIgnoreState YES >"$out" 2>"$tmp/err.txt"
status=$?
line="$(grep -E '^audit-done ' "$out" | tail -n 1)"
if [ -z "$line" ]; then
  echo "ui-audit: the app ended (status $status) without reporting; stderr:" >&2
  tail -n 20 "$tmp/err.txt" >&2
  exit 1
fi
echo "$line"
if [[ "$line" != *" 0 issues" ]]; then
  echo "ui-audit: issues found, see $report:" >&2
  grep -E '"(screen|detail)"' "$report" | head -n 40 >&2
  exit 1
fi
echo "ui-audit: ok ($report)"
