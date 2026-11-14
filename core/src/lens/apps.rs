//! The apps of the Apps category: who each Apps byte belongs to, the same
//! for the Type lens (the Apps category lists one block per app) and the
//! App lens (an app of [`super::owners::APP_OWNER_MIN_BYTES`] or more is its
//! own owner, the rest is Other apps).
//!
//! **Units.** Apps bytes are cut into units: each child of an Applications
//! folder (`/Applications`, `~/Applications`, and a plain folder in them
//! holding apps, like `Utilities`), each child of an app data folder
//! (`~/Library/Application Support/<X>`, `~/Library/Containers/<X>`, ...,
//! see [`crate::classify`]), each area of `~/Library` that is app data
//! (`~/Library/Safari`), and each topmost Apps node anywhere else (an `.app`
//! bundle in Downloads). Units never overlap and hold every Apps byte.
//!
//! **Apps.** Each unit belongs to one app:
//!
//! - a top-level `.app` bundle is its own app, known by its bundle id
//!   ([`crate::index::BundleInfo`], read from its Info.plist at scan time)
//!   and named after its file; Apple's own bundles in macOS's places
//!   (`/Library/Apple/.../XProtect.app`) are macOS services;
//! - app data named like a bundle id (`com.apple.Safari.WebApp`,
//!   `6N38VWS5BX.ru.keepcoder.Telegram`, `group.com.docker`), after dropping
//!   a team id, a `group.` prefix and a file suffix, belongs to the installed
//!   app with the longest bundle id that is a prefix of it, or whose bundle
//!   id it is the only prefix of (not below `com.apple.`, where a Safari web
//!   app would take Safari's data); else Apple's apps by a short table, else
//!   macOS services for any other `com.apple.*`;
//! - other app data (and the bundle-id-like names no installed app has)
//!   matches an installed app by name, ignoring case and punctuation (the
//!   bundle's file name, `CFBundleName` or `CFBundleDisplayName`: `Code` is
//!   Visual Studio Code's), then the last part of one installed app's bundle
//!   id (`Codex` is ChatGPT's, `com.openai.codex`), then a short alias table
//!   for known mismatches
//!   (`BraveSoftware` is Brave Browser), then Apple's apps and macOS's own
//!   folders by name;
//! - what is left keeps its own name (an app that is no longer installed,
//!   a command line tool), and units of the same name are one app.
//!
//! An app is its bundles and its data, its size their Apps bytes. It is known
//! by one node ([`AppGroup::id`]): its largest bundle, else its largest
//! folder, else its largest unit.

use super::{
    finish_as, node_name, projected, shown_path, virtual_entry, Children, Entry, Names, Owner,
    Scope, Sums, View,
};
use crate::classify::{
    app_data_folders, ends_with_ci, normalize_home, readable_app_name, Category,
};
use crate::index::{flags, Index, NodeId, NONE};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// The name of the level holding an app's data beside its bundle.
pub const APP_DATA_LABEL: &str = "App data";

/// The name of the app holding macOS's own app data.
pub const MACOS_SERVICES: &str = "macOS services";

/// One app: its bundles and its data, with their Apps bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppGroup {
    /// What the app is known by (see the module docs).
    pub(crate) id: NodeId,
    pub(crate) name: String,
    /// Apps bytes of every unit.
    pub(crate) bytes: u64,
    /// Top-level `.app` bundles, largest first.
    pub(crate) bundles: Vec<(NodeId, u64)>,
    /// Every other unit, largest first.
    pub(crate) data: Vec<(NodeId, u64)>,
    /// One of its bundles is in an Applications folder: it is installed.
    pub(crate) in_applications: bool,
}

impl AppGroup {
    /// Bundles first, then data.
    pub(crate) fn members(&self) -> impl Iterator<Item = (NodeId, u64)> + '_ {
        self.bundles.iter().chain(&self.data).copied()
    }

    /// The only unit, when there is one.
    pub(crate) fn single(&self) -> Option<NodeId> {
        let mut m = self.members();
        match (m.next(), m.next()) {
            (Some((id, _)), None) => Some(id),
            _ => None,
        }
    }

    /// Its data is a level of its own: it has a bundle and more than one
    /// data unit. (One data unit is listed beside the bundle as it is.)
    pub(crate) fn data_level(&self) -> bool {
        !self.bundles.is_empty() && self.data.len() > 1
    }

    pub(crate) fn data_bytes(&self) -> u64 {
        self.data.iter().fold(0u64, |s, m| s.saturating_add(m.1))
    }
}

/// Every app of an index, largest first, and which unit is whose.
#[derive(Debug, Default)]
pub(crate) struct AppSet {
    pub(crate) groups: Vec<AppGroup>,
    /// Group index by [`AppGroup::id`].
    by_id: HashMap<NodeId, usize>,
    /// Group index by unit.
    unit_of: HashMap<NodeId, usize>,
}

impl AppSet {
    /// The app known by `id`, or, when the app is known by another unit
    /// now (its largest folder changed after a trash), the app unit `id`
    /// belongs to: an open level or the inspector keep showing the app,
    /// never `id`'s folder alone (final review 2, M3). `None` when `id` is
    /// in no app now.
    pub(crate) fn group(&self, id: NodeId) -> Option<&AppGroup> {
        self.by_id
            .get(&id)
            .or_else(|| self.unit_of.get(&id))
            .map(|&g| &self.groups[g])
    }

    /// The unit holding `node` (itself or its nearest ancestor that is a
    /// unit) and its app.
    pub(crate) fn unit_holding(&self, index: &Index, node: NodeId) -> Option<(NodeId, &AppGroup)> {
        let mut at = node;
        for _ in 0..index.len() {
            if let Some(&g) = self.unit_of.get(&at) {
                return Some((at, &self.groups[g]));
            }
            let parent = index.try_node(at)?.parent;
            if parent == NONE {
                return None;
            }
            at = NodeId(parent);
        }
        None
    }
}

/// Whether `id` names an app now (it is one's key or one of its units):
/// an `Owner::App(id)` level that is not is gone.
pub fn is_app(ctx: &super::LensCtx, id: NodeId) -> bool {
    app_set(&Sums::new(ctx)).group(id).is_some()
}

/// The apps of `sums`' index, cached per index.
pub(crate) fn app_set(sums: &Sums) -> Arc<AppSet> {
    sums.ctx.cache.app_set_or(|| find_apps(sums))
}

/// Where units are: the folders whose children are units.
struct Containers {
    /// The Applications folders, and a plain folder in one that holds `.app`
    /// bundles: their children are bundles (or loose items).
    applications: HashSet<NodeId>,
    /// The app data folders: their children are app data.
    app_data: HashSet<NodeId>,
    /// `~/Library`: its children are areas.
    library: Option<NodeId>,
}

impl Containers {
    fn new(sums: &Sums) -> Containers {
        let ctx = sums.ctx;
        let index = ctx.index;
        let home = normalize_home(ctx.home);
        let find = |p: &str| {
            index
                .find(Path::new(p))
                .filter(|&id| index.is_live(id) && index.node(id).is_dir())
        };
        let mut applications: HashSet<NodeId> = HashSet::new();
        let mut paths = vec!["/Applications".to_string()];
        paths.extend(home.map(|h| format!("{h}/Applications")));
        for top in paths.iter().filter_map(|p| find(p)) {
            applications.insert(top);
            // `Utilities`, a vendor folder: a plain folder holding apps.
            for c in index.children(top) {
                let n = index.node(c);
                if n.is_dir()
                    && !n.has(flags::PACKAGE)
                    && index.children(c).any(|cc| is_top_level_app(index, cc))
                {
                    applications.insert(c);
                }
            }
        }
        let app_data = app_data_folders(home)
            .iter()
            .filter_map(|p| find(p))
            .collect();
        let library = home.and_then(|h| find(&format!("{h}/Library")));
        Containers {
            applications,
            app_data,
            library,
        }
    }

    fn contains(&self, id: NodeId) -> bool {
        self.applications.contains(&id) || self.app_data.contains(&id) || self.library == Some(id)
    }
}

