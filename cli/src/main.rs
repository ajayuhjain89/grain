#![deny(unsafe_code)]

//! The `grain` command line: read-only scans, accounting and reports on the
//! Grain core.
//!
//! Exit codes: 0 OK, 1 any other failure, 2 bad arguments, 3 the root could
//! not be read (permission denied), 130 cancelled with Ctrl-C.

mod bench;
mod histcmd;
mod output;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use grain_core::accounting::{self, Container};
use grain_core::classify::{self, Category};
use grain_core::index::fsevents::current_fsevents_id;
use grain_core::index::{flags, Index};
use grain_core::scan::{
    self, default_root, CancelToken, NoProgress, ProgressSink, ScanOptions, ScanProgress,
    ScanResult,
};
use grain_core::store::{self, SaveOutcome};
use grain_core::units::fmt_bytes;
use grain_core::{safety, GrainError};
use serde::Serialize;

use grain_core::explain::Confidence;
use grain_core::index::derived::Derived;
use grain_core::junk::{self, tools::SystemTools};
use grain_core::lens::{DiskTotals, LensCtx, ProjectionCache};
use grain_core::overrides::{Clock, Overrides, SystemClock};
use grain_core::rules;
use grain_core::safety::Safety;
use grain_core::suggest::{self, Suggestion};
use grain_core::usage::{self, spotlight::MdItemSource, Usage};
use std::sync::Arc;

use grain_core::dupes::{self, cache::HashCache, find::FindProgress, keep, scope::DupeScope};
use grain_core::totals;

use output::{
    fmt_count, printable, CategoriesReport, CategoryRow, DupeCopy, DupeGroupRow, DupesReport,
    EvidenceRow, JunkGroup, JunkItem, JunkReport, JunkRule, LargeFile, LargeReport, ScanSummary,
    SkippedRule, SuggestionRow, SuggestionsReport,
};

#[derive(Parser)]
#[command(name = "grain", version, about = "See what is using your disk")]
struct Cli {
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan a folder, or the whole Data volume, and save a snapshot.
    Scan {
        /// Folder to scan [default: the Data volume]
        path: Option<PathBuf>,
        /// Don't save a snapshot.
        #[arg(long)]
        no_snapshot: bool,
    },
    /// Reconcile the scan with the disk, the way System Settings shows it.
    Accounting,
    /// Size of each category, largest first.
    Categories {
        /// Folder to scan [default: the latest Data volume snapshot]
        path: Option<PathBuf>,
    },
    /// The largest files.
    Large {
        /// Folder to scan [default: the latest Data volume snapshot]
        path: Option<PathBuf>,
        /// Leave out files smaller than this (decimal units: 500M, 1.5G).
        #[arg(long, default_value = "0", value_parser = parse_size)]
        min: u64,
        /// Show at most this many files.
        #[arg(long, default_value_t = 50)]
        top: usize,
    },
    /// Files the cleanup rules found, by safety and rule.
    Junk {
        /// Folder to scan [default: the latest Data volume snapshot]
        path: Option<PathBuf>,
    },
    /// Files and folders with identical content, and similar projects.
    Dupes {
        /// Folder to scan [default: the latest Data volume snapshot]
        path: Option<PathBuf>,
        /// Leave out files smaller than this: 1mb, 10mb or 100mb.
        #[arg(long, default_value = "1mb", value_parser = parse_min_size)]
        min_size: u64,
    },
    /// What Grain suggests removing, ranked, with how sure it is.
    Suggestions {
        /// Folder to scan [default: the latest Data volume snapshot]
        path: Option<PathBuf>,
    },
    /// One line per day from the recorded history: used, free, freed, top grower.
    History {
        /// Days to show, newest last.
        #[arg(long, default_value_t = 30)]
        days: usize,
        /// Read the history file in this folder [default: Grain's folder].
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Storage Health: what looks unusual, with evidence, and the forecast.
    Health {
        /// Read the history file in this folder [default: Grain's folder].
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Growth per folder in the last hour.
    Activity {
        /// Read the history file in this folder [default: Grain's folder].
        #[arg(long)]
        data_dir: Option<PathBuf>,
    },
    /// Measure the performance targets on a generated tree.
    Bench {
        /// Files in the generated tree.
        #[arg(long, default_value_t = 1_000_000)]
        files: usize,
        /// Keep the tree in ~/Library/Caches/Grain/bench-tree and reuse it.
        #[arg(long)]
        keep: bool,
    },
    /// Internal to `bench`: load a snapshot in a fresh process and print its
    /// peak RSS.
    #[command(name = bench::LOAD_CHILD_COMMAND, hide = true)]
    BenchLoad { snapshot: PathBuf },
}

/// A size such as `1G`, `1.5GB`, `500m`, `10K` or `123` (bytes). Units are
/// decimal, like Finder.
fn parse_size(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let lower = t.to_ascii_lowercase();
    let num_end = lower
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(lower.len());
    let (num, unit) = lower.split_at(num_end);
    let value: f64 = num
        .parse()
        .map_err(|_| format!("`{t}` is not a size (try 500M or 1.5G)"))?;
    let mult: f64 = match unit.trim() {
        "" | "b" => 1.0,
        "k" | "kb" => 1e3,
        "m" | "mb" => 1e6,
        "g" | "gb" => 1e9,
        "t" | "tb" => 1e12,
        _ => return Err(format!("unknown unit in `{t}` (use K, M, G or T)")),
    };
    let bytes = value * mult;
    if !bytes.is_finite() || bytes > u64::MAX as f64 {
        return Err(format!("`{t}` is too large"));
    }
    Ok(bytes.round() as u64)
}

/// The duplicate finder's minimum size: one of the spec's three choices
/// (decimal, like Finder).
fn parse_min_size(s: &str) -> Result<u64, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1mb" => Ok(1_000_000),
        "10mb" => Ok(10_000_000),
        "100mb" => Ok(100_000_000),
        _ => Err(format!("`{s}` is not one of 1mb, 10mb, 100mb")),
    }
}

