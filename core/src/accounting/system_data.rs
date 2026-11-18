//! What System Settings calls "System Data", item by item (spec §5.4, design
//! plan §23), and what it calls "macOS".
//!
//! An item is the bytes of one (category, group) that [`super::account`]
//! counts as System Data, split by what the user can do about them
//! ([`SystemGroup`]): macOS frees it by itself (Managed), it is safe to clear
//! (Safe), it is worth a look (Review), or only an administrator can touch
//! it (another account, or a system folder: `/Library`, `/private`,
//! `/System`, `/cores`). The swap volume is one more item. The items
//! partition System Data's files, so their sum plus
//! [`super::Accounting::unattributed`] is System Settings' figure.
//!
//! Each item names the folder that holds all of it (its lowest common
//! folder, as the map's frontier would) and, when it is safe to clear, the
//! largest folders and files that hold nothing else ([`SystemItem::targets`]):
//! Move to Trash moves those, never a folder that also holds something the
//! item doesn't describe, and never a folder of every app's caches or logs
//! (`~/Library/Caches`): that is split into its children. The app narrows
//! them further to what Suggestions would offer (running apps, Keep, rules
//! turned off).

use super::{Accounting, Container, MACOS_GROUP, SYSTEM_DATA_DEVELOPER_GROUPS};
use crate::classify::{group_name, Category};
use crate::index::{flags, Index, Node, NodeId};
use crate::safety::Safety;
use std::collections::HashMap;

/// What the user can do about an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SystemGroup {
    /// Managed by macOS: it frees the space by itself. Details only.
    ShrinksOnItsOwn,
    /// Safe: Move to Trash.
    SafeToClear,
    /// Review: Show in map.
    WorthReviewing,
    /// Another account or a system folder: comes with the admin helper.
    NeedsAdmin,
}

/// One item of System Data or macOS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemItem {
    pub group: SystemGroup,
    pub name: String,
    /// One line: what it is and what removing it does.
    pub explanation: String,
    /// The display path of [`SystemItem::node`], or a volume's mount point.
    pub path: String,
    /// Allocated bytes (hard links once).
    pub bytes: u64,
    /// The folder (or file) holding all of it; `None` for a volume.
    pub node: Option<NodeId>,
    /// For [`SystemGroup::SafeToClear`]: the largest folders and files that
    /// hold only this item, which Move to Trash moves. Empty otherwise.
    pub targets: Vec<NodeId>,
}

/// System Data, item by item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemData {
    /// By group (as [`SystemGroup`] orders them), largest first.
    pub items: Vec<SystemItem>,
    /// What the scan couldn't see on the Data volume (APFS metadata, local
    /// snapshots): part of System Data, no item of its own.
    pub unattributed: u64,
    /// Σ items + `unattributed`: System Settings' figure, over the index as
    /// it is now (lower than at load by what was trashed since).
    pub total: u64,
}

/// No file below.
const NONE: u32 = 0;
/// A file that is not part of the scope.
const OUT: u32 = u32::MAX - 1;
/// Files of more than one key below.
const MIXED: u32 = u32::MAX;

fn key(category: u8, group: u8, g: SystemGroup) -> u32 {
    (u32::from(category) << 16) | (u32::from(group) << 8) | (g as u32 + 1)
}

fn unkey(k: u32) -> (u8, u8, SystemGroup) {
    let g = match (k & 0xff).saturating_sub(1) {
        0 => SystemGroup::ShrinksOnItsOwn,
        1 => SystemGroup::SafeToClear,
        2 => SystemGroup::WorthReviewing,
        _ => SystemGroup::NeedsAdmin,
    };
    ((k >> 16) as u8, (k >> 8) as u8, g)
}

/// Whether `display_path` is in a folder only an administrator can change.
fn is_admin_place(display_path: &str) -> bool {
    ["/Library", "/private", "/System", "/cores"]
        .iter()
        .any(|p| display_path == *p || display_path.starts_with(&format!("{p}/")))
}

