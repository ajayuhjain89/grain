//! The App lens: who the space belongs to.
//!
//! A fixed table maps every (category, group) pair to one [`Owner`], except
//! Apps. Apps bytes are split by app: each child of `/Applications` or
//! `~/Applications` (a bundle) and each item of an app data folder
//! (`~/Library/Application Support/<X>`, `~/Library/Containers/<X>`, ...) is
//! a unit named after its app, and the units that share a name
//! (case-insensitive) are one app: Claude.app with
//! `~/Library/Application Support/Claude`. An app holding at least
//! [`APP_OWNER_MIN_BYTES`] of Apps bytes is its own [`Owner::App`], and the
//! remaining Apps bytes are [`Owner::OtherApps`]. With the macOS volumes, the
//! swap volume and the unattributed space in [`Owner::MacosAndSystem`], the
//! App root sums to the same total as the Type root.
//!
//! An app's caches are still Caches (milestone 3).

use super::{
    entry_with, finish, finish_as, frontier, node_name, projected, shown_path, virtual_entry,
    Children, Entry, Names, Scope, Sums, Synthetic, View, ALL_GROUPS,
};
use crate::classify::{
    app_data_owner_with_home, app_name_with_home, groups, normalize_home, Category,
};
use crate::index::{flags, NodeId};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// An app with at least this many Apps bytes (1 GB) is its own owner.
pub const APP_OWNER_MIN_BYTES: u64 = 1_000_000_000;

/// Who a part of the disk belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    /// The macOS volumes, System internals, the swap volume, Unattributed.
    MacosAndSystem,
    /// Developer › Docker.
    Docker,
    /// Developer › Xcode and › Simulators.
    Xcode,
    /// Developer › AI models.
    AiModels,
    /// Every other Developer group, and ungrouped Developer bytes.
    DeveloperTools,
    /// Projects.
    YourProjects,
    /// Photos › Photos Library.
    Photos,
    /// Backups.
    DeviceBackups,
    /// Caches and temp.
    Caches,
    /// The user's own files: Videos, Photos outside the library, Documents,
    /// Audio, Messages, Archives, Cloud.
    You,
    /// One app with at least [`APP_OWNER_MIN_BYTES`] of Apps bytes: its bundle (a
    /// child of `/Applications` or `~/Applications`) and its app data. The
    /// node is the bundle, or the largest app data item when there is none.
    App(NodeId),
    /// The remaining Apps bytes.
    OtherApps,
    /// Other and Other accounts.
    EverythingElse,
}

impl Owner {
    /// The name the UI shows. An [`Owner::App`] entry is named after its app
    /// ([`crate::classify::app_name`]); its label here is only "App".
    pub fn label(&self) -> &'static str {
        match self {
            Owner::MacosAndSystem => "macOS and system",
            Owner::Docker => "Docker",
            Owner::Xcode => "Xcode",
            Owner::AiModels => "AI models",
            Owner::DeveloperTools => "Developer tools",
            Owner::YourProjects => "Your projects",
            Owner::Photos => "Photos",
            Owner::DeviceBackups => "Device backups",
            Owner::Caches => "Caches",
            Owner::You => "You",
            Owner::App(_) => "App",
            Owner::OtherApps => "Other apps",
            Owner::EverythingElse => "Everything else",
        }
    }
}

/// Mask of group ids `gs`.
fn bits(gs: &[u8]) -> u32 {
    gs.iter().fold(0, |m, &g| m | (1 << g))
}

/// The files an owner holds. `None` for [`Owner::App`] (it opens as its
/// folder with [`Scope::all`], or lists its parts, see `app_members`) and
/// [`Owner::OtherApps`] (it lists the
/// remaining units). [`Owner::MacosAndSystem`]'s scope holds only its files;
/// the volumes it also holds are not files.
pub fn owner_scope(o: &Owner) -> Option<Scope> {
    let mut s = Scope::none();
    let mut set = |c: Category, mask: u32| s.groups[c.index()] = mask;
    let docker = bits(&[groups::DOCKER]);
    let xcode = bits(&[groups::XCODE, groups::SIMULATORS]);
    let ai = bits(&[groups::AI_MODELS]);
    let library = bits(&[groups::PHOTOS_LIBRARY]);
    match o {
        Owner::App(_) | Owner::OtherApps => return None,
        Owner::MacosAndSystem => {
            set(Category::SystemInternals, ALL_GROUPS);
            set(Category::MacOS, ALL_GROUPS);
            set(Category::Unattributed, ALL_GROUPS);
        }
        Owner::Docker => set(Category::Developer, docker),
        Owner::Xcode => set(Category::Developer, xcode),
        Owner::AiModels => set(Category::Developer, ai),
        Owner::DeveloperTools => set(Category::Developer, ALL_GROUPS & !(docker | xcode | ai)),
        Owner::YourProjects => set(Category::Projects, ALL_GROUPS),
        Owner::Photos => set(Category::Photos, library),
        Owner::DeviceBackups => set(Category::Backups, ALL_GROUPS),
        Owner::Caches => set(Category::CachesTemp, ALL_GROUPS),
        Owner::You => {
            for c in [
                Category::Videos,
                Category::Documents,
                Category::Audio,
                Category::Messages,
                Category::Archives,
                Category::Cloud,
            ] {
                set(c, ALL_GROUPS);
            }
            set(Category::Photos, ALL_GROUPS & !library);
        }
        Owner::EverythingElse => {
            set(Category::Other, ALL_GROUPS);
            set(Category::OtherAccounts, ALL_GROUPS);
        }
    }
    Some(s)
}

