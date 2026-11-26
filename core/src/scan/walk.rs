//! The parallel walker behind [`super::scan`].
//!
//! # Shape
//!
//! One rayon task per directory reads it with [`read_dir_detailed`], decides
//! per entry what to do (skip rules, package flags), sends the whole listing
//! to a single collector thread over a bounded `std::sync::mpsc` channel, and
//! spawns a task per child directory to descend. The collector never waits
//! on a walker, so the bound only applies back-pressure; it cannot deadlock.
//! When the collector stops (cancel), sends fail and walkers stop descending.
//!
//! The collector owns the [`IndexBuilder`], so no locks guard the index. The
//! problem is that a child's node needs its parent's [`NodeId`], which only
//! the collector knows. Workers therefore never see node ids: every directory
//! that will be descended gets a **token** (a dense `u32` from an atomic
//! counter) when its parent lists it. The token travels in the parent's
//! message next to the entry; when the collector adds that entry it records
//! `token -> NodeId`. The directory's own message later names its token, and
//! the collector resolves it to the parent id for its children.
//!
//! A directory's task is spawned only after its parent's message was sent,
//! so the parent's message is always queued first and the token is known.
//! The collector still stashes a message whose token is not yet mapped and
//! replays it when the token appears, so correctness does not depend on the
//! channel's ordering.
//!
//! Hard links: the collector records every sighting of a file with
//! `link_count > 1` (its `(dev, inode)`, path and node). Once the walk is
//! over, and before the totals roll up, the sighting with the smallest path
//! (raw bytes) in each `(dev, inode)` group is the counted one; the others
//! are flagged `HARDLINK_DUP`. So which folder carries the bytes is the same
//! on every run. Every sighting, the counted one included, is flagged
//! `HARDLINKED`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::attrs::{is_dataless, read_dir_detailed, DirListing, ObjType, RawEntry};
use super::PACKAGE_EXTS;
use super::{default_root, CancelToken, ProgressSink, ScanOptions, ScanProgress, ScanResult};
use crate::classify::{self, Category};
use crate::index::{flags, Index, IndexBuilder, NodeId};
use crate::{GrainError, Result};

#[cfg(feature = "testkit")]
pub(super) use super::ScanHooks;

/// Outside the testkit feature there are no hooks: an uninhabited stand-in
/// keeps the signatures identical.
#[cfg(not(feature = "testkit"))]
pub(super) enum ScanHooks {}

pub(super) const NO_HOOKS: Option<&ScanHooks> = None;

/// Listings that may wait in the channel before walkers block on `send`.
const CHANNEL_DEPTH: usize = 4096;

/// Minimum time between two progress calls.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// "No token": the entry is not a directory that will be descended.
const NO_TOKEN: u32 = u32::MAX;
/// The root directory's token.
const ROOT_TOKEN: u32 = 0;

/// One listed entry, as the collector should add it.
struct Child {
    entry: RawEntry,
    flags: u16,
    /// Token of the directory when it will be descended, else [`NO_TOKEN`].
    token: u32,
}

enum Msg {
    /// The listing of the directory with `token`.
    Dir {
        token: u32,
        path: PathBuf,
        children: Vec<Child>,
        /// Entries the file system returned an error for.
        errored: Vec<PathBuf>,
    },
    /// The directory with `token` could not be read.
    Unreadable { token: u32, path: PathBuf },
}

impl Msg {
    fn token(&self) -> u32 {
        match self {
            Msg::Dir { token, .. } | Msg::Unreadable { token, .. } => *token,
        }
    }
}

/// Counters shared between the walkers and the collector, for progress.
#[derive(Default)]
struct TopLevelCounts {
    done: AtomicU32,
    total: AtomicU32,
}

/// One top-level folder's subtree. Every task in the subtree holds an `Arc`
/// to it; when the last task finishes, the drop marks the folder done.
struct TopLevel<'a> {
    counts: &'a TopLevelCounts,
}

impl Drop for TopLevel<'_> {
    fn drop(&mut self) {
        self.counts.done.fetch_add(1, Ordering::Relaxed);
    }
}

/// Which top-level subtree a directory belongs to.
#[derive(Clone)]
enum Top<'a> {
    /// The directory is the root itself.
    Root,
    Sub(Arc<TopLevel<'a>>),
}