/// Why a command failed, and so its exit code.
enum Failure {
    Grain(GrainError),
    Other(String),
}

impl From<GrainError> for Failure {
    fn from(e: GrainError) -> Self {
        Failure::Grain(e)
    }
}

impl Failure {
    fn report(self) -> ExitCode {
        match self {
            Failure::Grain(GrainError::Cancelled) => {
                eprintln!("grain: cancelled");
                ExitCode::from(130)
            }
            Failure::Grain(e @ GrainError::PermissionDenied(_)) => {
                eprintln!("grain: {e}");
                ExitCode::from(3)
            }
            Failure::Grain(e) => {
                eprintln!("grain: {e}");
                ExitCode::FAILURE
            }
            Failure::Other(msg) => {
                eprintln!("grain: {msg}");
                ExitCode::FAILURE
            }
        }
    }
}

/// What every command needs.
struct Ctx {
    json: bool,
    cancel: CancelToken,
}

impl Ctx {
    /// Stop with "cancelled" if Ctrl-C was pressed.
    fn check(&self) -> Result<(), Failure> {
        if self.cancel.is_cancelled() {
            Err(GrainError::Cancelled.into())
        } else {
            Ok(())
        }
    }

    /// A note for people: on stderr, and not with `--json`.
    fn note(&self, msg: &str) {
        if !self.json {
            eprintln!("{msg}");
        }
    }
}

fn warn(msg: &str) {
    eprintln!("grain: warning: {msg}");
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let cancel = CancelToken::new();
    let on_ctrl_c = cancel.clone();
    // The first Ctrl-C stops the scan at the next folder; a second one exits
    // at once.
    if let Err(e) = ctrlc::set_handler(move || {
        if on_ctrl_c.is_cancelled() {
            std::process::exit(130);
        }
        on_ctrl_c.cancel();
    }) {
        warn(&format!("couldn't install the Ctrl-C handler: {e}"));
    }
    let ctx = Ctx {
        json: cli.json,
        cancel,
    };
    let result = match cli.command {
        Cmd::Scan { path, no_snapshot } => cmd_scan(&ctx, path, no_snapshot),
        Cmd::Accounting => cmd_accounting(&ctx),
        Cmd::Categories { path } => cmd_categories(&ctx, path),
        Cmd::Large { path, min, top } => cmd_large(&ctx, path, min, top),
        Cmd::Junk { path } => cmd_junk(&ctx, path),
        Cmd::Dupes { path, min_size } => cmd_dupes(&ctx, path, min_size),
        Cmd::Suggestions { path } => cmd_suggestions(&ctx, path),
        Cmd::History { days, data_dir } => histcmd::history(&ctx, days, data_dir),
        Cmd::Health { data_dir } => histcmd::health(&ctx, data_dir),
        Cmd::Activity { data_dir } => histcmd::activity(&ctx, data_dir),
        Cmd::Bench { files, keep } => bench::run(&ctx, files, keep),
        Cmd::BenchLoad { snapshot } => bench::load_child(&snapshot),
    };
    match result.and_then(|()| ctx.check()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => f.report(),
    }
}