/// The owners with a scope, in table order.
const SCOPED: [Owner; 11] = [
    Owner::MacosAndSystem,
    Owner::Docker,
    Owner::Xcode,
    Owner::AiModels,
    Owner::DeveloperTools,
    Owner::YourProjects,
    Owner::Photos,
    Owner::DeviceBackups,
    Owner::Caches,
    Owner::You,
    Owner::EverythingElse,
];

/// The owners [`owner_scope`] gives a scope, in table order.
pub(crate) fn scoped_owners() -> &'static [Owner] {
    &SCOPED
}

/// `/Applications` and `~/Applications`, those that are live folders.
fn applications_folders(sums: &Sums) -> Vec<NodeId> {
    let ctx = sums.ctx;
    let mut paths = vec!["/Applications".to_string()];
    if let Some(home) = normalize_home(ctx.home) {
        paths.push(format!("{home}/Applications"));
    }
    live_folders(sums, &paths)
}

/// The nodes at `paths` that are live folders, without repeats.
fn live_folders(sums: &Sums, paths: &[String]) -> Vec<NodeId> {
    let index = sums.ctx.index;
    let mut folders: Vec<NodeId> = paths
        .iter()
        .filter_map(|p| index.find(Path::new(p)))
        .filter(|&id| index.is_live(id) && index.node(id).is_dir())
        .collect();
    folders.dedup();
    folders
}

/// The folders whose children are app units: the Applications folders
/// (whose children are bundles), and the app data folders `~/Library`, each
/// App data folder directly in it (`Application Support`, `Containers`,
/// ...) and `/Library/Application Support` (whose children are app data).
struct Containers {
    applications: Vec<NodeId>,
    app_data: Vec<NodeId>,
    /// Both, for [`Containers::contains`] (`~/Library` holds hundreds of
    /// app data folders, asked about for every folder of Other apps).
    all: HashSet<NodeId>,
}

impl Containers {
    fn new(sums: &Sums) -> Containers {
        let ctx = sums.ctx;
        let index = ctx.index;
        let mut app_data = live_folders(sums, &["/Library/Application Support".to_string()]);
        let home_library = normalize_home(ctx.home)
            .map(|home| live_folders(sums, &[format!("{home}/Library")]))
            .unwrap_or_default();
        for &library in &home_library {
            app_data.push(library);
            app_data.extend(index.children(library).filter(|&id| {
                let n = index.node(id);
                n.is_dir()
                    && !n.has(flags::REMOVED)
                    && n.category == Category::Apps as u8
                    && n.group == groups::APP_DATA
            }));
        }
        let applications = applications_folders(sums);
        let all = applications.iter().chain(&app_data).copied().collect();
        Containers {
            applications,
            app_data,
            all,
        }
    }

    fn contains(&self, id: NodeId) -> bool {
        self.all.contains(&id)
    }
}

/// An app owner: the bundle and the app data that share an app name, holding
/// at least [`APP_OWNER_MIN_BYTES`] of Apps bytes together.
#[derive(Debug, Clone)]
pub(crate) struct AppOwner {
    /// What the owner is known by: the bundle, or without one the largest
    /// member.
    id: NodeId,
    bytes: u64,
    /// The bundle (first) and the app data folders and files, with their
    /// Apps bytes.
    members: Vec<(NodeId, u64)>,
}

