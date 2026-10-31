//! The App lens: who the space belongs to.
//!
//! A fixed table maps every (category, group) pair to one [`Owner`], except
//! Apps: each child of `/Applications` or `~/Applications` holding at least
//! [`APP_OWNER_MIN_BYTES`] of Apps bytes is its own [`Owner::App`], and the
//! remaining Apps bytes are [`Owner::OtherApps`]. With the macOS volumes, the
//! swap volume and the unattributed space in [`Owner::MacosAndSystem`], the
//! App root sums to the same total as the Type root.
//!
//! True app sizes (containers, support data, caches) are milestone 3.

use super::{
    entry_with, finish, finish_as, frontier, node_name, projected, shown_path, virtual_entry,
    Children, Entry, Names, Scope, Sums, Synthetic, View, ALL_GROUPS,
};
use crate::classify::{app_name_with_home, groups, normalize_home, Category};
use crate::index::{flags, NodeId};
use std::collections::HashSet;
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
    /// One app (a child of `/Applications` or `~/Applications`) with at least
    /// [`APP_OWNER_MIN_BYTES`] of Apps bytes.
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
/// folder with [`Scope::all`]) and [`Owner::OtherApps`] (it lists the
/// remaining bundles). [`Owner::MacosAndSystem`]'s scope holds only its files;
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
    let mut folders: Vec<NodeId> = paths
        .iter()
        .filter_map(|p| ctx.index.find(Path::new(p)))
        .filter(|&id| ctx.index.is_live(id) && ctx.index.node(id).is_dir())
        .collect();
    folders.dedup();
    folders
}

/// The app owners with their Apps bytes, in folder order.
fn app_owners(sums: &Sums) -> Vec<(NodeId, u64)> {
    let ctx = sums.ctx;
    let apps = projected(ctx, &Scope::category(Category::Apps));
    applications_folders(sums)
        .into_iter()
        .flat_map(|f| ctx.index.children(f))
        .filter_map(|id| {
            let bytes = apps.get(id.index()).copied().unwrap_or(0);
            (bytes >= APP_OWNER_MIN_BYTES).then_some((id, bytes))
        })
        .collect()
}

/// The name of an app owner: the app's name, or the item's name when it is
/// not an `.app` bundle.
fn app_label(sums: &Sums, id: NodeId) -> String {
    let ctx = sums.ctx;
    let path = ctx.index.try_display_path(id).unwrap_or_default();
    match app_name_with_home(&path, normalize_home(ctx.home)) {
        Some(name) => name.to_string(),
        None => node_name(ctx.index, id),
    }
}

/// The Apps bytes no app owner holds.
fn other_apps_bytes(sums: &Sums, owners: &[(NodeId, u64)]) -> u64 {
    let apps = sums.scope_bytes(&Scope::category(Category::Apps));
    owners
        .iter()
        .fold(apps, |rest, (_, b)| rest.saturating_sub(*b))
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
    entries.extend(owners.into_iter().map(|(id, bytes)| Entry {
        view: Some(View::Owner(Owner::App(id))),
        node: Some(id),
        bytes,
        name: app_label(sums, id),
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
            let apps = projected(ctx, &Scope::category(Category::Apps));
            Entry {
                view: Some(view),
                node: Some(*id),
                bytes: if ctx.index.is_live(*id) {
                    apps.get(id.index()).copied().unwrap_or(0)
                } else {
                    0
                },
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
        Owner::App(id) => super::list(
            ctx,
            &View::Folder {
                node: *id,
                scope: Scope::all(),
            },
            names,
        ),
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

/// The Apps bytes no app owner holds, one entry per unit: each child of an
/// Applications folder, and each topmost Apps node elsewhere (an `.app`
/// bundle in Downloads). The context is the folder the unit is in.
fn other_apps(sums: &Sums, names: Names) -> Children {
    let ctx = sums.ctx;
    let index = ctx.index;
    let scope = Scope::category(Category::Apps);
    let apps = projected(ctx, &scope);
    let folders = applications_folders(sums);
    let owned: HashSet<NodeId> = app_owners(sums).into_iter().map(|(id, _)| id).collect();
    let is_apps = |id: NodeId| {
        index
            .try_node(id)
            .is_some_and(|n| n.category == Category::Apps as u8)
    };
    let mut entries = Vec::new();
    for id in index.ids() {
        let node = index.node(id);
        if node.has(flags::REMOVED) || node.category != Category::Apps as u8 {
            continue;
        }
        let parent = NodeId(node.parent);
        let unit = folders.contains(&parent) || !is_apps(parent);
        if !unit || folders.contains(&id) || owned.contains(&id) {
            continue;
        }
        let bytes = apps.get(id.index()).copied().unwrap_or(0);
        if bytes == 0 {
            continue;
        }
        let (name, context) = match names {
            Names::Resolve => (node_name(index, id), shown_path(ctx, parent)),
            Names::Defer | Names::Unsorted => (String::new(), String::new()),
        };
        entries.push(Entry {
            view: node.is_dir().then_some(View::Folder { node: id, scope }),
            node: Some(id),
            bytes,
            name,
            context: Some(context),
        });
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
