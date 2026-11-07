#!/bin/bash
# Speeds up UniFFI's generated Swift reader (Task 41). Its `readInt` and
# `readBytes` copy through `Data.copyBytes(to:from:)`, the generic
# DataProtocol path: unspecialized metadata lookups for every field, about
# 5 µs per map block, so a 2,000-block layout spent 10 ms in Swift and
# 0.4 ms in Rust. This swaps both bodies for direct loads from the buffer;
# the format and the errors stay the same, and the bounds are checked on
# the position in the buffer (the direct loads are unchecked in release). `make ffi`
# runs it on the copied bindings; it fails if UniFFI's code changed shape.
set -euo pipefail
f="${1:-app/Sources/GrainFFI/grain_ffi.swift}"

perl -0pi -e '
s{fileprivate func readInt<T: FixedWidthInteger>\(_ reader: inout \(data: Data, offset: Data\.Index\)\) throws -> T \{\n.*?\n\}\n}{fileprivate func readInt<T: FixedWidthInteger>(_ reader: inout (data: Data, offset: Data.Index)) throws -> T {
    // Patched by scripts/patch-bindings.sh: a direct load, not copyBytes.
    let size = MemoryLayout<T>.size
    // `at` is the position in the buffer, checked as such (the loads below
    // are unchecked in release builds).
    let at = reader.offset - reader.data.startIndex
    guard at >= 0, at <= reader.data.count - size else {
        throw UniffiInternalError.bufferOverflow
    }
    let raw = reader.data.withUnsafeBytes { \$0.loadUnaligned(fromByteOffset: at, as: T.self) }
    reader.offset += size
    return T(bigEndian: raw)
}
}s or die "readInt not found\n";
s{fileprivate func readBytes\(_ reader: inout \(data: Data, offset: Data\.Index\), count: Int\) throws -> Array<UInt8> \{\n.*?\n\}\n}{fileprivate func readBytes(_ reader: inout (data: Data, offset: Data.Index), count: Int) throws -> Array<UInt8> {
    // Patched by scripts/patch-bindings.sh: a direct copy, not copyBytes.
    let at = reader.offset - reader.data.startIndex
    guard count >= 0, at >= 0, at <= reader.data.count - count else {
        throw UniffiInternalError.bufferOverflow
    }
    let value = reader.data.withUnsafeBytes { Array(\$0[at..<(at + count)]) }
    reader.offset += count
    return value
}
}s or die "readBytes not found\n";
' "$f"
grep -q "Patched by scripts/patch-bindings.sh: a direct load" "$f"
# Both readers check the position in the buffer, not the raw offset.
[ "$(grep -c 'at >= 0, at <= reader.data.count' "$f")" -eq 2 ] || { echo "patch-bindings: bounds checks missing" >&2; exit 1; }
echo "patch-bindings: ok"
