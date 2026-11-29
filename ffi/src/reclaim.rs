//! Suggestions, Junk files, Settings › Cleanup's rules and the user's
//! overrides (spec §3.5–§3.7, §4); command plans and runs (§3.8); System
//! Data and macOS (§5.4).
//!
//! **Commands.** `plan_command` passes on only the item ids Grain listed for
//! the rule (never one starting with `-`), after the rule's own arguments;
//! an all-or-nothing rule takes the rule's arguments alone. The app runs the
//! command itself, between two `measure_command`s, and `record_command`
//! writes the history line and drops the command listing, so the tools are
//! asked again.
//!
//! **Caching.** Three layers, each computed once and reused:
//!
//! - Command findings ([`Commands`]): what `docker` and `xcrun` list, once
//!   per generation (and again after a command run). Listing runs on a
//!   thread of its own as soon as a generation is installed ([`prefetch`]),
//!   never under a lock of the content. Meanwhile, at utility QoS, the
//!   prefetch reads usage, runs the junk pass and builds the suggestions
//!   (the two layers below), so Suggestions opens on a warm cache.
//! - [`Base`], per content version: the installed apps (App lens), usage
//!   (Spotlight, git) and the junk pass over the index. It is evaluated with
//!   every rule on and nothing kept, so turning a rule off or keeping an item
//!   never needs another pass (and a broader rule never takes over what a
//!   narrower one turned off holds).
//! - [`Reclaim`], per content version, overrides epoch and command listing:
//!   `suggest::build` over the base with the user's overrides, which items
//!   need an administrator, and the totals. Keep, Not now and rules turned
//!   on or off bump the epoch, so only this layer is built again.
//!
//! A trash or a folder refresh (`trash::after_change`) clears the two
//! per-version layers under the content's write lock.
//!
//! Smart suggestions add a fourth layer beside [`Base`], `Loaded::smart`
//! (see `crate::relevance`): computed off the UI path, and only applied
//! (learning, overrides) by the [`Reclaim`] build, which is also keyed by
//! the smart layer it used.
//!
//! **Needs an administrator.** An item whose folder the user can't write
//! (`access(parent, W_OK) != 0`) can't be moved to the Trash: it is listed
//! with `needs_admin`, and left out of every total (rows, the header, Junk
//! files), its size reported on its own.
//!
//! Lock order: [`ReclaimShared::commands`] (never while the content is
//! locked); then the content's read lock; then `Loaded::reclaim`, then
//! `Loaded::reclaim_base`, then the smart layer's locks (see
//! `crate::relevance`: compute, `Loaded::smart`, the feature store,
//! learning), then [`ReclaimShared::overrides`].

#![deny(unsafe_code)]

use crate::checked;
use crate::engine::{lock, read, spawn_named, Content, Loaded, Shared};
use crate::map::Cx;
use crate::relevance::Smart;
use crate::{
    guard_ffi, ActionRec, ComesBackRec, CommandPlan, CommandRunRec, ConfidenceLevel, ContainerRec,
    DetailItem, Engine, EvidenceRec, FfiError, HistoryEntry, ItemKeyRec, JunkGroup, JunkRule,
    JunkTier, KeptItem, NodeRef, NotNowItem, RuleInfo, RulesPage, SafetyLevel, SuggestionDetail,
    SuggestionRow, SuggestionsPage, SystemAction, SystemDataItem, SystemDataPage, SystemGroup,
    TotalsRec, VolumeRec,
};
use grain_core::accounting::system_data::{self as sysdata, SystemItem};
use grain_core::explain::{ComesBack, Confidence, Evidence};
use grain_core::index::{Index, NodeId};
use grain_core::junk::{self, tools::SystemTools, AppsInUse, CommandFinding, Finding};
use grain_core::lens::apps::InstalledApp;
use grain_core::lens::{LensCtx, ProjectionCache};
use grain_core::overrides::{ItemKey, Overrides, SystemClock};
use grain_core::relevance::learn::Decision;
use grain_core::rules::{self, RuleAction, RuleSafety, RuleSet, Toolchain};
use grain_core::safety::Safety;
use grain_core::suggest::{self, ItemTarget, Suggestion};
use grain_core::totals::{self, Totals};
use grain_core::usage::{self, spotlight::MdItemSource, SpotlightSource, Usage};
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// The rule whose suggestions are one per app.
const UNUSED_APPS: &str = "apps.unused";

/// Stands in for a missing home, so `~` globs match nothing.
const NO_HOME: &str = "/nonexistent-home";

/// Where usage dates come from.
pub(crate) type Spotlight = Arc<dyn SpotlightSource + Send + Sync>;

/// The user's overrides and how many times they changed.
pub(crate) struct OverrideState {
    pub(crate) overrides: Overrides,
    /// Bumped by every change; a [`Reclaim`] of another epoch is stale.
    pub(crate) epoch: u64,
    /// "Your Keep list was damaged…", until the app asks for it once.
    pub(crate) notice: Option<String>,
}

/// What every generation shares: rules, overrides, tools, Spotlight and
/// the caches that outlive a content version.
pub(crate) struct ReclaimShared {
    /// Built-in packs and `<support>/rules/*.toml`, loaded once.
    pub(crate) rules: RuleSet,
    pub(crate) overrides: Mutex<OverrideState>,
    pub(crate) tools: SystemTools,
    pub(crate) spotlight: RwLock<Spotlight>,
    /// The latest command listing.
    pub(crate) commands: Mutex<Option<Arc<Commands>>>,
    /// Stamps command listings (and forces a new one after a run).
    command_stamp: AtomicU64,
    /// Usage answers, carried across content versions of a generation (only
    /// what changed is read again); a new generation reads all again.
    usage: Mutex<Option<(u64, Usage)>>,
    /// The last generation [`prefetch`] finished for.
    pub(crate) prefetched: Mutex<u64>,
    /// The running apps' bundle paths, as the app last passed them
    /// (`set_running_apps`): never unused-app candidates.
    pub(crate) running: Mutex<Vec<String>>,
    /// Junk passes and suggestion builds so far (the tests count them).
    pub(crate) passes: AtomicU64,
    pub(crate) builds: AtomicU64,
    /// Whether [`prefetch`] also builds the suggestions (the cold
    /// `suggestions_budget` turns it off).
    pub(crate) warm: AtomicBool,
    /// Test hook: the home for rules (`~`), the App lens and the Trash.
    #[cfg(feature = "test-hooks")]
    pub(crate) home_override: Mutex<Option<String>>,
    /// Test hook: every folder counts as writable (an in-memory tree's
    /// folders aren't on disk).
    #[cfg(feature = "test-hooks")]
    pub(crate) all_writable: std::sync::atomic::AtomicBool,
    /// The feature store, learning and the smart layer's state (ruling
    /// F30).
    pub(crate) relevance: crate::relevance::RelevanceShared,
}

impl ReclaimShared {
    /// Rules from the built-in packs and `<support>/rules`; overrides from
    /// `<support>/overrides.json`; tools found on `tool_path` (else
    /// `PATH`).
    pub(crate) fn new(support: &Option<PathBuf>, tool_path: Option<&str>) -> ReclaimShared {
        let user_rules = support.as_ref().map(|d| d.join("rules"));
        let rules = rules::load(rules::builtin(), user_rules.as_deref());
        let dir = support
            .clone()
            .unwrap_or_else(|| PathBuf::from("/nonexistent-grain-support"));
        let (overrides, notice) = Overrides::load(&dir, Arc::new(SystemClock));
        let relevance = crate::relevance::RelevanceShared::new(&dir);
        ReclaimShared {
            rules,
            overrides: Mutex::new(OverrideState {
                overrides,
                epoch: 0,
                notice,
            }),
            tools: tool_path.map_or_else(SystemTools::default, SystemTools::with_path),
            spotlight: RwLock::new(Arc::new(MdItemSource)),
            commands: Mutex::new(None),
            command_stamp: AtomicU64::new(0),
            usage: Mutex::new(None),
            prefetched: Mutex::new(0),
            running: Mutex::new(Vec::new()),
            passes: AtomicU64::new(0),
            builds: AtomicU64::new(0),
            warm: AtomicBool::new(true),
            #[cfg(feature = "test-hooks")]
            home_override: Mutex::new(None),
            #[cfg(feature = "test-hooks")]
            all_writable: std::sync::atomic::AtomicBool::new(false),
            relevance,
        }
    }
}