/// The app units, with their Apps bytes and whether each is a bundle (a
/// child of an Applications folder), grouped by app name, case-insensitive:
/// a bundle's [`app_label`], app data's [`app_data_owner_with_home`].
fn app_groups(sums: &Sums) -> Vec<Vec<(NodeId, u64, bool)>> {
    let ctx = sums.ctx;
    let index = ctx.index;
    let apps = projected(ctx, &Scope::category(Category::Apps));
    let containers = Containers::new(sums);
    let mut groups: Vec<Vec<(NodeId, u64, bool)>> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let folders = containers
        .applications
        .iter()
        .map(|&f| (f, true))
        .chain(containers.app_data.iter().map(|&f| (f, false)));
    for (folder, bundles) in folders {
        for id in index.children(folder) {
            let bytes = apps.get(ctx.index, id);
            if bytes == 0 || containers.contains(id) {
                continue;
            }
            let name = if bundles {
                Some(app_label(sums, id))
            } else {
                let path = index.try_display_path(id).unwrap_or_default();
                app_data_owner_with_home(&path, normalize_home(ctx.home)).map(str::to_string)
            };
            let Some(name) = name else { continue };
            let slot = *by_name.entry(name.to_lowercase()).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[slot].push((id, bytes, bundles));
        }
    }
    groups
}

/// The app owners, found: each group of [`app_groups`] with at least
/// [`APP_OWNER_MIN_BYTES`] of Apps bytes.
fn find_app_owners(sums: &Sums) -> Vec<AppOwner> {
    app_groups(sums)
        .into_iter()
        .filter_map(|mut group| {
            let bytes = group.iter().fold(0u64, |s, m| s.saturating_add(m.1));
            if bytes < APP_OWNER_MIN_BYTES {
                return None;
            }
            // The bundle first (the first one), then the largest.
            group.sort_by_key(|&(id, b, bundle)| (!bundle, Reverse(b), id));
            Some(AppOwner {
                id: group[0].0,
                bytes,
                members: group.into_iter().map(|(id, b, _)| (id, b)).collect(),
            })
        })
        .collect()
}

/// The app owners ([`find_app_owners`]), cached per index in `ctx.cache`:
/// the App root, its owners and Other apps all ask for them.
fn app_owners(sums: &Sums) -> Vec<AppOwner> {
    sums.ctx
        .cache
        .app_owners_or(|| find_app_owners(sums))
        .as_ref()
        .clone()
}

/// The app owner known by `id`, if it is one now.
fn app_owner(sums: &Sums, id: NodeId) -> Option<AppOwner> {
    app_owners(sums).into_iter().find(|o| o.id == id)
}

/// The parts of [`Owner::App`] `id`: each member with the scope it shows.
/// An owner that is one bundle shows all of it, as its folder; app data and
/// the members of an owner with app data show their Apps bytes. `id` alone
/// when it is no app owner now.
pub(crate) fn app_members(sums: &Sums, id: NodeId) -> Vec<(NodeId, Scope)> {
    let apps = Scope::category(Category::Apps);
    match app_owner(sums, id) {
        Some(o) if o.members.len() > 1 => o.members.iter().map(|&(m, _)| (m, apps)).collect(),
        _ if is_bundle(sums, id) => vec![(id, Scope::all())],
        _ => vec![(id, apps)],
    }
}

/// `id` is a child of an Applications folder.
fn is_bundle(sums: &Sums, id: NodeId) -> bool {
    let index = sums.ctx.index;
    index
        .try_node(id)
        .is_some_and(|n| applications_folders(sums).contains(&NodeId(n.parent)))
}

/// The name of an app owner: the app's name, the app that app data belongs
/// to, or the item's name.
fn app_label(sums: &Sums, id: NodeId) -> String {
    let ctx = sums.ctx;
    let home = normalize_home(ctx.home);
    let path = ctx.index.try_display_path(id).unwrap_or_default();
    match app_name_with_home(&path, home).or_else(|| app_data_owner_with_home(&path, home)) {
        Some(name) => name.to_string(),
        None => node_name(ctx.index, id),
    }
}

/// The Apps bytes no app owner holds.
fn other_apps_bytes(sums: &Sums, owners: &[AppOwner]) -> u64 {
    let apps = sums.scope_bytes(&Scope::category(Category::Apps));
    owners
        .iter()
        .fold(apps, |rest, o| rest.saturating_sub(o.bytes))
}

/// The entries of the App root.
pub(crate) fn app_root(sums: &Sums) -> Vec<Entry> {
    let mut entries: Vec<Entry> = SCOPED.iter().map(|o| owner_entry(sums, o)).collect();
    let owners = app_owners(sums);
    entries.push(virtual_entry(
        View::Owner(Owner::OtherApps),
        other_apps_bytes(sums, &owners),
        Owner::OtherApps.label().into(),
    ));
    entries.extend(owners.into_iter().map(|o| Entry {
        view: Some(View::Owner(Owner::App(o.id))),
        node: Some(o.id),
        bytes: o.bytes,
        name: app_label(sums, o.id),
        context: None,
    }));
    entries
}

