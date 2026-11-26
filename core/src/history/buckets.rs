//! Write buckets: how much a folder grew in one minute, and who wrote it.
//! Minute buckets roll into 10-minute buckets after 24 hours and are
//! dropped after 30 days.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MINUTE: i64 = 60;
const TEN_MINUTES: i64 = 600;
const DAY: i64 = 86_400;
/// Minute buckets older than this roll into 10-minute buckets.
pub const MINUTE_KEEP_SECS: i64 = DAY;
/// Buckets older than this are dropped.
pub const KEEP_SECS: i64 = 30 * DAY;

/// Growth of one folder in one bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bucket {
    /// Start of the bucket, Unix seconds (a multiple of 60, or of 600 once
    /// rolled).
    pub start: i64,
    pub folder: String,
    pub owner: Option<String>,
    /// Bytes the folder grew by (negative when it shrank).
    pub grew: i64,
    /// Written by something other than the app in front.
    pub background: bool,
}

type Key = (i64, String, Option<String>, bool);

/// The buckets in memory: a minute tier and a 10-minute tier.
#[derive(Debug, Clone, Default)]
pub struct Buckets {
    fine: BTreeMap<Key, i64>,
    coarse: BTreeMap<Key, i64>,
}

fn align(t: i64, step: i64) -> i64 {
    t.div_euclid(step) * step
}

impl Buckets {
    /// Add `grew` bytes written at `at` to the bucket of that minute for
    /// `folder` and `owner`; the same key adds up.
    pub fn add(&mut self, at: i64, folder: &str, owner: Option<&str>, grew: i64, background: bool) {
        let key = (
            align(at, MINUTE),
            folder.to_string(),
            owner.map(str::to_string),
            background,
        );
        let slot = self.fine.entry(key).or_insert(0);
        *slot = slot.saturating_add(grew);
    }

    /// Roll minute buckets older than 24 h before `now` into 10-minute
    /// buckets, and drop whatever is older than 30 days.
    pub fn roll(&mut self, now: i64) {
        let roll_before = now.saturating_sub(MINUTE_KEEP_SECS);
        let drop_before = now.saturating_sub(KEEP_SECS);
        let old: Vec<Key> = self
            .fine
            .range(..(roll_before, String::new(), None, false))
            .map(|(k, _)| k.clone())
            .collect();
        for key in old {
            let Some(grew) = self.fine.remove(&key) else {
                continue;
            };
            if key.0 < drop_before {
                continue;
            }
            let rolled = (align(key.0, TEN_MINUTES), key.1, key.2, key.3);
            let slot = self.coarse.entry(rolled).or_insert(0);
            *slot = slot.saturating_add(grew);
        }
        self.coarse.retain(|k, _| k.0 >= drop_before);
    }

    /// The minute buckets overlapping `since..`, oldest first.
    pub fn minute_series(&self, since: i64) -> Vec<Bucket> {
        self.fine
            .iter()
            .filter(|(k, _)| k.0 + MINUTE > since)
            .map(|(k, g)| bucket(k, *g))
            .collect()
    }

    /// Everything, in 10-minute buckets overlapping `since..`, oldest first
    /// (minute buckets that have not rolled yet are folded in).
    pub fn ten_minute_series(&self, since: i64) -> Vec<Bucket> {
        let mut merged: BTreeMap<Key, i64> = BTreeMap::new();
        for (k, g) in self.coarse.iter().chain(self.fine.iter()) {
            let start = align(k.0, TEN_MINUTES);
            if start + TEN_MINUTES <= since {
                continue;
            }
            let slot = merged
                .entry((start, k.1.clone(), k.2.clone(), k.3))
                .or_insert(0);
            *slot = slot.saturating_add(*g);
        }
        merged.iter().map(|(k, g)| bucket(k, *g)).collect()
    }

    /// Every bucket of both tiers, as stored.
    pub fn all(&self) -> Vec<Bucket> {
        self.coarse
            .iter()
            .chain(self.fine.iter())
            .map(|(k, g)| bucket(k, *g))
            .collect()
    }

    /// The newest bucket start, if any.
    pub fn newest(&self) -> Option<i64> {
        let f = self.fine.keys().next_back().map(|k| k.0);
        let c = self.coarse.keys().next_back().map(|k| k.0);
        f.max(c)
    }

    pub fn is_empty(&self) -> bool {
        self.fine.is_empty() && self.coarse.is_empty()
    }
}

fn bucket(k: &Key, grew: i64) -> Bucket {
    Bucket {
        start: k.0,
        folder: k.1.clone(),
        owner: k.2.clone(),
        grew,
        background: k.3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minute_buckets_roll_into_ten_minute_after_24h_and_drop_after_30_days() {
        let t0 = 1_700_000_040; // a multiple of 60
        let mut b = Buckets::default();
        b.add(t0 + 5, "/a", Some("x"), 10, false);
        b.add(t0 + 20, "/a", Some("x"), 5, false); // same minute: adds up
        b.add(t0 + 65, "/a", Some("x"), 7, false);
        assert_eq!(b.minute_series(0).len(), 2);
        assert_eq!(b.minute_series(0)[0].grew, 15);

        // 25 h later the old minutes roll into one 10-minute bucket.
        b.add(t0 + 25 * 3600, "/b", None, 1, true);
        b.roll(t0 + 25 * 3600);
        let minutes = b.minute_series(0);
        assert_eq!(minutes.len(), 1);
        assert_eq!(minutes[0].folder, "/b");
        let tens = b.ten_minute_series(0);
        assert_eq!(tens.len(), 2);
        assert_eq!(tens[0].folder, "/a");
        assert_eq!(tens[0].grew, 22);
        assert_eq!(tens[0].start % 600, 0);

        // 31 days after the first writes, they are gone.
        b.roll(t0 + 31 * 86_400);
        assert!(b.ten_minute_series(0).iter().all(|x| x.folder != "/a"));
    }

    #[test]
    fn series_respect_since() {
        let mut b = Buckets::default();
        b.add(600, "/a", None, 1, false);
        b.add(6_000, "/a", None, 2, false);
        assert_eq!(b.minute_series(6_000).len(), 1);
        assert_eq!(b.ten_minute_series(6_000).len(), 1);
    }
}
