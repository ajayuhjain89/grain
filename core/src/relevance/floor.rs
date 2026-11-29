//! Fixed-rule floors (M5 part 1, design 2026-11-29): how long Grain waits
//! before suggesting a throwaway file when it has learned no habit for its
//! group. They need no Spotlight, so Suggestions works with indexing off,
//! on a new install and on a migrated Mac.
//!
//! | Files | Floor |
//! |---|---|
//! | AI images | 60 days |
//! | screenshots | 30 days |
//! | `.dmg` / `.pkg` directly in a download folder | 30 days |
//! | anything else directly in a download folder, never opened | 90 days |
//! | the same, 100 MB or larger and opened before | 90 days |
//!
//! The user's Keep clicks stretch a floor ([`stretched`]); Trash never
//! shortens it.

use super::kind::KindGroup;

/// 100 MB, in the app's decimal units.
pub const LARGE_DOWNLOAD: u64 = 100_000_000;
/// The longest a stretched floor gets, in days.
pub const MAX_DAYS: u32 = 365;

/// A `.dmg` or `.pkg` file name.
pub fn is_installer_name(name: &str) -> bool {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => {
            ext.eq_ignore_ascii_case("dmg") || ext.eq_ignore_ascii_case("pkg")
        }
        _ => false,
    }
}

/// The floor in days for a file, or `None` when its kind has none there.
pub fn floor_for(
    kind: KindGroup,
    name: &str,
    size: u64,
    in_downloads: bool,
    never_opened: bool,
) -> Option<u32> {
    match kind {
        KindGroup::AiImages => Some(60),
        KindGroup::Screenshots => Some(30),
        // Ruling F12: no frame of a screen recording is read, so no group.
        KindGroup::ScreenRecordings => None,
        KindGroup::Installers if in_downloads && is_installer_name(name) => Some(30),
        _ if in_downloads && (never_opened || size >= LARGE_DOWNLOAD) => Some(90),
        _ => None,
    }
}

/// `days` stretched by the group's learning multiplier: lengthened when the
/// user kept files (`multiplier` < 1), never shortened, at most [`MAX_DAYS`].
pub fn stretched(days: u32, multiplier: f64) -> u32 {
    if !(multiplier > 0.0 && multiplier < 1.0) {
        return days.min(MAX_DAYS);
    }
    let d = (f64::from(days) / multiplier).round();
    (d.min(f64::from(MAX_DAYS)) as u32).max(days.min(MAX_DAYS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floors_by_group() {
        assert_eq!(
            floor_for(KindGroup::AiImages, "ChatGPT Image x.png", 1, false, false),
            Some(60)
        );
        assert_eq!(
            floor_for(KindGroup::Screenshots, "Screenshot x.png", 1, false, true),
            Some(30)
        );
        assert_eq!(
            floor_for(KindGroup::Installers, "Tool.dmg", 1, true, false),
            Some(30)
        );
        assert_eq!(
            floor_for(KindGroup::Installers, "Tool.dmg", 1, false, false),
            None
        );
        assert_eq!(
            floor_for(KindGroup::Documents, "a.pdf", 1, true, true),
            Some(90)
        );
        assert_eq!(
            floor_for(KindGroup::Documents, "a.pdf", 1, true, false),
            None
        );
        assert_eq!(
            floor_for(KindGroup::Videos, "m.mkv", LARGE_DOWNLOAD, true, false),
            Some(90)
        );
        assert_eq!(
            floor_for(KindGroup::Videos, "m.mkv", LARGE_DOWNLOAD - 1, true, false),
            None
        );
        assert_eq!(
            floor_for(KindGroup::Videos, "m.mkv", LARGE_DOWNLOAD, false, true),
            None
        );
        assert_eq!(
            floor_for(
                KindGroup::ScreenRecordings,
                "Screen Recording.mov",
                LARGE_DOWNLOAD,
                true,
                true
            ),
            None
        );
        assert_eq!(
            floor_for(KindGroup::Documents, "a.pdf", 1, false, true),
            None
        );
    }

    #[test]
    fn stretch() {
        assert_eq!(stretched(60, 1.0), 60);
        assert_eq!(stretched(60, 0.8), 75);
        assert_eq!(stretched(60, 0.512), 117);
        assert_eq!(stretched(60, 1.6), 60); // Trash never shortens
        assert_eq!(stretched(90, 0.25), 360);
        assert_eq!(stretched(120, 0.25), 365); // the cap
    }

    #[test]
    fn installer_names() {
        assert!(is_installer_name("Tool.DMG") && is_installer_name("a.pkg"));
        assert!(!is_installer_name(".dmg") && !is_installer_name("a.zip"));
    }
}