/// One listing of the command rules' tools, with every rule on and nothing
/// kept (the overrides apply in `suggest::build`).
pub(crate) struct Commands {
    pub(crate) generation: u64,
    pub(crate) stamp: u64,
    pub(crate) findings: Vec<CommandFinding>,
}

/// What one content version holds for cleanup: see the module docs.
pub(crate) struct Base {
    pub(crate) version: u64,
    pub(crate) home: String,
    pub(crate) apps: Vec<InstalledApp>,
    installed: HashSet<String>,
    defaults: HashMap<Toolchain, String>,
    pub(crate) usage: Usage,
    /// Every trash rule's findings, every rule on, nothing kept.
    pub(crate) findings: Vec<Finding>,
    /// Login items, read once per version (running apps are added per
    /// build).
    in_use: AppsInUse,
}

/// The suggestions over a [`Base`] with the user's overrides.
pub(crate) struct Reclaim {
    version: u64,
    epoch: u64,
    commands_stamp: u64,
    /// The smart layer it was built over.
    pub(crate) smart: Arc<Smart>,
    /// "Probably important to you"'s count, the overrides applied.
    protected_count: u32,
    pub(crate) base: Arc<Base>,
    pub(crate) commands: Arc<Commands>,
    pub(crate) suggestions: Vec<Suggestion>,
    /// Per suggestion, per item: it needs an administrator.
    pub(crate) admin: Vec<Vec<bool>>,
    /// Per suggestion: over its items that don't need an administrator.
    pub(crate) row_totals: Vec<Totals>,
    totals: Totals,
    /// What `totals` is over: its nodes, and the command items' bytes (for
    /// the combined total with duplicates).
    total_nodes: Vec<NodeId>,
    total_extra: u64,
    /// Over the Junk items ticked by default.
    junk_ticked: Totals,
    safe_totals: Totals,
    safe_count: u32,
    needs_admin: u64,
    /// Items each rule would find with every rule on and nothing kept.
    would_find: HashMap<String, u32>,
}

impl Shared {
    /// The home rules, the App lens and the Trash are read against.
    pub(crate) fn reclaim_home(&self) -> String {
        #[cfg(feature = "test-hooks")]
        if let Some(h) = lock(&self.reclaim.home_override).clone() {
            return h.trim_end_matches('/').to_string();
        }
        match self.home.as_deref() {
            Some(h) if !h.is_empty() => h.trim_end_matches('/').to_string(),
            _ => NO_HOME.to_string(),
        }
    }
}

/// List the command rules' tools for `generation`, unless that listing is
/// there already. Never called with the content locked: a tool may take
/// its whole 10 s.
pub(crate) fn commands(shared: &Shared, generation: u64) -> Arc<Commands> {
    let r = &shared.reclaim;
    let mut slot = lock(&r.commands);
    if let Some(c) = slot.as_ref() {
        if c.generation == generation {
            return Arc::clone(c);
        }
    }
    let neutral = Overrides::empty(Arc::new(SystemClock));
    let findings = junk::evaluate_commands(&r.rules, &r.tools, &neutral);
    let listed = Arc::new(Commands {
        generation,
        stamp: r.command_stamp.fetch_add(1, Ordering::Relaxed) + 1,
        findings,
    });
    *slot = Some(Arc::clone(&listed));
    listed
}

/// For a newly installed generation: list the command rules' tools on a
/// thread of its own, and meanwhile, at utility QoS, read usage
/// (Spotlight, git) for its apps and projects, run the junk pass and build
/// the suggestions, so the first `suggestions()` (and Junk files, System
/// Data) is a lookup. Usage is read without the content locked; the junk
/// pass runs while the tools list, holding the content's read lock and
/// `Loaded::reclaim_base` (as an on-demand one would); the build joins the
/// listing with nothing locked, then locks in the documented order.
/// Utility, not background, QoS: on this Mac's snapshot background puts the
/// ~240 ms pass on the efficiency cores at ~1.1 s, holding the content's
/// read lock that much longer; utility takes ~450 ms.
pub(crate) fn prefetch(shared: &Arc<Shared>, loaded: &Arc<Loaded>) {
    let (listed, listing) = std::sync::mpsc::channel::<Arc<Commands>>();
    {
        let shared = Arc::clone(shared);
        let loaded = Arc::clone(loaded);
        // Not started, `listing` sees a dropped sender and the warm-up
        // lists itself.
        let _ = spawn_named("grain-reclaim", move || {
            let _ = guard_ffi(AssertUnwindSafe(|| {
                let generation = loaded.generation;
                if shared.loaded().map(|l| l.generation) == Some(generation) {
                    let _ = listed.send(commands(&shared, generation));
                }
                Ok(())
            }));
        });
    }
    let shared = Arc::clone(shared);
    let loaded = Arc::clone(loaded);
    let warmer = Arc::clone(&shared);
    let generation = loaded.generation;
    let started = spawn_named("grain-reclaim-warm", move || {
        grain_core::qos::Qos::utility().apply();
        let _ = guard_ffi(AssertUnwindSafe(|| {
            warm(&shared, &loaded, &listing);
            Ok(())
        }));
        // Done (or given up) either way: nothing waits on a prefetch that
        // panicked.
        *lock(&shared.reclaim.prefetched) = generation;
    });
    if started.is_err() {
        // No thread: the first call does it all, as before the prefetch.
        *lock(&warmer.reclaim.prefetched) = generation;
    }
}

/// [`prefetch`]'s background part: usage, then (unless the tests turned it
/// off) the base and the suggestions of the content as it is now.
fn warm(shared: &Shared, loaded: &Loaded, listing: &std::sync::mpsc::Receiver<Arc<Commands>>) {
    let generation = loaded.generation;
    let current = || shared.loaded().map(|l| l.generation) == Some(generation);
    if !current() {
        return;
    }
    let (bundles, projects) = {
        let content = read(&loaded.content);
        usage_paths(shared, loaded, &content)
    };
    usage_for(shared, generation, &bundles, &projects);
    // The feature store from disk (smart suggestions), never on the UI
    // path.
    crate::relevance::ensure_store(shared);
    let on = shared.reclaim.warm.load(Ordering::Relaxed);
    if on && current() {
        // The junk pass and the smart layer while the tools still list.
        let content = read(&loaded.content);
        base_in(shared, loaded, &content);
        crate::relevance::smart_in(shared, loaded, &content);
    }
    // The listing, never with the content locked; a listing thread that
    // never started or panicked leaves this call to list.
    let commands = match listing.recv() {
        Ok(c) => c,
        Err(_) if current() => commands(shared, generation),
        Err(_) => return,
    };
    if on && current() {
        let content = read(&loaded.content);
        reclaim_in(shared, loaded, &content, commands);
    }
}

/// The installed apps of `content` (the App lens, against the reclaim
/// home) and their bundle paths, and the project roots usage reads.
fn usage_paths(shared: &Shared, loaded: &Loaded, content: &Content) -> (Vec<String>, Vec<String>) {
    let home = shared.reclaim_home();
    let apps = installed_apps(shared, loaded, content, &home);
    (
        bundle_paths(&content.index, &apps),
        usage::project_roots(&content.index),
    )
}

