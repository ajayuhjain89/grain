//! Safety levels and cleanup planning.
//!
//! Every node gets one of four [`Safety`] levels; [`apply`] writes it to
//! `Node.safety`. [`plan_cleanup`] turns a set of nodes into a [`Plan`] and
//! refuses anything protected, and [`recheck`] confirms that a node still
//! matches the disk before an action touches it. Nothing here writes, moves
//! or deletes a file.
//!
//! [`safety_for`] decides in this order, first match wins:
//!
//! 1. Category Other accounts or macOS: Protected.
//! 2. Swap and sleep image, Spotlight index, FSEvents history, Apple
//!    Intelligence and speech assets, outside a package: Managed (the system
//!    owns them), even on a protected path such as `/System/Library/AssetsV2`.
//! 3. [`is_protected`] path: Protected.
//! 4. Final Cut render, proxy and optimized media inside a `*.fcpbundle`:
//!    Safe, although the files are inside a package.
//! 5. Inside a package (`IN_PACKAGE`): Protected.
//! 6. The Safe list: Xcode DerivedData, package manager caches, project
//!    build output, app caches, logs and diagnostics, iOS software updates:
//!    Safe, except where the rule that put the space in that group keeps it
//!    at Review (rules version 2: `~/.cache`, `~/Library/pnpm`,
//!    `/Library/Logs`; see `classify::keeps_review`), so re-categorising never
//!    made anything Safe. Project dependencies (`node_modules`, `.venv`,
//!    `Pods`...) are not on the list: getting them back costs a download
//!    (`npm install`), so they are Review (amended spec §3.2), which keeps
//!    the map's colouring in step with Suggestions.
//! 7. Everything else: Review.
//!
//! The stored level is never trusted for a decision: [`plan_cleanup`] works
//! out protection again, and it refuses everything inside a package, so Final
//! Cut media is Safe to look at but is not planned. It refuses Managed items
//! too, since macOS frees that space itself. It also refuses a target that
//! contains protected items, so a whole folder cannot carry them away.

use crate::classify::{
    ends_with_ci, group_name, home_from_env, home_rest, keeps_review, matches_prefix,
    normalize_home, pass_path, push_component, strip_dir, Category, Classification, ProjectPart,
};
use crate::error::{GrainError, Result};
use crate::index::{flags, Index, NodeId};
use crate::scan::attrs::ObjType;
use nix::errno::Errno;
use nix::fcntl::{open, openat, AtFlags, OFlag, AT_FDCWD};
use nix::sys::stat::{fstatat, FileStat, Mode};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
#[cfg(test)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// How safe it is to remove a node. The discriminant is stored in
/// `Node.safety`; 0 there means "not computed", so a node that was never
/// processed cannot read as [`Safety::Safe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Safety {
    /// Regenerated on demand; removing it costs nothing but time.
    Safe = 1,
    /// Might matter to the user; needs a look first.
    Review = 2,
    /// Owned and cleaned by the system; Grain only reports it.
    Managed = 3,
    /// Never touched.
    Protected = 4,
}

impl Safety {
    /// The level stored in `Node.safety`, or `None` for 0 ("not computed")
    /// and unknown values.
    pub fn from_u8(v: u8) -> Option<Safety> {
        match v {
            1 => Some(Safety::Safe),
            2 => Some(Safety::Review),
            3 => Some(Safety::Managed),
            4 => Some(Safety::Protected),
            _ => None,
        }
    }
}

/// Path prefixes that are protected with everything below them.
const PROTECTED_PREFIXES: [&[u8]; 6] = [
    b"/System",
    b"/bin",
    b"/sbin",
    b"/private/etc",
    b"/private/var/db",
    b"/Library/Apple",
];

/// Grain's data directory, relative to a home.
const DATA_DIR: &[u8] = b"Library/Application Support/Grain";

/// Sign-in files kept among caches, relative to a home: protected with
/// everything below them, so no cache rule (`~/.cache/*` included) ever
/// offers them, whole or inside a folder it matches. Rule evaluation cuts
/// matched folders around them (`junk::evaluate`).
pub const HOME_CREDENTIALS: [&str; 2] = [
    ".cache/huggingface/token",
    ".cache/huggingface/stored_tokens",
];

/// Places relative to a home that hold what nobody can get back or what
/// macOS itself runs on: protected with everything below them, so no rule
/// offers them and no folder holding them is moved whole. Device backups,
/// AI assistants' session histories (their age can't be read reliably), and
/// macOS's own user settings: the per-machine `ByHost` folder and the login
/// window's settings. `.GlobalPreferences*.plist` beside them is matched by
/// name ([`is_macos_settings_name`]).
pub const HOME_PROTECTED: [&str; 6] = [
    "Library/Application Support/MobileSync/Backup",
    ".claude/projects",
    ".codex/sessions",
    ".gemini/tmp",
    "Library/Preferences/ByHost",
    "Library/Preferences/loginwindow.plist",
];

/// The folder, relative to a home, of the user's settings files.
const HOME_PREFERENCES: &[u8] = b"Library/Preferences";

/// Whether `name`, directly in `~/Library/Preferences`, is macOS's
/// system-wide settings file (`.GlobalPreferences.plist`,
/// `.GlobalPreferences_m.plist`).
pub fn is_macos_settings_name(name: &[u8]) -> bool {
    name.starts_with(b".GlobalPreferences")
}

/// Folders, relative to a home, that hold every app's caches or logs: never
/// moved whole (each app's own folder in them is judged on its own), like
/// `~/Library`.
const HOME_ROOTS_OF_APP_DATA: [&[u8]; 3] = [b"Library/Caches", b"Library/Logs", b".cache"];

/// The cache folder, relative to a home, where any file with a sign-in
/// name ([`is_credential_name`]) is protected, at any depth.
pub const HOME_CACHE: &str = ".cache";

/// Whether a file name looks like a sign-in file: `token`,
/// `stored_tokens`, `credentials*`, `*.pem`, `*.key` or `auth*.json` (any
/// case). Such files under `~/.cache` ([`HOME_CACHE`]) are protected, with
/// everything below them, so a broad cache rule never carries them away.
pub fn is_credential_name(name: &[u8]) -> bool {
    let lower = name.to_ascii_lowercase();
    let n = lower.as_slice();
    n == b"token"
        || n == b"stored_tokens"
        || n.starts_with(b"credentials")
        || n.ends_with(b".pem")
        || n.ends_with(b".key")
        || (n.starts_with(b"auth") && n.ends_with(b".json"))
}

/// Folder names that hold regenerable media inside a `*.fcpbundle`.
const FCP_MEDIA: [&[u8]; 4] = [
    b"Render Files",
    b"Proxy Media",
    b"High Quality Media",
    b"Optimized Media",
];

/// `path` without trailing slashes, but never empty: `/` stays `/`.
fn trim_slashes(path: &[u8]) -> &[u8] {
    let end = path.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    if end == 0 && !path.is_empty() {
        &path[..1]
    } else {
        &path[..end]
    }
}

/// True for `path` itself and anything below it when a component of `path`
/// is a `*.photoslibrary`.
fn in_photos_library(path: &[u8]) -> bool {
    path.split(|&b| b == b'/')
        .any(|comp| ends_with_ci(comp, b".photoslibrary"))
}

/// What path checks depend on besides the path: the home directory and the
/// running app. Public functions read both from the process; tests inject them.
#[derive(Debug, Clone, Copy)]
struct Env<'a> {
    /// `$HOME`, normalised (see [`normalize_home`]).
    home: Option<&'a str>,
    /// Display path of the running app, see [`running_app`].
    app: Option<&'a [u8]>,
}

impl<'a> Env<'a> {
    /// The running app when it is a `*.app` bundle. A bundle protects the
    /// folders above it too, since it can't be carried away inside one; a
    /// bare executable outside a bundle protects only itself (a running
    /// binary can be moved, and the folders it sits in are often build output).
    fn app_bundle(&self) -> Option<&'a [u8]> {
        self.app.filter(|app| ends_with_ci(app, b".app"))
    }
}

/// Run `f` with the environment of this process.
fn with_env<R>(f: impl FnOnce(&Env) -> R) -> R {
    let home = home_from_env();
    f(&Env {
        home: normalize_home(home.as_deref()),
        app: running_app(),
    })
}

/// The part of `exe` (a canonical path) that Grain protects as "the running
/// app": the outermost `*.app` bundle containing it, or the executable itself.
/// A leading `/System/Volumes/Data` is dropped, as in display paths.
fn app_unit(exe: &[u8]) -> Vec<u8> {
    let shown = match strip_dir(exe, b"/System/Volumes/Data") {
        Some(rest) if !rest.is_empty() => &exe[exe.len() - rest.len() - 1..],
        _ => exe,
    };
    let mut end = 0;
    for comp in shown.split(|&b| b == b'/') {
        end += comp.len();
        if ends_with_ci(comp, b".app") {
            return shown[..end].to_vec();
        }
        end += 1;
    }
    shown.to_vec()
}

/// Display path of the running app (see [`app_unit`]), read once. `None` when
/// the executable cannot be found or canonicalised: nothing extra is
/// protected then.
fn running_app() -> Option<&'static [u8]> {
    static APP: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    APP.get_or_init(|| {
        use std::os::unix::ffi::OsStrExt;
        let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
        Some(app_unit(exe.as_os_str().as_bytes()))
    })
    .as_deref()
}

/// [`is_protected`] with the environment (`$HOME`, the user under `sudo`,
/// the running app) read once, for checking many paths in a row: rule
/// evaluation asks for every candidate node, and reading the environment
/// each time cost a third of a pass.
#[derive(Debug, Clone)]
pub struct Protection {
    home: Option<String>,
    app: Option<&'static [u8]>,
}

impl Protection {
    /// The environment of this process, now.
    pub fn current() -> Protection {
        let home = home_from_env();
        Protection {
            home: normalize_home(home.as_deref()).map(str::to_string),
            app: running_app(),
        }
    }

    /// The protection of the user whose home is `home` (the running app as
    /// now), for callers that already know the home they judge.
    pub fn for_home(home: Option<&str>) -> Protection {
        Protection {
            home: normalize_home(home).map(str::to_string),
            app: running_app(),
        }
    }

    /// [`is_protected`] for a display path given as bytes.
    pub fn is_protected(&self, display_path: &[u8]) -> bool {
        is_protected_in(
            display_path,
            &Env {
                home: self.home.as_deref(),
                app: self.app,
            },
        )
    }
}

/// Whether `display_path` must never be touched. Protected are `/`, `/System`,
/// `/bin`, `/sbin`, `/usr` (but not `/usr/local`), `/private/etc`,
/// `/private/var/db` and `/Library/Apple` with everything below them; the
/// exact paths `$HOME`, `$HOME/Library`, `$HOME/Library/Mobile Documents`
/// and the folders of every app's caches and logs (`~/Library/Caches`,
/// `~/Library/Logs`, `~/.cache`); Grain's own data directory and its data
/// in any `~/Library` area (`Caches/Grain`, `dev.grain.*`); the places in
/// [`HOME_PROTECTED`] and macOS's `.GlobalPreferences*.plist`; the sign-in
/// files in [`HOME_CREDENTIALS`]
/// and any file with a sign-in name under `~/.cache` ([`is_credential_name`]);
/// every `*.photoslibrary`, inside and out; and
/// the running app (the outermost `*.app` bundle around the current
/// executable, or the executable itself outside a bundle).
///
/// Prefixes match whole path components (`/usrx` is not `/usr`). `IN_PACKAGE`
/// is a node flag rather than a path property and is checked by
/// [`safety_for`] and [`plan_cleanup`]. With `$HOME` unset the three
/// home-relative entries and the data directory are not recognised.
///
/// Matching is on bytes and case-sensitive: `display_path` must be canonical
/// and case-exact, as [`Index::display_path`] produces it. A path typed by a
/// user (`~/library`, a symlinked folder) must be canonicalised first.
pub fn is_protected(display_path: &str) -> bool {
    with_env(|env| is_protected_in(display_path.as_bytes(), env))
}

fn is_protected_in(path: &[u8], env: &Env) -> bool {
    let path = trim_slashes(path);
    env.app.is_some_and(|app| matches_prefix(path, app))
        || in_photos_library(path)
        || is_protected_place(path, env)
}

/// [`is_protected_in`] without the running app and the photo libraries: `/`,
/// the fixed prefixes, `/usr` but not `/usr/local`, the three home entries
/// and Grain's data directory. `path` has no trailing slash.
fn is_protected_place(path: &[u8], env: &Env) -> bool {
    if is_exact_place(path, env) {
        return true;
    }
    if PROTECTED_PREFIXES.iter().any(|p| matches_prefix(path, p)) {
        return true;
    }
    if matches_prefix(path, b"/usr") && !matches_prefix(path, b"/usr/local") {
        return true;
    }
    env.home
        .and_then(|h| strip_dir(path, h.as_bytes()))
        .is_some_and(|rest| {
            strip_dir(rest, DATA_DIR).is_some()
                || HOME_CREDENTIALS
                    .iter()
                    .chain(HOME_PROTECTED.iter())
                    .any(|c| strip_dir(rest, c.as_bytes()).is_some())
                || is_grains_own(rest)
                || strip_dir(rest, HOME_PREFERENCES).is_some_and(|inside| {
                    inside
                        .split(|&b| b == b'/')
                        .next()
                        .is_some_and(is_macos_settings_name)
                })
                || strip_dir(rest, HOME_CACHE.as_bytes()).is_some_and(|inside| {
                    inside
                        .split(|&b| b == b'/')
                        .any(|c| !c.is_empty() && is_credential_name(c))
                })
        })
}

/// Whether `rest` (a path below the home) is Grain's own app data: what
/// Grain keeps in any `~/Library` area under its name or bundle id
/// (`~/Library/Caches/Grain`, `~/Library/Preferences/dev.grain.Grain.plist`).
fn is_grains_own(rest: &[u8]) -> bool {
    let mut comps = rest.split(|&b| b == b'/');
    comps.next() == Some(b"Library")
        && comps.next().is_some()
        && comps
            .next()
            .is_some_and(|c| c == b"Grain" || c.starts_with(b"dev.grain."))
}

