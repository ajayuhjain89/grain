//! The App lens: who the space belongs to.
//!
//! A fixed table maps every (category, group) pair to one [`Owner`], except
//! Apps. Apps bytes are split by app, as the Type lens's Apps category splits
//! them ([`super::apps`]): Claude.app with
//! `~/Library/Application Support/Claude`. An app holding at least
//! [`APP_OWNER_MIN_BYTES`] of Apps bytes is its own [`Owner::App`], and the
//! other apps are [`Owner::OtherApps`], which lists them. With the macOS volumes, the
//! swap volume and the unattributed space in [`Owner::MacosAndSystem`], the
//! App root sums to the same total as the Type root.
//!
//! An app's caches are still Caches (milestone 3).

use super::apps::{self, AppSet};
use super::{
    entry_with, finish, finish_as, frontier, node_name, projected, virtual_entry, Children, Entry,
    GroupMask, Names, Scope, Sums, Synthetic, View, ALL_GROUPS,
};
use crate::classify::{groups, Category};
use crate::index::NodeId;
use std::sync::Arc;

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
    /// One app ([`super::apps`]): its bundles and its data, known by its
    /// largest bundle, else its largest folder. In the App lens, an app with
    /// at least [`APP_OWNER_MIN_BYTES`] of Apps bytes; in the Type lens, every
    /// app of the Apps category.
    App(NodeId),
    /// The apps below [`APP_OWNER_MIN_BYTES`].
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
fn bits(gs: &[u8]) -> GroupMask {
    gs.iter().fold(0, |m, &g| m | super::group_bit(g))
}

/// The files an owner holds. `None` for [`Owner::App`] (it lists its parts,
/// see `app_members`) and [`Owner::OtherApps`] (it lists the smaller apps).
/// [`Owner::MacosAndSystem`]'s scope holds only its files;
/// the volumes it also holds are not files.
pub fn owner_scope(o: &Owner) -> Option<Scope> {
    let mut s = Scope::none();
    let mut set = |c: Category, mask: GroupMask| s.groups[c.index()] = mask;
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

/// The apps, and how many of them (the first, as they are largest first)
/// hold [`APP_OWNER_MIN_BYTES`] or more, each its own owner; the rest are
/// Other apps.
fn split_apps(sums: &Sums) -> (Arc<AppSet>, usize) {
    let set = apps::app_set(sums);
    let big = set
        .groups
        .partition_point(|g| g.bytes >= APP_OWNER_MIN_BYTES);
    (set, big)
}

/// The Apps bytes of the apps below [`APP_OWNER_MIN_BYTES`].
fn other_apps_bytes(sums: &Sums) -> u64 {
    let (set, big) = split_apps(sums);
    set.groups[big..]
        .iter()
        .fold(0u64, |s, g| s.saturating_add(g.bytes))
}

/// The units app owner `id` holds, each seen in the Apps scope; `id` alone
/// when it is no app now.
pub(crate) fn app_members(sums: &Sums, id: NodeId) -> Vec<(NodeId, Scope)> {
    let scope = Scope::category(Category::Apps);
    apps::members(sums, id)
        .into_iter()
        .map(|m| (m, scope))
        .collect()
}

/// The units Other apps holds: those of every app below
/// [`APP_OWNER_MIN_BYTES`].
pub(crate) fn other_apps_members(sums: &Sums) -> Vec<NodeId> {
    let (set, big) = split_apps(sums);
    set.groups[big..]
        .iter()
        .flat_map(|g| g.members().map(|(m, _)| m))
        .collect()
}

/// The entries of the App root.
pub(crate) fn app_root(sums: &Sums) -> Vec<Entry> {
    let mut entries: Vec<Entry> = SCOPED.iter().map(|o| owner_entry(sums, o)).collect();
    entries.push(virtual_entry(
        View::Owner(Owner::OtherApps),
        other_apps_bytes(sums),
        Owner::OtherApps.label().into(),
    ));
    let (set, big) = split_apps(sums);
    entries.extend(set.groups[..big].iter().map(apps::app_entry));
    entries
}

/// The entry of owner `o` in the App root (an app's in either lens).
pub(crate) fn owner_entry(sums: &Sums, o: &Owner) -> Entry {
    let ctx = sums.ctx;
    let view = View::Owner(*o);
    match o {
        Owner::App(id) => match apps::app_set(sums).group(*id) {
            Some(g) => apps::app_entry(g),
            // In no app now (changed since): its node's Apps bytes, and no
            // item: what was shown as an app is never offered as a folder
            // to trash (final review 2, M3; the engine reports the level
            // gone).
            None => {
                let bytes = if ctx.index.is_live(*id) {
                    projected(ctx, &Scope::category(Category::Apps)).get(ctx.index, *id)
                } else {
                    0
                };
                Entry {
                    view: Some(view),
                    node: None,
                    bytes,
                    name: node_name(ctx.index, *id),
                    context: None,
                }
            }
        },
        Owner::OtherApps => virtual_entry(view, other_apps_bytes(sums), o.label().into()),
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
        Owner::App(id) => apps::app_children(sums, *id, names),
        Owner::OtherApps => {
            let (set, big) = split_apps(sums);
            let entries = set.groups[big..].iter().map(apps::app_entry).collect();
            finish_as(ctx, entries, names)
        }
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
                    .filter(|o| {
                        owner_scope(o).unwrap().groups[c.index()] & crate::lens::group_bit(g) != 0
                    })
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
        // Stray.app in Downloads is an app too.
        assert!(owners.contains(&Owner::App(w.id("/Users/me/Downloads/Stray.app"))));
        assert_eq!(apps.len(), 3, "only apps of 1 GB or more: {apps:?}");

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
        // An app that is one bundle opens as its folder, its Apps bytes.
        assert_eq!(
            children(&ctx, &View::Owner(Owner::App(big))),
            children(
                &ctx,
                &View::Folder {
                    node: big,
                    scope: Scope::category(Category::Apps)
                }
            )
        );

        // The rest: the apps below 1 GB, one entry each.
        let other = entry(Owner::OtherApps);
        assert_eq!((other.name.as_str(), other.bytes), ("Other apps", 100 * MB));
        let rest = children(&ctx, &View::Owner(Owner::OtherApps));
        assert_eq!(names(&rest), ["Small"]);
        assert_eq!(
            rest.entries[0].view,
            Some(View::Owner(Owner::App(w.id("/Applications/Small.app"))))
        );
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
            // Two units: a level, not one item.
            ("Claude", 13 * GB + 400 * MB, None)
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

        // The rest: one entry per smaller app, named after the app.
        let other = entry(Owner::OtherApps);
        assert_eq!(other.bytes, 300 * MB + 10 * MB + MB);
        let rest = children(&ctx, &View::Owner(Owner::OtherApps));
        assert_eq!(names(&rest), ["Zed", "Tiny", "Bar"]);
        // One unit each: an item, opening as its folder.
        let zed = w.id("/Users/me/Library/Application Support/Zed");
        assert_eq!(rest.entries[0].node, Some(zed));
        let inside = children(&ctx, rest.entries[0].view.as_ref().unwrap());
        assert_eq!(names(&inside), ["x"]);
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
