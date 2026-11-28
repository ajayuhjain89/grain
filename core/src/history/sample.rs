//! The daily sample: the disk's numbers and its biggest folders, once a day.

use crate::accounting::Accounting;
use crate::index::derived::Derived;
use crate::index::{flags, Index, NodeId, NONE};
use crate::lens::apps::app_set;
use crate::lens::{
    owner_scope, owners::APP_OWNER_MIN_BYTES, DiskTotals, LensCtx, Owner, ProjectionCache, Sums,
};
use std::collections::HashMap;
use std::sync::Arc;

/// Folders kept per sample.
pub const MAX_FOLDERS: usize = 5_000;
const DAY_SECS: i64 = 86_400;
/// The key for the apps below [`APP_OWNER_MIN_BYTES`].
const OTHER_APPS: &str = "Other apps";

/// One day's numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailySample {
    /// Days since the Unix epoch, in local time.
    pub day: u32,
    pub taken_at: i64,
    pub used: u64,
    pub free: u64,
    pub purgeable: u64,
    pub freed_by_grain: u64,
    pub reclaimable: u64,
    /// `(category, bytes)`, category as in `Node.category`.
    pub categories: Vec<(u8, u64)>,
    /// `(owner key, bytes)`: an owner's label, or an app's bundle id.
    pub owners: Vec<(String, u64)>,
    /// `(display path, allocated bytes)`, largest first. The paths are shared
    /// with every other sample of the store that holds the same folder
    /// (`&*path` is the `&str`).
    pub folders: Vec<(Arc<str>, u64)>,
}

/// The local day number of `at` for a zone `tz_offset_secs` east of UTC.
pub fn day_of(at: i64, tz_offset_secs: i32) -> u32 {
    (at + i64::from(tz_offset_secs)).div_euclid(DAY_SECS).max(0) as u32
}