/// The installed apps, from the App lens with `home`.
fn installed_apps(
    shared: &Shared,
    loaded: &Loaded,
    content: &Content,
    home: &str,
) -> Vec<InstalledApp> {
    let fresh = ProjectionCache::default();
    // The generation's projections were made with the engine's own home.
    let same_home = shared.home.as_deref().map(|h| h.trim_end_matches('/')) == Some(home);
    let lens = LensCtx {
        index: &content.index,
        derived: &content.derived,
        disk: &content.disk,
        home: Some(home),
        now: content.now,
        cache: if same_home {
            &loaded.projections
        } else {
            &fresh
        },
    };
    grain_core::lens::apps::installed(&lens)
}

fn bundle_paths(index: &Index, apps: &[InstalledApp]) -> Vec<String> {
    apps.iter()
        .flat_map(|a| a.bundles.iter().map(|&b| checked::display(index, b)))
        .collect()
}

/// Run `f` with the current generation read-locked and its suggestions.
pub(crate) fn with_reclaim<T>(
    shared: &Shared,
    f: impl FnOnce(&Cx, &Reclaim) -> Result<T, FfiError>,
) -> Result<T, FfiError> {
    let loaded = shared.current()?;
    let commands = commands(shared, loaded.generation);
    let content = read(&loaded.content);
    let reclaim = reclaim_in(shared, &loaded, &content, commands);
    let cx = Cx::new(shared, &loaded, &content);
    f(&cx, &reclaim)
}

/// The suggestions of `content` (read-locked by the caller), built when
/// the cached ones are of another version, epoch or listing.
pub(crate) fn reclaim_in(
    shared: &Shared,
    loaded: &Loaded,
    content: &Content,
    commands: Arc<Commands>,
) -> Arc<Reclaim> {
    let mut slot = lock(&loaded.reclaim);
    let smart_stamp = lock(&loaded.smart).as_ref().map(|s| s.stamp);
    let epoch = lock(&shared.reclaim.overrides).epoch;
    if let Some(r) = slot.as_ref() {
        if r.version == content.version
            && r.epoch == epoch
            && r.commands_stamp == commands.stamp
            && Some(r.smart.stamp) == smart_stamp
        {
            return Arc::clone(r);
        }
    }
    let base = base_in(shared, loaded, content);
    let built = Arc::new(build(shared, loaded, content, base, commands));
    *slot = Some(Arc::clone(&built));
    built
}

/// The [`Base`] of `content`, computed when the cached one is of another
/// version.
pub(crate) fn base_in(shared: &Shared, loaded: &Loaded, content: &Content) -> Arc<Base> {
    let mut slot = lock(&loaded.reclaim_base);
    if let Some(b) = slot.as_ref() {
        if b.version == content.version {
            return Arc::clone(b);
        }
    }
    let home = shared.reclaim_home();
    let index = &content.index;
    let apps = installed_apps(shared, loaded, content, &home);
    let bundles = bundle_paths(index, &apps);
    let projects = usage::project_roots(index);
    let usage = usage_for(shared, loaded.generation, &bundles, &projects);
    let installed = junk::installed_names(index, Some(&home), &apps);
    let defaults = junk::toolchains::read_defaults(&home);
    let in_use = AppsInUse::read(&home);
    let neutral = Overrides::empty(Arc::new(SystemClock));
    let findings = {
        let cx = junk::Context {
            index,
            home: &home,
            now: content.now,
            usage: &usage,
            installed_apps: &installed,
            excluded: &content.source.excluded,
            toolchain_defaults: &defaults,
        };
        junk::evaluate(&shared.reclaim.rules, &cx, &neutral)
    };
    shared.reclaim.passes.fetch_add(1, Ordering::Relaxed);
    let base = Arc::new(Base {
        version: content.version,
        home,
        apps,
        installed,
        defaults,
        usage,
        findings,
        in_use,
    });
    *slot = Some(Arc::clone(&base));
    base
}

/// Usage for `bundles` and `projects`: read again only where something
/// changed since the last time in this generation.
fn usage_for(shared: &Shared, generation: u64, bundles: &[String], projects: &[String]) -> Usage {
    let spotlight = Arc::clone(&*read(&shared.reclaim.spotlight));
    let mut slot = lock(&shared.reclaim.usage);
    let usage = match slot.take() {
        Some((g, mut u)) if g == generation => {
            u.refresh(bundles, projects, spotlight.as_ref());
            u
        }
        _ => Usage::gather(bundles, projects, spotlight.as_ref()),
    };
    *slot = Some((generation, usage.clone()));
    usage
}

