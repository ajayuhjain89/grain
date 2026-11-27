//! Fast-growth alerts: the settings, the amount rule and the copy.

use crate::history::AlertRecord;
use crate::units::fmt_bytes_plain;

/// When a folder's growth is an alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertSettings {
    /// Growth within the window that raises an alert (default 5 GB).
    pub bytes: u64,
    /// The window, seconds (default 10 minutes).
    pub window_secs: i64,
}

impl Default for AlertSettings {
    fn default() -> Self {
        AlertSettings {
            bytes: 5_000_000_000,
            window_secs: 600,
        }
    }
}

/// The alert amount: the folder's growth, but never more than the volume's
/// used space grew, so moving files between folders raises nothing. `None`
/// when either did not grow.
pub(super) fn alert_amount(folder_growth: i64, volume_growth: i64) -> Option<u64> {
    let m = folder_growth.min(volume_growth);
    (m > 0).then_some(m as u64)
}

/// `fmt_bytes` without a trailing ".0" ("6 GB", not "6.0 GB").
fn size(bytes: u64) -> String {
    fmt_bytes_plain(bytes)
}

fn window_text(window_secs: i64) -> String {
    let minutes = (window_secs / 60).max(1);
    if minutes == 1 {
        "minute".to_string()
    } else {
        format!("{minutes} minutes")
    }
}

/// What the home folder is called in alerts and activity rows.
pub const HOME_NAME: &str = "Your home folder";

/// The alert for `folder` that grew `bytes`; `owner_name` is the owner's
/// display name, when the folder is an owner's ([`HOME_NAME`] for the
/// home, which is no owner's).
pub(super) fn record(
    folder: &str,
    owner: Option<&str>,
    owner_name: Option<&str>,
    bytes: u64,
    window_secs: i64,
    at: i64,
) -> AlertRecord {
    let hour = at.div_euclid(3600);
    let what = match owner_name.or(owner) {
        Some(HOME_NAME) => HOME_NAME.to_string(),
        Some(o) => format!("{o}'s data"),
        None => folder
            .rsplit('/')
            .find(|c| !c.is_empty())
            .unwrap_or("/")
            .to_string(),
    };
    AlertRecord {
        id: format!("{folder}@{hour}"),
        at,
        folder: folder.to_string(),
        owner: owner.map(str::to_string),
        bytes,
        window_secs,
        title: format!(
            "{what} grew {} in the last {}.",
            size(bytes),
            window_text(window_secs)
        ),
    }
}