/// Test hooks with canonical paths.
#[cfg(feature = "testkit")]
struct Hooks<'a> {
    fake_dev: Option<(PathBuf, i32)>,
    fake_dataless: Vec<PathBuf>,
    remove_before_descend: Option<PathBuf>,
    cancel_before_descend: Option<PathBuf>,
    fake_errored: Vec<(PathBuf, i32)>,
    read_dir_calls: &'a std::sync::atomic::AtomicU64,
}

#[cfg(feature = "testkit")]
impl<'a> Hooks<'a> {
    fn resolve(h: &'a ScanHooks) -> Self {
        Hooks {
            fake_dev: h.fake_dev.as_ref().map(|(p, dev)| (canonical(p), *dev)),
            fake_dataless: h.fake_dataless.iter().map(|p| canonical(p)).collect(),
            remove_before_descend: h.remove_before_descend.as_deref().map(canonical),
            cancel_before_descend: h.cancel_before_descend.as_deref().map(canonical),
            fake_errored: h
                .fake_errored
                .iter()
                .map(|(p, errno)| (canonical(p), *errno))
                .collect(),
            read_dir_calls: &h.read_dir_calls,
        }
    }
}

/// Everything the walker tasks share.
struct Walker<'a> {
    root_dev: i32,
    one_device: bool,
    /// Canonical excluded paths, plus their Data-volume aliases.
    excluded: Vec<PathBuf>,
    cancel: &'a CancelToken,
    counts: &'a TopLevelCounts,
    next_token: AtomicU32,
    tx: SyncSender<Msg>,
    #[cfg(feature = "testkit")]
    hooks: Option<Hooks<'a>>,
}