/// `suggest::build` over `base` with the user's overrides, then which items
/// need an administrator and the totals without them.
fn build(
    shared: &Shared,
    loaded: &Loaded,
    content: &Content,
    base: Arc<Base>,
    commands: Arc<Commands>,
) -> Reclaim {
    let index = &content.index;
    let r = &shared.reclaim;
    // The smart layer and learning before the overrides (lock order); a
    // stale layer (another content version) is filtered here and refreshed
    // in the background.
    let smart = crate::relevance::smart_for_build(shared, loaded, content, &base);
    let stale = smart.key.version != content.version;
    let (smart_findings, multipliers) = {
        let learning = lock(&r.relevance.learning);
        (
            smart.findings(index, stale, &learning),
            smart.multipliers(&learning),
        )
    };
    let state = lock(&r.overrides);
    let cx = junk::Context {
        index,
        home: &base.home,
        now: content.now,
        usage: &base.usage,
        installed_apps: &base.installed,
        excluded: &content.source.excluded,
        toolchain_defaults: &base.defaults,
    };
    // App rules are cheap (no pass over the tree) and drop a kept app as a
    // whole, so they run with the real overrides and the running apps.
    let in_use = {
        let running = lock(&r.running);
        base.in_use
            .clone()
            .with_running(running.iter().map(String::as_str))
    };
    let unused = junk::evaluate_unused_apps(&r.rules, &cx, &base.apps, &state.overrides, &in_use);
    let mut findings =
        Vec::with_capacity(base.findings.len() + unused.len() + smart_findings.len());
    // The rule packs' items, minus the user's files that look personal or
    // that Grain couldn't judge (spec §6.7; ruling F16).
    for f in &base.findings {
        let mut f = f.clone();
        f.items
            .retain(|it| smart.keeps_rule_item(index, it.node, stale));
        findings.push(f);
    }
    findings.extend(unused.iter().cloned());
    findings.extend(smart_findings);
    let mut suggestions = suggest::build(&suggest::Input {
        rules: &r.rules,
        findings: &findings,
        commands: &commands.findings,
        index,
        usage: &base.usage,
        overrides: &state.overrides,
        apps: &base.apps,
        home: &base.home,
        now: content.now,
    });
    grain_core::relevance::smart::annotate(&mut suggestions, &smart.out, &multipliers);
    let epoch = state.epoch;
    let protected_count = smart.protected_count(index, &state.overrides);
    drop(state);
    r.builds.fetch_add(1, Ordering::Relaxed);

    let mut writable: HashMap<NodeId, bool> = HashMap::new();
    #[cfg(feature = "test-hooks")]
    let all_writable = r.all_writable.load(Ordering::Relaxed);
    #[cfg(not(feature = "test-hooks"))]
    let all_writable = false;
    let admin: Vec<Vec<bool>> = suggestions
        .iter()
        .map(|s| {
            s.items
                .iter()
                .map(|it| match it.target {
                    ItemTarget::Node(id) => !all_writable && needs_admin(index, id, &mut writable),
                    ItemTarget::Command(_) => false,
                })
                .collect()
        })
        .collect();
    let row_totals = suggestions
        .iter()
        .zip(&admin)
        .map(|(s, a)| {
            if a.iter().any(|&x| x) {
                combine(index, [(s, a.as_slice())])
            } else {
                s.totals
            }
        })
        .collect();
    let all = suggestions
        .iter()
        .zip(admin.iter().map(Vec::as_slice))
        .filter(|(s, _)| !s.couldnt_tell);
    let (total_nodes, total_extra) = combine_parts(all.clone());
    let totals = with_extra(totals::of(index, &total_nodes), total_extra);
    // Junk's default ticks: an item ticked by default and not needing an
    // administrator (masked as if it did).
    let unticked: Vec<Vec<bool>> = suggestions
        .iter()
        .zip(&admin)
        .map(|(s, a)| {
            s.items
                .iter()
                .zip(a)
                .map(|(it, &x)| x || !it.ticked)
                .collect()
        })
        .collect();
    let junk_ticked = combine(
        index,
        suggestions
            .iter()
            .zip(unticked.iter().map(Vec::as_slice))
            .filter(|(s, _)| !s.couldnt_tell),
    );
    let safe = all
        .clone()
        .filter(|(s, _)| s.safety == Safety::Safe)
        .collect::<Vec<_>>();
    let safe_totals = combine(index, safe.iter().copied());
    let safe_count = safe
        .iter()
        .map(|(_, a)| a.iter().filter(|&&x| !x).count())
        .sum::<usize>();
    let admin_nodes: Vec<NodeId> = all
        .flat_map(|(s, a)| s.items.iter().zip(a))
        .filter(|(_, &x)| x)
        .filter_map(|(it, _)| match it.target {
            ItemTarget::Node(id) => Some(id),
            ItemTarget::Command(_) => None,
        })
        .collect();
    let needs_admin = totals::of(index, &admin_nodes).reclaimable;

    let mut would_find: HashMap<String, u32> = HashMap::new();
    for f in base.findings.iter().chain(&unused) {
        *would_find.entry(f.rule_id.clone()).or_default() += count(f.items.len());
    }
    for c in &commands.findings {
        *would_find.entry(c.rule_id.clone()).or_default() += count(c.items.len());
    }
    // Smart rules: before learning and overrides (ruling F38).
    for (rule, n) in &smart.would_find {
        *would_find.entry(rule.clone()).or_default() += n;
    }

    Reclaim {
        version: content.version,
        epoch,
        commands_stamp: commands.stamp,
        smart,
        protected_count,
        base,
        commands,
        suggestions,
        admin,
        row_totals,
        totals,
        total_nodes,
        total_extra,
        junk_ticked,
        safe_totals,
        safe_count: count(safe_count),
        needs_admin,
        would_find,
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Whether the user can't move `id` to the Trash: its folder isn't
/// writable (`access(parent, W_OK)`), checked once per folder.
fn needs_admin(index: &Index, id: NodeId, writable: &mut HashMap<NodeId, bool>) -> bool {
    let Some(parent) = checked::parent(index, id) else {
        return false;
    };
    let ok = *writable.entry(parent).or_insert_with(|| {
        checked::real_path(index, parent)
            .is_none_or(|p| nix::unistd::access(&p, nix::unistd::AccessFlags::W_OK).is_ok())
    });
    !ok
}

/// [`Totals`] over the distinct files of the items of `parts` that don't
/// need an administrator (a command item once per key).
fn combine<'a>(
    index: &Index,
    parts: impl IntoIterator<Item = (&'a Suggestion, &'a [bool])>,
) -> Totals {
    let (nodes, extra) = combine_parts(parts);
    with_extra(totals::of(index, &nodes), extra)
}

/// `t` plus `extra` bytes that are in no file (command items).
fn with_extra(t: Totals, extra: u64) -> Totals {
    Totals {
        on_disk: t.on_disk.saturating_add(extra),
        reclaimable: t.reclaimable.saturating_add(extra),
        shared: t.shared,
    }
}

/// What [`combine`] sums: the nodes of the items of `parts` that don't need
/// an administrator, and the command items' bytes (once per key).
fn combine_parts<'a>(
    parts: impl IntoIterator<Item = (&'a Suggestion, &'a [bool])>,
) -> (Vec<NodeId>, u64) {
    let mut nodes = Vec::new();
    let mut commands: HashMap<&ItemKey, u64> = HashMap::new();
    for (s, admin) in parts {
        for (it, &a) in s.items.iter().zip(admin) {
            if a {
                continue;
            }
            match &it.target {
                ItemTarget::Node(id) => nodes.push(*id),
                ItemTarget::Command(_) => {
                    commands.insert(&it.key, it.totals.reclaimable);
                }
            }
        }
    }
    (nodes, commands.values().sum())
}

pub(crate) fn totals_rec(t: Totals) -> TotalsRec {
    TotalsRec {
        on_disk: t.on_disk,
        reclaimable: t.reclaimable,
        shared: t.shared,
    }
}

fn evidence_rec(e: &Evidence) -> EvidenceRec {
    EvidenceRec {
        claim: e.claim.clone(),
        source: e.source.clone(),
        reliable: e.reliable,
    }
}

fn safety_level(s: Safety) -> SafetyLevel {
    match s {
        Safety::Safe => SafetyLevel::Safe,
        _ => SafetyLevel::Review,
    }
}

fn confidence_level(c: Confidence) -> ConfidenceLevel {
    match c {
        Confidence::Low => ConfidenceLevel::Low,
        Confidence::Medium => ConfidenceLevel::Medium,
        Confidence::High => ConfidenceLevel::High,
    }
}

fn comes_back_rec(c: &ComesBack) -> ComesBackRec {
    match c {
        ComesBack::Automatically => ComesBackRec::Automatically,
        ComesBack::ByCommand(command) => ComesBackRec::ByCommand {
            command: command.clone(),
        },
        ComesBack::No => ComesBackRec::No,
    }
}

fn action_rec(a: &RuleAction) -> ActionRec {
    match a {
        RuleAction::Trash => ActionRec::Trash,
        RuleAction::Command { tool, args } => ActionRec::Command {
            tool: tool.clone(),
            args: args.clone(),
        },
    }
}

fn key_rec(k: &ItemKey) -> ItemKeyRec {
    ItemKeyRec {
        path: k.path.clone(),
        inode: k.inode,
    }
}

fn item_key(k: ItemKeyRec) -> ItemKey {
    ItemKey {
        path: k.path,
        inode: k.inode,
    }
}

impl Reclaim {
    fn row(&self, at: usize) -> SuggestionRow {
        let s = &self.suggestions[at];
        let t = self.row_totals[at];
        SuggestionRow {
            id: s.id.clone(),
            title: s.title.clone(),
            reason: s.reason.clone(),
            top_evidence: evidence_rec(&s.top_evidence),
            safety: safety_level(s.safety),
            confidence: confidence_level(s.confidence),
            reclaimable: t.reclaimable,
            on_disk: t.on_disk,
            item_count: count(s.items.len()),
            couldnt_tell: s.couldnt_tell,
        }
    }

    /// The items of suggestion `at`, as the detail and Junk files list
    /// them.
    fn items(&self, cx: &Cx, at: usize) -> Vec<DetailItem> {
        let s = &self.suggestions[at];
        s.items
            .iter()
            .zip(&self.admin[at])
            .map(|(it, &admin)| {
                let (node, command_item) = match &it.target {
                    ItemTarget::Node(id) => (Some(cx.node_ref(*id)), None),
                    ItemTarget::Command(c) => (None, Some(c.clone())),
                };
                let (owner_bundle_id, owner_name) = match &it.owner_app {
                    Some((id, name)) => (Some(id.clone()), Some(name.clone())),
                    None => (None, None),
                };
                DetailItem {
                    key: key_rec(&it.key),
                    node,
                    command_item,
                    name: it.name.clone(),
                    path: it.path.clone(),
                    last_used: it.last_used,
                    reclaimable: it.totals.reclaimable,
                    on_disk: it.totals.on_disk,
                    owner_bundle_id,
                    owner_name,
                    needs_admin: admin,
                    ticked_by_default: it.ticked && !admin,
                    can_keep: !s.all_or_nothing,
                    times_opened: it.times_opened,
                    reason: it.reason.clone(),
                }
            })
            .collect()
    }