/// Whether a file of `category` / `group` is System Data, as
/// [`super::account`] counts it.
fn in_system_data(category: Category, group: Option<&str>) -> bool {
    match category {
        Category::SystemInternals => group != Some(MACOS_GROUP),
        Category::CachesTemp => group != Some("Trash"),
        Category::Developer => group.is_some_and(|g| SYSTEM_DATA_DEVELOPER_GROUPS.contains(&g)),
        Category::Apps => group == Some("App data"),
        Category::Other | Category::OtherAccounts => true,
        _ => false,
    }
}

/// The group of a System Data file.
fn group_of(node: &Node, category: Category, admin_place: bool) -> SystemGroup {
    if category == Category::OtherAccounts {
        return SystemGroup::NeedsAdmin;
    }
    match Safety::from_u8(node.safety) {
        Some(Safety::Managed) => SystemGroup::ShrinksOnItsOwn,
        _ if admin_place => SystemGroup::NeedsAdmin,
        Some(Safety::Safe) => SystemGroup::SafeToClear,
        _ => SystemGroup::WorthReviewing,
    }
}

/// Per key: bytes and the largest nodes holding only that key.
struct Partition {
    bytes: HashMap<u32, u64>,
    tops: HashMap<u32, Vec<NodeId>>,
}

/// Split the counted files of `index` by `key_of` (`OUT` for a file outside
/// the scope): one pass up (children before parents) to find, for each
/// folder, the one key below it or `MIXED`; one pass to collect the largest
/// single-key nodes. The root is never one: it is always mixed.
fn partition(index: &Index, key_of: impl Fn(NodeId, &Node, bool) -> u32) -> Partition {
    let n = index.len();
    let root = index.root();
    // Below a folder only an administrator can change: from the root's
    // display path and the names of its children.
    let mut admin = vec![false; n];
    let root_path = index.display_path(root);
    let root_admin = is_admin_place(&root_path);
    for id in index.ids() {
        let node = index.node(id);
        if node.has(flags::REMOVED) {
            continue;
        }
        admin[id.index()] = if id == root {
            root_admin
        } else if node.parent == root.0 {
            root_admin || is_admin_place(&index.display_path(id))
        } else {
            admin.get(node.parent as usize).copied().unwrap_or(false)
        };
    }
    let mut agg = vec![NONE; n];
    let mut bytes: HashMap<u32, u64> = HashMap::new();
    for id in index.ids().collect::<Vec<_>>().into_iter().rev() {
        let node = index.node(id);
        if node.has(flags::REMOVED) {
            continue;
        }
        let own = if node.is_dir() {
            agg[id.index()]
        } else if node.has(flags::HARDLINK_DUP) {
            NONE
        } else {
            let k = key_of(id, node, admin[id.index()]);
            if k != OUT {
                let b = bytes.entry(k).or_default();
                *b = b.saturating_add(node.allocated);
            }
            k
        };
        agg[id.index()] = own;
        if id == root {
            continue;
        }
        if let Some(p) = agg.get_mut(node.parent as usize) {
            *p = match (*p, own) {
                (a, NONE) => a,
                (NONE, b) => b,
                (a, b) if a == b => a,
                _ => MIXED,
            };
        }
    }
    let mut tops: HashMap<u32, Vec<NodeId>> = HashMap::new();
    for id in index.ids() {
        let node = index.node(id);
        if id == root || node.has(flags::REMOVED) {
            continue;
        }
        let k = agg[id.index()];
        if matches!(k, NONE | OUT | MIXED) {
            continue;
        }
        let parent = NodeId(node.parent);
        if parent == root || agg[parent.index()] != k {
            tops.entry(k).or_default().push(narrow(index, id));
        }
    }
    Partition { bytes, tops }
}

/// Whether `id` is a folder that holds every app's data of a kind
/// (`~/Library/Caches`, `~/Library/Logs`, `~/.cache`) or one Grain never
/// moves whole: a Move to Trash target must be what is in it, app by app.
fn is_app_data_root(index: &Index, id: NodeId) -> bool {
    if !index.node(id).is_dir() {
        return false;
    }
    let path = index.display_path(id);
    ["/Library/Caches", "/Library/Logs", "/.cache"]
        .iter()
        .any(|end| path.ends_with(end))
        || crate::safety::is_protected(&path)
}