impl<'a> Walker<'a> {
    /// Task body for one directory below the root.
    fn walk<'s>(
        &'s self,
        s: &rayon::Scope<'s>,
        dir: PathBuf,
        token: u32,
        in_package: bool,
        top: Top<'s>,
    ) where
        'a: 's,
    {
        if self.cancel.is_cancelled() {
            return;
        }
        self.before_read(&dir);
        match read_dir_detailed(&dir) {
            Ok(mut listing) => {
                self.adjust_listing(&dir, &mut listing);
                self.process(s, dir, token, in_package, top, listing)
            }
            // Vanished since its parent was listed.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            // Permission denied, a malformed record, anything else: record
            // it and keep going.
            Err(_) => {
                // A failed send means the collector stopped: nothing to do.
                let _ = self.tx.send(Msg::Unreadable { token, path: dir });
            }
        }
    }

    /// Apply the skip rules to one listing, hand it to the collector, and
    /// spawn a task per child directory to descend.
    fn process<'s>(
        &'s self,
        s: &rayon::Scope<'s>,
        dir: PathBuf,
        token: u32,
        in_package: bool,
        top: Top<'s>,
        listing: DirListing,
    ) where
        'a: 's,
    {
        let errored: Vec<PathBuf> = listing
            .errored
            .into_iter()
            .filter(|&(_, errno)| errno != libc::ENOENT)
            .map(|(name, _)| dir.join(OsStr::from_bytes(&name)))
            .collect();
        // Since `dir` itself is not excluded, an entry is excluded only when
        // it equals an excluded path, i.e. that path's parent is `dir`.
        let excluded_here: Vec<&OsStr> = self
            .excluded
            .iter()
            .filter(|x| x.parent() == Some(dir.as_path()))
            .filter_map(|x| x.file_name())
            .collect();

        let inherited = if in_package { flags::IN_PACKAGE } else { 0 };
        let mut children = Vec::with_capacity(listing.entries.len());
        let mut descend = Vec::new();
        let mut dirs = 0u32;
        for mut entry in listing.entries {
            if excluded_here.contains(&OsStr::from_bytes(&entry.name)) {
                continue;
            }
            self.adjust_entry(&dir, &mut entry);
            let own = entry_flags(&entry, self.root_dev, self.one_device);
            let node_flags = inherited | own;
            let mut child_token = NO_TOKEN;
            if entry.kind == ObjType::Dir {
                dirs += 1;
                if own & (flags::DATALESS | flags::SKIPPED) == 0 {
                    child_token = self.next_token.fetch_add(1, Ordering::Relaxed);
                    let path = dir.join(OsStr::from_bytes(&entry.name));
                    let package = own & flags::PACKAGE != 0;
                    descend.push((path, child_token, in_package || package));
                }
            }
            children.push(Child {
                entry,
                flags: node_flags,
                token: child_token,
            });
        }

        if matches!(top, Top::Root) {
            // Every top-level folder counts; those not descended are done now.
            self.counts.total.store(dirs, Ordering::Relaxed);
            let not_descended = dirs - descend.len() as u32;
            self.counts.done.fetch_add(not_descended, Ordering::Relaxed);
        }

        let sent = self.tx.send(Msg::Dir {
            token,
            path: dir,
            children,
            errored,
        });
        if sent.is_err() {
            // The collector stopped (cancelled): descend no further.
            return;
        }

        for (path, child_token, child_in_package) in descend {
            let child_top = match &top {
                Top::Root => Top::Sub(Arc::new(TopLevel {
                    counts: self.counts,
                })),
                Top::Sub(t) => Top::Sub(Arc::clone(t)),
            };
            s.spawn(move |s| self.walk(s, path, child_token, child_in_package, child_top));
        }
    }

    #[cfg(feature = "testkit")]
    fn before_read(&self, dir: &Path) {
        let Some(h) = &self.hooks else { return };
        if h.remove_before_descend.as_deref() == Some(dir) {
            let _ = fs::remove_dir_all(dir);
        }
        if h.cancel_before_descend.as_deref() == Some(dir) {
            self.cancel.cancel();
        }
        if h.fake_dataless.iter().any(|p| dir.starts_with(p)) {
            h.read_dir_calls.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[cfg(not(feature = "testkit"))]
    fn before_read(&self, _dir: &Path) {}

    #[cfg(feature = "testkit")]
    fn adjust_entry(&self, dir: &Path, entry: &mut RawEntry) {
        let Some(h) = &self.hooks else { return };
        let path = dir.join(OsStr::from_bytes(&entry.name));
        if let Some((p, dev)) = &h.fake_dev {
            if *p == path {
                entry.dev = *dev;
            }
        }
        if h.fake_dataless.contains(&path) {
            entry.flags |= super::attrs::SF_DATALESS;
        }
    }

    #[cfg(not(feature = "testkit"))]
    fn adjust_entry(&self, _dir: &Path, _entry: &mut RawEntry) {}

    /// Move `fake_errored` entries to the listing's per-entry errors, as if
    /// the file system had reported them.
    #[cfg(feature = "testkit")]
    fn adjust_listing(&self, dir: &Path, listing: &mut DirListing) {
        let Some(h) = &self.hooks else { return };
        listing.entries.retain(|e| {
            let path = dir.join(OsStr::from_bytes(&e.name));
            match h.fake_errored.iter().find(|(p, _)| *p == path) {
                Some(&(_, errno)) => {
                    listing.errored.push((e.name.clone(), errno));
                    false
                }
                None => true,
            }
        });
    }

    #[cfg(not(feature = "testkit"))]
    fn adjust_listing(&self, _dir: &Path, _listing: &mut DirListing) {}
}

/// The single thread that builds the index.
struct Collector<'a> {
    builder: IndexBuilder,
    /// `token -> NodeId`, `u32::MAX` while unknown.
    token_node: Vec<u32>,
    /// Messages whose token was not mapped yet, by token.
    pending: HashMap<u32, Vec<Msg>>,
    /// Every sighting of a multiply-linked file: `(dev, inode)`, raw path
    /// bytes, node. Resolved in [`Collector::finish`].
    links: Vec<((i32, u64), Vec<u8>, NodeId)>,
    /// `(dev, inode)` already counted in the progress bytes.
    progress_links: HashSet<(i32, u64)>,
    skipped: Vec<PathBuf>,
    dataless_dirs: u64,
    progress: ScanProgress,
    last_progress: Instant,
    /// The directory handled last, for the final progress call.
    last_dir: PathBuf,
    /// `$HOME` for the live category bytes, read once.
    home: Option<String>,
    sink: &'a dyn ProgressSink,
    counts: &'a TopLevelCounts,
}