    pub(crate) fn position(&self, id: &str) -> Option<usize> {
        self.suggestions.iter().position(|s| s.id == id)
    }

    /// What this build is of: content version, overrides epoch, command
    /// listing and smart layer.
    pub(crate) fn stamp_key(&self) -> (u64, u64, u64, u64) {
        (
            self.version,
            self.epoch,
            self.commands_stamp,
            self.smart.stamp,
        )
    }

    /// "You could free": Suggestions with Junk files' items (reclaimable).
    pub(crate) fn total_reclaimable(&self) -> u64 {
        self.totals.reclaimable
    }

    /// The nodes and command bytes "You could free" is over.
    pub(crate) fn total_parts(&self) -> (Vec<NodeId>, u64) {
        (self.total_nodes.clone(), self.total_extra)
    }
}

/// The size of `~/.Trash` in the index.
fn in_trash(index: &Index, home: &str) -> u64 {
    index
        .find(Path::new(&format!("{home}/.Trash")))
        .map_or(0, |id| checked::allocated(index, id))
}

fn suggestions(shared: &Shared) -> Result<SuggestionsPage, FfiError> {
    // Read first: a page a refresh installs from here on moves it past this.
    let stamp = shared.reclaim.relevance.page_stamp.load(Ordering::SeqCst);
    with_reclaim(shared, |cx, r| {
        let (duplicates, combined) =
            crate::dupes::suggestions_totals(shared, cx.loaded, cx.content, r, r.totals);
        Ok(SuggestionsPage {
            rows: (0..r.suggestions.len()).map(|at| r.row(at)).collect(),
            totals: totals_rec(r.totals),
            safe_totals: totals_rec(r.safe_totals),
            safe_count: r.safe_count,
            purgeable: cx.content.disk.purgeable.unwrap_or(0),
            in_trash: in_trash(&cx.content.index, &r.base.home),
            needs_admin: r.needs_admin,
            junk_ticked: totals_rec(r.junk_ticked),
            protected_count: r.protected_count,
            pending_images: count(r.smart.out.pending_images),
            refreshing: crate::relevance::refreshing(shared, &r.smart, cx.content.version),
            stamp,
            duplicates: totals_rec(duplicates),
            combined: totals_rec(combined),
        })
    })
}

fn suggestion_detail(shared: &Shared, id: &str) -> Result<SuggestionDetail, FfiError> {
    with_reclaim(shared, |cx, r| {
        let at = r.position(id).ok_or_else(FfiError::gone)?;
        let s = &r.suggestions[at];
        let rule_title = shared
            .reclaim
            .rules
            .rules
            .iter()
            .find(|x| x.id == s.rule_id)
            .map_or_else(|| s.title.clone(), |x| x.title.clone());
        Ok(SuggestionDetail {
            row: r.row(at),
            items: r.items(cx, at),
            evidence: s.evidence.iter().map(evidence_rec).collect(),
            consequence: s.consequence.clone(),
            comes_back: comes_back_rec(&s.comes_back),
            stays: s.stays.clone(),
            action: action_rec(&s.action),
            rule_id: s.rule_id.clone(),
            rule_title,
            all_or_nothing: s.all_or_nothing,
        })
    })
}

/// The Junk files tier of a rule (spec §5.3).
fn tier(safety: RuleSafety, comes_back: &ComesBack) -> JunkTier {
    match (safety, comes_back) {
        (RuleSafety::Safe, _) => JunkTier::NothingBreaks,
        (RuleSafety::Review, ComesBack::No) => JunkTier::GoneForGood,
        (RuleSafety::Review, _) => JunkTier::ComesBack,
    }
}