/// `tops` with every app data root ([`is_app_data_root`]) replaced by its
/// children holding bytes, all the way down.
fn split_roots(index: &Index, tops: &[NodeId]) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeId> = tops.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        if is_app_data_root(index, id) {
            let mut kids: Vec<NodeId> = index
                .children(id)
                .filter(|&c| index.is_live(c) && index.node(c).allocated > 0)
                .collect();
            kids.reverse();
            stack.extend(kids);
        } else {
            out.push(id);
        }
    }
    out
}

/// Down from `id` while it is a folder whose one child holding bytes is a
/// folder, as the map's frontier goes down.
fn narrow(index: &Index, mut id: NodeId) -> NodeId {
    for _ in 0..index.len() {
        if !index.node(id).is_dir() {
            break;
        }
        let mut filled = index
            .children(id)
            .filter(|&c| index.is_live(c) && index.node(c).allocated > 0);
        let (Some(only), None) = (filled.next(), filled.next()) else {
            break;
        };
        if !index.node(only).is_dir() {
            break;
        }
        id = only;
    }
    id
}

fn depth(index: &Index, mut id: NodeId) -> usize {
    let mut d = 0;
    while let Some(n) = index.try_node(id) {
        if n.parent == u32::MAX {
            break;
        }
        id = NodeId(n.parent);
        d += 1;
    }
    d
}

/// The lowest folder (or the node itself) holding every one of `ids`.
fn common_ancestor(index: &Index, ids: &[NodeId]) -> Option<NodeId> {
    let mut iter = ids.iter().copied();
    let mut at = iter.next()?;
    let mut at_depth = depth(index, at);
    for mut other in iter {
        let mut d = depth(index, other);
        while d > at_depth {
            other = NodeId(index.node(other).parent);
            d -= 1;
        }
        while at_depth > d {
            at = NodeId(index.node(at).parent);
            at_depth -= 1;
        }
        while at != other {
            at = NodeId(index.node(at).parent);
            other = NodeId(index.node(other).parent);
            at_depth -= 1;
        }
    }
    Some(narrow(index, at))
}

/// The one-line explanation of a group (or, with none, a category).
fn explanation(category: Category, group: Option<&str>, g: SystemGroup) -> String {
    let text = match group {
        Some("Swap and sleep image") => {
            "Memory macOS moved to disk, and the copy of memory it keeps for sleep. macOS shrinks it by itself, at the latest after a restart."
        }
        Some("Spotlight index") => {
            "The index Spotlight searches your files with. macOS keeps it up to date and trims it by itself."
        }
        Some("FSEvents history") => {
            "The record of file changes that Spotlight and Time Machine read. macOS trims it by itself."
        }
        Some("Logs and diagnostics") => {
            "Logs and crash reports apps and macOS write. Clearing them only loses past diagnostics."
        }
        Some("App caches") => {
            "Files apps keep so they open and load faster. Apps make them again when needed."
        }
        Some("System caches") => "Caches macOS and apps keep for every account on this Mac.",
        Some("Temporary files") => {
            "Files apps set aside while they work. Most go when the app quits or the Mac restarts."
        }
        Some("Docker") => {
            "Docker's disk image: your containers, images and volumes. Look inside with Docker before removing anything."
        }
        Some("AI models") => {
            "Models AI tools downloaded. A tool downloads its model again when it needs it, which can take long."
        }
        Some("Package managers") => {
            "Downloads Homebrew, npm, pip and other package managers keep. They download again when needed."
        }
        Some("Toolchains") => "Language and SDK versions that version managers installed.",
        Some("Simulators") => "Simulators for iPhone, iPad and other devices, with the apps and data in them.",
        Some("Editors and tools") => "Caches, indexes and extensions of code editors and developer tools.",
        Some("App data") => {
            "Settings, databases and files apps keep in the Library. Removing it resets the app or loses its data."
        }
        Some("System databases") => "Databases macOS keeps about your files and apps.",
        Some("Other accounts") => "Files of the other user accounts on this Mac.",
        _ => match category {
            Category::SystemInternals => "Files macOS keeps to run: settings, databases and support files.",
            Category::CachesTemp => "Caches and temporary files of apps and macOS.",
            Category::Developer => "Files developer tools keep.",
            Category::Apps => "Settings, databases and files apps keep.",
            Category::OtherAccounts => "Files of the other user accounts on this Mac.",
            _ => "Files of no known kind: support files, databases and files without a type.",
        },
    };
    match g {
        SystemGroup::NeedsAdmin => format!("{text} Only an administrator can remove them."),
        _ => text.to_string(),
    }
}