/// Print `value` as JSON, or `human(value)` as text. A closed pipe
/// (`grain large | head`) is not an error.
fn emit<T: Serialize>(
    ctx: &Ctx,
    value: &T,
    human: impl FnOnce(&T) -> String,
) -> Result<(), Failure> {
    let text = if ctx.json {
        let mut s = serde_json::to_string_pretty(value)
            .map_err(|e| Failure::Other(format!("couldn't encode JSON: {e}")))?;
        s.push('\n');
        s
    } else {
        human(value)
    };
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            Err(Failure::Other(format!("couldn't write the output: {e}")))
        }
        _ => Ok(()),
    }
}

/// A single updating progress line on stderr, at most 10 times a second.
struct TerminalProgress {
    last: Mutex<Option<Instant>>,
}

impl TerminalProgress {
    const INTERVAL: Duration = Duration::from_millis(100);
    /// Characters of the current folder shown at most.
    const PATH_CHARS: usize = 50;

    fn new() -> Self {
        TerminalProgress {
            last: Mutex::new(None),
        }
    }

    /// Erase the progress line, if one was drawn.
    fn clear(&self) {
        let drawn = self.last.lock().map(|l| l.is_some()).unwrap_or(false);
        if drawn {
            eprint!("\r\x1b[2K");
        }
    }
}

impl ProgressSink for TerminalProgress {
    fn progress(&self, p: &ScanProgress) {
        let Ok(mut last) = self.last.lock() else {
            return;
        };
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < Self::INTERVAL) {
            return;
        }
        *last = Some(now);
        let current = printable(&p.current);
        let count = current.chars().count();
        let shown: String = if count > Self::PATH_CHARS {
            let tail: String = current
                .chars()
                .skip(count - (Self::PATH_CHARS - 1))
                .collect();
            format!("…{tail}")
        } else {
            current.into_owned()
        };
        let folders = if p.top_level_total > 0 {
            format!("  {}/{} folders", p.top_level_done, p.top_level_total)
        } else {
            String::new()
        };
        let mut err = io::stderr().lock();
        let _ = write!(
            err,
            "\r\x1b[2KScanning  {} files  {}{folders}  {shown}",
            fmt_count(p.files),
            fmt_bytes(p.bytes)
        );
        let _ = err.flush();
    }
}

/// Scan `root`, then classify it and set safety levels. Unreadable folders
/// are reported on stderr.
fn scan_tree(ctx: &Ctx, root: &Path) -> Result<ScanResult, Failure> {
    let opts = ScanOptions::new(root);
    let result = if !ctx.json && io::stderr().is_terminal() {
        let sink = TerminalProgress::new();
        let r = scan::scan(&opts, &sink, &ctx.cancel);
        sink.clear();
        r
    } else {
        scan::scan(&opts, &NoProgress, &ctx.cancel)
    };
    let mut result = result?;
    ctx.check()?;
    if let Some(line) = skipped_message(result.skipped.len(), has_full_disk_access) {
        eprintln!("{line}");
    }
    classify::apply(&mut result.index);
    safety::apply(&mut result.index);
    Ok(result)
}

/// Readable only with Full Disk Access (macOS's own TCC database).
const FDA_PROBE_FILE: &str = "/Library/Application Support/com.apple.TCC/TCC.db";

/// Whether this process has Full Disk Access: macOS lets a process open
/// the TCC database only with it (the app's probe does the same).
fn has_full_disk_access() -> bool {
    std::fs::File::open(FDA_PROBE_FILE).is_ok()
}