fn junk_findings(shared: &Shared) -> Result<Vec<JunkGroup>, FfiError> {
    with_reclaim(shared, |cx, r| {
        let rules = &shared.reclaim.rules.rules;
        // Rules in ranking order, each with its suggestions (one per app
        // for the unused-apps rule).
        let mut order: Vec<&str> = Vec::new();
        let mut of_rule: HashMap<&str, Vec<usize>> = HashMap::new();
        for (at, s) in r.suggestions.iter().enumerate() {
            let list = of_rule.entry(s.rule_id.as_str()).or_default();
            if list.is_empty() {
                order.push(&s.rule_id);
            }
            list.push(at);
        }
        let mut groups: Vec<JunkGroup> = [
            JunkTier::NothingBreaks,
            JunkTier::ComesBack,
            JunkTier::GoneForGood,
        ]
        .into_iter()
        .map(|tier| JunkGroup {
            tier,
            rules: Vec::new(),
        })
        .collect();
        for id in order {
            let Some(rule) = rules.iter().find(|x| x.id == id) else {
                continue;
            };
            // "Couldn't tell" apps are not in Junk files.
            let ats: Vec<usize> = of_rule[id]
                .iter()
                .copied()
                .filter(|&at| !r.suggestions[at].couldnt_tell)
                .collect();
            // One entry per app for the unused-apps rule, so one tick never
            // removes every app; one per rule otherwise.
            let entries: Vec<(String, String, Vec<usize>)> = if rule.id == UNUSED_APPS {
                ats.iter()
                    .map(|&at| {
                        let s = &r.suggestions[at];
                        (s.id.clone(), s.title.clone(), vec![at])
                    })
                    .collect()
            } else if ats.is_empty() {
                Vec::new()
            } else {
                vec![(rule.id.clone(), rule.title.clone(), ats)]
            };
            for (entry_id, title, ats) in entries {
                let parts = ats
                    .iter()
                    .map(|&at| (&r.suggestions[at], r.admin[at].as_slice()));
                let items: Vec<DetailItem> = ats.iter().flat_map(|&at| r.items(cx, at)).collect();
                let junk = JunkRule {
                    id: entry_id,
                    rule_id: rule.id.clone(),
                    title,
                    explanation: rule.explanation.clone(),
                    stays: rule.stays.clone(),
                    totals: totals_rec(combine(&cx.content.index, parts)),
                    ticked_by_default: items.iter().any(|it| it.ticked_by_default),
                    items,
                    action: action_rec(&rule.action),
                    all_or_nothing: ats.iter().any(|&at| r.suggestions[at].all_or_nothing),
                };
                let t = tier(rule.safety, &rule.comes_back);
                if let Some(g) = groups.iter_mut().find(|g| g.tier == t) {
                    g.rules.push(junk);
                }
            }
        }
        for g in &mut groups {
            g.rules.sort_by(|a, b| {
                b.totals
                    .reclaimable
                    .cmp(&a.totals.reclaimable)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        groups.retain(|g| !g.rules.is_empty());
        Ok(groups)
    })
}

fn rules_page(shared: &Shared) -> Result<RulesPage, FfiError> {
    let r = &shared.reclaim;
    let load_errors = r
        .rules
        .errors
        .iter()
        .map(|e| match e.line {
            Some(l) => format!("{}:{l}: {}", e.file, e.reason),
            None => format!("{}: {}", e.file, e.reason),
        })
        .collect();
    let (on, kept, not_now) = {
        let state = lock(&r.overrides);
        let on: HashSet<String> = r
            .rules
            .rules
            .iter()
            .filter(|x| state.overrides.rule_on(&x.id))
            .map(|x| x.id.clone())
            .collect();
        (on, state.overrides.kept(), state.overrides.not_now_items())
    };
    let not_now = not_now
        .into_iter()
        .map(|(k, until)| NotNowItem {
            name: k.path.rsplit('/').next().unwrap_or(&k.path).to_string(),
            key: key_rec(&k),
            until,
        })
        .collect();
    let kept = kept
        .into_iter()
        .map(|(k, at)| KeptItem {
            name: k.path.rsplit('/').next().unwrap_or(&k.path).to_string(),
            key: key_rec(&k),
            kept_at: at,
        })
        .collect();
    let counts = |reclaim: Option<&Reclaim>| {
        r.rules
            .rules
            .iter()
            .map(|rule| {
                let is_on = on.contains(&rule.id);
                let (item_count, problem) = match reclaim {
                    None => (0, None),
                    Some(rc) => {
                        let found = if is_on {
                            rc.suggestions
                                .iter()
                                .filter(|s| s.rule_id == rule.id)
                                .map(|s| count(s.items.len()))
                                .sum()
                        } else {
                            rc.would_find.get(&rule.id).copied().unwrap_or(0)
                        };
                        let problem = rc
                            .commands
                            .findings
                            .iter()
                            .find(|c| c.rule_id == rule.id)
                            .and_then(|c| c.skipped.clone());
                        (found, problem)
                    }
                };
                RuleInfo {
                    id: rule.id.clone(),
                    title: rule.title.clone(),
                    pack: rule.pack.clone(),
                    on: is_on,
                    item_count,
                    problem,
                }
            })
            .collect::<Vec<_>>()
    };
    // Before anything is loaded the rules are still listed, without counts.
    let rules = match shared.loaded() {
        Some(_) => with_reclaim(shared, |_, rc| Ok(counts(Some(rc))))?,
        None => counts(None),
    };
    let marked = lock(&r.overrides).overrides.not_sensitive_items();
    let not_sensitive = crate::relevance::not_sensitive_items(shared, marked);
    Ok(RulesPage {
        rules,
        load_errors,
        kept,
        not_now,
        not_sensitive,
    })
}

/// Change the overrides with `change`, save them and bump the epoch, so the
/// next call builds the suggestions again (without a junk pass).
pub(crate) fn change_overrides(
    shared: &Shared,
    change: impl FnOnce(&mut Overrides),
) -> Result<(), FfiError> {
    let saved = {
        let mut state = lock(&shared.reclaim.overrides);
        change(&mut state.overrides);
        state.epoch += 1;
        state.overrides.save()
    };
    if let Some(loaded) = shared.loaded() {
        *lock(&loaded.reclaim) = None;
    }
    saved.map_err(FfiError::from)
}

/// `Invalid` when `key` is an item of a command that removes every item or
/// none: Keep or Not now on it is a promise the command breaks.
fn refuse_all_or_nothing(shared: &Shared, key: &ItemKey) -> Result<(), FfiError> {
    if key.inode != 0 || shared.loaded().is_none() {
        return Ok(());
    }
    let listed = commands(shared, shared.current()?.generation);
    let hit = listed.findings.iter().any(|c| {
        c.all_or_nothing
            && c.items
                .iter()
                .any(|it| junk::item_key(&c.rule_id, &it.id) == *key)
    });
    if hit {
        return Err(FfiError::invalid(
            "this command removes every item it lists; it can't keep one",
        ));
    }
    Ok(())
}

fn set_rule_enabled(shared: &Shared, id: &str, on: bool) -> Result<(), FfiError> {
    if !shared.reclaim.rules.rules.iter().any(|r| r.id == id) {
        return Err(FfiError::gone());
    }
    change_overrides(shared, |o| o.set_rule(id, on))
}

fn totals_of(shared: &Shared, nodes: Vec<NodeRef>) -> Result<TotalsRec, FfiError> {
    crate::map::with_cx(shared, |cx| {
        let ids = nodes
            .into_iter()
            .map(|n| cx.resolve(n))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(totals_rec(totals::of(&cx.content.index, &ids)))
    })
}

/// The command rule `rule_id`: its tool and arguments. `NotFound` for an
/// unknown rule, `Invalid` for a trash rule.
fn command_rule<'r>(
    shared: &'r Shared,
    rule_id: &str,
) -> Result<(&'r rules::Rule, &'r str, &'r [String]), FfiError> {
    let rule = shared
        .reclaim
        .rules
        .rules
        .iter()
        .find(|r| r.id == rule_id)
        .ok_or_else(FfiError::gone)?;
    match &rule.action {
        RuleAction::Command { tool, args } => Ok((rule, tool.as_str(), args.as_slice())),
        RuleAction::Trash => Err(FfiError::invalid(format!("{rule_id} isn't a command rule"))),
    }
}

/// The plan for running command rule `rule_id` on the ticked `items`
/// (command item ids). Only ids Grain listed for the rule are passed on, in
/// the listing's order; none left is `Invalid` ("nothing ticked"). An
/// all-or-nothing rule takes every item whatever is ticked.
fn plan_command(
    shared: &Shared,
    rule_id: &str,
    items: Vec<String>,
) -> Result<CommandPlan, FfiError> {
    let (rule, tool, args) = command_rule(shared, rule_id)?;
    let tool_path = shared
        .reclaim
        .tools
        .find(tool)
        .ok_or_else(|| FfiError::NotFound {
            path: tool.to_string(),
        })?;
    let ticked: HashSet<String> = items.into_iter().collect();
    with_reclaim(shared, |cx, r| {
        let ats: Vec<usize> = (0..r.suggestions.len())
            .filter(|&at| r.suggestions[at].rule_id == rule.id)
            .collect();
        if ats.is_empty() {
            return Err(FfiError::gone());
        }
        let all = ats.iter().any(|&at| r.suggestions[at].all_or_nothing);
        let listed: Vec<DetailItem> = ats.iter().flat_map(|&at| r.items(cx, at)).collect();
        let chosen: Vec<DetailItem> = listed
            .into_iter()
            .filter(|it| {
                it.command_item.as_ref().is_some_and(|id| {
                    // Never an id that could read as an option.
                    all || (ticked.contains(id) && !id.starts_with('-'))
                })
            })
            .collect();
        if chosen.is_empty() {
            return Err(FfiError::invalid("nothing ticked"));
        }
        let mut full: Vec<String> = args.to_vec();
        if !all {
            full.extend(chosen.iter().filter_map(|it| it.command_item.clone()));
        }
        let estimated = chosen
            .iter()
            .fold(0u64, |sum, it| sum.saturating_add(it.reclaimable));
        Ok(CommandPlan {
            rule_id: rule.id.clone(),
            tool_path: tool_path.to_string_lossy().into_owned(),
            args: full,
            items: chosen,
            estimated,
            undoable: false,
            all_or_nothing: all,
        })
    })
}

/// What command rule `rule_id`'s items take now, asked of its tool again
/// (every item, kept ones too: a run never touches those, so they cancel
/// out of before − after). The tool's failure is an error.
fn measure_command(shared: &Shared, rule_id: &str) -> Result<u64, FfiError> {
    let (rule, tool, _) = command_rule(shared, rule_id)?;
    let one = RuleSet {
        rules: vec![rule.clone()],
        errors: Vec::new(),
    };
    let neutral = Overrides::empty(Arc::new(SystemClock));
    let found = junk::evaluate_commands(&one, &shared.reclaim.tools, &neutral);
    let Some(f) = found.into_iter().next() else {
        return Ok(0);
    };
    if let Some(reason) = f.skipped {
        return Err(FfiError::Io {
            path: tool.to_string(),
            message: reason,
        });
    }
    Ok(f.items
        .iter()
        .fold(0u64, |sum, it| sum.saturating_add(it.bytes)))
}

/// Write a command run to Cleanup history, the tool's name in front of its
/// arguments, and drop the command listing so the next call asks the
/// tools again.
fn record_command(shared: &Shared, rec: CommandRunRec) -> Result<HistoryEntry, FfiError> {
    let (rule, tool, _) = command_rule(shared, &rec.rule_id)?;
    let mut command = vec![tool.to_string()];
    command.extend(rec.args);
    let entry = shared
        .history()?
        .record_command(&grain_core::actions::CommandRecord {
            rule_id: rule.id.clone(),
            command,
            exit: rec.exit,
            bytes_before: rec.bytes_before,
            bytes_after: rec.bytes_after,
            time: crate::engine::now_secs(),
            stopped: rec.stopped,
        })?;
    *lock(&shared.reclaim.commands) = None;
    if let Some(loaded) = shared.loaded() {
        *lock(&loaded.reclaim) = None;
    }
    Ok(crate::trash::entry(entry))
}

fn system_group(g: sysdata::SystemGroup) -> (SystemGroup, SystemAction) {
    match g {
        sysdata::SystemGroup::ShrinksOnItsOwn => {
            (SystemGroup::ShrinksOnItsOwn, SystemAction::Details)
        }
        sysdata::SystemGroup::SafeToClear => (SystemGroup::SafeToClear, SystemAction::Trash),
        sysdata::SystemGroup::WorthReviewing => {
            (SystemGroup::WorthReviewing, SystemAction::ShowInMap)
        }
        sysdata::SystemGroup::NeedsAdmin => (SystemGroup::NeedsAdmin, SystemAction::Unlock),
    }
}

/// A System Data row. `offer` narrows a Safe-to-clear row's targets to
/// what Suggestions offers inside them (see [`offered_within`]); `None`
/// makes the row details-only (macOS).
fn system_item(cx: &Cx, it: SystemItem, offer: Option<&Offer>) -> SystemDataItem {
    let (group, action) = system_group(it.group);
    let (action, targets, suggestion_ids) = match offer {
        None => (SystemAction::Details, Vec::new(), Vec::new()),
        Some(offer) if action == SystemAction::Trash => {
            let (targets, ids) = offered_within(&cx.content.index, offer, &it.targets);
            if targets.is_empty() {
                // Nothing Suggestions would offer: look, don't trash.
                (SystemAction::ShowInMap, Vec::new(), Vec::new())
            } else {
                (action, targets, ids)
            }
        }
        Some(_) => (action, Vec::new(), Vec::new()),
    };
    SystemDataItem {
        group,
        name: it.name,
        explanation: it.explanation,
        path: crate::shown(Path::new(&it.path)),
        bytes: it.bytes,
        action,
        node: it.node.map(|n| cx.node_ref(n)),
        targets: targets.into_iter().map(|n| cx.node_ref(n)).collect(),
        suggestion_ids,
    }
}

/// What Suggestions offers to move to the Trash, item by item: the node,
/// the suggestion it is in. Without "Couldn't tell" rows, command items,
/// items that need an administrator and items of running apps.
struct Offer {
    items: Vec<(NodeId, usize)>,
    ids: Vec<String>,
}

impl Offer {
    fn new(index: &Index, r: &Reclaim, running: &[String]) -> Offer {
        let running_ids: HashSet<String> = running
            .iter()
            .filter_map(|p| index.find(Path::new(p)))
            .filter_map(|id| index.bundle(id).map(|b| b.id.to_lowercase()))
            .collect();
        let mut items = Vec::new();
        for (at, (s, admin)) in r.suggestions.iter().zip(&r.admin).enumerate() {
            if s.couldnt_tell || s.action != RuleAction::Trash {
                continue;
            }
            for (it, &a) in s.items.iter().zip(admin) {
                let ItemTarget::Node(id) = it.target else {
                    continue;
                };
                let owner_runs = it
                    .owner_app
                    .as_ref()
                    .is_some_and(|(b, _)| running_ids.contains(&b.to_lowercase()));
                if !a && !owner_runs {
                    items.push((id, at));
                }
            }
        }
        Offer {
            items,
            ids: r.suggestions.iter().map(|s| s.id.clone()).collect(),
        }
    }
}

/// The items of `offer` at or below one of `targets`, and the ids of their
/// suggestions (in ranking order): never a target itself unless
/// Suggestions offers it as one item.
fn offered_within(index: &Index, offer: &Offer, targets: &[NodeId]) -> (Vec<NodeId>, Vec<String>) {
    let tops: HashSet<NodeId> = targets.iter().copied().collect();
    let mut nodes = Vec::new();
    let mut ats: Vec<usize> = Vec::new();
    for &(id, at) in &offer.items {
        let mut cur = Some(id);
        let inside = loop {
            match cur {
                Some(c) if tops.contains(&c) => break true,
                Some(c) => cur = checked::parent(index, c),
                None => break false,
            }
        };
        if inside {
            nodes.push(id);
            if !ats.contains(&at) {
                ats.push(at);
            }
        }
    }
    ats.sort_unstable();
    (
        nodes,
        ats.into_iter().map(|at| offer.ids[at].clone()).collect(),
    )
}

fn system_data(shared: &Shared) -> Result<SystemDataPage, FfiError> {
    let running = lock(&shared.reclaim.running).clone();
    with_reclaim(shared, |cx, r| {
        let acc = &cx.content.accounting;
        let d = sysdata::system_data(&cx.content.index, acc);
        let offer = Offer::new(&cx.content.index, r, &running);
        let c = &acc.container;
        Ok(SystemDataPage {
            total: d.total,
            unattributed: d.unattributed,
            items: d
                .items
                .into_iter()
                .map(|it| system_item(cx, it, Some(&offer)))
                .collect(),
            container: ContainerRec {
                capacity: c.capacity,
                free: c.free,
                purgeable: cx.content.disk.purgeable,
                volumes: c
                    .volumes
                    .iter()
                    .map(|v| VolumeRec {
                        name: v.name.clone(),
                        roles: v.roles.clone(),
                        in_use: v.in_use,
                    })
                    .collect(),
                snapshots: acc.snapshots.clone(),
            },
        })
    })
}

fn macos_items(shared: &Shared) -> Result<Vec<SystemDataItem>, FfiError> {
    crate::map::with_cx(shared, |cx| {
        let items = sysdata::macos_items(&cx.content.index, &cx.content.accounting.container);
        Ok(items
            .into_iter()
            .map(|it| system_item(cx, it, None))
            .collect())
    })
}

#[uniffi::export]
impl Engine {
    /// The exact command for running command rule `rule_id` on the ticked
    /// `items` (`DetailItem::command_item` ids): the tool's path, the
    /// arguments with the ticked ids last, the items and their estimated
    /// bytes; never undoable. An all-or-nothing rule ignores `items`.
    /// `Invalid` when nothing (listed) is ticked or the rule isn't a
    /// command rule; `NotFound` for an unknown rule, one with nothing to
    /// remove now, or a tool that is gone.
    pub fn plan_command(
        &self,
        rule_id: String,
        items: Vec<String>,
    ) -> Result<CommandPlan, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            plan_command(&self.shared, &rule_id, items)
        }))
    }

    /// What command rule `rule_id`'s items take now, asked of its tool (up
    /// to 10 s): call before and after a run, for what it freed.
    pub fn measure_command(&self, rule_id: String) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| measure_command(&self.shared, &rule_id)))
    }

    /// Record a command run in Cleanup history (freed = before − after for
    /// exit 0, else 0; Put back refuses it). The tools are asked again on
    /// the next call.
    pub fn record_command(&self, rec: CommandRunRec) -> Result<HistoryEntry, FfiError> {
        guard_ffi(AssertUnwindSafe(|| record_command(&self.shared, rec)))
    }

    /// System Data: System Settings' figure, every item in one of four
    /// groups with an explanation, a path and one action, and the APFS
    /// container.
    pub fn system_data(&self) -> Result<SystemDataPage, FfiError> {
        guard_ffi(AssertUnwindSafe(|| system_data(&self.shared)))
    }

    /// macOS: its volumes and Apple Intelligence, read-only (every item
    /// `Details`).
    pub fn macos_items(&self) -> Result<Vec<SystemDataItem>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| macos_items(&self.shared)))
    }
}