/// `id` is a live `.app` package folder not inside another package.
pub(crate) fn is_top_level_app(index: &Index, id: NodeId) -> bool {
    index.try_node(id).is_some_and(|n| {
        n.is_dir()
            && n.has(flags::PACKAGE)
            && n.flags & (flags::IN_PACKAGE | flags::REMOVED) == 0
            && ends_with_ci(index.name(id), b".app")
    })
}

/// What a unit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A top-level `.app` bundle; `true` in an Applications folder.
    Bundle(bool),
    /// Anything else.
    Data,
}

/// Every unit with its Apps bytes (see the module docs), by the folders
/// holding Apps bytes: every live folder that holds some, and the files
/// directly in a container or in a folder of another category. A file in an
/// Apps folder is never a unit. Not every node of the index.
fn units(sums: &Sums, containers: &Containers) -> Vec<(NodeId, u64)> {
    let ctx = sums.ctx;
    let index = ctx.index;
    let apps = projected(ctx, &Scope::category(Category::Apps));
    let is_apps = |id: NodeId| {
        index
            .try_node(id)
            .is_some_and(|n| n.category == Category::Apps as u8)
    };
    let mut out = Vec::new();
    let mut consider = |id: NodeId, bytes: u64| {
        let node = index.node(id);
        if node.has(flags::REMOVED) || node.category != Category::Apps as u8 {
            return;
        }
        let parent = NodeId(node.parent);
        let unit = containers.contains(parent) || !is_apps(parent);
        if unit && !containers.contains(id) {
            out.push((id, bytes));
        }
    };
    for (folder, bytes) in apps.filled_folders() {
        consider(folder, bytes);
        if containers.contains(folder) || !is_apps(folder) {
            for c in index.children(folder) {
                if index.node(c).first_child == NONE {
                    let bytes = apps.get(index, c);
                    if bytes > 0 {
                        consider(c, bytes);
                    }
                }
            }
        }
    }
    out
}

/// Which app a unit belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    /// An installed bundle, by lower-case bundle id, or `n:` and its
    /// normalized file name when it has none.
    Bundle(String),
    /// One of Apple's apps from [`APPLE_APPS`], by name.
    Apple(&'static str),
    /// macOS services.
    Services,
    /// Anything else, by normalized name.
    Named(String),
}

/// Lower case, letters and digits only: `Visual Studio Code` and
/// `visual-studio-code` are both `visualstudiocode`.
fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Apple's apps whose data is commonly on the Data volume while the app is
/// on the System volume (the scan never sees the bundle): bundle id below
/// `com.apple.` (lower case) and name. A prefix at a dot boundary matches.
const APPLE_APPS: &[(&str, &str)] = &[
    ("safari", "Safari"),
    ("mail", "Mail"),
    ("notes", "Notes"),
    ("photos", "Photos"),
    ("ichat", "Messages"),
    ("mobilesms", "Messages"),
    ("music", "Music"),
    ("tv", "TV"),
    ("podcasts", "Podcasts"),
    ("ibooksx", "Books"),
    ("maps", "Maps"),
    ("ical", "Calendar"),
    ("calendar", "Calendar"),
    ("reminders", "Reminders"),
    ("facetime", "FaceTime"),
    ("preview", "Preview"),
    ("textedit", "TextEdit"),
    ("news", "News"),
    ("stocks", "Stocks"),
    ("weather", "Weather"),
    ("freeform", "Freeform"),
    ("shortcuts", "Shortcuts"),
    ("addressbook", "Contacts"),
    ("contacts", "Contacts"),
    ("home", "Home"),
    ("voicememos", "Voice Memos"),
    ("passwords", "Passwords"),
    ("appstore", "App Store"),
    ("calculator", "Calculator"),
    ("clock", "Clock"),
    ("quicktimeplayerx", "QuickTime Player"),
    ("terminal", "Terminal"),
    ("finder", "Finder"),
    ("systempreferences", "System Settings"),
    ("journal", "Journal"),
    ("iwork.keynote", "Keynote"),
    ("iwork.pages", "Pages"),
    ("iwork.numbers", "Numbers"),
    ("garageband10", "GarageBand"),
    ("imovieapp", "iMovie"),
];

/// Folder names (normalized) of Apple's apps' data, beside their names in
/// [`APPLE_APPS`]: `~/Library/HomeKit` is Home's.
const APPLE_FOLDERS: &[(&str, &str)] = &[
    ("homekit", "Home"),
    ("calendars", "Calendar"),
    ("addressbook", "Contacts"),
    ("voicememos", "Voice Memos"),
];

/// Folder names (normalized) of macOS's own data in the app data folders
/// and `~/Library`.
const MACOS_FOLDERS: &[&str] = &[
    "daemoncontainers",
    "intelligenceplatform",
    "trial",
    "suggestions",
    "personalizationportrait",
    "biome",
    "keychains",
    "statuskit",
    "accessibility",
    "keyboardservices",
    "mediaanalysis",
    "applemediaservices",
    "knowledge",
    "clouddocs",
    "fileprovider",
    "differentialprivacy",
    "callhistorydb",
    "callhistorytransactions",
    "apple",
    "crashreporter",
    "dock",
    "finance",
    "assistant",
    "assistants",
    "coreduet",
    "icdd",
    "locationaccessstored",
    "networkserviced",
    "homeenergyd",
    "syncservices",
    "quicklook",
    "animoji",
    "identityservices",
    "familycircle",
    "accounts",
    "languagemodeling",
    "spelling",
    "passes",
    "sharing",
    "frontboard",
    "containermanager",
    "cookies",
    "applicationscripts",
    "voicetrigger",
    "speech",
    "translation",
    "usernotifications",
    "notificationcenter",
    "siri",
    "screentime",
    "autosaveinformation",
];

/// Folder names (normalized) whose app's bundle id differs from them: the
/// installed app with a bundle id equal to the target, or below it for a
/// target ending in `.`.
const ALIASES: &[(&str, &str)] = &[
    ("code", "com.microsoft.vscode"),
    ("codeinsiders", "com.microsoft.vscodeinsiders"),
    ("bravesoftware", "com.brave.browser"),
    ("google", "com.google.chrome"),
    ("mathworks", "com.mathworks."),
    ("mozilla", "org.mozilla.firefox"),
    ("dockerdesktop", "com.docker.docker"),
    ("torbrowserdata", "org.torproject.torbrowser"),
    ("telegramdesktop", "org.telegram.desktop"),
    ("obsstudio", "com.obsproject.obs-studio"),
];

/// Last parts of bundle ids too generic to say which app a folder of that
/// name is (`com.foo.app`, `com.bar.helper`): a data folder named `App` or
/// `Helper` doesn't join them (final review 2, M4).
const GENERIC_LAST_PARTS: &[&str] = &[
    "app", "mac", "macos", "osx", "desktop", "client", "helper", "agent", "daemon", "service",
    "launcher", "main", "beta", "free", "pro", "lite", "plus", "full", "core", "ui",
];

/// Whether a normalized bundle id last part names an app well enough to
/// match a data folder by: four characters or more, and not generic.
fn is_telling_last_part(last: &str) -> bool {
    last.chars().count() >= 4 && !GENERIC_LAST_PARTS.contains(&last)
}

/// The installed apps, for matching data to them.
#[derive(Default)]
struct Installed {
    /// Lower-case bundle id → key.
    by_id: HashMap<String, Key>,
    /// Every dot prefix of two or more components of a bundle id → its key,
    /// `None` when several apps share it.
    by_id_prefix: HashMap<String, Option<Key>>,
    /// Normalized names → key; the largest app wins a tie.
    by_name: HashMap<String, Key>,
    /// The normalized last part of a bundle id (`com.openai.codex`: `codex`)
    /// → its key, `None` when several apps share it. Asked after the names.
    by_id_last: HashMap<String, Option<Key>>,
}

