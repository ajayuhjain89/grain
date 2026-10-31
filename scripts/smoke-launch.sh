#!/bin/bash
# Launches build.noindex/Grain.app with -GrainSmoke YES and waits up to 10 s
# for the smoke marker it writes into its data dir once its first window is
# up (it then quits on its own).
set -uo pipefail
cd "$(dirname "$0")/.."

APP=build.noindex/Grain.app
if [ ! -d "$APP" ]; then
  echo "smoke-launch: $APP is missing; run: make app" >&2
  exit 1
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/grain-smoke.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

open -n "$APP" --args -GrainDataDir "$tmp" -GrainSmoke YES
for _ in $(seq 1 100); do
  if [ -f "$tmp/smoke-ok" ]; then
    echo "smoke-launch: ok"
    exit 0
  fi
  sleep 0.1
done
echo "smoke-launch: no smoke marker in $tmp after 10 s" >&2
exit 1