/// The entry of owner `o` in the App root.
pub(crate) fn owner_entry(sums: &Sums, o: &Owner) -> Entry {
    let ctx = sums.ctx;
    let view = View::Owner(*o);
    match o {
        Owner::App(id) => {
            let bytes = match app_owner(sums, *id) {
                Some(owner) => owner.bytes,
                None if ctx.index.is_live(*id) => {
                    let apps = projected(ctx, &Scope::category(Category::Apps));
                    apps.get(ctx.index, *id)
                }
                None => 0,
            };
            Entry {
                view: Some(view),
                node: Some(*id),
                bytes,
                name: app_label(sums, *id),
                context: None,
            }
        }
        Owner::OtherApps => {
            let bytes = other_apps_bytes(sums, &app_owners(sums));
            virtual_entry(view, bytes, o.label().into())
        }
        Owner::MacosAndSystem => {
            let files = owner_scope(o).map_or(0, |s| sums.scope_bytes(&s));
            let d = ctx.disk;
            let bytes = files
                .saturating_add(d.macos_bytes())
                .saturating_add(d.vm)
                .saturating_add(d.unattributed());
            virtual_entry(view, bytes, o.label().into())
        }
        _ => {
            let bytes = owner_scope(o).map_or(0, |s| sums.scope_bytes(&s));
            virtual_entry(view, bytes, o.label().into())
        }
    }
}

/// What owner `o` holds.
pub(crate) fn owner_children(sums: &Sums, o: &Owner, names: Names) -> Children {
    let ctx = sums.ctx;
    match o {
        Owner::App(id) => match app_members(sums, *id).as_slice() {
            &[(node, scope)] => super::list(ctx, &View::Folder { node, scope }, names),
            members => {
                let apps = projected(ctx, &Scope::category(Category::Apps));
                let entries = members
                    .iter()
                    .filter_map(|&(id, scope)| {
                        let bytes = apps.get(ctx.index, id);
                        unit_entry(sums, id, scope, bytes, names)
                    })
                    .collect();
                finish_as(ctx, entries, names)
            }
        },
        Owner::OtherApps => other_apps(sums, names),
        Owner::MacosAndSystem => {
            let views = [
                View::MacOs,
                View::Category(Category::SystemInternals),
                View::SyntheticLeaf(Synthetic::Unattributed),
                // Never assigned by classify; listed so no byte is lost.
                View::Category(Category::MacOS),
                View::Category(Category::Unattributed),
            ];
            finish(ctx, views.iter().map(|v| entry_with(sums, v)).collect())
        }
        _ => match owner_scope(o) {
            Some(scope) => frontier(ctx, &scope, names),
            None => Children::default(),
        },
    }
}

/// The entry of app unit `id` with `bytes` in `scope`: a folder opens in
/// `scope`; the context is the folder it is in. `None` for a node that is
/// gone.
fn unit_entry(sums: &Sums, id: NodeId, scope: Scope, bytes: u64, names: Names) -> Option<Entry> {
    let ctx = sums.ctx;
    let index = ctx.index;
    let node = index.try_node(id).filter(|_| index.is_live(id))?;
    let (name, context) = match names {
        Names::Resolve => (node_name(index, id), shown_path(ctx, NodeId(node.parent))),
        Names::Defer | Names::Unsorted => (String::new(), String::new()),
    };
    Some(Entry {
        view: node.is_dir().then_some(View::Folder { node: id, scope }),
        node: Some(id),
        bytes,
        name,
        context: Some(context),
    })
}