/// The places protected as exact paths, not with everything below: `/`,
/// `$HOME`, `$HOME/Library`, `$HOME/Library/Mobile Documents` and the
/// folders of every app's caches and logs (`~/Library/Caches`,
/// `~/Library/Logs`, `~/.cache`). `path` has no trailing slash.
fn is_exact_place(path: &[u8], env: &Env) -> bool {
    if path == b"/" {
        return true;
    }
    env.home
        .and_then(|h| strip_dir(path, h.as_bytes()))
        .is_some_and(|rest| {
            rest.is_empty()
                || rest == b"Library"
                || rest == b"Library/Mobile Documents"
                || HOME_ROOTS_OF_APP_DATA.contains(&rest)
        })
}

/// Whether `display_path` is protected only as itself: one of the places
/// [`is_protected`] names as an exact path (`/`, `$HOME`, `$HOME/Library`,
/// `$HOME/Library/Mobile Documents`) and protected by no other rule. Grain
/// never moves such a folder whole (and [`plan_cleanup`] refuses any folder
/// holding protected items), but what is inside is judged on its own, so a
/// UI should not present the folder as untouchable. Same matching rules as
/// [`is_protected`].
pub fn protects_only_itself(display_path: &str) -> bool {
    with_env(|env| protects_only_itself_in(display_path.as_bytes(), env))
}

fn protects_only_itself_in(path: &[u8], env: &Env) -> bool {
    let path = trim_slashes(path);
    is_exact_place(path, env)
        && !env.app.is_some_and(|app| matches_prefix(path, app))
        && !in_photos_library(path)
        && !(path != b"/" && PROTECTED_PREFIXES.iter().any(|p| matches_prefix(path, p)))
}

/// A path inside a `*.fcpbundle` that has a render, proxy or optimized media
/// folder at or above it.
fn is_fcp_media(path: &[u8]) -> bool {
    let mut in_bundle = false;
    for comp in path.split(|&b| b == b'/') {
        if in_bundle && FCP_MEDIA.iter().any(|m| comp.eq_ignore_ascii_case(m)) {
            return true;
        }
        in_bundle |= ends_with_ci(comp, b".fcpbundle");
    }
    false
}

/// The groups whose space the system owns and frees itself.
fn is_managed_group(group: Option<&str>) -> bool {
    matches!(
        group,
        Some(
            "Swap and sleep image"
                | "Spotlight index"
                | "FSEvents history"
                | "Apple Intelligence and speech"
        )
    )
}

/// `path` is at or below `~/Library/Developer/Xcode/DerivedData`.
fn is_derived_data(path: &[u8], home: Option<&str>) -> bool {
    home_rest(path, home)
        .and_then(|rest| strip_dir(rest, b"Library/Developer/Xcode/DerivedData"))
        .is_some()
}

/// The safety level for a node with classification `c`, display path
/// `display_path` and `Node.flags` `flags`. See the module docs for the
/// decision order.
pub fn safety_for(c: &Classification, display_path: &str, flags: u16) -> Safety {
    with_env(|env| safety_for_in(c, display_path.as_bytes(), flags, env))
}

fn safety_for_in(c: &Classification, path: &[u8], node_flags: u16, env: &Env) -> Safety {
    let in_package = node_flags & flags::IN_PACKAGE != 0;
    if matches!(c.category, Category::OtherAccounts | Category::MacOS) {
        return Safety::Protected;
    }
    if is_managed_group(c.group) && !in_package {
        return Safety::Managed;
    }
    if is_protected_in(path, env) {
        return Safety::Protected;
    }
    if is_fcp_media(path) {
        return Safety::Safe;
    }
    if in_package {
        return Safety::Protected;
    }
    match c.group {
        Some(
            "Package managers" | "App caches" | "Logs and diagnostics" | "iOS software updates",
        ) if !keeps_review(path, env.home) => return Safety::Safe,
        Some("Xcode") if is_derived_data(path, env.home) => return Safety::Safe,
        _ => {}
    }
    match c.project_part {
        Some(ProjectPart::BuildOutput) => Safety::Safe,
        _ => Safety::Review,
    }
}

/// Write `Node.safety` for every node. Run [`crate::classify::apply`] first: the
/// level is derived from the built-in category and group
/// ([`Index::builtin_category`], never a user rule's) and `Node.part`.
///
/// One pre-order pass builds each display path from its parent's, like
/// [`crate::classify::apply`]; `$HOME` is read once.
pub fn apply(index: &mut Index) {
    with_env(|env| apply_in(index, env));
}

/// [`apply`] as the user whose home is `home` instead of `$HOME`, with no
/// running app: an index built in memory for another user (the app's DEBUG
/// demo disk). Run [`crate::classify::apply_as`] first.
pub fn apply_as(index: &mut Index, home: &str) {
    apply_in(
        index,
        &Env {
            home: Some(home),
            app: None,
        },
    );
}

/// [`apply`] as the user whose home is `home`, with no running app, for
/// tests outside this module that build `/Users/<name>` trees.
#[cfg(any(test, feature = "testkit"))]
pub(crate) fn apply_with_home(index: &mut Index, home: Option<&str>) {
    apply_in(index, &Env { home, app: None });
}

fn apply_in(index: &mut Index, env: &Env) {
    let root_display = index.display_path(index.root()).into_bytes();
    run_pass(index, index.root(), root_display, env);
}

/// [`apply`] for the subtree of `id` only, after
/// [`Index::replace_children`] and [`crate::classify::apply_subtree`]. A
/// level depends on the node's own classification and its display path, so
/// the path is rebuilt from root → `id` and the normal pass runs on `id` and
/// everything below it. Does nothing for an id that is not
/// [`Index::is_live`].
pub fn apply_subtree(index: &mut Index, id: NodeId) {
    with_env(|env| apply_subtree_in(index, id, env));
}

fn apply_subtree_in(index: &mut Index, id: NodeId, env: &Env) {
    if index.is_live(id) {
        let path = pass_path(index, id);
        run_pass(index, id, path, env);
    }
}

/// The pre-order pass over `start`'s subtree; `start_path` is `start`'s
/// display path.
fn run_pass(index: &mut Index, start: NodeId, start_path: Vec<u8>, env: &Env) {
    // Display path of the node being visited, built from its parent's.
    let mut path: Vec<u8> = Vec::new();
    // `lens[d]` is the length of `path` for the ancestor at depth `d`.
    let mut lens: Vec<usize> = Vec::new();
    let mut stack = vec![(start, 0usize)];
    while let Some((id, depth)) = stack.pop() {
        match depth.checked_sub(1) {
            None => {
                path.clear();
                path.extend_from_slice(&start_path);
            }
            Some(up) => {
                path.truncate(lens.get(up).copied().unwrap_or(0));
                push_component(&mut path, index.name(id));
            }
        }
        lens.truncate(depth);
        lens.push(path.len());

        let node = index.node(id);
        // Built-in values: user category rules never change a level.
        let class = Classification {
            category: Category::from_u8(index.builtin_category(id)).unwrap_or(Category::Other),
            group: group_name(index.builtin_group(id)),
            owner: None,
            project_part: ProjectPart::from_u8(node.part),
        };
        let safety = safety_for_in(&class, &path, node.flags, env);
        stack.extend(index.children(id).map(|c| (c, depth + 1)));
        index.node_mut(id).safety = safety as u8;
    }
}

/// What a cleanup would do, worked out before anything is touched.
#[derive(Debug, Default)]
pub struct Plan {
    /// The nodes to act on, in the caller's order. Duplicates and nodes
    /// inside another target are left out: their bytes are already counted.
    pub targets: Vec<NodeId>,
    /// Allocated bytes of the targets.
    pub bytes: u64,
    /// Bytes that would actually come back: the targets' private sizes, so a
    /// clone that shares all its blocks counts 0.
    pub reclaimable: u64,
    /// Allocated bytes of the distinct files in the targets
    /// ([`crate::totals::of`]): a hard-linked file counts once.
    pub on_disk: u64,
    /// `on_disk - reclaimable`: blocks shared with clones or kept by other
    /// hard links.
    pub shared: u64,
    /// Targets that were turned down, with the reason: `Protected` for a
    /// protected or Managed item, `NotFound` for an id that is not in the
    /// index.
    pub refused: Vec<(NodeId, GrainError)>,
}

/// Paths that are protected as a whole and so must not be carried away inside
/// a bigger folder: the fixed prefixes, `$HOME` and its two protected folders,
/// Grain's data directory and the running app if it is a bundle (see
/// [`Env::app_bundle`]).
fn protected_roots(env: &Env) -> Vec<Vec<u8>> {
    let mut roots: Vec<Vec<u8>> = PROTECTED_PREFIXES.iter().map(|p| p.to_vec()).collect();
    roots.push(b"/usr".to_vec());
    if let Some(home) = env.home {
        let fixed = [&b""[..], b"Library", b"Library/Mobile Documents", DATA_DIR];
        let more = HOME_PROTECTED.iter().map(|p| p.as_bytes());
        for rel in fixed.into_iter().chain(more).chain(HOME_ROOTS_OF_APP_DATA) {
            let mut root = home.as_bytes().to_vec();
            if !rel.is_empty() {
                root.push(b'/');
                root.extend_from_slice(rel);
            }
            roots.push(root);
        }
    }
    roots.extend(env.app_bundle().map(<[u8]>::to_vec));
    roots
}

/// `path` is a proper ancestor of one of `roots`.
fn is_ancestor_of_any(path: &[u8], roots: &[Vec<u8>]) -> bool {
    let path = trim_slashes(path);
    roots.iter().any(|root| {
        root != path
            && match path {
                b"/" => true,
                _ => strip_dir(root, path).is_some(),
            }
    })
}

/// Per plan, for every node the descendant walk has finished with: whether
/// it, or something below it that the walk looks at, is protected (see
/// [`walk_protects`]). Shared by all targets of one plan, so the walk stops at
/// any node it has seen and every node is walked at most once.
type Memo = HashMap<NodeId, bool>;

#[cfg(test)]
thread_local! {
    /// Nodes entered by the descendant walk on this thread. Per thread, so
    /// tests running in parallel don't add to each other's count.
    static PLAN_VISITS: AtomicU64 = const { AtomicU64::new(0) };
}

/// Count one node entered by the descendant walk (tests only).
fn count_visit() {
    #[cfg(test)]
    PLAN_VISITS.with(|v| v.fetch_add(1, Ordering::Relaxed));
}

/// Whether the descendant walk counts `id`, at display path `path`, as
/// protected: [`flags::PROTECTED`], another account or macOS, a
/// `*.photoslibrary` by its own name, the running app bundle, or a protected
/// place ([`is_protected_place`]). What is inside a library needs no check of
/// its own: the walk meets the library first. A bare running executable
/// does not count (see [`Env::app_bundle`]).
fn walk_protects(index: &Index, id: NodeId, path: &[u8], env: &Env) -> bool {
    let node = index.node(id);
    let path = trim_slashes(path);
    node.flags & flags::PROTECTED != 0
        || is_other_account_or_macos(index.builtin_category(id))
        || ends_with_ci(index.name(id), b".photoslibrary")
        || env
            .app_bundle()
            .is_some_and(|app| matches_prefix(path, app))
        || is_protected_place(path, env)
}

/// A folder on the walk's stack: its id, the length of `path` for it, and its
/// children not looked at yet.
struct Frame<I> {
    id: NodeId,
    len: usize,
    children: I,
}

/// `id` (whose display path is `base`) or some node below it is protected
/// (see [`walk_protects`]). Nodes inside a package are not looked at: a
/// folder holding a `Foo.app` may go as a whole. A depth-first walk with
/// incremental display paths that skips every node already in `memo` and
/// records each node it finishes; on the first protected node it records the
/// folders on its stack as protected and stops.
fn contains_protected(index: &Index, id: NodeId, base: &[u8], env: &Env, memo: &mut Memo) -> bool {
    if let Some(&known) = memo.get(&id) {
        return known;
    }
    // `id` itself first: a later target above it reads this memo entry, so it
    // must not say false for a protected `id`, whatever `refusal` checked.
    if walk_protects(index, id, base, env) {
        memo.insert(id, true);
        return true;
    }
    count_visit();
    let mut path = base.to_vec();
    let mut stack = vec![Frame {
        id,
        len: path.len(),
        children: index.children(id),
    }];
    while let Some(top) = stack.last_mut() {
        let Some(child) = top.children.next() else {
            memo.insert(top.id, false);
            stack.pop();
            continue;
        };
        let protected = match memo.get(&child) {
            Some(&known) => known,
            None if index.node(child).flags & flags::IN_PACKAGE != 0 => {
                count_visit();
                memo.insert(child, false);
                false
            }
            None => {
                count_visit();
                path.truncate(top.len);
                push_component(&mut path, index.name(child));
                let protected = walk_protects(index, child, &path, env);
                if protected {
                    memo.insert(child, true);
                } else {
                    stack.push(Frame {
                        id: child,
                        len: path.len(),
                        children: index.children(child),
                    });
                }
                protected
            }
        };
        if protected {
            // Every folder on the stack holds `child`.
            for frame in &stack {
                memo.insert(frame.id, true);
            }
            return true;
        }
    }
    false
}

fn is_other_account_or_macos(category: u8) -> bool {
    matches!(
        Category::from_u8(category),
        Some(Category::OtherAccounts | Category::MacOS)
    )
}

/// The reason `id` must not be planned, if any. Protection is worked out
/// here again from the path and the flags, not read from `Node.safety` alone,
/// and covers what the target contains. A Managed target, stored or derived
/// from its group, is refused as well: macOS frees that space itself.
fn refusal(
    index: &Index,
    id: NodeId,
    env: &Env,
    roots: &[Vec<u8>],
    memo: &mut Memo,
) -> Option<GrainError> {
    let node = index.node(id);
    let display = index.display_path(id);
    let protected = node.flags & (flags::IN_PACKAGE | flags::PROTECTED) != 0
        || matches!(
            Safety::from_u8(node.safety),
            Some(Safety::Protected | Safety::Managed)
        )
        || is_managed_group(group_name(index.builtin_group(id)))
        || is_other_account_or_macos(index.builtin_category(id))
        || is_protected_in(display.as_bytes(), env)
        || is_ancestor_of_any(display.as_bytes(), roots)
        || contains_protected(index, id, display.as_bytes(), env, memo);
    protected.then(|| GrainError::Protected(index.path(id)))
}

