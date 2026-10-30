#![deny(unsafe_code)]

//! The `grain` command line: read-only scans, accounting and reports on the
//! Grain core.
//!
//! Exit codes: 0 OK, 1 any other failure, 2 bad arguments, 3 the root could
//! not be read (permission denied), 130 cancelled with Ctrl-C.

mod bench;
mod output;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use clap::{Parser, Subcommand};
use grain_core::accounting::{self, Container};
use grain_core::classify::{self, Category};
use grain_core::index::fsevents::current_fsevents_id;
use grain_core::index::snapshot;
use grain_core::index::{flags, Index};
use grain_core::scan::{
    self, default_root, CancelToken, NoProgress, ProgressSink, ScanOptions, ScanProgress,
    ScanResult,
};
use grain_core::units::fmt_bytes;
use grain_core::{safety, GrainError};
use serde::Serialize;

use output::{
    fmt_count, printable, CategoriesReport, CategoryRow, LargeFile, LargeReport, ScanSummary,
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
    let n = result.skipped.len();
    if n > 0 {
        eprintln!("Couldn't read {n} folders. Grant Full Disk Access for a complete scan.");
    }
    classify::apply(&mut result.index);
    safety::apply(&mut result.index);
    Ok(result)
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
/// a warning, when there is no Data volume or no home directory (the path
/// would be relative to the current directory).
fn snapshot_file(container: &Container) -> Option<PathBuf> {
    let Some(data) = container.data_volume() else {
        warn("the APFS container has no Data volume; no snapshot is used");
        return None;
    };
    let path = snapshot::snapshot_path(&data.uuid);
    if !path.is_absolute() {
        warn("no home directory; no snapshot is used");
        return None;
    }
    Some(path)
}

/// Save a whole-volume `index` to `path`; a failure is only a warning.
///
/// Under `sudo` nothing is saved: the file would be owned by root inside the
/// user's Library, where the user's own `grain` couldn't replace it.
fn save_snapshot(index: &Index, fsevents_id: u64, path: &Path) -> Option<PathBuf> {
    if let Some(user) = classify::sudo_user() {
        warn(&format!(
            "running as root under sudo; the snapshot is not saved (it would be owned by root). Run `grain scan` as {user} to save one."
        ));
        return None;
    }
    match snapshot::save(index, fsevents_id, path) {
        Ok(()) => Some(path.to_path_buf()),
        Err(e) => {
            warn(&format!("couldn't save the snapshot: {e}"));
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
    let saved = save_to.and_then(|p| save_snapshot(&result.index, fsevents_id, p));
    Ok((result, saved))
}

/// The classified index of the whole Data volume: the latest snapshot, or a
/// fresh scan (saved as the snapshot) when there is none or it can't be read.
fn volume_index(ctx: &Ctx, container: Option<&Container>) -> Result<Index, Failure> {
    let path = container.and_then(snapshot_file);
    if let Some(p) = path.as_deref().filter(|p| p.exists()) {
        match snapshot::load(p) {
            Ok((mut index, _)) => {
                ctx.check()?;
                // Classify again, so a snapshot saved by an older binary never
                // shows stale categories or safety levels. Costs about 1 s at
                // 2.5M nodes.
                classify::apply(&mut index);
                safety::apply(&mut index);
                let age = std::fs::metadata(p)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok());
                let age = age.map_or_else(String::new, |a| format!(" from {}", fmt_age(a)));
                ctx.note(&format!(
                    "Using the snapshot{age}. Run `grain scan` to refresh it."
                ));
                return Ok(index);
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
                Ok(c) => snapshot_file(&c),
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

#[cfg(test)]
mod tests {
    use super::{default_root, is_data_volume_root, parse_size, scan_root};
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
}