/// The stderr line after a scan that couldn't read `n` folders. With Full
/// Disk Access granted, macOS still keeps some folders (SIP, root-only)
/// from every process, so the call to grant access comes only when the
/// probe says it is missing (hand check bug 13). The probe runs only when
/// `n > 0`.
fn skipped_message(n: usize, has_access: impl FnOnce() -> bool) -> Option<String> {
    if n == 0 {
        None
    } else if has_access() {
        Some(if n == 1 {
            "1 folder wasn't scanned: macOS doesn't let apps read it.".to_string()
        } else {
            format!("{n} folders weren't scanned: macOS doesn't let apps read them.")
        })
    } else {
        Some(format!(
            "Couldn't read {n} folders. Grant Full Disk Access for a complete scan."
        ))
    }
}

/// Whether `path` is the root of the Data volume, so a scan of it is a
/// whole-disk scan.
fn is_data_volume_root(path: &Path) -> bool {
    match (
        std::fs::canonicalize(path),
        std::fs::canonicalize(default_root()),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Where the snapshot of the Data volume in `container` lives. `None`, with
/// a warning, when there is no Data volume or no home directory.
fn snapshot_or_warn(container: &Container) -> Option<PathBuf> {
    match store::snapshot_file(container) {
        Ok(path) => Some(path),
        Err(_) if container.data_volume().is_none() => {
            warn("the APFS container has no Data volume; no snapshot is used");
            None
        }
        Err(_) => {
            warn("no home directory; no snapshot is used");
            None
        }
    }
}

/// Scan the whole Data volume and save it to `save_to`, if given.
fn scan_volume(
    ctx: &Ctx,
    save_to: Option<&Path>,
) -> Result<(ScanResult, Option<PathBuf>), Failure> {
    // Taken before the walk, so replaying events from it misses nothing.
    let fsevents_id = current_fsevents_id();
    let result = scan_tree(ctx, &default_root())?;
    // A failed save is only a warning.
    let saved = save_to.and_then(
        |p| match store::save_snapshot(&result.index, fsevents_id, p) {
            Ok(SaveOutcome::Saved) => Some(p.to_path_buf()),
            Ok(SaveOutcome::SkippedUnderSudo { user }) => {
                warn(&format!(
                    "running as root under sudo; the snapshot is not saved (it would be owned by root). Run `grain scan` as {user} to save one."
                ));
                None
            }
            Err(e) => {
                warn(&format!("couldn't save the snapshot: {e}"));
                None
            }
        },
    );
    Ok((result, saved))
}

/// The classified index of the whole Data volume: the latest snapshot, or a
/// fresh scan (saved as the snapshot) when there is none or it can't be read.
fn volume_index(ctx: &Ctx, container: Option<&Container>) -> Result<Index, Failure> {
    let path = container.and_then(snapshot_or_warn);
    if let Some(p) = path.as_deref().filter(|p| p.exists()) {
        // Classified again only when saved with other rules.
        match store::load_classified(p) {
            Ok(loaded) => {
                ctx.check()?;
                let age = loaded
                    .age
                    .map_or_else(String::new, |a| format!(" from {}", fmt_age(a)));
                ctx.note(&format!(
                    "Using the snapshot{age}. Run `grain scan` to refresh it."
                ));
                return Ok(loaded.index);
            }
            Err(e) => warn(&format!("couldn't read the snapshot ({e}); scanning again")),
        }
    } else if container.is_none() {
        ctx.note("Can't locate the snapshot (no APFS container); scanning the Data volume.");
    } else {
        ctx.note("No snapshot yet: scanning the Data volume first.");
    }
    let (result, _) = scan_volume(ctx, path.as_deref())?;
    Ok(result.index)
}

fn fmt_age(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

/// The index for `categories` and `large`: a fresh scan of `path`, which
/// leaves the snapshot alone, or the whole Data volume.
fn report_index(ctx: &Ctx, path: Option<PathBuf>) -> Result<Index, Failure> {
    if let Some(p) = path {
        return Ok(scan_tree(ctx, &p)?.index);
    }
    let container = match accounting::read_container() {
        Ok(c) => Some(c),
        Err(e) => {
            warn(&format!(
                "couldn't read the APFS container ({e}); no snapshot is used"
            ));
            None
        }
    };
    volume_index(ctx, container.as_ref())
}

fn lossy(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// What `grain scan [path]` walks: the Data volume for no path and for `/`
/// (the startup disk as Finder shows it, whose user files live on the Data
/// volume), otherwise `path`.
fn scan_root(path: Option<PathBuf>) -> PathBuf {
    match path {
        Some(p) if p != Path::new("/") => p,
        _ => default_root(),
    }
}

fn cmd_scan(ctx: &Ctx, path: Option<PathBuf>, no_snapshot: bool) -> Result<(), Failure> {
    let root = scan_root(path);
    let whole_volume = is_data_volume_root(&root);
    let (result, saved) = if whole_volume {
        let save_to = if no_snapshot {
            None
        } else {
            match accounting::read_container() {
                Ok(c) => snapshot_or_warn(&c),
                Err(e) => {
                    warn(&format!(
                        "couldn't read the APFS container ({e}); the snapshot is not saved"
                    ));
                    None
                }
            }
        };
        scan_volume(ctx, save_to.as_deref())?
    } else {
        // A folder scan never replaces the whole-volume snapshot.
        (scan_tree(ctx, &root)?, None)
    };
    let index = &result.index;
    // Like `allocated`: hard links counted once.
    let files = index
        .ids()
        .skip(1)
        .map(|i| index.node(i))
        .filter(|n| !n.is_dir() && n.flags & flags::HARDLINK_DUP == 0)
        .count() as u64;
    let summary = ScanSummary {
        root: lossy(&index.root_path()),
        files,
        allocated: index.node(index.root()).allocated,
        elapsed_ms: result.elapsed.as_millis() as u64,
        skipped: result.skipped.iter().map(|p| lossy(p)).collect(),
        dataless_dirs: result.dataless_dirs,
        snapshot: saved.as_deref().map(lossy),
    };
    emit(ctx, &summary, output::render_scan)
}

fn cmd_accounting(ctx: &Ctx) -> Result<(), Failure> {
    let container = accounting::read_container()?;
    let index = volume_index(ctx, Some(&container))?;
    let purgeable = accounting::purgeable_bytes(&default_root());
    let snapshots = accounting::local_snapshots();
    let report = accounting::account(&index, container, purgeable, snapshots);
    emit(ctx, &report, output::render_accounting)
}

fn cmd_categories(ctx: &Ctx, path: Option<PathBuf>) -> Result<(), Failure> {
    let index = report_index(ctx, path)?;
    let total = index.node(index.root()).allocated;
    let categories = classify::category_totals(&index)
        .into_iter()
        .map(|(c, bytes)| CategoryRow {
            category: c.label(),
            bytes,
            share: if total == 0 {
                0.0
            } else {
                bytes as f64 / total as f64
            },
        })
        .collect();
    let report = CategoriesReport {
        root: lossy(&index.root_path()),
        total,
        categories,
    };
    emit(ctx, &report, output::render_categories)
}

fn cmd_large(ctx: &Ctx, path: Option<PathBuf>, min: u64, top: usize) -> Result<(), Failure> {
    let index = report_index(ctx, path)?;
    // Largest first, so the files of at least `min` are a prefix.
    let files = index
        .largest_files(top)
        .into_iter()
        .map(|id| (id, index.node(id)))
        .take_while(|(_, n)| n.allocated >= min)
        .map(|(id, n)| LargeFile {
            path: index.display_path(id),
            name: String::from_utf8_lossy(index.name(id)).into_owned(),
            allocated: n.allocated,
            category: Category::from_u8(n.category).map_or("Other", |c| c.label()),
        })
        .collect();
    let report = LargeReport {
        root: lossy(&index.root_path()),
        min,
        top,
        files,
    };
    emit(ctx, &report, output::render_large)
}

/// What the cleanup rules found over an index.
struct Cleanup {
    suggestions: Vec<Suggestion>,
    skipped: Vec<SkippedRule>,
}

/// Run every rule (built-in packs and the user's, minus those turned off)
/// over `index`, with the user's Keep and Not now, Spotlight and git dates,
/// and the tools on `PATH`; then rank the suggestions. Reads, never writes.
fn cleanup(ctx: &Ctx, index: &Index) -> Result<Cleanup, Failure> {
    let home = classify::home_from_env()
        .map(|h| h.trim_end_matches('/').to_string())
        .ok_or_else(|| Failure::Other("no home directory".into()))?;
    let support = store::app_support_dir().ok();
    let set = rules::load(
        rules::builtin(),
        support.as_ref().map(|d| d.join("rules")).as_deref(),
    );
    for e in &set.errors {
        warn(&format!(
            "rule file {}{}: {}",
            e.file,
            e.line.map_or_else(String::new, |l| format!(":{l}")),
            e.reason
        ));
    }
    let clock = Arc::new(SystemClock);
    let now = clock.now();
    let (overrides, notice) = Overrides::load(
        support.as_deref().unwrap_or(Path::new("/nonexistent")),
        clock,
    );
    if let Some(n) = notice {
        warn(&n);
    }
    ctx.check()?;

    let derived = Derived::build(index);
    let disk = DiskTotals {
        capacity: 0,
        free: 0,
        purgeable: None,
        macos_volumes: Vec::new(),
        vm: 0,
        scanned: index.node(index.root()).allocated,
    };
    let cache = ProjectionCache::default();
    let lens = LensCtx {
        index,
        derived: &derived,
        disk: &disk,
        home: Some(&home),
        now,
        cache: &cache,
    };
    let apps = grain_core::lens::apps::installed(&lens);
    let bundles: Vec<String> = apps
        .iter()
        .flat_map(|a| a.bundles.iter().map(|&b| index.display_path(b)))
        .collect();
    let usage = Usage::gather(&bundles, &usage::project_roots(index), &MdItemSource);
    let installed = junk::installed_names(index, Some(&home), &apps);
    let defaults = junk::toolchains::read_defaults(&home);
    let cx = junk::Context {
        index,
        home: &home,
        now,
        usage: &usage,
        installed_apps: &installed,
        excluded: &[],
        toolchain_defaults: &defaults,
    };
    let mut findings = junk::evaluate(&set, &cx, &overrides);
    // Running apps (from `ps`) and login items are never unused.
    let running = junk::in_use::running_app_paths();
    let in_use = junk::AppsInUse::read(&home).with_running(running.iter().map(String::as_str));
    findings.extend(junk::evaluate_unused_apps(
        &set, &cx, &apps, &overrides, &in_use,
    ));
    ctx.check()?;
    let commands = junk::evaluate_commands(&set, &SystemTools::default(), &overrides);
    let skipped = commands
        .iter()
        .filter_map(|c| {
            c.skipped.as_ref().map(|r| SkippedRule {
                rule: c.rule_id.clone(),
                reason: r.clone(),
            })
        })
        .collect();
    let suggestions = suggest::build(&suggest::Input {
        rules: &set,
        findings: &findings,
        commands: &commands,
        index,
        usage: &usage,
        overrides: &overrides,
        apps: &apps,
        home: &home,
        now,
    });
    Ok(Cleanup {
        suggestions,
        skipped,
    })
}

fn safety_word(s: Safety) -> &'static str {
    match s {
        Safety::Safe => "safe",
        _ => "review",
    }
}

fn confidence_word(c: Confidence) -> &'static str {
    match c {
        Confidence::High => "high",
        Confidence::Medium => "medium",
        Confidence::Low => "low",
    }
}

fn cmd_suggestions(ctx: &Ctx, path: Option<PathBuf>) -> Result<(), Failure> {
    let index = report_index(ctx, path)?;
    let found = cleanup(ctx, &index)?;
    let refs: Vec<&Suggestion> = found
        .suggestions
        .iter()
        .filter(|s| !s.couldnt_tell)
        .collect();
    let report = SuggestionsReport {
        root: lossy(&index.root_path()),
        total: suggest::combined(&index, &refs),
        suggestions: found
            .suggestions
            .iter()
            .map(|s| SuggestionRow {
                id: s.id.clone(),
                rule: s.rule_id.clone(),
                title: s.title.clone(),
                reason: s.reason.clone(),
                safety: safety_word(s.safety),
                confidence: confidence_word(s.confidence),
                confidence_label: s.confidence.label(),
                top_evidence: EvidenceRow {
                    claim: s.top_evidence.claim.clone(),
                    source: s.top_evidence.source.clone(),
                    reliable: s.top_evidence.reliable,
                },
                reclaimable: s.totals.reclaimable,
                on_disk: s.totals.on_disk,
                shared: s.totals.shared,
                items: s.items.len(),
                couldnt_tell: s.couldnt_tell,
            })
            .collect(),
        skipped: found.skipped,
    };
    emit(ctx, &report, output::render_suggestions)
}

fn cmd_junk(ctx: &Ctx, path: Option<PathBuf>) -> Result<(), Failure> {
    let index = report_index(ctx, path)?;
    let found = cleanup(ctx, &index)?;
    // "Couldn't tell" apps are not junk.
    let all: Vec<&Suggestion> = found
        .suggestions
        .iter()
        .filter(|s| !s.couldnt_tell)
        .collect();
    let mut groups = Vec::new();
    for level in [Safety::Safe, Safety::Review] {
        let in_group: Vec<&Suggestion> =
            all.iter().copied().filter(|s| s.safety == level).collect();
        if in_group.is_empty() {
            continue;
        }
        // Rules in ranking order; an app rule's suggestions under one rule.
        let mut order: Vec<&str> = Vec::new();
        for s in &in_group {
            if !order.contains(&s.rule_id.as_str()) {
                order.push(&s.rule_id);
            }
        }
        let rules = order
            .into_iter()
            .map(|rule| {
                let of_rule: Vec<&Suggestion> = in_group
                    .iter()
                    .copied()
                    .filter(|s| s.rule_id == rule)
                    .collect();
                let title = if of_rule.len() == 1 {
                    of_rule[0].title.clone()
                } else {
                    of_rule
                        .iter()
                        .map(|s| s.title.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                JunkRule {
                    rule: rule.to_string(),
                    title,
                    totals: suggest::combined(&index, &of_rule),
                    items: of_rule
                        .iter()
                        .flat_map(|s| &s.items)
                        .map(|it| JunkItem {
                            name: it.name.clone(),
                            path: it.path.clone(),
                            reclaimable: it.totals.reclaimable,
                            on_disk: it.totals.on_disk,
                        })
                        .collect(),
                }
            })
            .collect();
        groups.push(JunkGroup {
            safety: safety_word(level),
            totals: suggest::combined(&index, &in_group),
            rules,
        });
    }
    let report = JunkReport {
        root: lossy(&index.root_path()),
        total: suggest::combined(&index, &all),
        groups,
        skipped: found.skipped,
    };
    emit(ctx, &report, output::render_junk)
}

/// Run the duplicate check on `index` and save the hash cache to Grain's
/// folder, keeping only entries of files still in the index. Reads files,
/// never changes them. Personal-file states come from the app's content
/// check, which the CLI doesn't run: every copy is taken as not personal.
fn cmd_dupes(ctx: &Ctx, path: Option<PathBuf>, min_size: u64) -> Result<(), Failure> {
    let index = report_index(ctx, path)?;
    let home = classify::home_from_env()
        .map(|h| h.trim_end_matches('/').to_string())
        .ok_or_else(|| Failure::Other("no home directory".into()))?;
    let support = store::app_support_dir().ok();
    let (mut cache, notice) = match support.as_deref() {
        Some(dir) => HashCache::load(dir),
        None => (HashCache::default(), None),
    };
    if let Some(n) = notice {
        warn(&n);
    }
    let scope = DupeScope {
        home,
        min_size,
        excluded: Vec::new(),
        screenshot_dir: None,
    };
    let progress = DupeProgress::new(!ctx.json && io::stderr().is_terminal());
    let report = dupes::run(
        &index,
        &scope,
        &mut cache,
        &ctx.cancel,
        &|p| progress.show(p),
        &|_| keep::CopyPersonal::No,
    );
    progress.clear();
    ctx.check()?;
    if support.is_some() {
        dupes::retain_live(&mut cache, &index, &ctx.cancel);
        if let Err(e) = cache.save() {
            warn(&format!("couldn't save the duplicate hash cache: {e}"));
        }
    }
    ctx.note("The personal-file check runs in the app: every copy is listed here as not personal.");

    let mut groups: Vec<DupeGroupRow> = report
        .groups
        .iter()
        .map(|g| {
            let removable: Vec<_> = g.removable().collect();
            DupeGroupRow {
                kind: match g.kind {
                    keep::GroupKind::File => "file",
                    keep::GroupKind::Folder => "folder",
                    keep::GroupKind::Clone => "clone",
                },
                bytes_each: index.node(g.keeper).logical,
                copies: g
                    .members
                    .iter()
                    .map(|&m| DupeCopy {
                        path: index.display_path(m),
                        keeps: m == g.keeper,
                    })
                    .collect(),
                frees: totals::of(&index, &removable).reclaimable,
            }
        })
        .collect();
    // Stable: equal groups keep the finder's order (largest size first).
    groups.sort_by_key(|g| std::cmp::Reverse(g.frees));
    let similar_projects = report
        .similar
        .iter()
        .map(|s| {
            let (reason, overlap_percent) = match s.reason {
                dupes::projects::SimilarReason::RootCommit => ("root_commit", None),
                dupes::projects::SimilarReason::Remote => ("remote", None),
                dupes::projects::SimilarReason::SourceOverlap(p) => ("source_overlap", Some(p)),
            };
            output::SimilarRow {
                folders: s.folders.iter().map(|&f| index.display_path(f)).collect(),
                newest: index.display_path(s.newest),
                reason,
                overlap_percent,
            }
        })
        .collect();
    let out = DupesReport {
        root: lossy(&index.root_path()),
        min_size,
        groups,
        similar_projects,
        unreadable: report.unreadable,
        total_reclaimable: report.total.reclaimable,
    };
    emit(ctx, &out, output::render_dupes)
}

/// "Checking for duplicates… N %" on stderr, at most 10 times a second.
struct DupeProgress {
    on: bool,
    last: std::cell::Cell<Option<Instant>>,
}

impl DupeProgress {
    fn new(on: bool) -> Self {
        DupeProgress {
            on,
            last: std::cell::Cell::new(None),
        }
    }

    fn show(&self, p: FindProgress) {
        if !self.on {
            return;
        }
        let now = Instant::now();
        if self
            .last
            .get()
            .is_some_and(|t| now.duration_since(t) < TerminalProgress::INTERVAL)
        {
            return;
        }
        self.last.set(Some(now));
        let pct = if p.total_bytes == 0 {
            0
        } else {
            (u128::from(p.done_bytes) * 100 / u128::from(p.total_bytes)).min(100)
        };
        let mut err = io::stderr().lock();
        let _ = write!(err, "\r\x1b[2KChecking for duplicates… {pct} %");
        let _ = err.flush();
    }

    fn clear(&self) {
        if self.on && self.last.get().is_some() {
            eprint!("\r\x1b[2K");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{default_root, is_data_volume_root, parse_size, scan_root, skipped_message};
    use std::path::{Path, PathBuf};

    #[test]
    fn scan_of_slash_is_a_whole_volume_scan() {
        assert_eq!(scan_root(Some(PathBuf::from("/"))), default_root());
        assert_eq!(scan_root(None), default_root());
        assert_eq!(
            scan_root(Some(PathBuf::from("/tmp/x"))),
            Path::new("/tmp/x")
        );
        // So `grain scan /` saves the whole-volume snapshot.
        if default_root().exists() {
            assert!(is_data_volume_root(&scan_root(Some(PathBuf::from("/")))));
            assert!(!is_data_volume_root(Path::new("/")));
        }
    }

    #[test]
    fn sizes_parse_in_decimal_units() {
        assert_eq!(parse_size("1G"), Ok(1_000_000_000));
        assert_eq!(parse_size("1.5gb"), Ok(1_500_000_000));
        assert_eq!(parse_size("500M"), Ok(500_000_000));
        assert_eq!(parse_size("10k"), Ok(10_000));
        assert_eq!(parse_size("123"), Ok(123));
        assert_eq!(parse_size("2 TB"), Ok(2_000_000_000_000));
        assert!(parse_size("lots").is_err());
        assert!(parse_size("1X").is_err());
        assert!(parse_size("").is_err());
        assert!(parse_size("1.2.3G").is_err());
    }

    #[test]
    fn grant_access_is_asked_only_when_access_is_missing() {
        assert_eq!(skipped_message(0, || panic!("no probe for 0")), None);
        assert_eq!(
            skipped_message(236, || false).as_deref(),
            Some("Couldn't read 236 folders. Grant Full Disk Access for a complete scan.")
        );
        let granted = skipped_message(236, || true).unwrap();
        assert_eq!(
            granted,
            "236 folders weren't scanned: macOS doesn't let apps read them."
        );
        assert!(!granted.contains("Full Disk Access"));
        assert_eq!(
            skipped_message(1, || true).as_deref(),
            Some("1 folder wasn't scanned: macOS doesn't let apps read it.")
        );
    }
}
