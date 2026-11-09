import Testing
@testable import Grain

@Test(arguments: [
    (216_700_000_000 as UInt64, "217 GB"), (15_400_000_000, "15 GB"), (4_800_000_000, "4.8 GB"),
    (600_000_000, "600 MB"), (1_000_000, "1 MB"), (999_600_000, "1.0 GB"), (9_960_000_000, "10 GB"),
])
func decimalMatchesRust(bytes: UInt64, text: String) {
    #expect(ByteFormat.string(bytes) == text)
}

/// Text nits: a category of a few KB read "0 MB". Below 1 MB a size shows
/// its real value, as Finder does, and in step with Rust's `fmt_bytes`.
@Test(arguments: [
    (0 as UInt64, "Zero KB"), (1, "1 byte"), (999, "999 bytes"), (1_000, "1 KB"), (1_499, "1 KB"),
    (1_500, "2 KB"), (12_288, "12 KB"), (499_999, "500 KB"), (999_499, "999 KB"), (999_500, "1 MB"),
])
func sizesBelowAMegabyteShowTheirRealValue(bytes: UInt64, text: String) {
    #expect(ByteFormat.string(bytes) == text)
}

@Test func binaryUnits() {
    #expect(ByteFormat.string(1_073_741_824, binary: true) == "1.0 GiB")
    #expect(ByteFormat.string(0, binary: true) == "Zero KiB")
    #expect(ByteFormat.string(12 << 10, binary: true) == "12 KiB")
    #expect(ByteFormat.string(1 << 20, binary: true) == "1 MiB")
    #expect(ByteFormat.string(600 << 20, binary: true) == "600 MiB")
    // The unit is chosen after rounding, as in decimal.
    #expect(ByteFormat.string((999 << 20) + (600 << 10), binary: true) == "1.0 GiB")
    #expect(ByteFormat.string(UInt64(4.8 * Double(1 << 30)), binary: true) == "4.8 GiB")
    #expect(ByteFormat.string(UInt64(9.96 * Double(1 << 30)), binary: true) == "10 GiB")
    #expect(ByteFormat.string(217 << 30, binary: true) == "217 GiB")
}

@Test func extremesDoNotOverflow() {
    // Rust's saturating arithmetic: u64::MAX is 18446744073 GB.
    #expect(ByteFormat.string(.max) == "18446744073 GB")
    #expect(ByteFormat.string(.max, binary: true) == "17179869183 GiB")
}