/// Some proper ancestor of `id` is in `set`. `memo` remembers the answer for
/// every folder walked through (whether a proper ancestor of it is in `set`;
/// such a folder is not in `set` itself), so over one plan each folder is
/// walked through once.
fn has_ancestor_in(
    index: &Index,
    id: NodeId,
    set: &HashSet<NodeId>,
    memo: &mut HashMap<NodeId, bool>,
) -> bool {
    let mut walked = Vec::new();
    let mut found = false;
    let mut cur = index.node(id).parent;
    // A valid index has no cycles; the bound keeps a corrupt one finite.
    for _ in 0..index.len() {
        if cur as usize >= index.len() {
            break;
        }
        let parent = NodeId(cur);
        if set.contains(&parent) {
            found = true;
            break;
        }
        if let Some(&known) = memo.get(&parent) {
            found = known;
            break;
        }
        walked.push(parent);
        cur = index.node(parent).parent;
    }
    for folder in walked {
        memo.insert(folder, found);
    }
    found
}

/// Plan removing `targets`. A target is refused with
/// [`GrainError::Protected`] when it is protected (see [`is_protected`]), is
/// Managed (by its stored level or by its group), is inside a package,
/// belongs to another account or macOS, is an ancestor of a protected path
/// (`/Users`, `~/Library/Application Support`, a folder holding the running
/// app bundle) or contains a node that is protected by path, carries
/// [`flags::PROTECTED`], belongs to another account or macOS, or is a
/// `*.photoslibrary` (inside `~/Pictures`, say). Packages inside a target do
/// not block it. A running executable outside a `*.app` bundle is protected
/// itself but does not protect the folders holding it. Ids that are not
/// [`Index::is_live`] (outside the index, or removed) are refused with
/// [`GrainError::NotFound`] and an empty path.
///
/// A symlink is planned as the link itself, never its target. A hard-link
/// duplicate adds no bytes, as in the folder rollups. A file with another
/// hard link ([`flags::HARDLINKED`]) adds its bytes but nothing to
/// `reclaimable`, since the other link keeps the data; a folder's private
/// size already leaves such files out. Duplicate targets and targets inside
/// another accepted target are dropped, from `refused` too: the accepted
/// ancestor already carries them.
///
/// Linear in the size of the index: targets are decided descendants first,
/// and the walk below each target stops at nodes an earlier target covered.
///
/// The plan only describes; run [`recheck`] on each target right before
/// acting on it.
pub fn plan_cleanup(index: &Index, targets: &[NodeId]) -> Plan {
    with_env(|env| plan_cleanup_in(index, targets, env))
}

fn plan_cleanup_in(index: &Index, targets: &[NodeId], env: &Env) -> Plan {
    let roots = protected_roots(env);
    let mut seen = HashSet::new();
    // Every distinct target, in the caller's order.
    let distinct: Vec<NodeId> = targets
        .iter()
        .copied()
        .filter(|&id| seen.insert(id))
        .collect();
    // A parent's id is always below its children's (the builder adds parents
    // first; `validate` checks it), so descending ids decide every target
    // after all the targets below it, whose walks are then in the memo.
    let mut order: Vec<usize> = (0..distinct.len()).collect();
    order.sort_unstable_by_key(|&i| Reverse(distinct[i]));
    let mut verdicts: Vec<Option<GrainError>> = distinct.iter().map(|_| None).collect();
    let mut memo = Memo::new();
    for i in order {
        let id = distinct[i];
        verdicts[i] = if !index.is_live(id) {
            Some(GrainError::NotFound(PathBuf::new()))
        } else {
            refusal(index, id, env, &roots, &mut memo)
        };
    }
    let accepted: HashSet<NodeId> = distinct
        .iter()
        .zip(&verdicts)
        .filter(|(_, verdict)| verdict.is_none())
        .map(|(&id, _)| id)
        .collect();
    let mut covered = HashMap::new();
    let mut plan = Plan::default();
    for (id, verdict) in distinct.into_iter().zip(verdicts) {
        if id.index() < index.len() && has_ancestor_in(index, id, &accepted, &mut covered) {
            continue;
        }
        match verdict {
            Some(err) => plan.refused.push((id, err)),
            None => {
                let node = index.node(id);
                if node.flags & flags::HARDLINK_DUP == 0 {
                    plan.bytes = plan.bytes.saturating_add(node.allocated);
                    if node.flags & flags::HARDLINKED == 0 {
                        plan.reclaimable = plan.reclaimable.saturating_add(node.private);
                    }
                }
                plan.targets.push(id);
            }
        }
    }
    plan.on_disk = crate::totals::of(index, &plan.targets).on_disk;
    plan.shared = plan.on_disk.saturating_sub(plan.reclaimable);
    plan
}

/// What [`recheck`] found on disk for a node that still matches the scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    /// The node's real path, [`Index::path`].
    pub path: PathBuf,
    /// The entry's `st_dev`, equal to [`Index::root_dev`].
    pub dev: i32,
    /// The entry's inode, equal to the node's.
    pub inode: u64,
}

/// The entry type in `mode` (`st_mode`).
fn obj_type(mode: libc::mode_t) -> ObjType {
    match mode & libc::S_IFMT {
        libc::S_IFDIR => ObjType::Dir,
        libc::S_IFLNK => ObjType::Symlink,
        libc::S_IFREG => ObjType::File,
        _ => ObjType::Other,
    }
}

/// `st_dev` as the scan records it in [`Index::root_dev`]: the `u64` that
/// `MetadataExt::dev` returns, truncated to `i32`.
#[allow(clippy::unnecessary_cast)] // `dev_t` is `u64` on Linux, `i32` on macOS.
fn dev_of(st: &FileStat) -> i32 {
    st.st_dev as u64 as i32
}

/// The public error for a failed step of the walk to `path`. A symlink
/// (`ELOOP` under `O_NOFOLLOW`) or a non-folder (`ENOTDIR`) where the scan saw
/// a folder means the path no longer leads where it did.
fn walk_error(e: Errno, path: PathBuf) -> GrainError {
    match e {
        Errno::ELOOP | Errno::ENOTDIR => GrainError::Changed(path),
        Errno::ENOENT => GrainError::NotFound(path),
        Errno::EACCES | Errno::EPERM => GrainError::PermissionDenied(path),
        _ => GrainError::Io {
            path,
            source: e.into(),
        },
    }
}

