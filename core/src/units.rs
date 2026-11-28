//! Byte-size formatting. Units are decimal, like Finder (1 GB = 1,000,000,000 bytes).

const KB: u64 = 1_000;
const MB: u64 = 1_000_000;
const GB: u64 = 1_000_000_000;

/// [`fmt_bytes`] without a trailing ".0" ("6 GB", not "6.0 GB"), for sentences.
pub fn fmt_bytes_plain(bytes: u64) -> String {
    fmt_bytes(bytes).replace(".0 GB", " GB")
}

/// Formats a byte count the way Finder does.
///
/// - 10 GB and above: whole gigabytes (`217 GB`).
/// - 1 GB up to 10 GB: one decimal (`4.8 GB`).
/// - 1 MB up to 1 GB: whole megabytes (`600 MB`).
/// - below 1 MB: whole kilobytes (`12 KB`), bytes below 1 KB (`512 bytes`,
///   `1 byte`), and `Zero KB` for nothing, so a few KB never read `0 MB`.
///
/// Values are rounded half-up to the precision shown, and the unit is chosen
/// after rounding, so 999_600_000 prints `1.0 GB` (not `1000 MB`) and
/// 9_960_000_000 prints `10 GB` (not `10.0 GB`).
pub fn fmt_bytes(bytes: u64) -> String {
    if bytes < MB {
        match bytes {
            0 => return "Zero KB".to_owned(),
            1 => return "1 byte".to_owned(),
            2..KB => return format!("{bytes} bytes"),
            _ => {
                let kilobytes = (bytes + KB / 2) / KB;
                if kilobytes < 1000 {
                    return format!("{kilobytes} KB");
                }
            }
        }
    }
    let megabytes = bytes.saturating_add(MB / 2) / MB;
    if megabytes < 1000 {
        return format!("{megabytes} MB");
    }
    let tenths = bytes.saturating_add(GB / 20) / (GB / 10);
    if tenths < 100 {
        return format!("{}.{} GB", tenths / 10, tenths % 10);
    }
    let gigabytes = bytes.saturating_add(GB / 2) / GB;
    format!("{gigabytes} GB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_finder() {
        assert_eq!(fmt_bytes(216_700_000_000), "217 GB");
        assert_eq!(fmt_bytes(15_400_000_000), "15 GB");
        assert_eq!(fmt_bytes(4_800_000_000), "4.8 GB");
        assert_eq!(fmt_bytes(600_000_000), "600 MB");
        assert_eq!(fmt_bytes(1_000_000), "1 MB");
        // The unit is chosen after rounding.
        assert_eq!(fmt_bytes(999_600_000), "1.0 GB");
        assert_eq!(fmt_bytes(9_960_000_000), "10 GB");
    }

    #[test]
    fn sizes_below_a_megabyte_show_their_real_value() {
        assert_eq!(fmt_bytes(0), "Zero KB");
        assert_eq!(fmt_bytes(1), "1 byte");
        assert_eq!(fmt_bytes(999), "999 bytes");
        assert_eq!(fmt_bytes(1_000), "1 KB");
        assert_eq!(fmt_bytes(1_499), "1 KB");
        assert_eq!(fmt_bytes(1_500), "2 KB");
        assert_eq!(fmt_bytes(12_288), "12 KB");
        assert_eq!(fmt_bytes(499_999), "500 KB");
        assert_eq!(fmt_bytes(999_499), "999 KB");
        // The unit is chosen after rounding here too.
        assert_eq!(fmt_bytes(999_500), "1 MB");
    }
}