#[uniffi::export]
impl Engine {
    /// Suggestions, ranked, with "You could free" (`totals`), the safe
    /// rows' total and item count, and apart from them purgeable space,
    /// the Trash and what needs an administrator. Computed once per index
    /// change; Keep, Not now and rule changes build it again without a new
    /// pass over the index.
    pub fn suggestions(&self) -> Result<SuggestionsPage, FfiError> {
        guard_ffi(AssertUnwindSafe(|| suggestions(&self.shared)))
    }

    /// A suggestion's detail view. `NotFound` when it is gone (its items
    /// trashed, kept or put off, its rule turned off).
    pub fn suggestion_detail(&self, id: String) -> Result<SuggestionDetail, FfiError> {
        guard_ffi(AssertUnwindSafe(|| suggestion_detail(&self.shared, &id)))
    }

    /// Junk files: rules with what they found, in the three tiers (Nothing
    /// breaks, Comes back if you need it, Gone for good), largest first.
    pub fn junk_findings(&self) -> Result<Vec<JunkGroup>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| junk_findings(&self.shared)))
    }

    /// Settings › Cleanup: every rule with its switch, item count and
    /// problem; user rule files that didn't load; the kept items.
    pub fn rules(&self) -> Result<RulesPage, FfiError> {
        guard_ffi(AssertUnwindSafe(|| rules_page(&self.shared)))
    }

    /// Turn a rule on or off (saved). `NotFound` for an unknown rule.
    pub fn set_rule_enabled(&self, id: String, on: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| set_rule_enabled(&self.shared, &id, on)))
    }

    /// Never suggest this item again, until `clear_override` (saved).
    /// `Invalid` for an all-or-nothing command's item (`can_keep` false):
    /// the command would remove it anyway.
    pub fn keep(&self, key: ItemKeyRec) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let key = item_key(key);
            refuse_all_or_nothing(&self.shared, &key)?;
            change_overrides(&self.shared, |o| o.keep(&key))?;
            crate::relevance::learn_from(&self.shared, &key, Decision::Keep);
            Ok(())
        }))
    }

    /// Hide this item for 30 days (saved). `Invalid` for an all-or-nothing
    /// command's item, as for `keep`.
    pub fn not_now(&self, key: ItemKeyRec) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let key = item_key(key);
            refuse_all_or_nothing(&self.shared, &key)?;
            change_overrides(&self.shared, |o| o.not_now(&key))?;
            crate::relevance::learn_from(&self.shared, &key, Decision::NotNow);
            Ok(())
        }))
    }

    /// The apps running now, as their bundle paths
    /// (`NSRunningApplication.bundleURL`; a helper's path counts for the app
    /// around it). Call at launch and whenever an app launches or quits: a
    /// running app is never an unused-app candidate, and System Data's
    /// Move to Trash leaves out its items. Suggestions are built again (no
    /// pass over the index) when the set changed.
    pub fn set_running_apps(&self, paths: Vec<String>) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let mut paths = paths;
            paths.sort();
            paths.dedup();
            let changed = {
                let mut running = lock(&self.shared.reclaim.running);
                let changed = *running != paths;
                *running = paths;
                changed
            };
            if changed {
                lock(&self.shared.reclaim.overrides).epoch += 1;
                if let Some(loaded) = self.shared.loaded() {
                    *lock(&loaded.reclaim) = None;
                }
            }
            Ok(())
        }))
    }

    /// Forget Keep or Not now for this item (saved): "Show again" for a Not
    /// now item in Settings › Cleanup.
    pub fn clear_override(&self, key: ItemKeyRec) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let key = item_key(key);
            change_overrides(&self.shared, |o| o.clear(&key))
        }))
    }

    /// The three numbers over the distinct files of `nodes` ("Frees" for
    /// what is ticked).
    pub fn totals(&self, nodes: Vec<NodeRef>) -> Result<TotalsRec, FfiError> {
        guard_ffi(AssertUnwindSafe(|| totals_of(&self.shared, nodes)))
    }

    /// The one-time notice that the Keep and Not now list was damaged and
    /// started empty, or else that what Grain learned about the files was
    /// (ruling F34); `None` once both were handed over.
    pub fn overrides_notice(&self) -> Result<Option<String>, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let own = lock(&self.shared.reclaim.overrides).notice.take();
            Ok(own.or_else(|| lock(&self.shared.reclaim.relevance.notice).take()))
        }))
    }
}

