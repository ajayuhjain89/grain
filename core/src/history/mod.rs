//! The history store: a local, append-only record of how the disk changes
//! over time. Daily samples ([`sample`]), per-minute write buckets
//! ([`buckets`]) and an event log of alerts and findings, kept in one file
//! per container ([`store`], `history-<container uuid>.v1.log`).
//!
//! Activity, Storage Health and the forecast read this store; the live
//! session writes it. Everything here is data: no I/O beyond the store file.

use serde::{Deserialize, Serialize};

pub mod buckets;
pub mod sample;
pub mod store;

pub use buckets::{Bucket, Buckets};
pub use sample::{sample_from, DailySample, MAX_FOLDERS};
pub use store::{HistoryStore, RESET_NOTICE};

/// A write alert: `folder` grew by `bytes` within `window_secs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlertRecord {
    pub id: String,
    pub at: i64,
    pub folder: String,
    pub owner: Option<String>,
    pub bytes: u64,
    pub window_secs: i64,
    pub title: String,
}

/// A Storage Health finding that was raised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingRecord {
    pub id: String,
    pub kind: u8,
    pub at: i64,
    pub level: u64,
    pub title: String,
}

/// One entry of the event log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LogEvent {
    Alert(AlertRecord),
    Finding(FindingRecord),
    Dismissed { id: String, at: i64, level: u64 },
    Restored { id: String, at: i64 },
    Resolved { id: String, at: i64 },
    Notified { id: String, kind: u8, at: i64 },
}

impl LogEvent {
    /// When the event happened, Unix seconds.
    pub fn at(&self) -> i64 {
        match self {
            LogEvent::Alert(a) => a.at,
            LogEvent::Finding(f) => f.at,
            LogEvent::Dismissed { at, .. }
            | LogEvent::Restored { at, .. }
            | LogEvent::Resolved { at, .. }
            | LogEvent::Notified { at, .. } => *at,
        }
    }
}