impl<'a> Collector<'a> {
    fn new(
        root: &Path,
        root_dev: i32,
        sink: &'a dyn ProgressSink,
        counts: &'a TopLevelCounts,
    ) -> Self {
        let builder = builder_for(root, root_dev);
        let root_id = builder.root().0;
        Collector {
            builder,
            token_node: vec![root_id],
            pending: HashMap::new(),
            links: Vec::new(),
            progress_links: HashSet::new(),
            skipped: Vec::new(),
            dataless_dirs: 0,
            progress: ScanProgress::default(),
            last_progress: Instant::now(),
            last_dir: root.to_path_buf(),
            home: classify::home_from_env(),
            sink,
            counts,
        }
    }

    /// Build from messages until every walker is gone, or until `cancel`
    /// fires. Returning drops `rx`, so walkers' sends then fail and they stop.
    fn run(mut self, rx: Receiver<Msg>, cancel: &CancelToken) -> Self {
        for msg in rx {
            if cancel.is_cancelled() {
                return self;
            }
            self.handle(msg);
        }
        debug_assert!(self.pending.is_empty(), "messages for unknown tokens");
        self
    }

    fn node_for(&self, token: u32) -> Option<NodeId> {
        match self.token_node.get(token as usize) {
            Some(&id) if id != u32::MAX => Some(NodeId(id)),
            _ => None,
        }
    }

    fn map_token(&mut self, token: u32, id: NodeId, work: &mut Vec<Msg>) {
        let ix = token as usize;
        if ix >= self.token_node.len() {
            self.token_node.resize(ix + 1, u32::MAX);
        }
        self.token_node[ix] = id.0;
        if !self.pending.is_empty() {
            if let Some(waiting) = self.pending.remove(&token) {
                work.extend(waiting);
            }
        }
    }

    fn handle(&mut self, msg: Msg) {
        let mut work = vec![msg];
        while let Some(msg) = work.pop() {
            let Some(parent) = self.node_for(msg.token()) else {
                self.pending.entry(msg.token()).or_default().push(msg);
                continue;
            };
            match msg {
                Msg::Unreadable { path, .. } => {
                    self.builder.add_flags(parent, flags::SKIPPED);
                    self.skipped.push(path);
                }
                Msg::Dir {
                    path,
                    children,
                    errored,
                    ..
                } => {
                    self.skipped.extend(errored);
                    let rule = self.folder_category(&path);
                    for child in children {
                        self.add(parent, &path, child, rule, &mut work);
                    }
                    self.report(&path);
                    self.last_dir = path;
                }
            }
        }
    }

    /// The category of the path rule that claims the directory at `dir`, for
    /// the live per-category bytes; see [`ScanProgress::category_bytes`].
    fn folder_category(&self, dir: &Path) -> Option<(Category, bool)> {
        folder_category(&display(dir), self.home.as_deref())
    }

    /// Add one entry of the directory at `dir` (node `parent`); `rule` is
    /// [`Collector::folder_category`] of `dir`.
    fn add(
        &mut self,
        parent: NodeId,
        dir: &Path,
        child: Child,
        rule: Option<(Category, bool)>,
        work: &mut Vec<Msg>,
    ) {
        let e = &child.entry;
        let linked = e.kind == ObjType::File && e.link_count > 1;
        let node_flags = if linked {
            child.flags | flags::HARDLINKED
        } else {
            child.flags
        };
        let id = self.builder.add(parent, e, node_flags);
        if e.kind == ObjType::Dir {
            if child.flags & flags::DATALESS != 0 {
                self.dataless_dirs += 1;
            }
        } else {
            self.progress.files += 1;
            let mut counted = true;
            if linked {
                let key = (e.dev, e.inode);
                let path = dir.join(OsStr::from_bytes(&e.name)).into_os_string();
                self.links.push((key, path.into_vec(), id));
                counted = self.progress_links.insert(key);
            }
            if counted {
                self.progress.bytes += e.allocated;
                let c = file_category(rule, &e.name);
                self.progress.category_bytes[c.index()] += e.allocated;
            }
        }
        if child.token != NO_TOKEN {
            self.map_token(child.token, id, work);
        }
    }

    /// Send progress if the last call was at least [`PROGRESS_EVERY`] ago.
    fn report(&mut self, current: &Path) {
        if self.last_progress.elapsed() < PROGRESS_EVERY {
            return;
        }
        self.progress.current = display(current);
        self.progress.top_level_done = self.counts.done.load(Ordering::Relaxed);
        self.progress.top_level_total = self.counts.total.load(Ordering::Relaxed);
        self.sink.progress(&self.progress);
        self.last_progress = Instant::now();
    }