impl Installed {
    fn add(&mut self, key: &Key, id: &str, names: &[&str]) {
        if !id.is_empty() {
            let id = id.to_lowercase();
            let comps: Vec<&str> = id.split('.').collect();
            for n in 2..comps.len() {
                let prefix = comps[..n].join(".");
                self.by_id_prefix
                    .entry(prefix)
                    .and_modify(|k| {
                        if k.as_ref() != Some(key) {
                            *k = None;
                        }
                    })
                    .or_insert_with(|| Some(key.clone()));
            }
            let last = normalize(comps[comps.len() - 1]);
            if comps.len() >= 2 && is_telling_last_part(&last) {
                self.by_id_last
                    .entry(last)
                    .and_modify(|k| {
                        if k.as_ref() != Some(key) {
                            *k = None;
                        }
                    })
                    .or_insert_with(|| Some(key.clone()));
            }
            self.by_id.entry(id).or_insert_with(|| key.clone());
        }
        for name in names {
            let n = normalize(name);
            if !n.is_empty() {
                self.by_name.entry(n).or_insert_with(|| key.clone());
            }
        }
    }

    /// The installed app whose bundle id is `id` or the longest one that is
    /// a prefix of it at a dot; else the only one `id` is a prefix of,
    /// except below `com.apple.`: a Safari web app
    /// (`com.apple.Safari.WebApp.<uuid>`) is not Safari, whose data is
    /// matched by [`APPLE_APPS`] instead.
    fn by_bundle_id(&self, id: &str) -> Option<Key> {
        let mut prefix = id;
        loop {
            if let Some(k) = self.by_id.get(prefix) {
                return Some(k.clone());
            }
            match prefix.rfind('.') {
                Some(dot) => prefix = &prefix[..dot],
                None => break,
            }
        }
        if id.starts_with("com.apple.") {
            return None;
        }
        self.by_id_prefix.get(id).cloned().flatten()
    }

    /// The installed app an alias `target` names.
    fn by_alias(&self, target: &str) -> Option<Key> {
        let below = target.ends_with('.');
        self.by_id
            .iter()
            .filter(|(id, _)| {
                if below {
                    id.starts_with(target)
                } else {
                    *id == target
                        || id
                            .strip_prefix(target)
                            .is_some_and(|rest| rest.starts_with('.'))
                }
            })
            .min_by_key(|(id, _)| id.len())
            .map(|(_, k)| k.clone())
    }
}

/// `raw` without a file suffix (`.plist`), a team id (`6N38VWS5BX.`) and a
/// `group.` or `groups.` prefix.
fn bare_name(raw: &str) -> &str {
    let mut name = raw;
    for suffix in [".plist", ".savedState", ".binarycookies"] {
        if let Some(stem) = name.strip_suffix(suffix).filter(|s| !s.is_empty()) {
            name = stem;
            break;
        }
    }
    if let Some((first, rest)) = name.split_once('.') {
        let team_id = first.len() == 10
            && first
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if team_id && !rest.is_empty() {
            name = rest;
        }
    }
    for prefix in ["group.", "groups."] {
        if let Some(rest) = name.strip_prefix(prefix).filter(|r| r.contains('.')) {
            name = rest;
            break;
        }
    }
    name
}

/// `name` looks like a bundle id: two or more dot-separated components, the
/// first 2 to 6 lower-case letters (`com`, `net`, `dev`).
fn is_bundle_id_like(name: &str) -> bool {
    let Some((first, rest)) = name.split_once('.') else {
        return false;
    };
    rest.split('.').all(|c| !c.is_empty())
        && (2..=6).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_lowercase())
}

/// The Apple app whose name or data folder is `plain` (normalized):
/// [`APPLE_APPS`]' names, then [`APPLE_FOLDERS`].
fn apple_by_name(plain: &str) -> Option<&'static str> {
    static TABLE: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let mut t = HashMap::new();
            let names = APPLE_APPS.iter().map(|&(_, name)| (normalize(name), name));
            let folders = APPLE_FOLDERS.iter().map(|&(f, name)| (f.to_string(), name));
            for (k, name) in names.chain(folders) {
                t.entry(k).or_insert(name);
            }
            t
        })
        .get(plain)
        .copied()
}