#[cfg(test)]
thread_local! {
    /// Names that [`is_dataless_now`] reports as dataless on this thread, so
    /// tests on a file system without `SF_DATALESS` can exercise the checks.
    static FAKE_DATALESS: std::cell::RefCell<Vec<Vec<u8>>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

/// `st_flags` of `st` (macOS; elsewhere there are none).
#[cfg(target_os = "macos")]
fn st_flags(st: &FileStat) -> u32 {
    st.st_flags
}

#[cfg(not(target_os = "macos"))]
fn st_flags(_st: &FileStat) -> u32 {
    0
}

/// The entry `name`, stated as `st`, is dataless (an iCloud placeholder)
/// now. Looking anything up inside a dataless folder would download it.
fn is_dataless_now(st: &FileStat, name: &[u8]) -> bool {
    #[cfg(test)]
    if FAKE_DATALESS.with(|names| names.borrow().iter().any(|n| n == name)) {
        return true;
    }
    #[cfg(not(test))]
    let _ = name;
    crate::scan::attrs::is_dataless(st_flags(st))
}

/// Why [`stat_nofollow`] stopped.
enum WalkStop {
    /// A system call failed.
    Errno(Errno),
    /// A folder on the way, or the entry itself, is dataless now.
    Dataless,
}

impl From<Errno> for WalkStop {
    fn from(e: Errno) -> WalkStop {
        WalkStop::Errno(e)
    }
}

/// `lstat` of `id`, reached from the scan root one folder at a time without
/// following a symlink: the root is opened as a folder, every folder below it
/// with `O_NOFOLLOW`, and the last component is stated with
/// `AT_SYMLINK_NOFOLLOW`. The root node itself is stated by its path, again
/// without following a symlink. Every folder is stated before it is opened,
/// and the walk stops at one that is dataless (see [`is_dataless_now`]), so
/// no lookup ever runs inside an evicted folder; a dataless entry at the end
/// stops it too.
fn stat_nofollow(index: &Index, id: NodeId) -> std::result::Result<FileStat, WalkStop> {
    let root = index.root_path();
    let lineage = index.lineage(id);
    let checked = |st: FileStat, folder: NodeId| {
        if is_dataless_now(&st, index.name(folder)) {
            Err(WalkStop::Dataless)
        } else {
            Ok(st)
        }
    };
    let Some((&last, folders)) = lineage.split_last().filter(|(_, up)| !up.is_empty()) else {
        let st = fstatat(AT_FDCWD, &root, AtFlags::AT_SYMLINK_NOFOLLOW)?;
        return checked(st, index.root());
    };
    // Followed like the `open` below.
    checked(fstatat(AT_FDCWD, &root, AtFlags::empty())?, index.root())?;
    let mut dir = open(
        &root,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    // `folders[0]` is the root, already open.
    for &folder in &folders[1..] {
        let name = OsStr::from_bytes(index.name(folder));
        checked(fstatat(&dir, name, AtFlags::AT_SYMLINK_NOFOLLOW)?, folder)?;
        dir = openat(
            &dir,
            name,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )?;
    }
    let st = fstatat(
        &dir,
        OsStr::from_bytes(index.name(last)),
        AtFlags::AT_SYMLINK_NOFOLLOW,
    )?;
    checked(st, last)
}

/// Check that `id` still is what the scan saw, right before an action, and
/// return what was found.
///
/// Walks from the scan root to the node without following a symlink at any
/// step (see [`stat_nofollow`]), so a folder on the way that was swapped for
/// a symlink gives [`GrainError::Changed`] even when the link leads to the
/// same file. Also [`GrainError::Changed`] when the entry is on another
/// device than [`Index::root_dev`], or the inode, the entry type or the mtime
/// (whole seconds) differ, or, for anything but a folder, the logical size. A
/// folder's stored size is the sum over its children, not its own size, so it
/// is not compared; its children are rechecked on their own. A path that is
/// gone gives [`GrainError::NotFound`], an unreadable one
/// [`GrainError::PermissionDenied`], an id that is not [`Index::is_live`]
/// (outside the index, or removed) [`GrainError::NotFound`] with an empty
/// path. A folder on the way, or the entry itself, that is dataless now
/// (iCloud evicted it since the scan) gives [`GrainError::Changed`] without
/// anything inside it being looked up. Read-only.
///
/// Turns off dataless materialization for the process first, as a scan does,
/// since a process may load a snapshot and recheck without ever scanning.
pub fn recheck(index: &Index, id: NodeId) -> Result<Verified> {
    // Idempotent and one system call. A failure leaves the walk's own
    // dataless checks, so it is not fatal.
    let _ = crate::scan::attrs::disable_dataless_materialization();
    if !index.is_live(id) {
        return Err(GrainError::NotFound(PathBuf::new()));
    }
    let path = index.path(id);
    let st = match stat_nofollow(index, id) {
        Ok(st) => st,
        Err(WalkStop::Errno(e)) => return Err(walk_error(e, path)),
        Err(WalkStop::Dataless) => return Err(GrainError::Changed(path)),
    };
    let node = index.node(id);
    let kind = obj_type(st.st_mode);
    let dev = dev_of(&st);
    let same = dev == index.root_dev()
        && st.st_ino == node.inode
        && kind == node.obj_type()
        && st.st_mtime == node.mtime
        && (kind == ObjType::Dir || st.st_size as u64 == node.logical);
    if same {
        Ok(Verified {
            path,
            dev,
            inode: node.inode,
        })
    } else {
        Err(GrainError::Changed(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classify::{self, group_name};
    use crate::index::IndexBuilder;
    use crate::scan::attrs::{ObjType, RawEntry};
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::collections::HashMap;
    use std::fs::{self, File};
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    const ME: &str = "/Users/me";

    fn env() -> Env<'static> {
        Env {
            home: Some(ME),
            app: None,
        }
    }

    fn no_env() -> Env<'static> {
        Env {
            home: None,
            app: None,
        }
    }

    fn home() -> String {
        std::env::var("HOME").expect("HOME is set")
    }

    fn entry(name: &[u8], kind: ObjType, allocated: u64) -> RawEntry {
        RawEntry {
            name: name.to_vec(),
            kind,
            dev: 1,
            inode: 1,
            link_count: 1,
            logical: allocated,
            allocated,
            private_size: None,
            clone_id: None,
            mtime: 0,
            flags: 0,
            mount_point: false,
        }
    }

    /// An in-memory index rooted at the Data volume, so display paths are
    /// absolute macOS paths (`/Users/me/...`) on any host.
    struct Tree {
        builder: IndexBuilder,
        ids: HashMap<String, NodeId>,
    }

    impl Tree {
        fn new() -> Tree {
            Tree::at(Path::new("/System/Volumes/Data"))
        }

        /// A tree rooted at `root`; paths given to [`Tree::add`] are relative
        /// to it.
        fn at(root: &Path) -> Tree {
            let builder = IndexBuilder::new(root);
            let mut ids = HashMap::new();
            ids.insert(String::new(), builder.root());
            Tree { builder, ids }
        }

        /// Add `path` (relative to `/`), creating missing parent folders.
        fn add(&mut self, path: &str, e: RawEntry, node_flags: u16) -> NodeId {
            let (parent, _) = path.rsplit_once('/').unwrap_or(("", path));
            let parent_id = match self.ids.get(parent) {
                Some(&id) => id,
                None => self.add(parent, entry(b"", ObjType::Dir, 0), 0),
            };
            let name = path.rsplit('/').next().expect("name");
            let e = RawEntry {
                name: name.as_bytes().to_vec(),
                ..e
            };
            let id = self.builder.add(parent_id, &e, node_flags);
            self.ids.insert(path.to_string(), id);
            id
        }

        fn file(&mut self, path: &str, size: u64) -> NodeId {
            self.add(path, entry(b"", ObjType::File, size), 0)
        }

        fn file_flags(&mut self, path: &str, size: u64, node_flags: u16) -> NodeId {
            self.add(path, entry(b"", ObjType::File, size), node_flags)
        }

        fn dir(&mut self, path: &str, node_flags: u16) -> NodeId {
            self.add(path, entry(b"", ObjType::Dir, 0), node_flags)
        }

        fn id(&self, path: &str) -> NodeId {
            self.ids[path]
        }

        /// Classify and apply safety as the user `/Users/me`.
        fn finish(self) -> Index {
            let mut index = self.builder.finish();
            classify::apply_with_home(&mut index, Some(ME));
            apply_in(&mut index, &env());
            index
        }
    }

    fn level(index: &Index, path: &str) -> Safety {
        let id = index
            .find(Path::new(path))
            .unwrap_or_else(|| panic!("no node {path}"));
        Safety::from_u8(index.node(id).safety).unwrap_or_else(|| panic!("safety not set: {path}"))
    }

    fn class(
        category: Category,
        group: Option<&'static str>,
        part: Option<ProjectPart>,
    ) -> Classification<'static> {
        Classification {
            category,
            group,
            owner: None,
            project_part: part,
        }
    }

    fn plain(path: &str, node_flags: u16) -> Safety {
        safety_for_in(
            &class(Category::Other, None, None),
            path.as_bytes(),
            node_flags,
            &env(),
        )
    }

    fn grouped(group: &'static str, path: &str, node_flags: u16) -> Safety {
        safety_for_in(
            &class(Category::Developer, Some(group), None),
            path.as_bytes(),
            node_flags,
            &env(),
        )
    }

    fn scanned(f: &Fixture) -> Index {
        scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("scan")
        .index
    }

    fn at(index: &Index, rel: &str) -> NodeId {
        index
            .find(&index.root_path().join(rel))
            .unwrap_or_else(|| panic!("no node {rel}"))
    }

    // The six tests from the brief.

    #[test]
    fn protected_paths() {
        assert!(is_protected("/System/Library/Kernels"));
        assert!(!is_protected("/usr/local/bin/x"));
        assert!(is_protected(&home()));
    }

    #[test]
    fn plan_refuses_protected_and_in_package() {
        let mut f = Fixture::new();
        f.file("Foo.app/Contents/MacOS/foo", 4096)
            .file("keep/big.bin", 8192);
        let index = scanned(&f);
        let inner = at(&index, "Foo.app/Contents/MacOS/foo");
        assert!(index.node(inner).flags & flags::IN_PACKAGE != 0);
        let keep = at(&index, "keep/big.bin");

        let plan = plan_cleanup(&index, &[inner, keep]);

        assert_eq!(plan.targets, vec![keep]);
        assert_eq!(plan.bytes, index.node(keep).allocated);
        assert_eq!(plan.refused.len(), 1);
        assert_eq!(plan.refused[0].0, inner);
        assert!(matches!(&plan.refused[0].1, GrainError::Protected(p) if p == &index.path(inner)));
    }

    #[test]
    fn plan_counts_clone_private_size_as_reclaimable() {
        let mut t = Tree::new();
        let clone = t.add(
            "Users/me/Movies/clone.mov",
            RawEntry {
                private_size: Some(0),
                ..entry(b"", ObjType::File, 1_000_000)
            },
            0,
        );
        let index = t.builder.finish();
        assert!(index.node(clone).flags & flags::CLONE != 0);

        let plan = plan_cleanup(&index, &[clone]);

        assert_eq!(plan.targets, vec![clone]);
        assert_eq!(plan.bytes, 1_000_000);
        assert_eq!(plan.reclaimable, 0);
        assert!(plan.refused.is_empty());
    }

    #[test]
    fn recheck_detects_modification() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let index = scanned(&f);
        let id = at(&index, "a/data.bin");
        recheck(&index, id).expect("unchanged file passes");

        // Rewrite in place (same inode) and pin the mtime back: only the size
        // differs.
        let path = f.root().join("a/data.bin");
        let old = fs::metadata(&path).expect("stat");
        fs::write(&path, vec![1u8; 2500]).expect("rewrite");
        File::options()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(old.modified().expect("mtime"))
            .expect("set mtime");
        let new = fs::metadata(&path).expect("stat");
        assert_eq!((new.ino(), new.mtime()), (old.ino(), old.mtime()));

        assert!(matches!(recheck(&index, id), Err(GrainError::Changed(_))));
    }

    #[test]
    fn recheck_detects_replacement() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let index = scanned(&f);
        let id = at(&index, "a/data.bin");
        let original = f.root().join("a/data.bin");
        let old = fs::metadata(&original).expect("stat");

        // Same name, size and mtime; only the inode differs.
        let beside = f.root().join("a/data.new");
        fs::write(&beside, vec![0xA5u8; 1000]).expect("write replacement");
        File::options()
            .write(true)
            .open(&beside)
            .expect("open")
            .set_modified(old.modified().expect("mtime"))
            .expect("set mtime");
        fs::rename(&beside, &original).expect("rename over original");

        assert!(matches!(recheck(&index, id), Err(GrainError::Changed(_))));
    }

    #[test]
    fn recheck_returns_the_verified_identity() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let index = scanned(&f);
        assert_ne!(index.root_dev(), 0);
        let id = at(&index, "a/data.bin");

        let v = recheck(&index, id).expect("unchanged file passes");

        assert_eq!(v.inode, index.node(id).inode);
        assert_eq!(v.dev, index.root_dev());
        assert_eq!(v.path, index.path(id));
    }

    #[test]
    fn recheck_refuses_symlinked_parent() {
        let mut f = Fixture::new();
        f.file("a/f", 100);
        let index = scanned(&f);
        let id = at(&index, "a/f");
        recheck(&index, id).expect("unchanged file passes");

        // The same file, reached through a symlink where the folder was.
        fs::rename(f.root().join("a"), f.root().join("a2")).expect("rename");
        std::os::unix::fs::symlink("a2", f.root().join("a")).expect("symlink");
        let followed = fs::metadata(f.root().join("a/f")).expect("stat through link");
        assert_eq!(followed.ino(), index.node(id).inode);

        assert!(matches!(
            recheck(&index, id),
            Err(GrainError::Changed(p)) if p == index.path(id)
        ));
    }

    #[test]
    fn recheck_refuses_other_device() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let mut index = scanned(&f);
        let id = at(&index, "a/data.bin");
        recheck(&index, id).expect("unchanged file passes");

        let real = index.root_dev();
        index.set_root_dev(real.wrapping_add(1));

        assert!(matches!(recheck(&index, id), Err(GrainError::Changed(_))));
        assert!(matches!(
            recheck(&index, index.root()),
            Err(GrainError::Changed(_))
        ));
    }

    #[test]
    fn symlink_target_is_never_planned() {
        let mut f = Fixture::new();
        f.file("real/big.bin", 1_000_000)
            .symlink("real/big.bin", "links/link");
        let index = scanned(&f);
        let link = at(&index, "links/link");
        let big = at(&index, "real/big.bin");
        assert_eq!(index.node(link).obj_type(), ObjType::Symlink);

        let plan = plan_cleanup(&index, &[link]);

        assert_eq!(plan.targets, vec![link]);
        assert!(!plan.targets.contains(&big));
        assert_eq!(plan.bytes, index.node(link).allocated);
        assert!(plan.bytes < 1_000_000);
        assert!(plan.refused.is_empty());
    }

    // Rulings.

    #[test]
    fn safety_discriminants_and_from_u8() {
        assert_eq!(Safety::Safe as u8, 1);
        assert_eq!(Safety::Review as u8, 2);
        assert_eq!(Safety::Managed as u8, 3);
        assert_eq!(Safety::Protected as u8, 4);
        assert_eq!(Safety::from_u8(0), None);
        assert_eq!(Safety::from_u8(5), None);
        for s in [
            Safety::Safe,
            Safety::Review,
            Safety::Managed,
            Safety::Protected,
        ] {
            assert_eq!(Safety::from_u8(s as u8), Some(s));
        }
    }

    #[test]
    fn protected_prefixes_match_at_component_boundaries() {
        for p in [
            "/",
            "/System",
            "/System/Library/CoreServices",
            "/bin/sh",
            "/sbin",
            "/usr",
            "/usr/bin/ls",
            "/usr/localx",
            "/private/etc/hosts",
            "/private/var/db/dslocal",
            "/Library/Apple/System",
            "/Library/Apple",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/usrx",
            "/usrx/bin",
            "/usr/local",
            "/usr/local/bin/x",
            "/binary",
            "/sbinx",
            "/Systems",
            "/private",
            "/private/etcetera",
            "/private/var/dbx",
            "/private/var/folders/zz",
            "/Library",
            "/Library/Application Support",
            "/Library/Apples",
            "/Users",
            "/Applications/Foo.app",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
    }

    #[test]
    fn credential_files_under_the_cache_folder_are_protected() {
        for p in [
            "/Users/me/.cache/huggingface/token",
            "/Users/me/.cache/huggingface/stored_tokens",
            "/Users/me/.cache/huggingface/stored_tokens/x",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/Users/me/.cache/huggingface",
            "/Users/me/.cache/huggingface/hub",
            "/Users/me/.cache/huggingface/tokens",
            "/Users/you/.cache/huggingface/token",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        assert!(!is_protected_in(
            b"/Users/me/.cache/huggingface/token",
            &no_env()
        ));
        assert!(HOME_CREDENTIALS.contains(&".cache/huggingface/token"));
    }

    #[test]
    fn backups_assistant_histories_and_macos_settings_are_protected() {
        for p in [
            "/Users/me/Library/Application Support/MobileSync/Backup",
            "/Users/me/Library/Application Support/MobileSync/Backup/00008030-ABC/Manifest.db",
            "/Users/me/.claude/projects",
            "/Users/me/.claude/projects/-Users-me-old/session.jsonl",
            "/Users/me/.codex/sessions/2025/rollout.jsonl",
            "/Users/me/.gemini/tmp/abc/chat.json",
            "/Users/me/Library/Preferences/ByHost",
            "/Users/me/Library/Preferences/ByHost/com.apple.x.ABCD.plist",
            "/Users/me/Library/Preferences/loginwindow.plist",
            "/Users/me/Library/Preferences/.GlobalPreferences.plist",
            "/Users/me/Library/Preferences/.GlobalPreferences_m.plist",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/Users/me/Library/Application Support/MobileSync",
            "/Users/me/.claude",
            "/Users/me/.claude/settings.json",
            "/Users/me/.codex",
            "/Users/me/Library/Preferences",
            "/Users/me/Library/Preferences/com.example.app.plist",
            "/Users/you/.claude/projects/x",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        // Their folders are ancestors of protected places: never moved whole.
        let roots = protected_roots(&env());
        for p in [
            "/Users/me/.claude",
            "/Users/me/Library/Application Support/MobileSync",
        ] {
            assert!(is_ancestor_of_any(p.as_bytes(), &roots), "{p}");
        }
    }

    #[test]
    fn grains_own_app_data_is_protected() {
        for p in [
            "/Users/me/Library/Caches/Grain",
            "/Users/me/Library/Caches/dev.grain.Grain/x",
            "/Users/me/Library/Preferences/dev.grain.Grain.plist",
            "/Users/me/Library/Preferences/dev.grain.Grain.audit.plist",
            "/Users/me/Library/HTTPStorages/dev.grain.Grain",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/Users/me/Library/Caches/Grainy",
            "/Users/me/Library/Caches/com.example.grain",
            "/Users/me/Documents/Grain",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
    }

    #[test]
    fn folders_of_every_apps_caches_and_logs_protect_only_themselves() {
        for p in [
            "/Users/me/Library/Caches",
            "/Users/me/Library/Logs",
            "/Users/me/.cache",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
            assert!(protects_only_itself_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/Users/me/Library/Caches/com.example.app",
            "/Users/me/Library/Logs/App",
            "/Users/me/.cache/pip",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
    }

    #[test]
    fn plan_never_moves_the_caches_folder_whole() {
        let mut t = Tree::new();
        t.file("Users/me/Library/Caches/com.example.a/x", 10);
        let caches = t.id("Users/me/Library/Caches");
        let app = t.id("Users/me/Library/Caches/com.example.a");
        let index = t.builder.finish();
        let plan = plan_cleanup_in(&index, &[caches, app], &env());
        assert_eq!(refused_ids(&plan), vec![caches]);
        assert_eq!(plan.targets, vec![app]);
    }

    #[test]
    fn protection_answers_as_is_protected_does() {
        let p = Protection::current();
        let home = home();
        for path in [
            "/".to_string(),
            "/System/Library".to_string(),
            "/usr/local/bin".to_string(),
            home.clone(),
            format!("{home}/Library"),
            format!("{home}/Library/Caches"),
            format!("{home}/.cache/gh/token"),
            format!("{home}/Pictures/Photos Library.photoslibrary/x"),
            "/Applications/Foo.app".to_string(),
        ] {
            assert_eq!(
                p.is_protected(path.as_bytes()),
                is_protected(&path),
                "{path}"
            );
        }
    }

    #[test]
    fn credential_looking_files_anywhere_under_the_cache_folder_are_protected() {
        for p in [
            "/Users/me/.cache/gh/token",
            "/Users/me/.cache/tool/stored_tokens/a",
            "/Users/me/.cache/gcloud/credentials.db",
            "/Users/me/.cache/x/y/credentials",
            "/Users/me/.cache/certs/client.pem",
            "/Users/me/.cache/ssh/id.key",
            "/Users/me/.cache/app/auth.json",
            "/Users/me/.cache/app/auth_v2.json",
            "/Users/me/.cache/app/Auth-Token.JSON",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/Users/me/.cache/gh",
            "/Users/me/.cache/app/tokens.txt",
            "/Users/me/.cache/app/author.txt",
            "/Users/me/.cache/app/keys",
            "/Users/me/.cache/app/auth.jsonl",
            // Only under `~/.cache`.
            "/Users/me/Library/Caches/app/token",
            "/Users/me/Projects/site/server.key",
            "/Users/you/.cache/gh/token",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        assert!(is_credential_name(b"token"));
        assert!(is_credential_name(b"credentials.json"));
        assert!(!is_credential_name(b"tokenizer.json"));
    }

    #[test]
    fn protected_home_entries_are_exact() {
        for p in [
            "/Users/me",
            "/Users/me/",
            "/Users/me/Library",
            "/Users/me/Library/Mobile Documents",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/Users/me2",
            "/Users/me/Documents",
            "/Users/me/Library/Caches/x",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/x",
            "/Users/me/Library/Application Support",
            "/Users/you",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        // Without a home only the home-relative entries are off.
        assert!(!is_protected_in(b"/Users/me", &no_env()));
        assert!(!is_protected_in(b"/Users/me/Library", &no_env()));
        assert!(is_protected_in(b"/System/x", &no_env()));
        assert!(is_protected_in(b"/", &no_env()));
        // The public wrapper reads $HOME.
        let lib = format!("{}/Library", home());
        assert!(is_protected(&lib));
    }

    /// Hand check bug 9: the exact places protect only themselves; what is
    /// below them, or elsewhere, is not such a place (and stays as
    /// protected, or not, as before).
    #[test]
    fn exact_places_protect_only_themselves() {
        for p in [
            "/",
            "/Users/me",
            "/Users/me/",
            "/Users/me/Library",
            "/Users/me/Library/Mobile Documents",
        ] {
            assert!(protects_only_itself_in(p.as_bytes(), &env()), "{p}");
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/System",
            "/usr",
            "/Users/me/Documents",
            "/Users/me/Library/Caches/x",
            "/Users/me/Library/Application Support/Grain",
            "/Users/mel",
            "/Users/ana",
        ] {
            assert!(!protects_only_itself_in(p.as_bytes(), &env()), "{p}");
        }
        assert!(!protects_only_itself_in(b"/Users/me", &no_env()));
        assert!(protects_only_itself_in(b"/", &no_env()));
        let slash_home = Env {
            home: normalize_home(Some("/Users/me/")),
            app: None,
        };
        assert!(protects_only_itself_in(b"/Users/me", &slash_home));
        // Protected by another rule too: not "only itself".
        let app_home = Env {
            home: Some(ME),
            app: Some(b"/Users/me"),
        };
        assert!(!protects_only_itself_in(b"/Users/me", &app_home));
        // The public wrapper reads $HOME.
        assert!(protects_only_itself(&home()));
        assert!(!protects_only_itself(&format!("{}/Documents", home())));
    }

    #[test]
    fn grain_data_dir_is_protected_with_everything_below() {
        let dir = "/Users/me/Library/Application Support/Grain";
        assert!(is_protected_in(dir.as_bytes(), &env()));
        assert!(is_protected_in(
            format!("{dir}/snapshots/vol.bin").as_bytes(),
            &env()
        ));
        assert!(!is_protected_in(
            b"/Users/me/Library/Application Support/GrainX/a",
            &env()
        ));
        assert!(!is_protected_in(
            b"/Users/me/Library/Application Support/Other",
            &env()
        ));
    }

    #[test]
    fn photoslibrary_is_one_protected_unit() {
        for p in [
            "/Users/me/Pictures/Photos Library.photoslibrary",
            "/Users/me/Pictures/Photos Library.photoslibrary/originals/A/a.heic",
            "/Volumes/X/Old.PhotosLibrary/database/Photos.sqlite",
        ] {
            assert!(is_protected_in(p.as_bytes(), &env()), "{p}");
        }
        for p in [
            "/Users/me/Pictures/x.photoslibraryx/a",
            "/Users/me/Pictures/photoslibrary",
            "/Users/me/Pictures/.photoslibrary",
            "/Users/me/Pictures",
        ] {
            assert!(!is_protected_in(p.as_bytes(), &env()), "{p}");
        }
    }

    #[test]
    fn decision_order() {
        let nonsense = class(Category::Developer, Some("Package managers"), None);
        // 3. A protected path beats every later step, even a Safe group.
        assert_eq!(
            safety_for_in(&nonsense, b"/usr/lib/x", 0, &env()),
            Safety::Protected
        );
        assert_eq!(
            safety_for_in(
                &nonsense,
                b"/System/Foo.fcpbundle/Render Files/r.mov",
                0,
                &env()
            ),
            Safety::Protected
        );
        // 1. Other accounts and macOS.
        for category in [Category::OtherAccounts, Category::MacOS] {
            assert_eq!(
                safety_for_in(
                    &class(category, Some("App caches"), None),
                    b"/Users/ana/Library/Caches/x",
                    0,
                    &env()
                ),
                Safety::Protected
            );
        }
        // 4. Final Cut media is Safe even inside the package ...
        let fcp = "/Users/me/Movies/Lib.fcpbundle";
        for media in [
            "Event/Render Files/r.mov",
            "Event/Transcoded Media/High Quality Media/o.mov",
            "Event/Transcoded Media/Proxy Media/p.mov",
            "Event/Optimized Media/o.mov",
            "Event/render files",
            "Event/RENDER FILES/r.mov",
        ] {
            let path = format!("{fcp}/{media}");
            assert_eq!(plain(&path, flags::IN_PACKAGE), Safety::Safe, "{path}");
        }
        // ... but originals in the same package are not (5).
        for original in [
            "Event/Original Media/a.mov",
            "Event/CurrentVersion.fcpevent",
        ] {
            let path = format!("{fcp}/{original}");
            assert_eq!(plain(&path, flags::IN_PACKAGE), Safety::Protected, "{path}");
        }
        // A "Render Files" folder outside a .fcpbundle means nothing.
        assert_eq!(
            plain("/Users/me/Movies/Render Files/r.mov", 0),
            Safety::Review
        );
        // 5. Anything else in a package is protected, whatever its group.
        assert_eq!(
            grouped(
                "App caches",
                "/Applications/Foo.app/Contents/x",
                flags::IN_PACKAGE
            ),
            Safety::Protected
        );
        // Steps 1 and 4 in order: another account's Final Cut media stays
        // protected.
        assert_eq!(
            safety_for_in(
                &class(Category::OtherAccounts, None, None),
                b"/Users/ana/Movies/Lib.fcpbundle/Ev/Render Files/r.mov",
                flags::IN_PACKAGE,
                &env()
            ),
            Safety::Protected
        );
        // A Managed group applies outside a package only: a package node in
        // a Managed group stays protected (5).
        assert_eq!(
            grouped(
                "Spotlight index",
                "/Library/Foo.app/Contents/db",
                flags::IN_PACKAGE
            ),
            Safety::Protected
        );
        // 2. A Managed group is decided before path protection (R8.12): its
        // real paths can sit below a protected prefix. A Safe group there
        // stays protected (3, above).
        assert_eq!(
            grouped(
                "Apple Intelligence and speech",
                "/System/Library/AssetsV2/x",
                0
            ),
            Safety::Managed
        );
        // ... but another account or macOS still beats a Managed group (1).
        assert_eq!(
            safety_for_in(
                &class(Category::MacOS, Some("Spotlight index"), None),
                b"/System/Library/AssetsV2/x",
                0,
                &env()
            ),
            Safety::Protected
        );
        // 7. Everything else is Review.
        assert_eq!(plain("/Users/me/Downloads/a.bin", 0), Safety::Review);
    }

    #[test]
    fn managed_groups() {
        for group in [
            "Swap and sleep image",
            "Spotlight index",
            "FSEvents history",
            "Apple Intelligence and speech",
        ] {
            assert_eq!(
                grouped(group, "/Library/Something/x", 0),
                Safety::Managed,
                "{group}"
            );
        }
        // Swap lives under /private/var/vm: not a protected prefix.
        assert_eq!(
            grouped("Swap and sleep image", "/private/var/vm/swapfile0", 0),
            Safety::Managed
        );
    }

    #[test]
    fn managed_groups_on_their_real_paths() {
        // Classified from the path, as the scan pipeline does. AssetsV2 is
        // below `/System`, a protected prefix, and still reads Managed.
        let paths = [
            "private/var/vm/sleepimage",
            "private/var/vm/swapfile0",
            ".Spotlight-V100/Store-V2/x",
            ".fseventsd/0000000000000001",
            "System/Library/AssetsV2/com_apple_MobileAsset_UAF_Siri/x.asset/AssetData/m.bin",
        ];
        let mut t = Tree::new();
        for path in paths {
            t.file(path, 10);
        }
        let index = t.finish();
        for path in paths {
            assert_eq!(
                level(&index, &format!("/{path}")),
                Safety::Managed,
                "{path}"
            );
        }
        assert_eq!(level(&index, "/System/Library/AssetsV2"), Safety::Managed);
        // The rest of /System stays protected.
        assert_eq!(level(&index, "/System/Library"), Safety::Protected);
    }

    #[test]
    fn safe_list() {
        for (group, path) in [
            ("Package managers", "/Users/me/.npm/_cacache/x"),
            ("App caches", "/Users/me/Library/Caches/com.foo/x"),
            ("Logs and diagnostics", "/Users/me/Library/Logs/x.log"),
            (
                "iOS software updates",
                "/Users/me/Library/iTunes/iPhone Software Updates/a.ipsw",
            ),
            ("Xcode", "/Users/me/Library/Developer/Xcode/DerivedData"),
            (
                "Xcode",
                "/Users/me/Library/Developer/Xcode/DerivedData/App-abc/Build/x.o",
            ),
        ] {
            assert_eq!(grouped(group, path, 0), Safety::Safe, "{path}");
        }
        // Other Xcode data (Archives, device support) needs a look.
        for path in [
            "/Users/me/Library/Developer/Xcode/Archives/a.xcarchive",
            "/Users/me/Library/Developer/Xcode/DerivedDataX/a",
            "/Users/me/Library/Developer/Xcode",
        ] {
            assert_eq!(grouped("Xcode", path, 0), Safety::Review, "{path}");
        }
        // Everything else in Developer is Review.
        assert_eq!(
            grouped("Toolchains", "/Users/me/.rustup/toolchains/x", 0),
            Safety::Review
        );
        assert_eq!(
            grouped(
                "Docker",
                "/Users/me/Library/Containers/com.docker.docker/x",
                0
            ),
            Safety::Review
        );
    }

    /// Classify and apply safety to `files` (paths relative to `/`).
    fn applied(files: &[&str]) -> Index {
        let mut t = Tree::new();
        for f in files {
            t.file(f, 10);
        }
        let mut index = t.builder.finish();
        classify::apply_with_home(&mut index, Some(ME));
        apply_in(&mut index, &env());
        index
    }

    #[test]
    fn project_dependencies_are_review() {
        // Dependencies cost a download to get back (`npm install`), so they
        // are at most Review (amended spec §3.2).
        for (marker, dep) in [
            ("package.json", "node_modules/left-pad/index.js"),
            ("pyproject.toml", ".venv/lib/site.py"),
            ("App.xcodeproj/project.pbxproj", "Pods/Alamofire/a.swift"),
        ] {
            let index = applied(&[
                &format!("Users/me/proj/{marker}"),
                &format!("Users/me/proj/{dep}"),
            ]);
            let path = format!("/Users/me/proj/{dep}");
            let id = index.find(Path::new(&path)).expect("node");
            assert_eq!(
                ProjectPart::from_u8(index.node(id).part),
                Some(ProjectPart::Dependencies),
                "{path} is classified as dependencies"
            );
            assert_eq!(level(&index, &path), Safety::Review, "{path}");
            let top = format!("/Users/me/proj/{}", dep.split('/').next().unwrap());
            assert_eq!(level(&index, &top), Safety::Review, "{top}");
        }
    }

    #[test]
    fn project_build_output_stays_safe() {
        let index = applied(&["Users/me/proj/Cargo.toml", "Users/me/proj/target/debug/app"]);
        assert_eq!(level(&index, "/Users/me/proj/target"), Safety::Safe);
        assert_eq!(
            level(&index, "/Users/me/proj/target/debug/app"),
            Safety::Safe
        );
    }

    #[test]
    fn project_parts_safety() {
        let part = |p| {
            safety_for_in(
                &class(Category::Projects, None, Some(p)),
                b"/Users/me/proj/x",
                0,
                &env(),
            )
        };
        assert_eq!(part(ProjectPart::Dependencies), Safety::Review);
        assert_eq!(part(ProjectPart::BuildOutput), Safety::Safe);
        assert_eq!(part(ProjectPart::Source), Safety::Review);
        assert_eq!(part(ProjectPart::GitHistory), Safety::Review);
    }

    #[test]
    fn group_names_used_by_safety_exist_in_classify() {
        let known: Vec<&str> = (1..=u8::MAX).filter_map(group_name).collect();
        for name in [
            "Swap and sleep image",
            "Spotlight index",
            "FSEvents history",
            "Apple Intelligence and speech",
            "Xcode",
            "Package managers",
            "App caches",
            "Logs and diagnostics",
            "iOS software updates",
        ] {
            assert!(known.contains(&name), "{name}");
        }
    }

    #[test]
    fn apply_writes_node_safety_from_classification() {
        let mut t = Tree::new();
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/App-1/Build/x.o",
            10,
        );
        t.file("Users/me/Library/Developer/Xcode/Archives/a.xcarchive", 10);
        t.file(".Spotlight-V100/Store-V2/db", 10);
        t.file("Users/me/Downloads/a.bin", 10);
        t.file("System/Library/CoreServices/x", 10);
        t.file("Users/ana/Documents/secret.pdf", 10);
        t.file("Users/me/proj/package.json", 10);
        t.file("Users/me/proj/src/main.js", 10);
        t.file("Users/me/proj/node_modules/dep/index.js", 10);
        t.file("Users/me/proj/target/out.o", 10);
        t.dir("Applications/Foo.app", flags::PACKAGE);
        t.file_flags("Applications/Foo.app/Contents/x", 10, flags::IN_PACKAGE);
        t.dir("Users/me/Movies/Lib.fcpbundle", flags::PACKAGE);
        t.file_flags(
            "Users/me/Movies/Lib.fcpbundle/Ev/Render Files/r.mov",
            10,
            flags::IN_PACKAGE,
        );
        t.file_flags(
            "Users/me/Movies/Lib.fcpbundle/Ev/Original Media/o.mov",
            10,
            flags::IN_PACKAGE,
        );
        let mut index = t.builder.finish();
        classify::apply_with_home(&mut index, Some(ME));
        assert!(index.ids().all(|id| index.node(id).safety == 0));

        apply_in(&mut index, &env());

        use Safety::*;
        for (path, want) in [
            ("/Users/me/Library/Developer/Xcode/DerivedData", Safe),
            (
                "/Users/me/Library/Developer/Xcode/DerivedData/App-1/Build/x.o",
                Safe,
            ),
            (
                "/Users/me/Library/Developer/Xcode/Archives/a.xcarchive",
                Review,
            ),
            ("/.Spotlight-V100/Store-V2/db", Managed),
            ("/Users/me/Downloads/a.bin", Review),
            ("/System/Library/CoreServices/x", Protected),
            ("/Users/ana/Documents/secret.pdf", Protected),
            ("/Users/ana", Protected),
            ("/Users/me", Protected),
            ("/", Protected),
            ("/Users/me/proj/src/main.js", Review),
            ("/Users/me/proj/node_modules/dep/index.js", Review),
            ("/Users/me/proj/target/out.o", Safe),
            ("/Applications/Foo.app/Contents/x", Protected),
            ("/Users/me/Movies/Lib.fcpbundle/Ev/Render Files/r.mov", Safe),
            (
                "/Users/me/Movies/Lib.fcpbundle/Ev/Original Media/o.mov",
                Protected,
            ),
        ] {
            assert_eq!(level(&index, path), want, "{path}");
        }
        assert!(
            index
                .ids()
                .all(|id| Safety::from_u8(index.node(id).safety).is_some()),
            "every node gets a level"
        );
    }

    #[test]
    fn apply_uses_the_public_home() {
        // The public `apply` reads $HOME: the home directory itself is Protected.
        let mut t = Tree::new();
        let h = home();
        let rel = h.trim_start_matches('/');
        let file = t.file(&format!("{rel}/notes.txt"), 10);
        let mut index = t.builder.finish();
        apply(&mut index);
        assert_eq!(index.node(file).safety, Safety::Review as u8);
        let home_id = index.find(Path::new(&h)).expect("home node");
        assert_eq!(index.node(home_id).safety, Safety::Protected as u8);
    }

    #[test]
    fn plan_drops_duplicate_and_nested_targets() {
        let mut t = Tree::new();
        t.file("Users/me/proj/a.bin", 100);
        t.file("Users/me/proj/sub/b.bin", 200);
        t.file("Users/me/other/c.bin", 400);
        let (proj, a, sub, b, c) = (
            t.id("Users/me/proj"),
            t.id("Users/me/proj/a.bin"),
            t.id("Users/me/proj/sub"),
            t.id("Users/me/proj/sub/b.bin"),
            t.id("Users/me/other/c.bin"),
        );
        let index = t.builder.finish();
        let want_bytes = index.node(proj).allocated + index.node(c).allocated;

        for targets in [vec![proj, a, sub, b, c, proj], vec![b, sub, a, c, proj]] {
            let plan = plan_cleanup_in(&index, &targets, &env());
            let mut got = plan.targets.clone();
            got.sort();
            let mut want = vec![proj, c];
            want.sort();
            assert_eq!(got, want);
            assert_eq!(plan.bytes, want_bytes);
            assert_eq!(plan.reclaimable, want_bytes);
            assert!(plan.refused.is_empty());
        }
        // Targets keep the caller's order.
        let plan = plan_cleanup_in(&index, &[c, proj], &env());
        assert_eq!(plan.targets, vec![c, proj]);
    }

    #[test]
    fn plan_counts_a_hardlink_duplicate_as_nothing() {
        let mut t = Tree::new();
        t.file("Users/me/a/orig.bin", 5000);
        let dup = t.file_flags("Users/me/b/dup.bin", 5000, flags::HARDLINK_DUP);
        let orig = t.id("Users/me/a/orig.bin");
        let index = t.builder.finish();

        let plan = plan_cleanup_in(&index, &[orig, dup], &env());

        assert_eq!(plan.targets, vec![orig, dup]);
        assert_eq!(plan.bytes, 5000);
        assert_eq!(plan.reclaimable, 5000);
    }

    #[test]
    fn plan_rederives_protection_and_does_not_trust_stored_safety() {
        let mut t = Tree::new();
        let sys = t.file("System/Library/x", 10);
        let lib = t.file("Users/me/Pictures/L.photoslibrary/originals/a.heic", 10);
        let lib_root = t.id("Users/me/Pictures/L.photoslibrary");
        let grain = t.file("Users/me/Library/Application Support/Grain/snap.bin", 10);
        let home_dir = t.id("Users/me");
        let ana = t.file("Users/ana/a.pdf", 10);
        let stored = t.file("Users/me/Downloads/stored.bin", 10);
        let fine = t.file("Users/me/Downloads/fine.bin", 10);
        let mut index = t.builder.finish();
        // Nothing was applied: safety is 0 everywhere. Category of ana's file
        // comes from classify, which does not need safety.
        classify::apply_with_home(&mut index, Some(ME));
        index.node_mut(stored).safety = Safety::Protected as u8;

        let all = [sys, lib, lib_root, grain, home_dir, ana, stored, fine];
        let plan = plan_cleanup_in(&index, &all, &env());

        assert_eq!(plan.targets, vec![fine]);
        let refused: Vec<NodeId> = plan.refused.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            refused,
            vec![sys, lib, lib_root, grain, home_dir, ana, stored]
        );
        for (id, err) in &plan.refused {
            assert!(
                matches!(err, GrainError::Protected(p) if p == &index.path(*id)),
                "{err:?}"
            );
        }
    }

    #[test]
    fn plan_refuses_managed_targets() {
        let mut t = Tree::new();
        let sleep = t.file("private/var/vm/sleepimage", 10);
        let vm = t.id("private/var/vm");
        let spot = t.dir(".Spotlight-V100", 0);
        t.file(".Spotlight-V100/Store-V2/x", 10);
        let fse = t.file(".fseventsd/0001", 10);
        let assets = t.file("System/Library/AssetsV2/a/m.bin", 10);
        // Derived only: classified, but safety never applied.
        let unapplied = t.file("private/var/vm/swapfile0", 10);
        // Stored only: no Managed group, but `Node.safety` says Managed.
        let stored = t.file("Users/me/Downloads/stored.bin", 10);
        let fine = t.file("Users/me/Downloads/fine.bin", 10);
        let mut index = t.finish();
        index.node_mut(unapplied).safety = 0;
        index.node_mut(stored).safety = Safety::Managed as u8;
        assert_eq!(level(&index, "/private/var/vm/sleepimage"), Safety::Managed);
        assert_eq!(level(&index, "/.Spotlight-V100"), Safety::Managed);

        let all = [sleep, vm, spot, fse, assets, unapplied, stored, fine];
        let plan = plan_cleanup_in(&index, &all, &env());

        assert_eq!(plan.targets, vec![fine]);
        let refused: Vec<NodeId> = plan.refused.iter().map(|(id, _)| *id).collect();
        assert_eq!(
            refused,
            vec![sleep, vm, spot, fse, assets, unapplied, stored]
        );
        for (id, err) in &plan.refused {
            assert!(
                matches!(err, GrainError::Protected(p) if p == &index.path(*id)),
                "{err:?}"
            );
        }
    }

    #[test]
    fn plan_ignores_out_of_range_ids() {
        let mut t = Tree::new();
        let ok = t.file("Users/me/a.bin", 10);
        let index = t.builder.finish();
        let bad = NodeId(index.len() as u32 + 100);

        let plan = plan_cleanup_in(&index, &[bad, ok, bad, NodeId(u32::MAX)], &env());

        assert_eq!(plan.targets, vec![ok]);
        assert_eq!(plan.refused.len(), 2);
        assert_eq!(plan.refused[0].0, bad);
        assert!(matches!(&plan.refused[0].1, GrainError::NotFound(p) if p.as_os_str().is_empty()));
        assert_eq!(plan.refused[1].0, NodeId(u32::MAX));
    }

    #[test]
    fn plan_refuses_final_cut_media_inside_the_package() {
        let mut t = Tree::new();
        t.dir("Users/me/Movies/Lib.fcpbundle", flags::PACKAGE);
        let render = t.file_flags(
            "Users/me/Movies/Lib.fcpbundle/Ev/Render Files/r.mov",
            10,
            flags::IN_PACKAGE,
        );
        let index = t.finish();
        assert_eq!(
            Safety::from_u8(index.node(render).safety),
            Some(Safety::Safe)
        );

        let plan = plan_cleanup_in(&index, &[render], &env());

        assert!(plan.targets.is_empty());
        assert!(matches!(plan.refused[0].1, GrainError::Protected(_)));
    }

    #[test]
    fn recheck_passes_for_unchanged_entries_of_every_kind() {
        let mut f = Fixture::new();
        f.file("d/file.bin", 3000)
            .symlink("d/file.bin", "d/link")
            .dir("empty");
        let index = scanned(&f);
        for rel in ["d", "d/file.bin", "d/link", "empty"] {
            recheck(&index, at(&index, rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
        }
        recheck(&index, index.root()).expect("root");
    }

    /// Run `f` with the entries named in `names` reading as dataless.
    fn with_dataless<R>(names: &[&str], f: impl FnOnce() -> R) -> R {
        FAKE_DATALESS
            .with(|d| *d.borrow_mut() = names.iter().map(|n| n.as_bytes().to_vec()).collect());
        let r = f();
        FAKE_DATALESS.with(|d| d.borrow_mut().clear());
        r
    }

    #[test]
    fn recheck_refuses_a_dataless_ancestor_or_target() {
        let mut f = Fixture::new();
        f.file("a/b/c/f.bin", 1000).file("a/g.bin", 10);
        let index = scanned(&f);
        let ids = ["a", "a/b", "a/b/c", "a/b/c/f.bin", "a/g.bin"].map(|rel| at(&index, rel));
        for &id in &ids {
            recheck(&index, id).expect("unchanged entry passes");
        }
        let changed =
            |id| matches!(recheck(&index, id), Err(GrainError::Changed(p)) if p == index.path(id));

        // An evicted folder: nothing below it is looked up, and it is
        // refused itself.
        with_dataless(&["b"], || {
            let [a, b, c, file, g] = ids;
            assert!(changed(b) && changed(c) && changed(file));
            recheck(&index, a).expect("above the evicted folder");
            recheck(&index, g).expect("beside the evicted folder");
        });
        // An evicted file.
        with_dataless(&["f.bin"], || {
            assert!(changed(ids[3]));
            recheck(&index, ids[2]).expect("its folder");
        });
        // The scan root itself.
        let root_name = index.name(index.root()).to_vec();
        with_dataless(&[std::str::from_utf8(&root_name).unwrap()], || {
            assert!(changed(index.root()) && changed(ids[0]) && changed(ids[3]));
        });
    }

    /// Needs an iCloud Drive file evicted with `brctl evict <file>` (stat
    /// shows `SF_DATALESS`), named by `GRAIN_EVICTED_FILE`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs an evicted iCloud Drive file in GRAIN_EVICTED_FILE"]
    fn recheck_refuses_an_evicted_file_without_downloading_it() {
        use std::os::macos::fs::MetadataExt as _;
        let file =
            PathBuf::from(std::env::var_os("GRAIN_EVICTED_FILE").expect("GRAIN_EVICTED_FILE"));
        let dataless = |p: &Path| {
            crate::scan::attrs::is_dataless(fs::symlink_metadata(p).expect("lstat").st_flags())
        };
        assert!(dataless(&file), "{} is not evicted", file.display());
        let index = scan(
            &ScanOptions::new(file.parent().expect("parent")),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("scan")
        .index;
        let id = index
            .find(&index.root_path().join(file.file_name().expect("name")))
            .expect("the file is in the scan");
        assert!(index.node(id).has(flags::DATALESS));
        assert!(matches!(recheck(&index, id), Err(GrainError::Changed(_))));
        assert!(dataless(&file), "recheck downloaded {}", file.display());
    }

    #[test]
    fn contains_protected_counts_the_node_itself() {
        let mut t = Tree::new();
        let locked = t.dir("Users/me/stuff/locked", flags::PROTECTED);
        t.file("Users/me/stuff/locked/plain.txt", 10);
        let index = t.finish();
        let mut memo = Memo::new();
        let shown = index.display_path(locked);
        assert!(contains_protected(
            &index,
            locked,
            shown.as_bytes(),
            &env(),
            &mut memo
        ));
        assert_eq!(memo.get(&locked), Some(&true));
    }

    #[test]
    fn recheck_reports_missing_and_out_of_range() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000);
        let index = scanned(&f);
        let id = at(&index, "a/data.bin");
        fs::remove_file(f.root().join("a/data.bin")).expect("remove");

        assert!(matches!(
            recheck(&index, id),
            Err(GrainError::NotFound(p)) if p == index.path(id)
        ));
        assert!(matches!(
            recheck(&index, NodeId(index.len() as u32)),
            Err(GrainError::NotFound(p)) if p.as_os_str().is_empty()
        ));
    }

    #[test]
    fn recheck_detects_changed_mtime_and_type() {
        let mut f = Fixture::new();
        f.file("a/data.bin", 1000).file("a/other.bin", 1000);
        let index = scanned(&f);

        // Same size, mtime moved.
        let data = at(&index, "a/data.bin");
        let path = f.root().join("a/data.bin");
        let old = fs::metadata(&path)
            .expect("stat")
            .modified()
            .expect("mtime");
        File::options()
            .write(true)
            .open(&path)
            .expect("open")
            .set_modified(old + Duration::from_secs(120))
            .expect("set mtime");
        assert!(matches!(recheck(&index, data), Err(GrainError::Changed(_))));

        // A file replaced by a directory of the same name.
        let other = at(&index, "a/other.bin");
        fs::remove_file(f.root().join("a/other.bin")).expect("remove");
        fs::create_dir(f.root().join("a/other.bin")).expect("mkdir");
        assert!(matches!(
            recheck(&index, other),
            Err(GrainError::Changed(_))
        ));
    }

    // Fix round 1: targets that contain protected items, nesting, running app.

    #[test]
    fn ancestors_of_fixed_protected_paths() {
        let mut e = env();
        let app = b"/Applications/Grain.app";
        e.app = Some(app);
        let roots = protected_roots(&e);
        for p in [
            "/",
            "/Users",
            "/Users/me/Library/Application Support",
            "/Users/me/Library",
            "/private",
            "/private/var",
            "/Library",
            "/Applications",
        ] {
            assert!(is_ancestor_of_any(p.as_bytes(), &roots), "{p}");
        }
        for p in [
            "/Users/me/Documents",
            "/Users/me2",
            "/Users/me/Library/Application Support/Grain",
            "/Users/me/Library/Caches/x",
            "/usr",
            "/usr/local",
            "/usr/local/bin",
            "/Applications/Grain.app",
            "/Applications/Other.app",
            "/System",
            "/tmp",
        ] {
            assert!(!is_ancestor_of_any(p.as_bytes(), &roots), "{p}");
        }
    }

    fn refused_ids(plan: &Plan) -> Vec<NodeId> {
        plan.refused.iter().map(|(id, _)| *id).collect()
    }

    #[test]
    fn plan_refuses_ancestors_of_protected_paths() {
        let mut t = Tree::new();
        t.file("Users/me/Library/Application Support/Grain/snap.bin", 10);
        t.file("Users/me/Library/Application Support/Other/x", 10);
        t.file("Users/me/Documents/d.txt", 10);
        t.file("usr/local/bin/tool", 10);
        let root = t.builder.root();
        let (users, home_dir, lib, asup, other, docs, local) = (
            t.id("Users"),
            t.id("Users/me"),
            t.id("Users/me/Library"),
            t.id("Users/me/Library/Application Support"),
            t.id("Users/me/Library/Application Support/Other"),
            t.id("Users/me/Documents"),
            t.id("usr/local"),
        );
        let index = t.builder.finish();

        let plan = plan_cleanup_in(
            &index,
            &[root, users, home_dir, lib, asup, other, docs, local],
            &env(),
        );

        assert_eq!(refused_ids(&plan), vec![root, users, home_dir, lib, asup]);
        assert!(plan
            .refused
            .iter()
            .all(|(_, e)| matches!(e, GrainError::Protected(_))));
        assert_eq!(plan.targets, vec![other, docs, local]);
    }

    #[test]
    fn plan_refuses_a_folder_holding_a_photos_library() {
        for library_children_in_package in [true, false] {
            let mut t = Tree::new();
            t.dir(
                "Users/me/Pictures/Photos Library.photoslibrary",
                flags::PACKAGE,
            );
            t.file_flags(
                "Users/me/Pictures/Photos Library.photoslibrary/originals/a.heic",
                10,
                if library_children_in_package {
                    flags::IN_PACKAGE
                } else {
                    0
                },
            );
            t.file("Users/me/Pictures/Snapshots/s.png", 10);
            let (pictures, snaps) = (
                t.id("Users/me/Pictures"),
                t.id("Users/me/Pictures/Snapshots"),
            );
            let index = t.builder.finish();

            let plan = plan_cleanup_in(&index, &[pictures, snaps], &env());

            assert_eq!(refused_ids(&plan), vec![pictures]);
            assert!(
                matches!(&plan.refused[0].1, GrainError::Protected(p) if p == &index.path(pictures))
            );
            assert_eq!(plan.targets, vec![snaps]);
        }
    }

    #[test]
    fn plan_refuses_a_folder_holding_another_accounts_home() {
        // Real classification: /Users holds /Users/ana.
        let mut t = Tree::new();
        t.file("Users/ana/Documents/secret.pdf", 10);
        let users = t.id("Users");
        let mut index = t.builder.finish();
        classify::apply_with_home(&mut index, Some(ME));
        assert!(!plan_cleanup_in(&index, &[users], &env()).refused.is_empty());

        // The category check alone (no path rule fires): an archive folder
        // holding a node that classify put in Other accounts.
        let mut t = Tree::new();
        let doc = t.file("Users/me/Archive/old-home/doc.pdf", 10);
        let (archive, old) = (t.id("Users/me/Archive"), t.id("Users/me/Archive/old-home"));
        let mut index = t.builder.finish();
        assert!(plan_cleanup_in(&index, &[archive], &env())
            .refused
            .is_empty());
        index.node_mut(doc).category = Category::OtherAccounts as u8;
        let plan = plan_cleanup_in(&index, &[archive, old], &env());
        assert_eq!(refused_ids(&plan), vec![archive, old]);
        index.node_mut(doc).category = Category::MacOS as u8;
        assert_eq!(plan_cleanup_in(&index, &[archive], &env()).refused.len(), 1);
    }

    #[test]
    fn plan_accepts_a_folder_holding_an_app() {
        let mut t = Tree::new();
        t.file("Users/me/Downloads/a.zip", 100);
        t.dir("Users/me/Downloads/Foo.app", flags::PACKAGE);
        t.file_flags(
            "Users/me/Downloads/Foo.app/Contents/MacOS/foo",
            200,
            flags::IN_PACKAGE,
        );
        let downloads = t.id("Users/me/Downloads");
        let index = t.builder.finish();

        let plan = plan_cleanup_in(&index, &[downloads], &env());

        assert_eq!(plan.targets, vec![downloads]);
        assert!(plan.refused.is_empty());
        assert_eq!(plan.bytes, 300);
    }

    #[test]
    fn plan_drops_a_refused_target_inside_an_accepted_one() {
        let mut t = Tree::new();
        t.file("Users/me/Movies/a.mov", 10);
        t.dir("Users/me/Movies/Lib.fcpbundle", flags::PACKAGE);
        let render = t.file_flags(
            "Users/me/Movies/Lib.fcpbundle/Ev/Render Files/r.mov",
            10,
            flags::IN_PACKAGE,
        );
        let movies = t.id("Users/me/Movies");
        let index = t.builder.finish();

        for targets in [vec![movies, render], vec![render, movies]] {
            let plan = plan_cleanup_in(&index, &targets, &env());
            assert_eq!(plan.targets, vec![movies]);
            assert!(plan.refused.is_empty(), "{:?}", plan.refused);
        }
        // On its own the in-package file is still refused.
        let plan = plan_cleanup_in(&index, &[render], &env());
        assert_eq!(refused_ids(&plan), vec![render]);
    }

    #[test]
    fn running_app_is_the_outermost_bundle_or_the_executable() {
        assert_eq!(
            app_unit(b"/Applications/Grain.app/Contents/MacOS/grain"),
            b"/Applications/Grain.app"
        );
        assert_eq!(
            app_unit(b"/Applications/Outer.app/Contents/Helpers/Inner.app/Contents/MacOS/x"),
            b"/Applications/Outer.app"
        );
        assert_eq!(
            app_unit(b"/System/Volumes/Data/Users/me/Apps/G.app/Contents/MacOS/g"),
            b"/Users/me/Apps/G.app"
        );
        assert_eq!(app_unit(b"/usr/local/bin/grain"), b"/usr/local/bin/grain");
        assert_eq!(
            app_unit(b"/System/Volumes/Data/opt/bin/grain"),
            b"/opt/bin/grain"
        );
        // Not a component boundary: stays as it is.
        assert_eq!(
            app_unit(b"/System/Volumes/Database/x"),
            b"/System/Volumes/Database/x"
        );
    }

    #[test]
    fn running_app_is_protected_and_so_are_its_ancestors() {
        let e = Env {
            home: Some(ME),
            app: Some(b"/Applications/Grain.app"),
        };
        assert!(is_protected_in(b"/Applications/Grain.app", &e));
        assert!(is_protected_in(
            b"/Applications/Grain.app/Contents/MacOS/grain",
            &e
        ));
        assert!(!is_protected_in(b"/Applications/Grain.app2", &e));
        assert!(!is_protected_in(b"/Applications/Other.app", &e));
        assert!(!is_protected_in(b"/Applications/Grain.app", &env()));

        let mut t = Tree::new();
        t.file("Applications/Grain.app/Contents/MacOS/grain", 10);
        t.file("Applications/Other.app/Contents/MacOS/other", 10);
        let (apps, grain, other) = (
            t.id("Applications"),
            t.id("Applications/Grain.app"),
            t.id("Applications/Other.app"),
        );
        let index = t.builder.finish();
        let plan = plan_cleanup_in(&index, &[apps, grain, other], &e);
        assert_eq!(refused_ids(&plan), vec![apps, grain]);
        assert_eq!(plan.targets, vec![other]);
    }

    #[test]
    fn the_test_executable_is_protected_by_the_public_api() {
        use std::os::unix::ffi::OsStrExt;
        let exe = fs::canonicalize(std::env::current_exe().expect("exe")).expect("canonical");
        let shown = app_unit(exe.as_os_str().as_bytes());
        assert!(is_protected(&String::from_utf8_lossy(&shown)));
        assert_eq!(running_app(), Some(&shown[..]));
    }

    #[test]
    fn recheck_detects_a_type_change_with_equal_inode_size_and_mtime() {
        let mut f = Fixture::new();
        f.dir("d").file("f", 100);
        let dir_meta = fs::metadata(f.root().join("d")).expect("stat dir");
        let file_meta = fs::metadata(f.root().join("f")).expect("stat file");
        let raw = |name: &[u8], kind, meta: &fs::Metadata, logical| RawEntry {
            inode: meta.ino(),
            mtime: meta.mtime(),
            logical,
            ..entry(name, kind, 0)
        };
        // The index says "file" where a directory with the same inode and
        // mtime is now, and "directory" where a file of the same size is.
        let mut b = IndexBuilder::new(f.root());
        let root = b.root();
        let as_file = b.add(root, &raw(b"d", ObjType::File, &dir_meta, 0), 0);
        let as_dir = b.add(root, &raw(b"f", ObjType::Dir, &file_meta, 100), 0);
        let index = b.finish();

        assert!(matches!(
            recheck(&index, as_file),
            Err(GrainError::Changed(_))
        ));
        assert!(matches!(
            recheck(&index, as_dir),
            Err(GrainError::Changed(_))
        ));
    }

    /// The volume a rescan replaces part of: projects, caches, a photo
    /// library, another account.
    fn rescan_base() -> Index {
        let mut t = Tree::new();
        t.file("Users/me/proj/Cargo.toml", 1);
        t.file("Users/me/proj/src/main.rs", 10);
        t.file("Users/me/proj/target/debug/app", 100);
        t.file("Users/me/work/notes.txt", 5);
        t.file("Users/me/Library/Caches/com.foo/x.bin", 50);
        t.file(
            "Users/me/Library/Developer/Xcode/DerivedData/App-1/Build/x.o",
            20,
        );
        t.dir("Users/me/Pictures", 0);
        t.dir("Users/me/Pictures/P.photoslibrary", flags::PACKAGE);
        t.dir(
            "Users/me/Pictures/P.photoslibrary/originals",
            flags::IN_PACKAGE,
        );
        t.file_flags(
            "Users/me/Pictures/P.photoslibrary/originals/a.jpg",
            30,
            flags::IN_PACKAGE,
        );
        t.file("Users/ana/Documents/a.pdf", 8);
        t.file("Users/me/Downloads/a.mov", 40);
        t.finish()
    }

    #[test]
    fn apply_subtree_equals_full_apply() {
        let in_pkg = flags::IN_PACKAGE;
        /// A rescanned folder and the files the rescan finds below it.
        type Rescan<'a> = (&'a str, &'a [(&'a str, u64, u16)]);
        let cases: [Rescan; 7] = [
            (
                "Users/me/proj/target",
                &[("debug/app", 100, 0), ("release/big", 500, 0)],
            ),
            (
                "Users/me/proj",
                &[
                    ("Cargo.toml", 1, 0),
                    ("src/lib.rs", 3, 0),
                    ("node_modules/dep/index.js", 9, 0),
                    (".git/HEAD", 1, 0),
                ],
            ),
            // Gains a marker: becomes a project root on the rescan.
            (
                "Users/me/work",
                &[
                    ("package.json", 1, 0),
                    ("notes.txt", 5, 0),
                    ("node_modules/x/y.js", 7, 0),
                ],
            ),
            ("Users/me/Library/Caches", &[("com.bar/y.bin", 70, 0)]),
            (
                "Users/me/Library/Developer/Xcode/DerivedData",
                &[("App-2/Build/y.o", 11, 0)],
            ),
            (
                "Users/me/Pictures/P.photoslibrary/originals",
                &[("b.jpg", 31, in_pkg)],
            ),
            ("Users/ana", &[("Documents/b.pdf", 9, 0)]),
        ];
        for (rel, fresh_files) in cases {
            let mut index = rescan_base();
            let display = format!("/{rel}");
            let parent = index.find(Path::new(&display)).expect("parent");
            let mut fresh = Tree::at(&index.path(parent));
            for &(path, size, node_flags) in fresh_files {
                fresh.file_flags(path, size, node_flags);
            }
            index
                .replace_children(parent, fresh.builder.finish())
                .expect("replace");
            classify::apply_subtree_with_home(&mut index, parent, Some(ME));
            apply_subtree_in(&mut index, parent, &env());

            let mut full = index.clone();
            classify::apply_with_home(&mut full, Some(ME));
            apply_in(&mut full, &env());
            let facts = |ix: &Index, id: NodeId| {
                let n = ix.node(id);
                (n.category, n.group, n.part, n.safety)
            };
            for id in index.ids().filter(|&id| index.is_live(id)) {
                assert_eq!(
                    facts(&index, id),
                    facts(&full, id),
                    "{rel}: {}",
                    index.display_path(id)
                );
                assert_ne!(index.node(id).category, 0, "{}", index.display_path(id));
            }
        }
        // The rescans really changed something the context decides.
        let mut index = rescan_base();
        let work = index.find(Path::new("/Users/me/work")).expect("work");
        let mut fresh = Tree::at(&index.path(work));
        fresh.file("package.json", 1);
        fresh.file("node_modules/x/y.js", 7);
        fresh.file("dist/app.js", 7);
        index
            .replace_children(work, fresh.builder.finish())
            .unwrap();
        classify::apply_subtree_with_home(&mut index, work, Some(ME));
        apply_subtree_in(&mut index, work, &env());
        assert_eq!(
            Category::from_u8(index.node(work).category),
            Some(Category::Projects)
        );
        // Build output became Safe because `work` is now a project.
        assert_eq!(level(&index, "/Users/me/work/dist/app.js"), Safety::Safe);
        let dep = index
            .find(Path::new("/Users/me/work/node_modules/x/y.js"))
            .expect("dep");
        assert_eq!(
            ProjectPart::from_u8(index.node(dep).part),
            Some(ProjectPart::Dependencies)
        );
    }

    // Task 8: linear plans and the four findings; hard-link reclaimable.

    #[test]
    fn plan_visits_each_node_at_most_once() {
        let dir = |name: &[u8]| entry(name, ObjType::Dir, 0);
        let mut b = IndexBuilder::new(Path::new("/System/Volumes/Data"));
        let root = b.root();
        let users = b.add(root, &dir(b"Users"), 0);
        let me = b.add(users, &dir(b"me"), 0);
        let mut cur = b.add(me, &dir(b"chain"), 0);
        let mut chain = vec![cur];
        for _ in 1..2000 {
            cur = b.add(cur, &dir(b"d"), 0);
            chain.push(cur);
        }
        b.add(cur, &entry(b"leaf.bin", ObjType::File, 10), 0);
        let index = b.finish();
        let visits = || PLAN_VISITS.with(|v| v.load(Ordering::Relaxed));

        for targets in [chain.clone(), chain.iter().rev().copied().collect()] {
            let before = visits();
            let plan = plan_cleanup_in(&index, &targets, &env());
            let walked = visits() - before;

            assert_eq!(plan.targets, vec![chain[0]]);
            assert!(plan.refused.is_empty());
            assert!(
                walked <= 2 * index.len() as u64,
                "{walked} visits for {} nodes",
                index.len()
            );
        }
    }

    #[test]
    fn protected_flag_below_a_target_refuses_it() {
        let mut t = Tree::new();
        let loose = t.file("Users/me/stuff/a.bin", 10);
        t.file_flags("Users/me/stuff/sub/locked", 10, flags::PROTECTED);
        let (stuff, sub) = (t.id("Users/me/stuff"), t.id("Users/me/stuff/sub"));
        let index = t.builder.finish();

        let plan = plan_cleanup_in(&index, &[stuff, sub, loose], &env());

        assert_eq!(refused_ids(&plan), vec![stuff, sub]);
        for (id, err) in &plan.refused {
            assert!(
                matches!(err, GrainError::Protected(p) if p == &index.path(*id)),
                "{err:?}"
            );
        }
        assert_eq!(plan.targets, vec![loose]);
    }

    #[test]
    fn photos_library_inside_a_folder_still_refuses_it() {
        let mut t = Tree::new();
        t.dir("Users/me/Archive/2019/Old.PhotosLibrary", flags::PACKAGE);
        t.file_flags(
            "Users/me/Archive/2019/Old.PhotosLibrary/originals/a.heic",
            10,
            flags::IN_PACKAGE,
        );
        t.file("Users/me/Archive/notes.txt", 10);
        t.file("Users/me/Archive/2020/x.bin", 10);
        let (archive, y2019, y2020) = (
            t.id("Users/me/Archive"),
            t.id("Users/me/Archive/2019"),
            t.id("Users/me/Archive/2020"),
        );
        let index = t.builder.finish();

        let plan = plan_cleanup_in(&index, &[archive, y2019, y2020], &env());

        assert_eq!(refused_ids(&plan), vec![archive, y2019]);
        assert!(plan
            .refused
            .iter()
            .all(|(_, e)| matches!(e, GrainError::Protected(_))));
        assert_eq!(plan.targets, vec![y2020]);
        // On its own, too.
        let plan = plan_cleanup_in(&index, &[archive], &env());
        assert_eq!(refused_ids(&plan), vec![archive]);
    }

    #[test]
    fn non_bundled_exe_protects_only_itself() {
        let e = Env {
            home: Some(ME),
            app: Some(b"/Users/me/grain/target/debug/grain"),
        };
        let mut t = Tree::new();
        let exe = t.file("Users/me/grain/target/debug/grain", 10);
        t.file("Users/me/grain/target/debug/deps/x.rlib", 10);
        let (target, debug) = (
            t.id("Users/me/grain/target"),
            t.id("Users/me/grain/target/debug"),
        );
        let index = t.finish();

        for folder in [target, debug] {
            let plan = plan_cleanup_in(&index, &[folder], &e);
            assert_eq!(plan.targets, vec![folder]);
            assert!(plan.refused.is_empty(), "{:?}", plan.refused);
        }
        let plan = plan_cleanup_in(&index, &[exe], &e);
        assert!(plan.targets.is_empty());
        assert!(matches!(&plan.refused[..], [(id, GrainError::Protected(_))] if *id == exe));
    }

    #[test]
    fn bundled_app_still_protects_its_ancestors() {
        let e = Env {
            home: Some(ME),
            app: Some(b"/Applications/Grain.app"),
        };
        let mut t = Tree::new();
        t.dir("Applications/Grain.app", flags::PACKAGE);
        t.file_flags(
            "Applications/Grain.app/Contents/MacOS/grain",
            10,
            flags::IN_PACKAGE,
        );
        t.file("Applications/Notes.txt", 10);
        let apps = t.id("Applications");
        let index = t.finish();

        let plan = plan_cleanup_in(&index, &[apps], &e);

        assert!(plan.targets.is_empty());
        assert!(matches!(&plan.refused[..], [(id, GrainError::Protected(_))] if *id == apps));
    }

    #[test]
    fn plan_reports_on_disk_and_shared() {
        let mut f = Fixture::new();
        f.file("f/a.bin", 1_000_000)
            .hardlink("f/a.bin", "f/a-link.bin")
            .file("f/plain.bin", 500_000)
            .clone_file("f/plain.bin", "g/clone.bin");
        let index = scanned(&f);
        let (folder, clone) = (at(&index, "f"), at(&index, "g/clone.bin"));
        let plan = plan_cleanup(&index, &[folder, clone]);
        let t = crate::totals::of(&index, &[folder, clone]);
        assert_eq!(plan.on_disk, t.on_disk);
        assert_eq!(plan.reclaimable, t.reclaimable);
        assert_eq!(plan.shared, plan.on_disk - plan.reclaimable);
        // The linked file is shared with its other link; the clone and
        // plain.bin share their blocks.
        let shared = |rel: &str| {
            let n = index.node(at(&index, rel));
            n.allocated - n.private
        };
        let linked = index.node(at(&index, "f/a.bin")).allocated;
        assert_eq!(
            plan.shared,
            linked + shared("f/plain.bin") + shared("g/clone.bin")
        );
        assert!(plan.refused.is_empty());
        // An empty plan has nothing.
        let empty = plan_cleanup(&index, &[]);
        assert_eq!((empty.on_disk, empty.shared), (0, 0));
    }

    #[test]
    fn hardlinked_files_reclaim_nothing() {
        let outside = tempfile::tempdir().expect("temp dir");
        let mut f = Fixture::new_in(outside.path());
        f.file("f/linked.bin", 1_000_000)
            .file("f/plain.bin", 2_000_000);
        // The second link is outside the scan: one sighting, HARDLINKED but
        // not a duplicate, so the folder's bytes include it.
        fs::hard_link(
            f.root().join("f/linked.bin"),
            outside.path().join("other-link.bin"),
        )
        .expect("hard link");
        let index = scanned(&f);
        let (folder, linked, plain) = (
            at(&index, "f"),
            at(&index, "f/linked.bin"),
            at(&index, "f/plain.bin"),
        );
        let has = |id: NodeId, bit: u16| index.node(id).flags & bit != 0;
        assert!(has(linked, flags::HARDLINKED) && !has(linked, flags::HARDLINK_DUP));
        assert!(!has(plain, flags::HARDLINKED));
        let near = |got: u64, want: u64| got.abs_diff(want) <= 8 * 1024;

        let plan = plan_cleanup(&index, &[folder]);

        assert_eq!(plan.targets, vec![folder]);
        assert!(near(plan.bytes, 3_000_000), "bytes {}", plan.bytes);
        assert!(
            near(plan.reclaimable, 2_000_000),
            "reclaimable {}",
            plan.reclaimable
        );
        assert_eq!(index.node(folder).private, index.node(plain).private);
        // The linked file alone takes its bytes along and frees nothing.
        let plan = plan_cleanup(&index, &[linked]);
        assert_eq!(plan.targets, vec![linked]);
        assert!(near(plan.bytes, 1_000_000), "bytes {}", plan.bytes);
        assert_eq!(plan.reclaimable, 0);
    }

    #[test]
    fn refresh_inside_a_package_keeps_its_nodes_in_the_package() {
        let mut f = Fixture::new();
        f.file("Foo.app/Contents/Frameworks/big.dylib", 100_000)
            .file("Foo.app/Contents/MacOS/foo", 4_096)
            .file("plain/a.bin", 1_000);
        let mut index = scanned(&f);
        classify::apply(&mut index);
        apply(&mut index);
        let frameworks = at(&index, "Foo.app/Contents/Frameworks");
        assert!(index.node(frameworks).has(flags::IN_PACKAGE));
        let refused = |index: &Index, id| {
            let plan = plan_cleanup(index, &[id]);
            plan.targets.is_empty() && refused_ids(&plan) == vec![id]
        };
        assert!(refused(
            &index,
            at(&index, "Foo.app/Contents/Frameworks/big.dylib")
        ));

        // Rescan the deepest changed folder, as a refresh after an app update.
        f.file("Foo.app/Contents/Frameworks/new.dylib", 50_000)
            .file("Foo.app/Contents/Frameworks/Lib/x.so", 7_000);
        let len_before = index.len();
        let fresh = scan(
            &ScanOptions::new(index.path(frameworks)),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("rescan")
        .index;
        index.replace_children(frameworks, fresh).expect("refresh");
        classify::apply_subtree(&mut index, frameworks);
        apply_subtree(&mut index, frameworks);

        assert!(index.node(frameworks).has(flags::IN_PACKAGE));
        assert!(index.len() > len_before);
        for i in len_before..index.len() {
            let id = NodeId(i as u32);
            let node = index.node(id);
            let shown = index.display_path(id);
            assert!(node.has(flags::IN_PACKAGE), "{shown}");
            assert_eq!(
                Safety::from_u8(node.safety),
                Some(Safety::Protected),
                "{shown}"
            );
        }
        for rel in ["big.dylib", "new.dylib", "Lib", "Lib/x.so"] {
            let id = at(&index, &format!("Foo.app/Contents/Frameworks/{rel}"));
            assert!(id.index() >= len_before, "{rel} is a fresh node");
            assert!(refused(&index, id), "{rel}");
        }

        // A folder outside any package gains nothing.
        let plain = at(&index, "plain");
        f.file("plain/b.bin", 2_000);
        let fresh = scan(
            &ScanOptions::new(index.path(plain)),
            &NoProgress,
            &CancelToken::new(),
        )
        .expect("rescan")
        .index;
        let len_before = index.len();
        index.replace_children(plain, fresh).expect("refresh");
        for i in len_before..index.len() {
            assert!(!index.node(NodeId(i as u32)).has(flags::IN_PACKAGE));
        }
    }

    #[test]
    fn recategorised_space_keeps_its_safety() {
        // Rules version 2 moved these out of Other (or gave them a group);
        // each keeps the level it had as Other with no group.
        let paths = [
            "Users/me/Library/Application Support/Claude/vm/rootfs.img",
            "Users/me/Library/Containers/com.apple.Safari/Data/x",
            "Users/me/Library/Group Containers/6N38VWS5BX.ru.keepcoder.Telegram/db",
            "Users/me/Library/Preferences/com.apple.Safari.plist",
            "Users/me/Library/Foo/Bar/baz",
            "Users/me/Library/Messages/chat.db",
            "Users/me/Library/Developer/Toolchains/x",
            "Users/me/.cache/lattice/models/m.onnx",
            "Users/me/.cache/lattice/models/tokenizer",
            "Users/me/.cache/codex-runtimes/x",
            "Users/me/.cache/uv/archive-v0/x",
            "Users/me/.cache/pip/http/x",
            "Users/me/Library/pnpm/store/v3/x",
            "Users/me/.claude/projects/x.jsonl",
            "Users/me/.local/share/claude/x",
            "Users/me/Library/Metadata/CoreSpotlight/index",
            "Users/me/Library/Biome/streams/x",
            "Users/me/Library/DuetExpertCenter/x",
            "Users/me/Downloads/llama.gguf",
            "opt/homebrew/Cellar/x/bin/x",
            "usr/local/Homebrew/x",
            "Library/Developer/CommandLineTools/usr/lib/x",
            "Library/Frameworks/Python.framework/Versions/3.13/x",
            "Library/Java/JavaVirtualMachines/x",
            "Library/Application Support/Logic/EXS Factory Samples/x",
            "Library/Application Support/Google/x",
            "Library/Audio/Apple Loops/x",
            "Library/Logs/CrashReporter/x",
            "private/var/db/diagnostics/Persist/x.tracev3",
            "private/var/db/uuidtext/dsc/x",
            "private/var/db/foo/x",
            "private/var/protected/x",
            "private/tmp/claude-501/x",
        ];
        let mut t = Tree::new();
        for p in paths {
            t.file(p, 1);
        }
        let index = t.finish();
        for p in paths {
            let shown = format!("/{p}");
            let id = index.find(Path::new(&shown)).expect("node");
            assert_ne!(
                Category::from_u8(index.node(id).category),
                Some(Category::Other),
                "{shown} is still Other"
            );
            assert_eq!(level(&index, &shown), plain(&shown, 0), "{shown}");
        }
    }
}
