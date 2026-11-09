import Foundation

/// Sizes as text, like Finder: whole KB below 1 MB (bytes below 1 KB, and
/// "Zero KB" for nothing, never "0 MB"), whole MB below 1 GB, GB with one
/// decimal below 10 GB, whole GB above. The unit is chosen after rounding.
enum ByteFormat {
    /// `bytes` as text. Decimal (1 GB = 10⁹ bytes) follows
    /// `grain_core::units::fmt_bytes` exactly; `binary` uses the same rules
    /// with 2²⁰ and 2³⁰ and the labels "MiB" and "GiB".
    static func string(_ bytes: UInt64, binary: Bool = false) -> String {
        let (mega, giga): (UInt64, UInt64) = binary ? (1 << 20, 1 << 30) : (1_000_000, 1_000_000_000)
        let (mb, gb) = binary ? ("MiB", "GiB") : ("MB", "GB")
        if bytes < mega {
            let (kilo, kb): (UInt64, String) = binary ? (1 << 10, "KiB") : (1_000, "KB")
            switch bytes {
            case 0: return "Zero \(kb)"
            case 1: return "1 byte"
            case 2..<kilo: return "\(bytes) bytes"
            default:
                let kilobytes = rounded(bytes, times: 1, over: kilo)
                if kilobytes < 1000 { return "\(kilobytes) \(kb)" }
            }
        }
        let megabytes = rounded(bytes, times: 1, over: mega)
        if megabytes < 1000 {
            return "\(megabytes) \(mb)"
        }
        let tenths = rounded(bytes, times: 10, over: giga)
        if tenths < 100 {
            return "\(tenths / 10).\(tenths % 10) \(gb)"
        }
        return "\(rounded(bytes, times: 1, over: giga)) \(gb)"
    }

    /// `bytes × times / over`, rounded half up, with Rust's saturation:
    /// `fmt_bytes` computes `bytes.saturating_add(unit / 2) / unit`.
    private static func rounded(_ bytes: UInt64, times: UInt64, over unit: UInt64) -> UInt64 {
        let scaled = UInt128(bytes) * UInt128(times) + UInt128(unit / 2)
        let cap = UInt128(UInt64.max) * UInt128(times)
        return UInt64(min(scaled, cap) / UInt128(unit))
    }
}

/// Ages as text (the mockup's `fage`, with "Modified" wording, constraint
/// "Ages"): "this month", "3 mo ago", "2 yr ago".
enum AgeFormat {
    /// The age of `modified` (seconds since 1970) at `now`; "" for 0 (a
    /// virtual level has no age of its own).
    static func string(modified: Int64, now: Date = Date()) -> String {
        guard modified > 0 else { return "" }
        let months = Int((now.timeIntervalSince1970 - Double(modified)) / (30 * 86_400))
        if months < 1 { return "this month" }
        return months < 12 ? "\(months) mo ago" : "\(months / 12) yr ago"
    }
}
