//! Byte-size formatting. Units are decimal, like Finder (1 GB = 1,000,000,000 bytes).

const MB: u64 = 1_000_000;
const GB: u64 = 1_000_000_000;

/// Formats a byte count the way Finder does.
///
/// - 10 GB and above: whole gigabytes (`217 GB`).
/// - 1 GB up to 10 GB: one decimal (`4.8 GB`).
/// - below 1 GB: whole megabytes (`600 MB`).
///
/// Values are rounded half-up to the precision shown, and the unit is chosen
/// after rounding, so 999_600_000 prints `1.0 GB` (not `1000 MB`) and
/// 9_960_000_000 prints `10 GB` (not `10.0 GB`).
pub fn fmt_bytes(bytes: u64) -> String {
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
        assert_eq!(fmt_bytes(0), "0 MB");
        // The unit is chosen after rounding.
        assert_eq!(fmt_bytes(999_600_000), "1.0 GB");
        assert_eq!(fmt_bytes(9_960_000_000), "10 GB");
    }
}