/// The Apple app (from [`APPLE_APPS`]) of a lower-case bundle id below
/// `com.apple.`.
fn apple_app(id: &str) -> Option<&'static str> {
    let below = id.strip_prefix("com.apple.")?;
    APPLE_APPS
        .iter()
        .filter(|(k, _)| {
            below == *k
                || below
                    .strip_prefix(k)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
        .max_by_key(|(k, _)| k.len())
        .map(|&(_, name)| name)
}

/// The app a unit that is not a bundle belongs to, by its name `raw`.
fn data_key(raw: &str, installed: &Installed) -> Key {
    let bare = bare_name(raw);
    let lower = bare.to_lowercase();
    if is_bundle_id_like(bare) {
        if let Some(k) = installed.by_bundle_id(&lower) {
            return k;
        }
        if lower.starts_with("com.apple.") {
            return match apple_app(&lower) {
                Some(name) => Key::Apple(name),
                None => Key::Services,
            };
        }
    }
    let readable = normalize(readable_app_name(raw));
    let plain = normalize(bare);
    // A bundle-id-like name's last part (`group.com.docker`: `docker`).
    let last = if is_bundle_id_like(bare) {
        normalize(bare.rsplit('.').next().unwrap_or_default())
    } else {
        String::new()
    };
    for n in [&plain, &readable, &last] {
        if let Some(k) = installed.by_name.get(n.as_str()) {
            return k.clone();
        }
    }
    // `Codex` is ChatGPT's (`com.openai.codex`).
    if let Some(k) = installed.by_id_last.get(plain.as_str()).cloned().flatten() {
        return k;
    }
    if let Some(k) = ALIASES
        .iter()
        .find(|(alias, _)| *alias == plain)
        .and_then(|(_, target)| installed.by_alias(target))
    {
        return k;
    }
    if let Some(name) = apple_by_name(&plain) {
        return Key::Apple(name);
    }
    if MACOS_FOLDERS.contains(&plain.as_str()) {
        return Key::Services;
    }
    Key::Named(readable)
}

/// Whether app data named `raw` (`com.apple.Safari`, `MobileSync`,
/// `CrashReporter`) is macOS's or one of Apple's built-in apps' by name
/// alone, with no installed app to match: never a deleted app's leftover.
pub(crate) fn is_macos_data(raw: &str) -> bool {
    matches!(
        data_key(raw, &Installed::default()),
        Key::Apple(_) | Key::Services
    )
}

/// Whether bundle `id` is in one of macOS's own places (`/System`,
/// `/Library`, `/usr`): an Apple bundle there is macOS's (XProtect in
/// `/Library/Apple`, scanner and printer helpers in `/Library/Image Capture`
/// and `/Library/Printers`), while one anywhere else (`Xcode.app` in
/// Downloads) is a user's download, an app of its own. `/Applications` is
/// handled before this is asked.
fn in_system_place(index: &Index, id: NodeId) -> bool {
    let path = index.display_path(id);
    ["/System/", "/Library/", "/usr/"]
        .iter()
        .any(|p| path.starts_with(p))
}

/// The key and name of a bundle unit, and whether it is installed.
fn bundle_key(index: &Index, id: NodeId, in_applications: bool) -> (Key, String) {
    let file = node_name(index, id);
    let stem = file
        .get(..file.len().saturating_sub(".app".len()))
        .unwrap_or(&file)
        .to_string();
    let info = index.bundle(id);
    let bundle_id = info.map(|b| b.id.to_lowercase()).unwrap_or_default();
    if !in_applications && bundle_id.starts_with("com.apple.") && in_system_place(index, id) {
        return (Key::Services, MACOS_SERVICES.into());
    }
    let key = if bundle_id.is_empty() {
        Key::Bundle(format!("n:{}", normalize(&stem)))
    } else {
        Key::Bundle(bundle_id)
    };
    (key, stem)
}

/// Find every app (see the module docs).
fn find_apps(sums: &Sums) -> AppSet {
    let ctx = sums.ctx;
    let index = ctx.index;
    let containers = Containers::new(sums);
    let mut units = units(sums, &containers);
    // Largest first: the largest unit names an app and wins name ties.
    units.sort_by_key(|&(id, bytes)| (Reverse(bytes), id));
    let kind = |id: NodeId| {
        if is_top_level_app(index, id) {
            let parent = NodeId(index.node(id).parent);
            Kind::Bundle(containers.applications.contains(&parent))
        } else {
            Kind::Data
        }
    };

    // Bundles first: they are what data is matched to.
    let mut installed = Installed::default();
    let mut keyed: Vec<(NodeId, u64, Key, String, Kind)> = Vec::with_capacity(units.len());
    for &(id, bytes) in &units {
        if let k @ Kind::Bundle(in_apps) = kind(id) {
            let (key, name) = bundle_key(index, id, in_apps);
            if matches!(key, Key::Bundle(_)) {
                let info = index.bundle(id);
                let names = [
                    name.as_str(),
                    info.map_or("", |b| b.name.as_str()),
                    info.map_or("", |b| b.display_name.as_str()),
                ];
                installed.add(&key, info.map_or("", |b| b.id.as_str()), &names);
            }
            keyed.push((id, bytes, key, name, k));
        }
    }
    for &(id, bytes) in &units {
        if kind(id) == Kind::Data {
            let raw = node_name(index, id);
            let key = data_key(&raw, &installed);
            let name = match &key {
                Key::Apple(name) => (*name).to_string(),
                Key::Services => MACOS_SERVICES.into(),
                _ => readable_app_name(&raw).to_string(),
            };
            keyed.push((id, bytes, key, name, Kind::Data));
        }
    }

    let mut groups: Vec<AppGroup> = Vec::new();
    let mut slot_of: HashMap<Key, usize> = HashMap::new();
    for (id, bytes, key, name, k) in keyed {
        let slot = *slot_of.entry(key).or_insert_with(|| {
            groups.push(AppGroup {
                id,
                name: name.clone(),
                bytes: 0,
                bundles: Vec::new(),
                data: Vec::new(),
                in_applications: false,
            });
            groups.len() - 1
        });
        let g = &mut groups[slot];
        g.bytes = g.bytes.saturating_add(bytes);
        match k {
            Kind::Bundle(in_apps) => {
                g.in_applications |= in_apps;
                // The first bundle (the largest) names an app with data.
                if g.bundles.is_empty() {
                    g.name = name;
                }
                g.bundles.push((id, bytes));
            }
            Kind::Data => g.data.push((id, bytes)),
        }
    }
    for g in &mut groups {
        let by_size = |v: &mut Vec<(NodeId, u64)>| v.sort_by_key(|&(id, b)| (Reverse(b), id));
        by_size(&mut g.bundles);
        by_size(&mut g.data);
        let folder = g
            .data
            .iter()
            .find(|&&(id, _)| index.node(id).is_dir())
            .copied();
        g.id = g
            .bundles
            .first()
            .copied()
            .or(folder)
            .or_else(|| g.data.first().copied())
            .map_or(g.id, |(id, _)| id);
    }
    groups.sort_by(|a, b| {
        Reverse(a.bytes)
            .cmp(&Reverse(b.bytes))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut set = AppSet {
        groups,
        ..AppSet::default()
    };
    for (g, group) in set.groups.iter().enumerate() {
        set.by_id.insert(group.id, g);
        for (m, _) in group.members() {
            set.unit_of.insert(m, g);
        }
    }
    set
}

/// An installed app: a bundle in an Applications folder, and the data the
/// App lens gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    /// Its top-level `.app` bundles, largest first (wherever they are).
    pub bundles: Vec<NodeId>,
    /// Every other unit it holds: its folders in the app data folders and
    /// `~/Library` areas, largest first.
    pub data: Vec<NodeId>,
}

/// Every app with a bundle in an Applications folder, largest first, for
/// the unused-apps rule. macOS services and apps whose bundle the scan
/// didn't see (Apple's apps on the System volume) are not in it.
pub fn installed(ctx: &super::LensCtx) -> Vec<InstalledApp> {
    let set = app_set(&Sums::new(ctx));
    set.groups
        .iter()
        .filter(|g| g.in_applications)
        .map(|g| InstalledApp {
            name: g.name.clone(),
            bundles: g.bundles.iter().map(|&(id, _)| id).collect(),
            data: g.data.iter().map(|&(id, _)| id).collect(),
        })
        .collect()
}

/// The view `view` is now: an app level ([`Owner::App`], [`View::AppData`])
/// opened by a unit its app is no longer known by becomes the app's current
/// level, so one app never has two levels. Anything else is unchanged.
pub(crate) fn canonical(sums: &Sums, view: &View) -> View {
    let current = |id: NodeId| app_set(sums).group(id).map_or(id, |g| g.id);
    match view {
        View::Owner(Owner::App(id)) => View::Owner(Owner::App(current(*id))),
        View::AppData(id) => View::AppData(current(*id)),
        other => other.clone(),
    }
}

/// The entry of app `g`: it opens as [`Owner::App`]; it is an item (has a
/// node) only when it is one unit.
pub(crate) fn app_entry(g: &AppGroup) -> Entry {
    Entry {
        view: Some(View::Owner(Owner::App(g.id))),
        node: g.single(),
        bytes: g.bytes,
        name: g.name.clone(),
        context: None,
    }
}

/// The Apps category: one entry per app.
pub(crate) fn category_children(sums: &Sums, names: Names) -> Children {
    let set = app_set(sums);
    let entries = set.groups.iter().map(app_entry).collect();
    finish_as(sums.ctx, entries, names)
}

/// The entry of unit `id` with `bytes`: a folder opens in the Apps scope;
/// the context is the folder it is in. `None` for a node that is gone.
pub(crate) fn unit_entry(sums: &Sums, id: NodeId, bytes: u64, names: Names) -> Option<Entry> {
    let ctx = sums.ctx;
    let index = ctx.index;
    let node = index.try_node(id).filter(|_| index.is_live(id))?;
    let (name, context) = match names {
        Names::Resolve => (node_name(index, id), shown_path(ctx, NodeId(node.parent))),
        Names::Defer | Names::Unsorted => (String::new(), String::new()),
    };
    Some(Entry {
        view: node.is_dir().then_some(View::Folder {
            node: id,
            scope: Scope::category(Category::Apps),
        }),
        node: Some(id),
        bytes,
        name,
        context: Some(context),
    })
}

/// What app `id` holds: one unit's own level; else its bundles and its data
/// (an [`APP_DATA_LABEL`] level when [`AppGroup::data_level`]). An `id` that
/// is no app now shows its node's Apps bytes.
pub(crate) fn app_children(sums: &Sums, id: NodeId, names: Names) -> Children {
    let ctx = sums.ctx;
    let apps = Scope::category(Category::Apps);
    let set = app_set(sums);
    let Some(g) = set.group(id) else {
        return super::list(
            ctx,
            &View::Folder {
                node: id,
                scope: apps,
            },
            names,
        );
    };
    if let Some(only) = g.single() {
        return super::list(
            ctx,
            &View::Folder {
                node: only,
                scope: apps,
            },
            names,
        );
    }
    let mut entries: Vec<Entry> = Vec::new();
    if g.data_level() {
        entries.extend(
            g.bundles
                .iter()
                .filter_map(|&(m, b)| unit_entry(sums, m, b, names)),
        );
        entries.push(virtual_entry(
            View::AppData(g.id),
            g.data_bytes(),
            APP_DATA_LABEL.into(),
        ));
    } else {
        entries.extend(
            g.members()
                .filter_map(|(m, b)| unit_entry(sums, m, b, names)),
        );
    }
    finish_as(ctx, entries, names)
}

/// The data of app `id` ([`View::AppData`]).
pub(crate) fn data_children(sums: &Sums, id: NodeId, names: Names) -> Children {
    let set = app_set(sums);
    let entries = set
        .group(id)
        .map(|g| {
            g.data
                .iter()
                .filter_map(|&(m, b)| unit_entry(sums, m, b, names))
                .collect()
        })
        .unwrap_or_default();
    finish_as(sums.ctx, entries, names)
}

/// The entry of [`View::AppData`] `id`.
pub(crate) fn data_entry(sums: &Sums, id: NodeId) -> Entry {
    let bytes = app_set(sums).group(id).map_or(0, AppGroup::data_bytes);
    virtual_entry(View::AppData(id), bytes, APP_DATA_LABEL.into())
}

/// The units app `id` holds, each to be seen in the Apps scope; `id` alone
/// when it is no app now.
pub(crate) fn members(sums: &Sums, id: NodeId) -> Vec<NodeId> {
    match app_set(sums).group(id) {
        Some(g) => g.members().map(|(m, _)| m).collect(),
        None => vec![id],
    }
}

/// The Type lens levels down to the one that lists `node`, a node holding
/// Apps bytes, and the folders between (see `inspect::chain_below`):
/// `Category(Apps)`, the app, its data level when the unit is in one, then
/// the unit and the folders down to `node`'s parent. Just `Category(Apps)`
/// for a node in no unit.
pub(crate) fn chain_below(sums: &Sums, node: NodeId) -> (Vec<View>, Vec<NodeId>) {
    let index = sums.ctx.index;
    let mut levels = vec![View::Category(Category::Apps)];
    let set = app_set(sums);
    let Some((unit, g)) = set.unit_holding(index, node) else {
        return (levels, Vec::new());
    };
    let single = g.single().is_some();
    if node == unit {
        if !single {
            levels.push(View::Owner(Owner::App(g.id)));
            if g.data_level() && g.data.iter().any(|&(m, _)| m == unit) {
                levels.push(View::AppData(g.id));
            }
        }
        return (levels, Vec::new());
    }
    levels.push(View::Owner(Owner::App(g.id)));
    if !single && g.data_level() && g.data.iter().any(|&(m, _)| m == unit) {
        levels.push(View::AppData(g.id));
    }
    let lineage = index.lineage(node);
    let at = lineage.iter().position(|&a| a == unit).unwrap_or(0);
    // One unit's app level shows the unit's children: the unit is not a
    // folder level of its own.
    let from = if single { at + 1 } else { at };
    let folders = lineage
        .get(from..lineage.len().saturating_sub(1))
        .map(<[NodeId]>::to_vec)
        .unwrap_or_default();
    (levels, folders)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::BundleInfo;
    use crate::lens::testing::*;
    use crate::lens::{children, Lens};

    const SUPPORT: &str = "Users/me/Library/Application Support";
    const CONTAINERS: &str = "Users/me/Library/Containers";
    const GROUPS: &str = "Users/me/Library/Group Containers";

    /// A `.app` package at `path` holding `bytes`.
    fn bundle(t: &mut Tree, path: &str, bytes: u64) {
        t.package(path);
        t.file(&format!("{path}/Contents/MacOS/main"), bytes);
    }

    /// `index` with the bundle infos `(display path, bundle id, CFBundleName)`.
    fn with_infos(mut index: Index, infos: &[(&str, &str, &str)]) -> World {
        for &(path, id, name) in infos {
            let node = index.find(Path::new(path)).unwrap();
            index.set_bundle(
                node,
                BundleInfo {
                    id: id.into(),
                    name: name.into(),
                    display_name: String::new(),
                },
            );
        }
        World::new(index)
    }

    /// The Type lens's Apps level: name and bytes of each app.
    fn apps_level(w: &World) -> Vec<(String, u64)> {
        children(&w.ctx(), &View::Category(Category::Apps))
            .entries
            .iter()
            .map(|e| (e.name.clone(), e.bytes))
            .collect()
    }

    /// The name of the app holding the node at `path`.
    fn app_of(w: &World, path: &str) -> String {
        let ctx = w.ctx();
        let sums = Sums::new(&ctx);
        let set = app_set(&sums);
        let (_, g) = set
            .unit_holding(&w.index, w.id(path))
            .unwrap_or_else(|| panic!("{path} is in no app"));
        g.name.clone()
    }

    #[test]
    fn containers_match_the_longest_bundle_id_prefix() {
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Safari.app", 100 * MB);
        bundle(&mut t, "Applications/Telegram.app", 200 * MB);
        bundle(&mut t, "Applications/Docker.app", 300 * MB);
        bundle(&mut t, "Applications/Docker Helper.app", 10 * MB);
        t.file(&format!("{CONTAINERS}/com.apple.Safari/Data/x"), GB);
        t.file(&format!("{CONTAINERS}/com.apple.Safari.WebApp/Data/x"), MB);
        t.file(
            &format!("{GROUPS}/6N38VWS5BX.ru.keepcoder.Telegram/x"),
            2 * GB,
        );
        t.file(&format!("{GROUPS}/group.com.docker/x"), 3 * MB);
        t.file(
            &format!("{GROUPS}/group.com.docker.helper.shared/x"),
            4 * MB,
        );
        // A container of an app that is not installed keeps its own name.
        t.file(&format!("{CONTAINERS}/com.example.Gone/Data/x"), 5 * MB);
        let w = with_infos(
            t.finish(),
            &[
                ("/Applications/Safari.app", "com.apple.Safari", "Safari"),
                (
                    "/Applications/Telegram.app",
                    "ru.keepcoder.Telegram",
                    "Telegram",
                ),
                ("/Applications/Docker.app", "com.docker.docker", "Docker"),
                (
                    "/Applications/Docker Helper.app",
                    "com.docker.helper",
                    "Docker Helper",
                ),
            ],
        );
        for (path, app) in [
            ("com.apple.Safari", "Safari"),
            ("com.apple.Safari.WebApp", "Safari"),
            ("com.example.Gone", "Gone"),
        ] {
            assert_eq!(app_of(&w, &format!("/{CONTAINERS}/{path}")), app, "{path}");
        }
        for (path, app) in [
            ("6N38VWS5BX.ru.keepcoder.Telegram", "Telegram"),
            // `com.docker` is a prefix of two apps' ids: no match by id, so
            // by name (`docker`).
            ("group.com.docker", "Docker"),
            // The longest installed bundle id that is a prefix wins.
            ("group.com.docker.helper.shared", "Docker Helper"),
        ] {
            assert_eq!(app_of(&w, &format!("/{GROUPS}/{path}")), app, "{path}");
        }
        let level = apps_level(&w);
        assert_eq!(level[0], ("Telegram".into(), 2 * GB + 200 * MB));
        assert_eq!(level[1], ("Safari".into(), GB + 101 * MB));
    }

    #[test]
    fn application_support_matches_by_name_and_alias() {
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Claude.app", 400 * MB);
        bundle(&mut t, "Applications/Visual Studio Code.app", 500 * MB);
        bundle(&mut t, "Applications/Brave Browser.app", 600 * MB);
        bundle(&mut t, "Applications/Google Chrome.app", 700 * MB);
        t.file(&format!("{SUPPORT}/Claude/vm/rootfs.img"), 13 * GB);
        t.file(&format!("{SUPPORT}/Code/User/workspaceStorage/x"), 2 * GB);
        t.file(&format!("{SUPPORT}/BraveSoftware/Brave-Browser/x"), GB);
        t.file(&format!("{SUPPORT}/Google/Chrome/Default/x"), 3 * GB);
        t.file(
            "Users/me/Library/Saved Application State/com.anthropic.claudefordesktop.savedState/x",
            MB,
        );
        t.file(
            "Users/me/Library/Preferences/com.microsoft.VSCode.plist",
            MB,
        );
        // By bundle id: an Application Support folder named like one.
        t.file(&format!("{SUPPORT}/com.anthropic.claudefordesktop/x"), MB);
        // By the last part of a bundle id.
        bundle(&mut t, "Applications/ChatGPT.app", 300 * MB);
        t.file(&format!("{SUPPORT}/Codex/x"), 7 * MB);
        let w = with_infos(
            t.finish(),
            &[
                (
                    "/Applications/Claude.app",
                    "com.anthropic.claudefordesktop",
                    "Claude",
                ),
                (
                    "/Applications/Visual Studio Code.app",
                    "com.microsoft.VSCode",
                    "Code",
                ),
                (
                    "/Applications/Brave Browser.app",
                    "com.brave.Browser",
                    "Brave Browser",
                ),
                (
                    "/Applications/Google Chrome.app",
                    "com.google.Chrome",
                    "Chrome",
                ),
                ("/Applications/ChatGPT.app", "com.openai.codex", "ChatGPT"),
            ],
        );
        assert_eq!(
            apps_level(&w),
            [
                ("Claude".into(), 13 * GB + 402 * MB),
                ("Google Chrome".into(), 3 * GB + 700 * MB),
                ("Visual Studio Code".into(), 2 * GB + 501 * MB),
                ("Brave Browser".into(), GB + 600 * MB),
                ("ChatGPT".into(), 307 * MB),
            ]
        );

        // Claude opens as its bundle and its data; the data opens as the
        // real folders.
        let ctx = w.ctx();
        let claude = w.id("/Applications/Claude.app");
        let level = children(&ctx, &View::Category(Category::Apps));
        assert_eq!(level.entries[0].view, Some(View::Owner(Owner::App(claude))));
        let inside = children(&ctx, &View::Owner(Owner::App(claude)));
        assert_eq!(names(&inside), [APP_DATA_LABEL, "Claude.app"]);
        assert_eq!(inside.entries[0].view, Some(View::AppData(claude)));
        let data = children(&ctx, &View::AppData(claude));
        assert_eq!(
            names(&data),
            [
                "Claude",
                "com.anthropic.claudefordesktop",
                "com.anthropic.claudefordesktop.savedState"
            ]
        );
        assert_eq!(sum(&data), 13 * GB + 2 * MB);
    }

    /// A Safari web app (`~/Applications/YouTube.app`) has a bundle id below
    /// Safari's; Safari's own containers stay Safari's.
    /// Final review 2, M4: a generic last part of a bundle id (`.app`,
    /// `.helper`, a short one) matches no data folder of that name; a
    /// telling one (`codex`) still does.
    #[test]
    fn generic_bundle_id_last_parts_match_no_data() {
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Foo.app", 300 * MB);
        bundle(&mut t, "Applications/Bar.app", 200 * MB);
        bundle(&mut t, "Applications/ChatGPT.app", 100 * MB);
        t.file(&format!("{SUPPORT}/App/x"), 7 * MB);
        t.file(&format!("{SUPPORT}/Helper/x"), 6 * MB);
        t.file(&format!("{SUPPORT}/Codex/x"), 5 * MB);
        let w = with_infos(
            t.finish(),
            &[
                ("/Applications/Foo.app", "com.foo.app", "Foo"),
                ("/Applications/Bar.app", "com.bar.helper", "Bar"),
                ("/Applications/ChatGPT.app", "com.openai.codex", "ChatGPT"),
            ],
        );
        assert_eq!(app_of(&w, &format!("/{SUPPORT}/App")), "App");
        assert_eq!(app_of(&w, &format!("/{SUPPORT}/Helper")), "Helper");
        assert_eq!(app_of(&w, &format!("/{SUPPORT}/Codex")), "ChatGPT");
    }

    /// Final review 2, M3: an app level opened by the unit it was known by
    /// keeps showing the app when another unit is its key now (a trash made
    /// the first smaller), never that one folder as an item to trash.
    #[test]
    fn a_stale_app_id_still_shows_its_app() {
        let mut t = Tree::new();
        t.file(&format!("{SUPPORT}/Leftover/big"), 10 * MB);
        t.file(&format!("{SUPPORT}/Leftover/small"), MB);
        t.file(&format!("{CONTAINERS}/Leftover/x"), 5 * MB);
        let mut w = World::new(t.finish());
        let first = w.id(&format!("/{SUPPORT}/Leftover"));
        let level = children(&w.ctx(), &View::Category(Category::Apps));
        assert_eq!(level.entries[0].view, Some(View::Owner(Owner::App(first))));
        let big = w.id(&format!("/{SUPPORT}/Leftover/big"));
        w.index.detach(big).unwrap();
        w.derived = crate::index::derived::Derived::build(&w.index);
        w.cache.clear();
        let ctx = w.ctx();
        let stale = View::Owner(Owner::App(first));
        let entry = crate::lens::entry_for(&ctx, &stale);
        assert_eq!(
            (entry.name.as_str(), entry.node, entry.bytes),
            ("Leftover", None, 6 * MB)
        );
        assert_eq!(children(&ctx, &stale).entries.len(), 2);
        assert!(is_app(&ctx, first));
        // A node in no app is no app.
        assert!(!is_app(&ctx, w.id("/Users/me/Library")));
    }

    #[test]
    fn a_safari_web_app_does_not_take_safaris_data() {
        let mut t = Tree::new();
        bundle(&mut t, "Users/me/Applications/YouTube.app", MB);
        t.file(&format!("{CONTAINERS}/com.apple.Safari/Data/x"), GB);
        t.file(
            &format!("{CONTAINERS}/com.apple.Safari.WebApp/Data/x"),
            200 * MB,
        );
        let w = with_infos(
            t.finish(),
            &[(
                "/Users/me/Applications/YouTube.app",
                "com.apple.Safari.WebApp.8C3D1A52-0B4E-4E5F-9F1E-2A7B6C5D4E3F",
                "YouTube",
            )],
        );
        assert_eq!(
            apps_level(&w),
            [("Safari".into(), GB + 200 * MB), ("YouTube".into(), MB)]
        );
    }

    #[test]
    fn macos_own_app_data_is_one_app() {
        let mut t = Tree::new();
        for daemon in ["mediaanalysisd", "geod", "photoanalysisd", "corespotlightd"] {
            t.file(&format!("{CONTAINERS}/com.apple.{daemon}/Data/x"), 10 * MB);
        }
        t.file(
            &format!("{GROUPS}/group.com.apple.secure-control-center-preferences/x"),
            MB,
        );
        t.file("Users/me/Library/Preferences/com.apple.dock.plist", MB);
        t.file(&format!("{SUPPORT}/Knowledge/x"), MB);
        // Apple's apps are their own, bundle or not.
        t.file(&format!("{CONTAINERS}/com.apple.mail/Data/x"), GB);
        t.file(&format!("{GROUPS}/group.com.apple.notes/x"), 20 * MB);
        let w = World::new(t.finish());
        assert_eq!(
            apps_level(&w),
            [
                ("Mail".into(), GB),
                (MACOS_SERVICES.into(), 43 * MB),
                ("Notes".into(), 20 * MB),
            ]
        );
        // One level of many units: no single item to trash.
        let level = children(&w.ctx(), &View::Category(Category::Apps));
        assert_eq!(level.entries[1].node, None);
    }

    #[test]
    fn apple_bundles_outside_applications_are_macos_services() {
        const XPROTECT: &str = "Library/Apple/System/Library/CoreServices/XProtect.app";
        let mut t = Tree::new();
        bundle(&mut t, XPROTECT, 50 * MB);
        bundle(&mut t, "Users/me/Downloads/Thing.app", 60 * MB);
        // Final review 2, M2: an Apple bundle a user downloaded is an app
        // of its own, not macOS's.
        bundle(&mut t, "Users/me/Downloads/Xcode-beta.app", 900 * MB);
        let w = with_infos(
            t.finish(),
            &[
                (
                    &format!("/{XPROTECT}"),
                    "com.apple.XProtectFramework.XProtect",
                    "XProtect",
                ),
                (
                    "/Users/me/Downloads/Xcode-beta.app",
                    "com.apple.dt.Xcode",
                    "Xcode",
                ),
                (
                    "/Users/me/Downloads/Thing.app",
                    "com.example.thing",
                    "Thing",
                ),
            ],
        );
        let level = apps_level(&w);
        assert!(level.contains(&("Thing".into(), 60 * MB)), "{level:?}");
        assert!(
            level.contains(&("Xcode-beta".into(), 900 * MB)),
            "{level:?}"
        );
        assert!(
            level.contains(&(MACOS_SERVICES.into(), 50 * MB)),
            "{level:?}"
        );
    }

    /// The App lens and the Type lens resolve owners the same way: every app
    /// owner of the App lens is an app of the Apps category with the same
    /// bytes, and Other apps is exactly the rest.
    #[test]
    fn app_lens_and_type_lens_agree() {
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Claude.app", 400 * MB);
        t.file(&format!("{SUPPORT}/Claude/vm/rootfs.img"), 13 * GB);
        bundle(&mut t, "Applications/Visual Studio Code.app", 500 * MB);
        t.file(&format!("{SUPPORT}/Code/x"), 2 * GB);
        bundle(&mut t, "Applications/Small.app", 30 * MB);
        t.file(&format!("{CONTAINERS}/com.apple.geod/Data/x"), 5 * MB);
        t.file(&format!("{SUPPORT}/Leftover/x"), 1500 * MB);
        t.file("Users/me/Movies/trip.mov", 40 * MB);
        let w = with_infos(
            t.finish(),
            &[
                (
                    "/Applications/Claude.app",
                    "com.anthropic.claudefordesktop",
                    "Claude",
                ),
                (
                    "/Applications/Visual Studio Code.app",
                    "com.microsoft.VSCode",
                    "Code",
                ),
            ],
        );
        let ctx = w.ctx();
        let by_type = children(&ctx, &View::Category(Category::Apps));
        let by_app = children(&ctx, &View::Root(Lens::App));
        let type_root = children(&ctx, &View::Root(Lens::Type));
        assert_eq!(sum(&by_app), sum(&type_root));
        let apps_total = type_root
            .entries
            .iter()
            .find(|e| e.view == Some(View::Category(Category::Apps)))
            .unwrap()
            .bytes;
        assert_eq!(sum(&by_type), apps_total);

        let owners: Vec<&Entry> = by_app
            .entries
            .iter()
            .filter(|e| matches!(e.view, Some(View::Owner(Owner::App(_)))))
            .collect();
        let names_bytes = |es: &[&Entry]| {
            es.iter()
                .map(|e| (e.name.clone(), e.bytes))
                .collect::<Vec<_>>()
        };
        let big: Vec<&Entry> = by_type
            .entries
            .iter()
            .filter(|e| e.bytes >= super::super::owners::APP_OWNER_MIN_BYTES)
            .collect();
        let mut got = names_bytes(&owners);
        got.sort();
        let mut want = names_bytes(&big);
        want.sort();
        assert_eq!(got, want);
        assert_eq!(
            want,
            [
                ("Claude".into(), 13 * GB + 400 * MB),
                ("Leftover".into(), 1500 * MB),
                ("Visual Studio Code".into(), 2 * GB + 500 * MB),
            ]
        );
        // Each app opens the same in both lenses.
        for e in &big {
            let v = e.view.as_ref().unwrap();
            assert_eq!(sum(&children(&ctx, v)), e.bytes, "{}", e.name);
        }
        let other = by_app
            .entries
            .iter()
            .find(|e| e.view == Some(View::Owner(Owner::OtherApps)))
            .unwrap();
        assert_eq!(other.bytes, 30 * MB + 5 * MB);
        let rest = children(&ctx, &View::Owner(Owner::OtherApps));
        assert_eq!(names(&rest), ["Small", MACOS_SERVICES]);
    }

    /// The list's Items for a virtual row (`inspect::items`, no walk) is
    /// the inspector's count, at every level of the three lenses: apps of
    /// one unit and of several, their data, Other apps, categories, groups,
    /// ages, folders, with a zero-byte file and a removed one.
    #[test]
    fn items_without_a_walk_match_the_inspector_everywhere() {
        use crate::lens::inspect::{inspect, items};
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Claude.app", 400 * MB);
        t.file(&format!("{SUPPORT}/Claude/vm/rootfs.img"), 13 * GB);
        t.file(&format!("{SUPPORT}/Claude/logs/a.log"), 2 * MB);
        t.file(&format!("{SUPPORT}/Claude/empty"), 0);
        t.file(
            &format!("{CONTAINERS}/com.anthropic.claudefordesktop/Data/x"),
            3 * MB,
        );
        bundle(&mut t, "Applications/Small.app", 30 * MB);
        t.file(
            &format!("{CONTAINERS}/ru.keepcoder.Telegram/Data/a"),
            80 * MB,
        );
        t.file(
            &format!("{CONTAINERS}/ru.keepcoder.Telegram/Data/Pictures/p.jpg"),
            3 * GB,
        );
        t.file(&format!("{SUPPORT}/Leftover/x"), 1500 * MB);
        t.file(&format!("{SUPPORT}/Leftover/gone"), MB);
        t.file("Users/me/Movies/trip.mov", 40 * MB);
        t.file("Users/me/Documents/tax.pdf", 7 * MB);
        let mut w = with_infos(
            t.finish(),
            &[(
                "/Applications/Claude.app",
                "com.anthropic.claudefordesktop",
                "Claude",
            )],
        );
        let gone = w.id(&format!("/{SUPPORT}/Leftover/gone"));
        w.index.detach(gone).unwrap();
        w.derived = crate::index::derived::Derived::build(&w.index);
        let ctx = w.ctx();
        let mut seen = 0;
        let mut levels: Vec<(View, usize)> = [Lens::Type, Lens::App, Lens::Age]
            .into_iter()
            .map(|l| (View::Root(l), 0))
            .collect();
        while let Some((level, depth)) = levels.pop() {
            assert_eq!(
                items(&ctx, &level),
                inspect(&ctx, &level).items,
                "{level:?}"
            );
            if depth == 6 {
                continue;
            }
            for e in children(&ctx, &level).entries {
                if let Some(v) = e.view {
                    seen += 1;
                    levels.push((v, depth + 1));
                }
            }
        }
        assert!(seen > 30, "only {seen} levels");
    }

    /// Final review 2, I5: a search within an app covers every unit, and
    /// the safety filter reads its largest unit, not the bundle it is
    /// known by.
    #[test]
    fn search_and_safety_see_every_unit_of_an_app() {
        use crate::lens::{safety_of, search_within, SearchWithin};
        use crate::safety::Safety;
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Claude.app", 400 * MB);
        t.file(&format!("{SUPPORT}/Claude/vm/rootfs.img"), 13 * GB);
        bundle(&mut t, "Applications/Docker.app", 300 * MB);
        t.file(&format!("{SUPPORT}/Docker/a"), 2 * MB);
        t.file(&format!("{GROUPS}/group.com.docker/b"), 3 * MB);
        t.file(&format!("{SUPPORT}/Leftover/x"), 1500 * MB);
        let mut w = with_infos(
            t.finish(),
            &[
                (
                    "/Applications/Claude.app",
                    "com.anthropic.claudefordesktop",
                    "Claude",
                ),
                ("/Applications/Docker.app", "com.docker.docker", "Docker"),
            ],
        );
        let bundle_id = w.id("/Applications/Claude.app");
        let data = w.id(&format!("/{SUPPORT}/Claude"));
        // Make the two differ, so the test tells which one is read.
        w.index.node_mut(bundle_id).safety = Safety::Review as u8;
        w.index.node_mut(data).safety = Safety::Protected as u8;
        let ctx = w.ctx();
        let level = children(&ctx, &View::Category(Category::Apps));
        let entry = |name: &str| {
            level
                .entries
                .iter()
                .find(|e| e.name == name)
                .unwrap_or_else(|| panic!("no {name}"))
                .clone()
        };
        let claude = entry("Claude");
        assert_eq!(claude.node, None, "two units");
        assert_eq!(safety_of(&ctx, &claude), Some(Safety::Protected));

        let within = |e: &Entry| search_within(&ctx, e.view.as_ref().unwrap()).unwrap();
        let mut want = vec![bundle_id, data];
        want.sort();
        let mut got = within(&claude);
        got.roots.sort();
        assert_eq!(
            got,
            SearchWithin {
                roots: want,
                roots_are_hits: true,
            }
        );
        // A one-unit app searches its unit, as a folder's level.
        let leftover = entry("Leftover");
        assert_eq!(
            within(&leftover),
            SearchWithin {
                roots: vec![w.id(&format!("/{SUPPORT}/Leftover"))],
                roots_are_hits: false,
            }
        );
        // An app's data level searches its data units.
        let docker = entry("Docker");
        let docker_level = children(&ctx, docker.view.as_ref().unwrap());
        let data_level = docker_level
            .entries
            .iter()
            .find(|e| e.name == APP_DATA_LABEL)
            .expect("Docker has a data level");
        let mut got = within(data_level).roots;
        got.sort();
        let mut want = vec![
            w.id(&format!("/{SUPPORT}/Docker")),
            w.id(&format!("/{GROUPS}/group.com.docker")),
        ];
        want.sort();
        assert_eq!(got, want);
        // A category level is no set of folders.
        assert_eq!(search_within(&ctx, &View::Category(Category::Apps)), None);
    }

    /// The units, found by the folders holding Apps bytes, are those looking
    /// at every node finds, nested ones included (an Apps folder below a
    /// folder of another category inside a bundle, an Apps file loose in
    /// Downloads, a removed one left out).
    #[test]
    fn units_are_those_every_node_would_give() {
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Big.app", 2 * GB);
        bundle(&mut t, "Applications/Utilities/Tool.app", 20 * MB);
        bundle(&mut t, "Users/me/Downloads/Stray.app", 3 * GB);
        t.file("Users/me/Downloads/Stray.app/Contents/Resources/r", MB);
        t.file(&format!("{SUPPORT}/Zed/x"), 300 * MB);
        t.file("Users/me/Library/Preferences/com.foo.Bar.plist", MB);
        t.file("Users/me/Downloads/x.zip", 8 * MB);
        t.file("Users/me/notes", MB);
        t.file("Users/me/Movies/trip.mov", 40 * MB);
        let mut index = t.finish();
        let set = |index: &mut Index, path: &str, c: Category| {
            let id = index.find(Path::new(path)).unwrap();
            index.node_mut(id).category = c as u8;
        };
        set(
            &mut index,
            "/Users/me/Downloads/Stray.app/Contents",
            Category::Documents,
        );
        set(&mut index, "/Users/me/Downloads/x.zip", Category::Apps);
        set(&mut index, "/Users/me/notes", Category::Apps);
        let gone = index.find(Path::new("/Users/me/notes")).unwrap();
        index.detach_all(&[gone]);
        let w = World::new(index);
        let ctx = w.ctx();
        let sums = Sums::new(&ctx);
        let containers = Containers::new(&sums);
        let apps = projected(&ctx, &Scope::category(Category::Apps));
        let index = &w.index;
        let is_apps = |id: NodeId| {
            index
                .try_node(id)
                .is_some_and(|n| n.category == Category::Apps as u8)
        };
        let mut want = Vec::new();
        for id in index.ids() {
            let node = index.node(id);
            if node.has(flags::REMOVED) || node.category != Category::Apps as u8 {
                continue;
            }
            let parent = NodeId(node.parent);
            let unit = containers.contains(parent) || !is_apps(parent);
            if unit && !containers.contains(id) {
                let bytes = apps.get(index, id);
                if bytes > 0 {
                    want.push((id, bytes));
                }
            }
        }
        want.sort();
        let mut got = units(&sums, &containers);
        got.sort();
        assert!(want.len() >= 5, "{want:?}");
        assert_eq!(got, want);
        // `Utilities` holds apps: Tool.app is a unit of its own.
        assert!(got
            .iter()
            .any(|&(id, _)| id == w.id("/Applications/Utilities/Tool.app")));
    }

    #[test]
    fn bare_names_and_bundle_id_shapes() {
        for (raw, bare) in [
            ("6N38VWS5BX.ru.keepcoder.Telegram", "ru.keepcoder.Telegram"),
            ("group.com.docker", "com.docker"),
            ("com.apple.Safari.plist", "com.apple.Safari"),
            ("group", "group"),
            ("Claude", "Claude"),
        ] {
            assert_eq!(bare_name(raw), bare, "{raw}");
        }
        assert!(is_bundle_id_like("com.docker"));
        assert!(is_bundle_id_like("ru.keepcoder.Telegram"));
        assert!(!is_bundle_id_like("zoom.us") || installed_free_zoom());
        assert!(!is_bundle_id_like("Claude"));
        assert!(!is_bundle_id_like("Code.app"));
    }

    /// `zoom.us` looks like a bundle id; with nothing installed it still
    /// keeps its own name.
    fn installed_free_zoom() -> bool {
        data_key("zoom.us", &Installed::default()) == Key::Named("zoomus".into())
    }

    /// M2 re-review: Apple's helper bundles elsewhere in `/Library` (scanner
    /// and printer drivers) are macOS's, not apps of their own.
    #[test]
    fn apple_helpers_in_library_join_macos_services() {
        const CAPTURE: &str = "Library/Image Capture/Devices/AirScanScanner.app";
        const PRINTER: &str =
            "Library/Printers/Canon/BJPrinter/Utilities/Canon IJ Printer Utility.app";
        let mut t = Tree::new();
        bundle(&mut t, CAPTURE, 30 * MB);
        bundle(&mut t, PRINTER, 20 * MB);
        // Someone else's driver there is still its own app.
        bundle(&mut t, "Library/Printers/Acme/Acme Utility.app", 10 * MB);
        let w = with_infos(
            t.finish(),
            &[
                (
                    &format!("/{CAPTURE}"),
                    "com.apple.AirScanScanner",
                    "AirScanScanner",
                ),
                (
                    &format!("/{PRINTER}"),
                    "com.apple.print.PrinterUtility",
                    "Utility",
                ),
                (
                    "/Library/Printers/Acme/Acme Utility.app",
                    "com.acme.utility",
                    "Acme Utility",
                ),
            ],
        );
        let level = apps_level(&w);
        assert!(
            level.contains(&(MACOS_SERVICES.into(), 50 * MB)),
            "{level:?}"
        );
        assert!(
            level.contains(&("Acme Utility".into(), 10 * MB)),
            "{level:?}"
        );
        assert_eq!(level.len(), 2, "{level:?}");
    }

    /// M2 re-review minor M3: an app level opened by the unit the app was
    /// known by is the same level as the one its new key opens.
    #[test]
    fn a_stale_app_view_equals_the_fresh_one() {
        let mut t = Tree::new();
        t.file(&format!("{SUPPORT}/Leftover/big"), 10 * MB);
        t.file(&format!("{SUPPORT}/Leftover/small"), MB);
        t.file(&format!("{CONTAINERS}/Leftover/x"), 5 * MB);
        let mut w = World::new(t.finish());
        let old = w.id(&format!("/{SUPPORT}/Leftover"));
        let big = w.id(&format!("/{SUPPORT}/Leftover/big"));
        w.index.detach(big).unwrap();
        w.derived = crate::index::derived::Derived::build(&w.index);
        w.cache.clear();
        let ctx = w.ctx();
        let new = w.id(&format!("/{CONTAINERS}/Leftover"));
        let fresh = View::Owner(Owner::App(new));
        let level = children(&ctx, &View::Category(Category::Apps));
        assert_eq!(level.entries[0].view, Some(fresh.clone()));
        let stale = View::Owner(Owner::App(old));
        assert_ne!(stale, fresh);
        assert_eq!(crate::lens::canonical(&ctx, &stale), fresh);
        assert_eq!(crate::lens::canonical(&ctx, &fresh), fresh);
        assert_eq!(
            crate::lens::canonical(&ctx, &View::AppData(old)),
            View::AppData(new)
        );
        // Other views, and an id in no app, stay as they are.
        let folder = w.folder("/Users/me/Library", Scope::category(Category::Apps));
        assert_eq!(crate::lens::canonical(&ctx, &folder), folder);
        let lib = View::Owner(Owner::App(w.id("/Users/me/Library")));
        assert_eq!(crate::lens::canonical(&ctx, &lib), lib);
    }

    #[test]
    fn installed_apps_are_bundles_in_applications_with_their_data() {
        let mut t = Tree::new();
        bundle(&mut t, "Applications/Old.app", 50 * MB);
        t.file(&format!("{SUPPORT}/Old/db"), 5 * MB);
        t.file(&format!("{CONTAINERS}/com.example.old/Data/x"), 3 * MB);
        bundle(&mut t, "Users/me/Downloads/Stray.app", 10 * MB);
        t.file(&format!("{SUPPORT}/Gone/x"), MB);
        let w = with_infos(
            t.finish(),
            &[
                ("/Applications/Old.app", "com.example.old", "Old"),
                (
                    "/Users/me/Downloads/Stray.app",
                    "com.example.stray",
                    "Stray",
                ),
            ],
        );
        let apps = installed(&w.ctx());
        assert_eq!(apps.len(), 1, "{apps:?}");
        let old = &apps[0];
        assert_eq!(old.name, "Old");
        assert_eq!(old.bundles, [w.id("/Applications/Old.app")]);
        let mut data = old.data.clone();
        data.sort();
        let mut want = vec![
            w.id(&format!("/{SUPPORT}/Old")),
            w.id(&format!("/{CONTAINERS}/com.example.old")),
        ];
        want.sort();
        assert_eq!(data, want);
    }
}
