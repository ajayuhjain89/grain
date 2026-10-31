#!/bin/bash
# Builds build.noindex/Grain.app: a universal (arm64 + x86_64) release build,
# bundled and signed with the hardened runtime; with --dmg, also
# build.noindex/Grain-local.dmg. Run `make ffi` first (or `make app`).
set -euo pipefail

APP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$APP_DIR/.." && pwd)"
APP_NAME="Grain"
# Spotlight skips folders named *.noindex. A Grain.app it can see gets
# registered with Launch Services, and "Open With" and similar lists then show
# it beside an installed /Applications/Grain.app as a second Grain.
BUILD_DIR="$ROOT/build.noindex"
APP_BUNDLE="$BUILD_DIR/$APP_NAME.app"
CONTENTS="$APP_BUNDLE/Contents"
DMG_PATH="$BUILD_DIR/$APP_NAME-local.dmg"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
# The self-signed development identity: a stable designated requirement, so
# Full Disk Access survives rebuilds (ad-hoc signatures change every build).
DEV_IDENTITY="Grain Development"

MAKE_DMG=false
IDENTITY=""

while [ $# -gt 0 ]; do
  case "$1" in
    --identity)
      IDENTITY="${2:?--identity needs a signing identity name}"
      shift 2
      ;;
    --dmg)
      MAKE_DMG=true
      shift
      ;;
    --notarize)
      echo "Notarization arrives in milestone 6" >&2
      exit 1
      ;;
    --help|-h)
      echo "Usage: app/build.sh [--identity <name>] [--dmg]"
      echo ""
      echo "  --identity <name>  Code signing identity. Default: \"$DEV_IDENTITY\" when the"
      echo "                     keychain has it, else ad-hoc (-)."
      echo "  --dmg              Also build build.noindex/$APP_NAME-local.dmg."
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      echo "Run 'app/build.sh --help' for usage." >&2
      exit 1
      ;;
  esac
done

if [ -z "${SDKROOT:-}" ]; then
  if [ ! -f "$BUILD_DIR/sdkroot" ]; then
    echo "Error: $BUILD_DIR/sdkroot is missing; run: make doctor" >&2
    exit 1
  fi
  SDKROOT="$(cat "$BUILD_DIR/sdkroot")"
fi
export SDKROOT

if [ ! -f "$BUILD_DIR/ffi/libgrain_ffi.a" ]; then
  echo "Error: $BUILD_DIR/ffi/libgrain_ffi.a is missing; run: make ffi" >&2
  exit 1
fi

if [ -z "$IDENTITY" ]; then
  # Not `-v`: the self-signed certificate isn't trusted, which codesign
  # doesn't mind, but `-v` lists only trusted identities.
  if security find-identity -p codesigning 2>/dev/null | grep -qF "\"$DEV_IDENTITY\""; then
    IDENTITY="$DEV_IDENTITY"
  else
    IDENTITY="-"
  fi
fi

# A stale bundle from an earlier build: out of Launch Services, then gone.
if [ -d "$APP_BUNDLE" ]; then
  "$LSREGISTER" -u "$APP_BUNDLE" 2>/dev/null || true
  rm -rf "$APP_BUNDLE"
fi

BINARIES=()
for arch in arm64 x86_64; do
  echo "==> Compiling $APP_NAME for macOS ($arch)..."
  # One scratch folder per architecture, so neither build overwrites or
  # invalidates the other's products.
  build_args=(--package-path "$APP_DIR" -c release --arch "$arch" --scratch-path "$BUILD_DIR/swift-$arch")
  swift build "${build_args[@]}"
  BINARIES+=("$(swift build "${build_args[@]}" --show-bin-path)/$APP_NAME")
done

echo "==> Creating application bundle at $APP_BUNDLE..."
mkdir -p "$CONTENTS/MacOS" "$CONTENTS/Resources"
lipo -create -output "$CONTENTS/MacOS/$APP_NAME" "${BINARIES[@]}"
cp "$APP_DIR/Info.plist" "$CONTENTS/Info.plist"
printf 'APPL????' >"$CONTENTS/PkgInfo"

echo "==> Signing ($IDENTITY)..."
codesign --force --options runtime -s "$IDENTITY" "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

if [ "$MAKE_DMG" = "true" ]; then
  echo "==> Creating $DMG_PATH..."
  DMG_STAGING="$BUILD_DIR/.dmg_staging"
  rm -rf "$DMG_STAGING"
  mkdir -p "$DMG_STAGING"
  cp -R "$APP_BUNDLE" "$DMG_STAGING/"
  ln -s /Applications "$DMG_STAGING/Applications"
  # `hdiutil create` is deprecated on macOS 27 (it prints a warning naming
  # `diskutil image create`); older systems have no `diskutil image`.
  if diskutil image create from --help >/dev/null 2>&1; then
    rm -f "$DMG_PATH"
    diskutil image create from --format UDZO --volumeName "$APP_NAME" "$DMG_STAGING" "$DMG_PATH"
  else
    hdiutil create -volname "$APP_NAME" -srcfolder "$DMG_STAGING" -ov -format UDZO "$DMG_PATH"
  fi
  rm -rf "$DMG_STAGING"
fi

echo "==> Done: $APP_BUNDLE"