/// Fixed Spotlight answers, for tests.
#[cfg(feature = "test-hooks")]
struct FakeSpotlight(HashMap<String, i64>);

#[cfg(feature = "test-hooks")]
impl SpotlightSource for FakeSpotlight {
    fn last_used(&self, path: &str) -> Option<(i64, u32)> {
        self.0.get(path).map(|&t| (t, 1))
    }
}

/// Hooks for the Rust tests only.
#[cfg(feature = "test-hooks")]
#[uniffi::export]
impl Engine {
    /// The home rules (`~`), the App lens and the Trash use from now on
    /// (`None`: the real one). Call before the first suggestions.
    pub fn debug_set_home(&self, home: Option<String>) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            *lock(&self.shared.reclaim.home_override) = home;
            Ok(())
        }))
    }

    /// Spotlight answers `answers` (app path → last used) and nothing else.
    pub fn debug_set_spotlight(&self, answers: HashMap<String, i64>) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            *crate::engine::write(&self.shared.reclaim.spotlight) =
                Arc::new(FakeSpotlight(answers));
            *lock(&self.shared.reclaim.usage) = None;
            Ok(())
        }))
    }

    /// Count every folder as writable from now on (no item needs an
    /// administrator), for in-memory trees. Call before the first
    /// suggestions.
    pub fn debug_assume_writable(&self) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.shared
                .reclaim
                .all_writable
                .store(true, Ordering::Relaxed);
            Ok(())
        }))
    }

    /// Pretend macOS reports `bytes` of purgeable space.
    pub fn debug_set_purgeable(&self, bytes: u64) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let loaded = self.shared.current()?;
            crate::engine::write(&loaded.content).disk.purgeable = Some(bytes);
            Ok(())
        }))
    }

    /// Whether [`prefetch`] (tools listed, usage read, suggestions built
    /// unless `debug_set_warm(false)`) finished for the current generation.
    pub fn debug_prefetched(&self) -> Result<bool, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            let generation = self.shared.loaded().map_or(0, |l| l.generation);
            Ok(generation != 0 && *lock(&self.shared.reclaim.prefetched) == generation)
        }))
    }

    /// Whether [`prefetch`] builds the suggestions after a load (on by
    /// default). Call before the load.
    pub fn debug_set_warm(&self, on: bool) -> Result<(), FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            self.shared.reclaim.warm.store(on, Ordering::Relaxed);
            Ok(())
        }))
    }

    /// How many junk passes over the index have run.
    pub fn debug_reclaim_passes(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(self.shared.reclaim.passes.load(Ordering::Relaxed))
        }))
    }

    /// How many times the suggestions were built.
    pub fn debug_suggest_builds(&self) -> Result<u64, FfiError> {
        guard_ffi(AssertUnwindSafe(|| {
            Ok(self.shared.reclaim.builds.load(Ordering::Relaxed))
        }))
    }
}