/// An item's name: its group, or its category with no group.
fn name(category: Category, group: Option<&str>) -> String {
    group.map_or_else(|| category.label().to_string(), str::to_string)
}

/// System Data of `index` (classified and with safety levels), item by
/// item, against the container of `acc`.
pub fn system_data(index: &Index, acc: &Accounting) -> SystemData {
    // Built-in classification: user category rules change no System Data.
    let part = partition(index, |id, node, admin| {
        let (c, g) = (index.builtin_category(id), index.builtin_group(id));
        let Some(category) = Category::from_u8(c) else {
            return OUT;
        };
        let group = group_name(g);
        if !in_system_data(category, group) {
            return OUT;
        }
        key(c, g, group_of(node, category, admin))
    });
    let mut items: Vec<SystemItem> = part
        .bytes
        .iter()
        .filter(|(_, &b)| b > 0)
        .filter_map(|(&k, &bytes)| {
            let (c, gid, g) = unkey(k);
            let category = Category::from_u8(c)?;
            let group = group_name(gid);
            let tops = part.tops.get(&k).map(Vec::as_slice).unwrap_or_default();
            let node = common_ancestor(index, tops);
            Some(SystemItem {
                group: g,
                name: name(category, group),
                explanation: explanation(category, group, g),
                path: node.map_or_else(String::new, |n| index.display_path(n)),
                bytes,
                node,
                targets: match g {
                    SystemGroup::SafeToClear => split_roots(index, tops),
                    _ => Vec::new(),
                },
            })
        })
        .collect();
    let vm = acc
        .container
        .vm_volumes()
        .fold(0u64, |sum, v| sum.saturating_add(v.in_use));
    if vm > 0 {
        items.push(SystemItem {
            group: SystemGroup::ShrinksOnItsOwn,
            name: "Swap".into(),
            explanation: "The swap volume: memory macOS moved to disk. It shrinks as memory frees up, at the latest after a restart.".into(),
            path: "/System/Volumes/VM".into(),
            bytes: vm,
            node: None,
            targets: Vec::new(),
        });
    }
    sort(&mut items);
    let sum = items.iter().fold(0u64, |s, it| s.saturating_add(it.bytes));
    SystemData {
        items,
        unattributed: acc.unattributed,
        total: sum.saturating_add(acc.unattributed),
    }
}

