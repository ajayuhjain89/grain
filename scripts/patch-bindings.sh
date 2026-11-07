#!/bin/bash
# Speeds up UniFFI's generated Swift reader (Task 41). Its `readInt` and
# `readBytes` copy through `Data.copyBytes(to:from:)`, the generic
# DataProtocol path: unspecialized metadata lookups for every field, about
# 5 µs per map block, so a 2,000-block layout spent 10 ms in Swift and
# 0.4 ms in Rust. This swaps both bodies for direct loads from the buffer;
# the format, the bounds checks and the errors stay the same. `make ffi`
# runs it on the copied bindings; it fails if UniFFI's code changed shape.
set -euo pipefail
f="${1:-app/Sources/GrainFFI/grain_ffi.swift}"

perl -0pi -e '
s{fileprivate func readInt<T: FixedWidthInteger>\(_ reader: inout \(data: Data, offset: Data\.Index\)\) throws -> T \{\n.*?\n\}\n}{fileprivate func readInt<T: FixedWidthInteger>(_ reader: inout (data: Data, offset: Data.Index)) throws -> T {
    // Patched by scripts/patch-bindings.sh: a direct load, not copyBytes.
    let size = MemoryLayout<T>.size
    guard reader.data.count >= reader.offset + size else {
        throw UniffiInternalError.bufferOverflow
    }
    let at = reader.offset - reader.data.startIndex
    let raw = reader.data.withUnsafeBytes { \$0.loadUnaligned(fromByteOffset: at, as: T.self) }
    reader.offset += size
    return T(bigEndian: raw)
}
}s or die "readInt not found\n";
s{fileprivate func readBytes\(_ reader: inout \(data: Data, offset: Data\.Index\), count: Int\) throws -> Array<UInt8> \{\n.*?\n\}\n}{fileprivate func readBytes(_ reader: inout (data: Data, offset: Data.Index), count: Int) throws -> Array<UInt8> {
    // Patched by scripts/patch-bindings.sh: a direct copy, not copyBytes.
    guard count >= 0, reader.data.count >= reader.offset + count else {
        throw UniffiInternalError.bufferOverflow
    }
    let at = reader.offset - reader.data.startIndex
    let value = reader.data.withUnsafeBytes { Array(\$0[at..<(at + count)]) }
    reader.offset += count
    return value
}
}s or die "readBytes not found\n";
' "$f"
grep -q "Patched by scripts/patch-bindings.sh: a direct load" "$f"
echo "patch-bindings: ok"