    /// The last progress call: the totals of the whole walk.
    fn report_final(&mut self) {
        self.progress.current = display(&self.last_dir);
        self.progress.top_level_done = self.counts.done.load(Ordering::Relaxed);
        self.progress.top_level_total = self.counts.total.load(Ordering::Relaxed);
        self.sink.progress(&self.progress);
    }

    fn finish(mut self) -> (Index, Vec<PathBuf>, u64) {
        // Hard links: the smallest path of each (dev, inode) is counted.
        self.links.sort_unstable();
        for pair in self.links.windows(2) {
            if pair[0].0 == pair[1].0 {
                self.builder.add_flags(pair[1].2, flags::HARDLINK_DUP);
            }
        }
        let index = self.builder.finish();
        let mut skipped = self.skipped;
        skipped.sort();
        (index, skipped, self.dataless_dirs)
    }
}

/// Run a scan; `hooks` is `None` outside tests.
pub(super) fn run(
    opts: &ScanOptions,
    sink: &dyn ProgressSink,
    cancel: &CancelToken,
    hooks: Option<&ScanHooks>,
) -> Result<ScanResult> {
    let start = Instant::now();
    if cancel.is_cancelled() {
        return Err(GrainError::Cancelled);
    }
    // Belt and braces: the walk never opens a dataless object, and with this
    // the kernel refuses to download one even if something did. A failure
    // leaves only the first guard, so it is not fatal.
    if let Err(e) = super::attrs::disable_dataless_materialization() {
        if cfg!(debug_assertions) {
            eprintln!("grain-core: couldn't turn off dataless materialization: {e}");
        }
    }
    let root = fs::canonicalize(&opts.root).map_err(|e| root_error(&opts.root, e))?;
    // lstat: the canonical root is not a symlink, and its dev is the one the
    // walk must stay on.
    let meta = fs::symlink_metadata(&root).map_err(|e| root_error(&root, e))?;
    if !meta.is_dir() {
        return Err(GrainError::Io {
            path: root,
            source: io::Error::from_raw_os_error(libc::ENOTDIR),
        });
    }
    let root_in_package = is_package(root.as_os_str().as_bytes());
    let excluded =
        with_data_volume_aliases(&root, opts.excluded.iter().map(|p| canonical(p)).collect());

    #[cfg(feature = "testkit")]
    let hooks = hooks.map(Hooks::resolve);
    #[cfg(not(feature = "testkit"))]
    if let Some(h) = hooks {
        match *h {}
    }

    let root_dev = meta.dev() as i32;
    let counts = TopLevelCounts::default();
    let (tx, rx) = mpsc::sync_channel(CHANNEL_DEPTH);
    let walker = Walker {
        root_dev,
        one_device: opts.one_device,
        excluded,
        cancel,
        counts: &counts,
        next_token: AtomicU32::new(ROOT_TOKEN + 1),
        tx,
        #[cfg(feature = "testkit")]
        hooks,
    };

    let finished = |index: Index, skipped, dataless_dirs| {
        let mut index = index;
        let r = index.root();
        let node = index.node_mut(r);
        node.mtime = meta.mtime();
        node.inode = meta.ino();
        if root_in_package {
            node.flags |= flags::PACKAGE;
        }
        ScanResult {
            index,
            skipped,
            dataless_dirs,
            elapsed: start.elapsed(),
        }
    };

    // Excluding the root, or a folder above it, leaves nothing to scan.
    if walker.excluded.iter().any(|x| root.starts_with(x)) {
        let mut index = builder_for(&root, root_dev).finish();
        let r = index.root();
        index.node_mut(r).flags |= flags::SKIPPED;
        return Ok(finished(index, Vec::new(), 0));
    }
    // A dataless root is never opened.
    if is_dataless(st_flags(&meta)) {
        let mut index = builder_for(&root, root_dev).finish();
        let r = index.root();
        index.node_mut(r).flags |= flags::DATALESS;
        return Ok(finished(index, Vec::new(), 1));
    }

    walker.before_read(&root);
    let mut listing = read_dir_detailed(&root).map_err(|e| root_error(&root, e))?;
    walker.adjust_listing(&root, &mut listing);
    if let Some(only) = &opts.only {
        let only = only.as_bytes();
        listing.entries.retain(|e| e.name == only);
        listing.errored.retain(|(name, _)| name == only);
    }

    let (walked, collected) = std::thread::scope(|threads| {
        let collector = Collector::new(&root, root_dev, sink, &counts);
        let handle = threads.spawn(move || collector.run(rx, cancel));
        // A panicking worker must not escape the public API.
        let walked = catch_unwind(AssertUnwindSafe(|| {
            rayon::scope(|s| {
                walker.process(
                    s,
                    root.clone(),
                    ROOT_TOKEN,
                    root_in_package,
                    Top::Root,
                    listing,
                );
            })
        }));
        // Dropping the walker drops the last sender, which ends the collector.
        drop(walker);
        (walked, handle.join())
    });
    let internal = |what: &str| GrainError::Io {
        path: root.clone(),
        source: io::Error::other(format!("{what} panicked")),
    };
    walked.map_err(|_| internal("scan worker"))?;
    let mut collector = collected.map_err(|_| internal("index builder thread"))?;

    if cancel.is_cancelled() {
        return Err(GrainError::Cancelled);
    }
    collector.report_final();
    let (mut index, skipped, dataless_dirs) = collector.finish();
    super::bundles::read_bundle_infos(&mut index);
    Ok(finished(index, skipped, dataless_dirs))
}