/// Take today's sample from a scanned `index`.
///
/// Folders: the [`MAX_FOLDERS`] largest by allocated bytes, folders only,
/// at depth 1 or more, never a package or inside one. Owners: the App
/// lens's table by category and group, plus each app (its bundles and its
/// app data, as the App lens groups them) under its bundle id; apps below
/// 1 GB add up as "Other apps". `home` is the user's home, as the lens
/// reads it (`~/Library` holds the app data).
pub fn sample_from(
    index: &Index,
    derived: &Derived,
    accounting: &Accounting,
    freed_today: u64,
    now: i64,
    tz_offset_secs: i32,
    home: Option<&str>,
) -> DailySample {
    let c = &accounting.container;
    let scoped: Vec<(Owner, crate::lens::Scope)> = crate::lens::owners::scoped_owners()
        .iter()
        .filter_map(|o| owner_scope(o).map(|s| (*o, s)))
        .collect();
    let mut owner_of: HashMap<(u8, u8), Option<usize>> = HashMap::new();
    let mut owner_bytes = vec![0u64; scoped.len()];
    let mut categories = [0u64; 18];
    let mut reclaimable = 0u64;
    let mut folders: Vec<(u64, NodeId)> = Vec::new();

    for id in index.ids() {
        let node = index.node(id);
        if node.has(flags::REMOVED) {
            continue;
        }
        if node.is_dir() {
            let packaged = node.flags & (flags::PACKAGE | flags::IN_PACKAGE) != 0;
            if node.parent != NONE && !packaged && node.allocated > 0 {
                folders.push((node.allocated, id));
            }
            continue;
        }
        if node.has(flags::HARDLINK_DUP) {
            continue;
        }
        let bytes = node.allocated;
        categories[usize::from(node.category).min(17)] += bytes;
        reclaimable = reclaimable.saturating_add(crate::lens::reclaimable(node));
        let slot = owner_of
            .entry((node.category, node.group))
            .or_insert_with(|| scoped.iter().position(|(_, s)| s.matches(node, 0)));
        if let Some(i) = *slot {
            owner_bytes[i] = owner_bytes[i].saturating_add(bytes);
        }
    }

    let mut owners: Vec<(String, u64)> = scoped
        .iter()
        .zip(&owner_bytes)
        .filter(|(_, b)| **b > 0)
        .map(|((o, _), b)| (o.label().to_string(), *b))
        .collect();
    let disk = DiskTotals::from_accounting(accounting, index);
    let cache = ProjectionCache::default();
    let ctx = LensCtx {
        index,
        derived,
        disk: &disk,
        home,
        now,
        cache: &cache,
    };
    let mut other = 0u64;
    for g in &app_set(&Sums::new(&ctx)).groups {
        if g.bytes >= APP_OWNER_MIN_BYTES {
            let bundle_id = g
                .bundles
                .iter()
                .find_map(|(id, _)| index.bundle(*id).map(|b| b.id.clone()))
                .filter(|id| !id.is_empty());
            owners.push((bundle_id.unwrap_or_else(|| g.name.clone()), g.bytes));
        } else {
            other = other.saturating_add(g.bytes);
        }
    }
    if other > 0 {
        owners.push((OTHER_APPS.to_string(), other));
    }
    owners.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    folders.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1 .0.cmp(&b.1 .0)));
    folders.truncate(MAX_FOLDERS);
    let folders = folders
        .into_iter()
        .map(|(bytes, id)| (Arc::from(index.display_path(id)), bytes))
        .collect();

    DailySample {
        day: day_of(now, tz_offset_secs),
        taken_at: now,
        used: c.capacity.saturating_sub(c.free),
        free: c.free,
        purgeable: accounting.purgeable.unwrap_or(0),
        freed_by_grain: freed_today,
        reclaimable,
        categories: categories
            .iter()
            .enumerate()
            .filter(|(i, b)| *i > 0 && **b > 0)
            .map(|(i, b)| (i as u8, *b))
            .collect(),
        owners,
        folders,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounting::{Container, SettingsView};
    use crate::testkit::{VirtualTree, VIRTUAL_HOME};

    fn accounting(capacity: u64, free: u64, purgeable: Option<u64>) -> Accounting {
        Accounting {
            container: Container {
                capacity,
                free,
                ..Container::default()
            },
            scanned: 0,
            unattributed: 0,
            purgeable,
            snapshots: Vec::new(),
            settings: SettingsView {
                macos: 0,
                system_data: 0,
                everything_else: 0,
            },
        }
    }

    #[test]
    fn sample_takes_the_top_5000_folders_and_skips_packages() {
        let now = 1_700_000_000;
        let mut t = VirtualTree::new(now);
        for i in 0..5_100u64 {
            t.file(&format!("~/Documents/d{i}/f"), 1_000 + i, 1);
        }
        t.app("/Applications/Big.app", "com.big", 2_000_000_000);
        t.file("/Applications/Big.app/Contents/Resources/x", 5, 0);
        let index = t.finish();
        let derived = Derived::build(&index);
        let acc = accounting(1_000_000_000_000, 400_000_000_000, Some(9));
        let s = sample_from(&index, &derived, &acc, 77, now, 3600, Some(VIRTUAL_HOME));
        assert_eq!(s.folders.len(), MAX_FOLDERS);
        assert!(s.folders.windows(2).all(|w| w[0].1 >= w[1].1));
        assert!(s
            .folders
            .iter()
            .all(|(p, _)| !p.contains("Big.app") && &**p != "/"));
        // The smallest 100 of the 5,100 were cut.
        assert!(s.folders.iter().all(|(_, b)| *b >= 1_000 + 100));
        assert_eq!(
            (s.used, s.free, s.purgeable),
            (600_000_000_000, 400_000_000_000, 9)
        );
        assert_eq!(s.freed_by_grain, 77);
        assert_eq!(s.day, ((now + 3600) / 86_400) as u32);
        assert!(s
            .owners
            .iter()
            .any(|(k, b)| k == "com.big" && *b >= 2_000_000_000));
        assert!(!s.categories.is_empty());
    }

    #[test]
    fn sample_attributes_app_data_to_its_app() {
        let now = 1_700_000_000;
        let mut t = VirtualTree::new(now);
        t.app("/Applications/Big.app", "com.big.app", 600_000_000);
        t.file("~/Library/Application Support/Big/data.bin", 500_000_000, 1);
        t.file(
            "~/Library/Containers/com.big.app/Data/x.bin",
            400_000_000,
            1,
        );
        let index = t.finish();
        let derived = Derived::build(&index);
        let acc = accounting(1_000_000_000_000, 400_000_000_000, None);
        let s = sample_from(&index, &derived, &acc, 0, now, 0, Some(VIRTUAL_HOME));
        let big: Vec<_> = s
            .owners
            .iter()
            .filter(|(k, _)| k == "com.big.app")
            .collect();
        assert_eq!(big.len(), 1, "{:?}", s.owners);
        assert!(big[0].1 >= 1_500_000_000 - 1_000_000, "{:?}", s.owners);
    }
}
