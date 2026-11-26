//! Storage over time: what live updates feed the history store and the
//! activity tracker. A stub for now: Task 9 owns that state
//! (`Shared.over_time`) and fills [`record_growth`] in.

#![deny(unsafe_code)]

use crate::engine::Shared;

/// After a live apply: each synced or rescanned folder's growth in bytes
/// (by its path as Finder shows it), the change of the volume's used bytes
/// (the scanned tree's growth) and the time (seconds since the epoch).
/// Does nothing yet.
pub(crate) fn record_growth(_shared: &Shared, _now: i64, _growth: &[(String, i64)], _used: i64) {}