/// The Apps bytes no app owner holds, one entry per unit: each child of an
/// Applications folder or of an app data folder (see [`Containers`]), and
/// each topmost Apps node elsewhere (an `.app` bundle in Downloads). The
/// context is the folder the unit is in.
fn other_apps(sums: &Sums, names: Names) -> Children {
    let ctx = sums.ctx;
    let index = ctx.index;
    let scope = Scope::category(Category::Apps);
    let apps = projected(ctx, &scope);
    let containers = Containers::new(sums);
    let owned: HashSet<NodeId> = app_owners(sums)
        .into_iter()
        .flat_map(|o| o.members.into_iter().map(|(id, _)| id))
        .collect();
    let is_apps = |id: NodeId| {
        index
            .try_node(id)
            .is_some_and(|n| n.category == Category::Apps as u8)
    };
    let mut entries = Vec::new();
    let mut consider = |id: NodeId, bytes: u64| {
        let node = index.node(id);
        if node.has(flags::REMOVED) || node.category != Category::Apps as u8 {
            return;
        }
        let parent = NodeId(node.parent);
        let unit = containers.contains(parent) || !is_apps(parent);
        if unit && !containers.contains(id) && !owned.contains(&id) {
            entries.extend(unit_entry(sums, id, scope, bytes, names));
        }
    };
    // Only nodes holding Apps bytes can be units: every live folder that
    // holds some, and the files (nodes without children) directly in a
    // container or in a folder of another category; a file in an Apps
    // folder is never a unit. Not every node of the index.
    for (folder, bytes) in apps.filled_folders() {
        consider(folder, bytes);
        if containers.contains(folder) || !is_apps(folder) {
            for c in index.children(folder) {
                if index.node(c).first_child == crate::index::NONE {
                    let bytes = apps.get(index, c);
                    if bytes > 0 {
                        consider(c, bytes);
                    }
                }
            }
        }
    }
    finish_as(ctx, entries, names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::groups;
    use crate::lens::testing::*;
    use crate::lens::{children, Lens, View};

    /// Something in every category the scan assigns, plus apps of all sizes.
    fn everything() -> World {
        let mut t = Tree::new();
        t.file("Users/me/Movies/trip.mov", 40 * MB);
        t.file("Users/me/Documents/tax.pdf", 7 * MB);
        t.file("Users/me/Music/a.m4a", 6 * MB);
        t.file("Users/me/Downloads/x.zip", 8 * MB);
        t.file("Users/me/Pictures/shot.png", 2 * MB);
        t.package("Users/me/Pictures/Photos Library.photoslibrary");
        t.file(
            "Users/me/Pictures/Photos Library.photoslibrary/originals/1.heic",
            25 * MB,
        );
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/A/x.o",
            30 * MB,
        );
        t.file(
            "Users/me/Library/Developer/CoreSimulator/Devices/D/data.img",
            12 * MB,
        );
        t.file(
            "Users/me/Library/Containers/com.docker.docker/Data/Docker.raw",
            20 * MB,
        );
        t.file("Users/me/.ollama/models/blobs/sha256-1", 15 * MB);
        t.file("Users/me/.npm/_cacache/a", 4 * MB);
        t.file("Users/me/.rustup/toolchains/stable/lib/x.rlib", 3 * MB);
        t.file("Users/me/code/app/Cargo.toml", MB);
        t.file("Users/me/code/app/target/debug/app", 9 * MB);
        t.file(
            "Users/me/Library/Application Support/MobileSync/Backup/0001/Manifest.db",
            11 * MB,
        );
        t.file("Users/me/Library/Caches/com.example/blob", 5 * MB);
        t.file("Users/me/Library/Messages/Attachments/aa/img.heic", 2 * MB);
        t.file(
            "Users/me/Library/Mobile Documents/com~apple~CloudDocs/a.key",
            3 * MB,
        );
        t.file("Users/me/notes", MB);
        t.file("Users/other/big.bin", 13 * MB);
        t.file("private/var/vm/sleepimage", 3 * MB);
        t.file("private/var/log/system.log", MB);
        t.package("Applications/Big.app");
        t.file("Applications/Big.app/Contents/MacOS/Big", 2 * GB);
        t.package("Applications/Small.app");
        t.file("Applications/Small.app/Contents/MacOS/Small", 100 * MB);
        t.package("Users/me/Applications/Mid.app");
        t.file(
            "Users/me/Applications/Mid.app/Contents/MacOS/Mid",
            1500 * MB,
        );
        t.package("Users/me/Downloads/Stray.app");
        t.file("Users/me/Downloads/Stray.app/Contents/MacOS/Stray", 3 * GB);
        World::new(t.finish())
    }

    /// [`other_apps`] as it was: every node of the index looked at.
    fn other_apps_by_every_node(sums: &Sums) -> Vec<(NodeId, u64)> {
        let ctx = sums.ctx;
        let index = ctx.index;
        let apps = projected(ctx, &Scope::category(Category::Apps));
        let containers = Containers::new(sums);
        let owned: HashSet<NodeId> = app_owners(sums)
            .into_iter()
            .flat_map(|o| o.members.into_iter().map(|(id, _)| id))
            .collect();
        let is_apps = |id: NodeId| {
            index
                .try_node(id)
                .is_some_and(|n| n.category == Category::Apps as u8)
        };
        let mut units = Vec::new();
        for id in index.ids() {
            let node = index.node(id);
            if node.has(flags::REMOVED) || node.category != Category::Apps as u8 {
                continue;
            }
            let unit = containers.contains(NodeId(node.parent)) || !is_apps(NodeId(node.parent));
            if !unit || containers.contains(id) || owned.contains(&id) {
                continue;
            }
            let bytes = apps.get(index, id);
            if bytes > 0 {
                units.push((id, bytes));
            }
        }
        units.sort();
        units
    }

    /// Other apps finds the units by the folders holding Apps bytes: the
    /// same ones as looking at every node, nested units included (an Apps
    /// folder below a folder of another category inside a bundle, an Apps
    /// file loose in Downloads, a removed one left out).
    #[test]
    fn other_apps_finds_the_units_every_node_would() {
        let mut index = everything().index;
        let set = |index: &mut crate::index::Index, path: &str, c: Category| {
            let id = index.find(std::path::Path::new(path)).unwrap();
            index.node_mut(id).category = c as u8;
        };
        set(
            &mut index,
            "/Users/me/Downloads/Stray.app/Contents",
            Category::Documents,
        );
        set(&mut index, "/Users/me/Downloads/x.zip", Category::Apps);
        set(&mut index, "/Users/me/notes", Category::Apps);
        let gone = index.find(std::path::Path::new("/Users/me/notes")).unwrap();
        index.detach_all(&[gone]);
        let w = World::new(index);
        let ctx = w.ctx();
        let sums = Sums::new(&ctx);
        let expect = other_apps_by_every_node(&sums);
        assert!(expect.len() >= 3, "{expect:?}");
        let mut got: Vec<(NodeId, u64)> = other_apps(&sums, Names::Defer)
            .entries
            .iter()
            .map(|e| (e.node.unwrap(), e.bytes))
            .collect();
        got.sort();
        assert_eq!(got, expect);
    }

    fn owners_of(c: &crate::lens::Children) -> Vec<Owner> {
        c.entries
            .iter()
            .map(|e| match &e.view {
                Some(View::Owner(o)) => *o,
                other => panic!("not an owner: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn app_root_owners_cover_everything_once() {
        let w = everything();
        let ctx = w.ctx();
        let by_type = children(&ctx, &View::Root(Lens::Type));
        let by_app = children(&ctx, &View::Root(Lens::App));
        assert_eq!(sum(&by_app), sum(&by_type));
        assert_eq!(sum(&by_app), w.disk.capacity - w.disk.free);

        // Every (category, group) belongs to exactly one fixed owner, except
        // Apps, which the app owners split.
        let fixed = [
            Owner::MacosAndSystem,
            Owner::Docker,
            Owner::Xcode,
            Owner::AiModels,
            Owner::DeveloperTools,
            Owner::YourProjects,
            Owner::Photos,
            Owner::DeviceBackups,
            Owner::Caches,
            Owner::You,
            Owner::EverythingElse,
        ];
        for c in Category::ALL {
            for g in 0..groups::COUNT as u8 {
                let claims = fixed
                    .iter()
                    .filter(|o| owner_scope(o).unwrap().groups[c.index()] & (1 << g) != 0)
                    .count();
                let expect = usize::from(c != Category::Apps);
                assert_eq!(claims, expect, "{c:?} group {g}");
            }
        }
        assert_eq!(owner_scope(&Owner::OtherApps), None);
        assert_eq!(
            owner_scope(&Owner::App(w.id("/Applications/Big.app"))),
            None
        );

        // Each owner's level adds up to its entry.
        for e in &by_app.entries {
            let inside = children(&ctx, e.view.as_ref().unwrap());
            assert_eq!(sum(&inside), e.bytes, "{}", e.name);
        }
        let find = |o: Owner| {
            by_app
                .entries
                .iter()
                .find(|e| e.view == Some(View::Owner(o)))
        };
        let system = find(Owner::MacosAndSystem).expect("macOS and system");
        assert_eq!(system.name, "macOS and system");
        assert_eq!(
            system.bytes,
            w.disk.macos_bytes() + w.disk.vm + w.disk.unattributed() + 4 * MB
        );
        assert_eq!(find(Owner::Xcode).unwrap().bytes, 42 * MB);
        assert_eq!(find(Owner::DeveloperTools).unwrap().bytes, 7 * MB);
        assert_eq!(find(Owner::Photos).unwrap().bytes, 25 * MB);
        assert_eq!(find(Owner::You).unwrap().bytes, 68 * MB);
        assert_eq!(find(Owner::EverythingElse).unwrap().bytes, 14 * MB);
        assert_eq!(find(Owner::YourProjects).unwrap().name, "Your projects");
    }

    #[test]
    fn apps_over_1gb_are_their_own_owner() {
        let w = everything();
        let ctx = w.ctx();
        let root = children(&ctx, &View::Root(Lens::App));
        let (big, mid) = (
            w.id("/Applications/Big.app"),
            w.id("/Users/me/Applications/Mid.app"),
        );
        let owners = owners_of(&root);
        assert!(owners.contains(&Owner::App(big)));
        assert!(owners.contains(&Owner::App(mid)));
        let apps: Vec<_> = owners
            .iter()
            .filter(|o| matches!(o, Owner::App(_)))
            .collect();
        assert_eq!(apps.len(), 2, "only apps of 1 GB or more: {apps:?}");

        let entry = |o: Owner| {
            root.entries
                .iter()
                .find(|e| e.view == Some(View::Owner(o)))
                .unwrap()
        };
        let b = entry(Owner::App(big));
        assert_eq!(
            (b.name.as_str(), b.bytes, b.node),
            ("Big", 2 * GB, Some(big))
        );
        assert_eq!(entry(Owner::App(mid)).name, "Mid");
        // An app owner opens as its folder, every byte.
        assert_eq!(
            children(&ctx, &View::Owner(Owner::App(big))),
            children(
                &ctx,
                &View::Folder {
                    node: big,
                    scope: crate::lens::Scope::all()
                }
            )
        );

        // The rest: small apps, and bundles outside the Applications folders.
        let other = entry(Owner::OtherApps);
        assert_eq!(
            (other.name.as_str(), other.bytes),
            ("Other apps", 3 * GB + 100 * MB)
        );
        let rest = children(&ctx, &View::Owner(Owner::OtherApps));
        assert_eq!(names(&rest), ["Stray.app", "Small.app"]);
        assert_eq!(rest.entries[0].context.as_deref(), Some("~/Downloads"));
        assert_eq!(rest.entries[1].context.as_deref(), Some("/Applications"));
    }

    #[test]
    fn app_data_appears_with_its_app() {
        const SUPPORT: &str = "Users/me/Library/Application Support";
        let mut t = Tree::new();
        t.package("Applications/Claude.app");
        t.file("Applications/Claude.app/Contents/MacOS/Claude", 400 * MB);
        t.file(&format!("{SUPPORT}/Claude/vm/rootfs.img"), 13 * GB);
        // A photo in app data is a photo: it is not the app's.
        t.file(&format!("{SUPPORT}/Claude/shot.jpg"), 5 * MB);
        t.file(
            "Users/me/Library/Containers/com.apple.Safari/Data/x",
            2 * GB,
        );
        t.file(
            "Users/me/Library/Containers/com.apple.Safari.WebApp/Data/x",
            500 * MB,
        );
        t.file(&format!("{SUPPORT}/Zed/x"), 300 * MB);
        t.file("Users/me/Library/Preferences/com.foo.Bar.plist", MB);
        t.package("Applications/Tiny.app");
        t.file("Applications/Tiny.app/Contents/MacOS/Tiny", 10 * MB);
        let w = World::new(t.finish());
        let ctx = w.ctx();
        let by_type = children(&ctx, &View::Root(Lens::Type));
        let root = children(&ctx, &View::Root(Lens::App));
        assert_eq!(sum(&root), sum(&by_type));
        for e in &root.entries {
            let inside = children(&ctx, e.view.as_ref().unwrap());
            assert_eq!(sum(&inside), e.bytes, "{}", e.name);
        }
        let entry = |o: Owner| {
            root.entries
                .iter()
                .find(|e| e.view == Some(View::Owner(o)))
                .unwrap_or_else(|| panic!("no owner {o:?}"))
        };

        // Claude: the bundle and its app data.
        let claude = w.id("/Applications/Claude.app");
        let c = entry(Owner::App(claude));
        assert_eq!(
            (c.name.as_str(), c.bytes, c.node),
            ("Claude", 13 * GB + 400 * MB, Some(claude))
        );
        let inside = children(&ctx, &View::Owner(Owner::App(claude)));
        assert_eq!(names(&inside), ["Claude", "Claude.app"]);
        let contexts: Vec<_> = inside
            .entries
            .iter()
            .map(|e| e.context.as_deref().unwrap_or_default())
            .collect();
        assert_eq!(contexts, ["~/Library/Application Support", "/Applications"]);

        // Safari has no bundle here: its containers are one owner, named
        // after the app.
        let safari = w.id("/Users/me/Library/Containers/com.apple.Safari");
        let s = entry(Owner::App(safari));
        assert_eq!((s.name.as_str(), s.bytes), ("Safari", 2 * GB + 500 * MB));
        let inside = children(&ctx, &View::Owner(Owner::App(safari)));
        assert_eq!(
            names(&inside),
            ["com.apple.Safari", "com.apple.Safari.WebApp"]
        );

        // The rest: one entry per app data folder or file, and small bundles.
        let other = entry(Owner::OtherApps);
        assert_eq!(other.bytes, 300 * MB + 10 * MB + MB);
        let rest = children(&ctx, &View::Owner(Owner::OtherApps));
        assert_eq!(names(&rest), ["Zed", "Tiny.app", "com.foo.Bar.plist"]);
        assert_eq!(
            rest.entries[0].context.as_deref(),
            Some("~/Library/Application Support")
        );
        assert_eq!(
            rest.entries[2].context.as_deref(),
            Some("~/Library/Preferences")
        );
    }

    #[test]
    fn owner_labels_match_the_table() {
        for (o, label) in [
            (Owner::MacosAndSystem, "macOS and system"),
            (Owner::Docker, "Docker"),
            (Owner::Xcode, "Xcode"),
            (Owner::AiModels, "AI models"),
            (Owner::DeveloperTools, "Developer tools"),
            (Owner::YourProjects, "Your projects"),
            (Owner::Photos, "Photos"),
            (Owner::DeviceBackups, "Device backups"),
            (Owner::Caches, "Caches"),
            (Owner::You, "You"),
            (Owner::OtherApps, "Other apps"),
            (Owner::EverythingElse, "Everything else"),
        ] {
            assert_eq!(o.label(), label);
        }
    }

    #[test]
    fn age_root_has_five_buckets_by_file_mtime() {
        const DAY: i64 = 86_400;
        let mut t = Tree::new();
        t.file_at("Users/me/a/new.mov", MB, NOW - 10 * DAY);
        t.file_at("Users/me/a/four.mov", 2 * MB, NOW - 4 * 30 * DAY);
        t.file_at("Users/me/b/nine.pdf", 3 * MB, NOW - 9 * 30 * DAY);
        t.file_at("Users/me/b/year.pdf", 4 * MB, NOW - 18 * 30 * DAY);
        t.file_at("Users/me/c/old.zip", 5 * MB, NOW - 3 * 365 * DAY);
        let w = World::new(t.finish());
        let root = children(&w.ctx(), &View::Root(Lens::Age));
        let got: Vec<(Option<View>, &str, u64)> = root
            .entries
            .iter()
            .map(|e| (e.view.clone(), e.name.as_str(), e.bytes))
            .collect();
        assert_eq!(
            got,
            [
                (Some(View::AgeBucket(4)), "Over 2 years ago", 5 * MB),
                (Some(View::AgeBucket(3)), "1–2 years ago", 4 * MB),
                (Some(View::AgeBucket(2)), "6–12 months ago", 3 * MB),
                (Some(View::AgeBucket(1)), "1–6 months ago", 2 * MB),
                (Some(View::AgeBucket(0)), "Modified this month", MB),
            ]
        );
    }

    #[test]
    fn age_bucket_children_are_categories() {
        const DAY: i64 = 86_400;
        let old = NOW - 3 * 365 * DAY;
        let mut t = Tree::new();
        t.file_at("Users/me/Movies/old.mov", 6 * MB, old);
        t.file_at("Users/me/Movies/new.mov", 9 * MB, NOW);
        t.file_at("Users/me/Docs/old.pdf", 2 * MB, old);
        t.file_at("Users/me/Docs/old2.pdf", MB, old);
        let w = World::new(t.finish());
        let ctx = w.ctx();
        let over2 = children(&ctx, &View::AgeBucket(4));
        assert_eq!(names(&over2), ["Videos", "Documents"]);
        assert_eq!(
            over2.entries[0].view,
            Some(View::AgeCategory(4, Category::Videos))
        );
        assert_eq!(sum(&over2), 9 * MB);
        // Inside: the frontier of that category at that age, never a mix.
        let videos = children(&ctx, &View::AgeCategory(4, Category::Videos));
        assert_eq!(names(&videos), ["old.mov"]);
        assert_eq!(videos.entries[0].context.as_deref(), Some("~/Movies"));
        let docs = children(&ctx, &View::AgeCategory(4, Category::Documents));
        assert_eq!(names(&docs), ["old.pdf", "old2.pdf"]);
        assert!(children(&ctx, &View::AgeCategory(0, Category::Documents))
            .entries
            .is_empty());
    }
}
