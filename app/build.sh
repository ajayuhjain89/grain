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
cp "$APP_DIR/Resources/AppIcon.icns" "$CONTENTS/Resources/AppIcon.icns"
printf 'APPL????' >"$CONTENTS/PkgInfo"

echo "==> Signing ($IDENTITY)..."
codesign --force --options runtime -s "$IDENTITY" "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

if [ "$MAKE_DMG" = "true" ]; then
  echo "==> Creating $DMG_PATH..."
  # A read-write image first, so Finder can lay out its window (the paper background
  # from app/packaging, the two icons either side of the arrow); then compressed.
  DMG_STAGING="$BUILD_DIR/.dmg_staging"
  DMG_RW="$BUILD_DIR/.dmg_rw.dmg"
  rm -rf "$DMG_STAGING" "$DMG_RW"
  mkdir -p "$DMG_STAGING/.background"
  cp -R "$APP_BUNDLE" "$DMG_STAGING/"
  ln -s /Applications "$DMG_STAGING/Applications"
  cp "$APP_DIR/packaging/dmg-background.tiff" "$DMG_STAGING/.background/background.tiff"
  hdiutil create -quiet -volname "$APP_NAME" -srcfolder "$DMG_STAGING" -fs HFS+ -format UDRW -ov "$DMG_RW"
  rm -rf "$DMG_STAGING"

  # An earlier Grain volume still mounted would take the name; detach it first.
  [ -d "/Volumes/$APP_NAME" ] && hdiutil detach -quiet -force "/Volumes/$APP_NAME" || true
  MOUNT_DIR="$(hdiutil attach -readwrite -noverify -noautoopen "$DMG_RW" | awk -F'\t' '/\/Volumes\//{print $NF}')"
  VOLUME="$(basename "$MOUNT_DIR")"
  if ! osascript - "$VOLUME" <<'APPLESCRIPT'
on run argv
  set volName to item 1 of argv
  tell application "Finder"
    tell disk volName
      open
      set win to container window
      set current view of win to icon view
      set toolbar visible of win to false
      set statusbar visible of win to false
      set the bounds of win to {200, 120, 860, 568}
      set opts to the icon view options of win
      set arrangement of opts to not arranged
      set icon size of opts to 128
      set text size of opts to 13
      set background picture of opts to file ".background:background.tiff"
      set position of item "Grain.app" of win to {170, 225}
      set position of item "Applications" of win to {490, 225}
      update without registering applications
      delay 1
      close
      -- Open and close once more: Finder writes the window's size and place into
      -- the volume's .DS_Store only when the window closes after they were set.
      open
      set the bounds of container window to {200, 120, 860, 568}
      delay 1
      close
    end tell
  end tell
end run
APPLESCRIPT
  then
    echo "warning: Finder could not lay out the disk image window (allow Terminal to control Finder in" >&2
    echo "         System Settings > Privacy & Security > Automation); the image works, unstyled." >&2
  fi
  for _ in $(seq 1 20); do [ -f "$MOUNT_DIR/.DS_Store" ] && break; sleep 0.5; done
  sync
  hdiutil detach -quiet "$MOUNT_DIR" || hdiutil detach -quiet -force "$MOUNT_DIR"

  rm -f "$DMG_PATH"
  hdiutil convert -quiet "$DMG_RW" -format UDZO -imagekey zlib-level=9 -o "$DMG_PATH"
  rm -f "$DMG_RW"
fi

echo "==> Done: $APP_BUNDLE"