/// The path rule claiming the folder at display path `dir` for the user whose
/// home is `home`: its category and whether it is weak; `None` when no rule
/// does.
fn folder_category(dir: &str, home: Option<&str>) -> Option<(Category, bool)> {
    classify::folder_rule_with_home(dir, home)
}

/// A listed file's live category: its folder's rule, else its extension (see
/// [`classify::live_file_category`]).
fn file_category(rule: Option<(Category, bool)>, name: &[u8]) -> Category {
    classify::live_file_category(rule, name)
}

/// An empty builder for `root`, which is on device `root_dev`.
fn builder_for(root: &Path, root_dev: i32) -> IndexBuilder {
    let mut builder = IndexBuilder::new(root);
    builder.set_root_dev(root_dev);
    builder
}

/// Map a failure to read the root itself to the public error.
fn root_error(root: &Path, e: io::Error) -> GrainError {
    let path = root.to_path_buf();
    match e.kind() {
        io::ErrorKind::NotFound => GrainError::NotFound(path),
        io::ErrorKind::PermissionDenied => GrainError::PermissionDenied(path),
        _ => GrainError::Io { path, source: e },
    }
}

/// The paths to exclude, given canonical `excluded` and `root`.
///
/// `realpath` does not resolve firmlinks: `/Users/me/Library` stays as is,
/// while a walk of the Data volume sees it as
/// `/System/Volumes/Data/Users/me/Library`. So when the root is on the Data
/// volume, an absolute excluded path outside it is also matched with
/// `/System/Volumes/Data` in front.
fn with_data_volume_aliases(root: &Path, excluded: Vec<PathBuf>) -> Vec<PathBuf> {
    let data = default_root();
    if !root.starts_with(&data) {
        return excluded;
    }
    let mut out = Vec::with_capacity(excluded.len() * 2);
    for x in excluded {
        if !x.starts_with(&data) {
            if let Ok(rel) = x.strip_prefix("/") {
                out.push(data.join(rel));
            }
        }
        out.push(x);
    }
    out
}