fn sort(items: &mut [SystemItem]) {
    items.sort_by(|a, b| {
        a.group
            .cmp(&b.group)
            .then(b.bytes.cmp(&a.bytes))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
}

/// What System Settings calls "macOS": the macOS volumes of `c` (System,
/// Preboot, Recovery, Update) and Apple Intelligence on the Data volume.
/// Sealed and read-only: every item is [`SystemGroup::ShrinksOnItsOwn`],
/// for Details only.
pub fn macos_items(index: &Index, c: &Container) -> Vec<SystemItem> {
    let mut items: Vec<SystemItem> = c
        .macos_volumes()
        .filter(|v| v.in_use > 0)
        .map(|v| {
            let role = ["System", "Preboot", "Recovery", "Update"]
                .into_iter()
                .find(|r| v.has_role(r))
                .unwrap_or("System");
            let (name, path, explanation) = match role {
                "System" => (
                    "macOS",
                    "/".to_string(),
                    "The sealed system volume macOS runs from. It is read-only and checked at every start.",
                ),
                "Preboot" => (
                    "Preboot",
                    "/System/Volumes/Preboot".to_string(),
                    "What the Mac needs to start up, and macOS's Apple Intelligence models.",
                ),
                "Recovery" => (
                    "Recovery",
                    "/System/Volumes/Recovery".to_string(),
                    "macOS Recovery, for repairing or reinstalling macOS.",
                ),
                _ => (
                    "Updates",
                    "/System/Volumes/Update".to_string(),
                    "A macOS update downloaded and prepared. macOS removes it once it is installed.",
                ),
            };
            SystemItem {
                group: SystemGroup::ShrinksOnItsOwn,
                name: name.into(),
                explanation: explanation.into(),
                path,
                bytes: v.in_use,
                node: None,
                targets: Vec::new(),
            }
        })
        .collect();
    let ai = partition(index, |id, _, _| {
        let ok = Category::from_u8(index.builtin_category(id)) == Some(Category::SystemInternals)
            && group_name(index.builtin_group(id)) == Some(MACOS_GROUP);
        if ok {
            1
        } else {
            OUT
        }
    });
    if let Some(&bytes) = ai.bytes.get(&1).filter(|&&b| b > 0) {
        let tops = ai.tops.get(&1).map(Vec::as_slice).unwrap_or_default();
        let node = common_ancestor(index, tops);
        items.push(SystemItem {
            group: SystemGroup::ShrinksOnItsOwn,
            name: MACOS_GROUP.into(),
            explanation: "Apple Intelligence models and speech voices macOS downloaded. macOS manages them by itself.".into(),
            path: node.map_or_else(String::new, |n| index.display_path(n)),
            bytes,
            node,
            targets: Vec::new(),
        });
    }
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounting::{account, Volume};
    use crate::testkit::VirtualTree;

    const MB: u64 = 1_000_000;

    fn tree() -> Index {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("/private/var/vm/sleepimage", 4 * MB, 1)
            .file("/.Spotlight-V100/Store-V2/store.db", 2 * MB, 1)
            .file("~/Library/Caches/com.example.app/cache.db", 3 * MB, 1)
            .file("~/Library/Caches/com.example.other/data", MB, 1)
            .file(
                "~/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw",
                5 * MB,
                1,
            )
            .file("/Library/Caches/com.apple.thing/x", MB, 1)
            .file("/Users/other/Movies/big.mov", 6 * MB, 1)
            .file(
                "/System/Library/AssetsV2/com_apple_MobileAsset_x/a.bin",
                7 * MB,
                1,
            )
            .file("~/Documents/report.pdf", MB, 1);
        t.finish()
    }

    fn container(index: &Index, vm: u64) -> Container {
        let scanned = index.node(index.root()).allocated;
        let vol = |name: &str, role: &str, in_use: u64| Volume {
            name: name.into(),
            uuid: format!("u-{name}"),
            roles: vec![role.into()],
            in_use,
        };
        Container {
            capacity: 1_000 * MB,
            free: 500 * MB,
            volumes: vec![
                vol("Macintosh HD", "System", 10 * MB),
                vol("Data", "Data", scanned + 9 * MB),
                vol("Preboot", "Preboot", 3 * MB),
                vol("VM", "VM", vm),
            ],
            booted_data_uuid: None,
            booted_system_uuid: None,
        }
    }

    fn item<'a>(d: &'a [SystemItem], name: &str, g: SystemGroup) -> &'a SystemItem {
        d.iter()
            .find(|i| i.name == name && i.group == g)
            .unwrap_or_else(|| panic!("no {name} in {g:?}: {d:#?}"))
    }

    #[test]
    fn items_partition_system_data_by_what_can_be_done() {
        let index = tree();
        let acc = account(&index, container(&index, 2 * MB), None, Vec::new());
        let d = system_data(&index, &acc);
        assert_eq!(d.total, acc.settings.system_data, "{d:#?}");
        assert_eq!(d.unattributed, 9 * MB);
        let sum: u64 = d.items.iter().map(|i| i.bytes).sum();
        assert_eq!(sum + d.unattributed, d.total);

        let swap = item(
            &d.items,
            "Swap and sleep image",
            SystemGroup::ShrinksOnItsOwn,
        );
        assert_eq!(swap.path, "/private/var/vm");
        assert!(swap.targets.is_empty());
        item(&d.items, "Spotlight index", SystemGroup::ShrinksOnItsOwn);
        item(&d.items, "Swap", SystemGroup::ShrinksOnItsOwn);
        let caches = item(&d.items, "App caches", SystemGroup::SafeToClear);
        assert_eq!(caches.path, "/Users/me/Library/Caches");
        assert_eq!(caches.bytes, 4 * MB);
        // Never the Caches folder itself: what is in it, app by app (final
        // review C2).
        assert!(!caches.targets.contains(&caches.node.unwrap()));
        assert!(!caches.targets.is_empty());
        for &t in &caches.targets {
            assert_eq!(
                index.node(t).parent,
                caches.node.unwrap().0,
                "{}",
                index.display_path(t)
            );
        }
        let docker = item(&d.items, "Docker", SystemGroup::WorthReviewing);
        assert_eq!(
            docker.path,
            "/Users/me/Library/Containers/com.docker.docker/Data/vms/0/data"
        );
        item(&d.items, "System caches", SystemGroup::NeedsAdmin);
        let other = item(&d.items, "Other accounts", SystemGroup::NeedsAdmin);
        assert!(other.explanation.contains("administrator"));
        // Not System Data: the document and Apple Intelligence (macOS).
        assert!(d.items.iter().all(|i| !i.path.contains("Documents")));
        assert!(d.items.iter().all(|i| i.name != MACOS_GROUP));
        assert!(d
            .items
            .iter()
            .all(|i| !i.explanation.is_empty() && !i.path.is_empty()));
        // In group order.
        assert!(d.items.windows(2).all(|w| w[0].group <= w[1].group));
    }

    #[test]
    fn move_to_trash_never_takes_a_folder_holding_something_else() {
        let mut t = VirtualTree::new(1_800_000_000);
        t.file("~/Library/Caches/com.example.app/cache.db", 3 * MB, 1)
            .file("~/Library/Caches/com.example.b/x", MB, 1)
            .file("~/Library/Caches/Homebrew/downloads/x.tar.gz", 2 * MB, 1)
            .file("~/Library/Caches/com.example.app/notes.txt", 1_000, 1);
        let index = t.finish();
        let acc = account(&index, Container::default(), None, Vec::new());
        let d = system_data(&index, &acc);
        let caches = item(&d.items, "App caches", SystemGroup::SafeToClear);
        // Caches holds Homebrew's downloads (Package managers) too: the
        // targets are the app folders, not Caches.
        assert_eq!(caches.path, "/Users/me/Library/Caches");
        let mut paths: Vec<String> = caches
            .targets
            .iter()
            .map(|&n| index.display_path(n))
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                "/Users/me/Library/Caches/com.example.app",
                "/Users/me/Library/Caches/com.example.b"
            ]
        );
        let brew = item(&d.items, "Package managers", SystemGroup::SafeToClear);
        assert_eq!(brew.path, "/Users/me/Library/Caches/Homebrew/downloads");
    }

    #[test]
    fn macos_items_are_the_volumes_and_apple_intelligence() {
        let index = tree();
        let c = container(&index, 0);
        let items = macos_items(&index, &c);
        let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["macOS", MACOS_GROUP, "Preboot"], "{items:#?}");
        assert!(items.iter().all(|i| i.group == SystemGroup::ShrinksOnItsOwn
            && !i.explanation.is_empty()
            && !i.path.is_empty()));
        assert_eq!(
            items[1].path,
            "/System/Library/AssetsV2/com_apple_MobileAsset_x"
        );
    }
}
