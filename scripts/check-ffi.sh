#!/bin/bash
# Checks what `make ffi` produces: the universal static library, the C module
# (header and modulemap), the Swift bindings, and that app/Package.swift links
# every native library Rust's static library needs.
set -uo pipefail
cd "$(dirname "$0")/.."

FFI=build.noindex/ffi
INCLUDE=app/Sources/grain_ffiFFI/include
BINDINGS=app/Sources/GrainFFI/grain_ffi.swift
PACKAGE=app/Package.swift

failures=0
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1"; failures=$((failures + 1)); }

archs="$(lipo -archs "$FFI/libgrain_ffi.a" 2>/dev/null || true)"
if [ "$archs" = "x86_64 arm64" ]; then
  pass "universal library ($archs)"
else
  fail "universal library: lipo -archs $FFI/libgrain_ffi.a printed '${archs:-nothing}', expected 'x86_64 arm64'"
fi

if [ -f "$INCLUDE/grain_ffiFFI.h" ] && [ -f "$INCLUDE/module.modulemap" ] \
    && grep -q 'module grain_ffiFFI' "$INCLUDE/module.modulemap"; then
  pass "C module (header, module.modulemap declares grain_ffiFFI)"
else
  fail "C module: $INCLUDE needs grain_ffiFFI.h and a module.modulemap declaring 'module grain_ffiFFI'"
fi

# UniFFI 0.28 declares object classes `open` (subclassable), which is public.
if [ -f "$BINDINGS" ] && grep -qE '(public|open) class Engine\b' "$BINDINGS" \
    && grep -q 'import grain_ffiFFI' "$BINDINGS"; then
  pass "Swift bindings ($BINDINGS)"
else
  fail "Swift bindings: $BINDINGS needs 'public class Engine' (or 'open class Engine') and 'import grain_ffiFFI'"
fi

# The reader's fast path (scripts/patch-bindings.sh, Task 41).
if [ -f "$BINDINGS" ] && grep -q 'Patched by scripts/patch-bindings.sh' "$BINDINGS"; then
  pass "Swift bindings' reader patched for speed"
else
  fail "Swift bindings: $BINDINGS lacks the reader patch; run: make ffi (it runs scripts/patch-bindings.sh)"
fi

if [ ! -f "$PACKAGE" ]; then
  echo "SKIP link flags: $PACKAGE doesn't exist yet (Task 22)"
elif [ ! -f "$FFI/native-static-libs.txt" ]; then
  fail "link flags: $FFI/native-static-libs.txt is missing"
else
  # The grain_ffiFFI target's declaration, up to the next target.
  settings="$(awk '/name: "grain_ffiFFI"/ { on = 1 } on && /\.(target|executableTarget|testTarget)\(/ && !/name: "grain_ffiFFI"/ { on = 0 } on' "$PACKAGE")"
  missing=""
  read -ra words <"$FFI/native-static-libs.txt"
  i=0
  while [ $i -lt ${#words[@]} ]; do
    word="${words[$i]}"
    if [ "$word" = "-framework" ]; then
      i=$((i + 1))
      name="${words[$i]:-}"
      echo "$settings" | grep -qF ".linkedFramework(\"$name\")" || missing="$missing -framework $name"
    elif [[ "$word" == -l* ]]; then
      name="${word#-l}"
      echo "$settings" | grep -qF ".linkedLibrary(\"$name\")" || missing="$missing $word"
    fi
    i=$((i + 1))
  done
  if [ -z "$missing" ]; then
    pass "link flags (every native-static-lib is in grain_ffiFFI's linkerSettings)"
  else
    fail "link flags: $PACKAGE's grain_ffiFFI target doesn't link:$missing"
  fi
fi

if [ "$failures" -gt 0 ]; then
  exit 1
fi
echo "check-ffi: ok"