/// `p` canonicalized, or as given when that fails (a path that does not
/// exist then simply matches nothing).
fn canonical(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The [`flags`] the scan gives an entry by itself (not
/// [`flags::IN_PACKAGE`], which comes from its folder, nor the hard-link
/// bits, which need the whole walk): [`flags::PACKAGE`] for a bundle
/// folder, [`flags::DATALESS`] for a placeholder, and [`flags::SKIPPED`]
/// for a folder on another file system when `one_device` (a folder with
/// either of the last two is not read).
pub(crate) fn entry_flags(entry: &RawEntry, root_dev: i32, one_device: bool) -> u16 {
    let mut f = 0;
    if entry.kind == ObjType::Dir {
        if is_package(&entry.name) {
            f |= flags::PACKAGE;
        }
        // The dataless check comes first: a placeholder is never opened,
        // whatever else is true of it.
        if is_dataless(entry.flags) {
            f |= flags::DATALESS;
        } else if one_device && (entry.mount_point || entry.dev != root_dev) {
            // Another file system. A mount point reports the dev of the
            // directory it covers, so `mount_point` is the real test; the
            // dev comparison is a backup.
            f |= flags::SKIPPED;
        }
    } else if is_dataless(entry.flags) {
        f |= flags::DATALESS;
    }
    f
}

/// True when the name's extension is in [`PACKAGE_EXTS`], ignoring case.
fn is_package(name: &[u8]) -> bool {
    Path::new(OsStr::from_bytes(name))
        .extension()
        .is_some_and(|ext| {
            PACKAGE_EXTS
                .iter()
                .any(|p| p.as_bytes().eq_ignore_ascii_case(ext.as_bytes()))
        })
}

/// The path as Finder shows it: without a leading `/System/Volumes/Data`.
fn display(path: &Path) -> String {
    match path.strip_prefix(default_root()) {
        Ok(rest) => format!("/{}", rest.to_string_lossy()),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

#[cfg(target_os = "macos")]
fn st_flags(meta: &fs::Metadata) -> u32 {
    std::os::macos::fs::MetadataExt::st_flags(meta)
}

#[cfg(not(target_os = "macos"))]
fn st_flags(_meta: &fs::Metadata) -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_extension_match_ignores_case_and_needs_an_extension() {
        assert!(is_package(b"Foo.app"));
        assert!(is_package(b"Foo.APP"));
        assert!(is_package(b"Proj.xcodeproj"));
        assert!(!is_package(b"app"));
        assert!(!is_package(b".app"));
        assert!(!is_package(b"Foo.apps"));
        assert!(!is_package(b"Foo.app.zip"));
    }

    #[test]
    fn excluded_paths_get_data_volume_aliases_on_the_data_volume() {
        let p = |s: &str| PathBuf::from(s);
        let data_root = p("/System/Volumes/Data");
        assert_eq!(
            with_data_volume_aliases(
                &data_root,
                vec![p("/Users/me/Library"), p("/System/Volumes/Data/tmp")]
            ),
            vec![
                p("/System/Volumes/Data/Users/me/Library"),
                p("/Users/me/Library"),
                p("/System/Volumes/Data/tmp"),
            ]
        );
        // Also below the Data root.
        assert_eq!(
            with_data_volume_aliases(&p("/System/Volumes/Data/Users"), vec![p("/Users/me")]),
            vec![p("/System/Volumes/Data/Users/me"), p("/Users/me")]
        );
        // A root elsewhere: unchanged.
        assert_eq!(
            with_data_volume_aliases(&p("/private/tmp/x"), vec![p("/Users/me")]),
            vec![p("/Users/me")]
        );
        // A relative path (canonicalize failed) gets no alias.
        assert_eq!(
            with_data_volume_aliases(&data_root, vec![p("rel/dir")]),
            vec![p("rel/dir")]
        );
        // A prefix that only shares characters is not "on the Data volume".
        assert_eq!(
            with_data_volume_aliases(&p("/System/Volumes/DataX"), vec![p("/a")]),
            vec![p("/a")]
        );
    }

    #[test]
    fn live_categories_follow_the_folder_rule_then_the_extension() {
        let me = Some("/Users/me");
        let caches = folder_category("/Users/me/Library/Caches/com.example/x", me);
        assert_eq!(caches, Some((Category::CachesTemp, false)));
        assert_eq!(file_category(caches, b"a.mov"), Category::CachesTemp);
        let movies = folder_category("/Users/me/Movies", me);
        assert_eq!(movies, None);
        assert_eq!(file_category(movies, b"a.mov"), Category::Videos);
        assert_eq!(file_category(movies, b"notes"), Category::Other);
        let library = folder_category("/Users/me/Pictures/P.photoslibrary/originals", me);
        assert_eq!(library, Some((Category::Photos, false)));
        assert_eq!(
            folder_category("/private/var/vm", me),
            Some((Category::SystemInternals, false))
        );
    }

    #[test]
    fn display_strips_the_data_volume() {
        assert_eq!(display(Path::new("/System/Volumes/Data")), "/");
        assert_eq!(
            display(Path::new("/System/Volumes/Data/Users/me")),
            "/Users/me"
        );
        assert_eq!(display(Path::new("/Users/me")), "/Users/me");
        assert_eq!(
            display(Path::new("/System/Volumes/DataX")),
            "/System/Volumes/DataX"
        );
    }
}
