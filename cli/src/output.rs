//! What the commands print: serde structs for `--json`, and aligned text
//! with Finder units for people.
//!
//! JSON keeps names exactly (serde escapes control characters such as a
//! newline in a file name). Paths that are not valid UTF-8 are converted
//! lossily; APFS only stores UTF-8 names, so on APFS nothing is lost. The
//! human output escapes control characters so one entry stays on one line.

use std::borrow::Cow;
use std::fmt::Write as _;

use grain_core::accounting::Accounting;
use grain_core::totals::Totals;
use grain_core::units::fmt_bytes;
use serde::Serialize;

/// `grain scan`.
#[derive(Debug, Serialize)]
pub struct ScanSummary {
    /// The scanned root, as given to the scan after canonicalization.
    pub root: String,
    /// Non-directory entries (files, symlinks, others), hard links counted
    /// once, like `allocated`.
    pub files: u64,
    /// Allocated bytes of the whole tree, hard links counted once.
    pub allocated: u64,
    pub elapsed_ms: u64,
    /// Folders and entries that could not be read.
    pub skipped: Vec<String>,
    /// Cloud-only folders that were not descended.
    pub dataless_dirs: u64,
    /// Where the snapshot was saved; `None` when none was saved.
    pub snapshot: Option<String>,
}

/// One line of `grain categories`.
#[derive(Debug, Serialize)]
pub struct CategoryRow {
    pub category: &'static str,
    pub bytes: u64,
    /// Fraction of `total`, 0 to 1.
    pub share: f64,
}

/// `grain categories`.
#[derive(Debug, Serialize)]
pub struct CategoriesReport {
    pub root: String,
    /// Allocated bytes of the whole tree; the rows add up to it.
    pub total: u64,
    /// Largest first.
    pub categories: Vec<CategoryRow>,
}

/// One file of `grain large`.
#[derive(Debug, Serialize)]
pub struct LargeFile {
    /// The path as Finder shows it.
    pub path: String,
    pub name: String,
    pub allocated: u64,
    pub category: &'static str,
}

/// `grain large`.
#[derive(Debug, Serialize)]
pub struct LargeReport {
    pub root: String,
    pub min: u64,
    pub top: usize,
    /// Largest first.
    pub files: Vec<LargeFile>,
}

/// One line of evidence.
#[derive(Debug, Serialize)]
pub struct EvidenceRow {
    pub claim: String,
    pub source: String,
    pub reliable: bool,
}

/// A command rule that found nothing, and why (the tool is missing, failed
/// or didn't answer).
#[derive(Debug, Serialize)]
pub struct SkippedRule {
    pub rule: String,
    pub reason: String,
}

/// One row of `grain suggestions`.
#[derive(Debug, Serialize)]
pub struct SuggestionRow {
    pub id: String,
    pub rule: String,
    pub title: String,
    pub reason: String,
    /// `safe` or `review`.
    pub safety: &'static str,
    /// `high`, `medium` or `low`.
    pub confidence: &'static str,
    /// The words the app shows for the confidence.
    pub confidence_label: &'static str,
    pub top_evidence: EvidenceRow,
    pub reclaimable: u64,
    pub on_disk: u64,
    pub shared: u64,
    pub items: usize,
    /// An app Spotlight has no date for: shown apart, not in `total`.
    pub couldnt_tell: bool,
}

/// `grain suggestions`.
#[derive(Debug, Serialize)]
pub struct SuggestionsReport {
    pub root: String,
    /// Over the distinct files of every suggestion but the "Couldn't tell"
    /// ones.
    pub total: Totals,
    /// Ranked, first is best.
    pub suggestions: Vec<SuggestionRow>,
    pub skipped: Vec<SkippedRule>,
}

/// One item of `grain junk`.
#[derive(Debug, Serialize)]
pub struct JunkItem {
    pub name: String,
    /// Empty for a command item (a Docker image).
    pub path: String,
    pub reclaimable: u64,
    pub on_disk: u64,
}

/// One rule's items in `grain junk`.
#[derive(Debug, Serialize)]
pub struct JunkRule {
    pub rule: String,
    pub title: String,
    pub totals: Totals,
    pub items: Vec<JunkItem>,
}

/// One safety level of `grain junk`.
#[derive(Debug, Serialize)]
pub struct JunkGroup {
    /// `safe` or `review`.
    pub safety: &'static str,
    pub totals: Totals,
    pub rules: Vec<JunkRule>,
}

/// `grain junk`.
#[derive(Debug, Serialize)]
pub struct JunkReport {
    pub root: String,
    pub total: Totals,
    /// Safe first.
    pub groups: Vec<JunkGroup>,
    pub skipped: Vec<SkippedRule>,
}

/// `You could free X`, with what it takes on disk when that differs.
fn could_free(out: &mut String, t: &Totals) {
    let _ = write!(out, "You could free {}", fmt_bytes(t.reclaimable));
    if t.on_disk != t.reclaimable {
        let _ = write!(
            out,
            " of {} on disk · {} is shared with other files",
            fmt_bytes(t.on_disk),
            fmt_bytes(t.shared)
        );
    }
    out.push('\n');
}

fn render_skipped(out: &mut String, skipped: &[SkippedRule]) {
    for s in skipped {
        let _ = writeln!(out, "Skipped {}: {}", s.rule, printable(&s.reason));
    }
}

pub fn render_suggestions(r: &SuggestionsReport) -> String {
    let mut out = String::new();
    if r.suggestions.is_empty() {
        out.push_str("No suggestions.\n");
    } else {
        could_free(&mut out, &r.total);
        let (sure, unsure): (Vec<_>, Vec<_>) = r.suggestions.iter().partition(|s| !s.couldnt_tell);
        for (i, s) in sure.iter().chain(&unsure).enumerate() {
            if i == sure.len() {
                out.push_str("Couldn't tell (not counted above):\n");
            }
            let _ = writeln!(
                out,
                "{:>10}  {:<6}  {:<11}  {}: {} ({})",
                fmt_bytes(s.reclaimable),
                if s.safety == "safe" { "Safe" } else { "Review" },
                s.confidence_label,
                printable(&s.title),
                printable(&s.reason),
                printable(&s.top_evidence.claim),
            );
        }
    }
    render_skipped(&mut out, &r.skipped);
    out
}

pub fn render_junk(r: &JunkReport) -> String {
    let mut out = String::new();
    if r.groups.is_empty() {
        out.push_str("No junk files.\n");
    } else {
        could_free(&mut out, &r.total);
        for g in &r.groups {
            let label = if g.safety == "safe" { "Safe" } else { "Review" };
            let _ = writeln!(out, "\n{label}  {}", fmt_bytes(g.totals.reclaimable));
            for rule in &g.rules {
                let _ = writeln!(
                    out,
                    "  {:>10}  {}",
                    fmt_bytes(rule.totals.reclaimable),
                    printable(&rule.title)
                );
                for it in &rule.items {
                    let shown = if it.path.is_empty() {
                        &it.name
                    } else {
                        &it.path
                    };
                    let _ = writeln!(
                        out,
                        "    {:>10}  {}",
                        fmt_bytes(it.reclaimable),
                        printable(shown)
                    );
                }
            }
        }
    }
    render_skipped(&mut out, &r.skipped);
    out
}

/// One copy in a group of `grain dupes`.
#[derive(Debug, Serialize)]
pub struct DupeCopy {
    /// The path as Finder shows it.
    pub path: String,
    /// The copy Grain keeps.
    pub keeps: bool,
}

/// One group of `grain dupes`.
#[derive(Debug, Serialize)]
pub struct DupeGroupRow {
    /// `file`, `folder` or `clone`.
    pub kind: &'static str,
    /// Logical bytes of one copy.
    pub bytes_each: u64,
    /// Every copy, in index order.
    pub copies: Vec<DupeCopy>,
    /// Bytes removing every copy but the keeper would free.
    pub frees: u64,
}

/// Two sibling projects that look like versions of one another.
#[derive(Debug, Serialize)]
pub struct SimilarRow {
    pub folders: Vec<String>,
    /// The one most recently worked on.
    pub newest: String,
    /// `root_commit`, `remote` or `source_overlap`.
    pub reason: &'static str,
    /// For `source_overlap`: the share of identical source files, in percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_percent: Option<u8>,
}

/// `grain dupes`.
#[derive(Debug, Serialize)]
pub struct DupesReport {
    pub root: String,
    /// Smallest file looked at, in bytes.
    pub min_size: u64,
    /// Largest `frees` first.
    pub groups: Vec<DupeGroupRow>,
    pub similar_projects: Vec<SimilarRow>,
    /// Files that couldn't be read.
    pub unreadable: u32,
    /// What removing every copy but the keepers would free, each file
    /// counted once.
    pub total_reclaimable: u64,
}

pub fn render_dupes(r: &DupesReport) -> String {
    let mut out = String::new();
    if r.groups.is_empty() {
        out.push_str("No duplicates.\n");
    } else {
        let _ = writeln!(
            out,
            "You could free {} · {} group{}",
            fmt_bytes(r.total_reclaimable),
            fmt_count(r.groups.len() as u64),
            if r.groups.len() == 1 { "" } else { "s" }
        );
        for g in &r.groups {
            let what = match g.kind {
                "folder" => "folder",
                "clone" => "clone",
                _ => "file",
            };
            let _ = writeln!(
                out,
                "\n{:>10}  {} copies of a {} {what}",
                fmt_bytes(g.frees),
                g.copies.len(),
                fmt_bytes(g.bytes_each)
            );
            for c in &g.copies {
                let mark = if c.keeps { "keeps" } else { "" };
                let _ = writeln!(out, "  {mark:<5}  {}", printable(&c.path));
            }
        }
    }
    if !r.similar_projects.is_empty() {
        out.push_str("\nSimilar projects\n");
        for s in &r.similar_projects {
            let names: Vec<String> = s
                .folders
                .iter()
                .map(|f| printable(f).into_owned())
                .collect();
            let _ = writeln!(out, "  {}", names.join("  ·  "));
        }
    }
    if r.unreadable > 0 {
        let n = r.unreadable;
        let _ = writeln!(
            out,
            "Couldn't read {} file{}",
            fmt_count(u64::from(n)),
            if n == 1 { "" } else { "s" }
        );
    }
    out
}

/// `s` with control characters escaped (`\n`, `\t`, `\u{1b}`), for one-line
/// human output.
pub fn printable(s: &str) -> Cow<'_, str> {
    if !s.chars().any(char::is_control) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .map(|c| {
                if c.is_control() {
                    c.escape_default().collect()
                } else {
                    c.to_string()
                }
            })
            .collect(),
    )
}

/// `1234567` as `1,234,567`.
pub fn fmt_count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `n folder` / `n folders`.
fn folders(n: u64) -> String {
    format!("{} folder{}", fmt_count(n), if n == 1 { "" } else { "s" })
}

/// A `label  value` line with the value starting in column 15.
fn field(out: &mut String, label: &str, value: &str) {
    let _ = writeln!(out, "{label:<14} {value}");
}

pub fn render_scan(s: &ScanSummary) -> String {
    let mut out = String::new();
    field(&mut out, "Scanned", &printable(&s.root));
    field(&mut out, "Files", &fmt_count(s.files));
    field(&mut out, "Size", &fmt_bytes(s.allocated));
    field(
        &mut out,
        "Elapsed",
        &format!("{:.1} s", s.elapsed_ms as f64 / 1000.0),
    );
    field(&mut out, "Unreadable", &folders(s.skipped.len() as u64));
    if s.dataless_dirs > 0 {
        field(
            &mut out,
            "Cloud-only",
            &format!("{} not downloaded", folders(s.dataless_dirs)),
        );
    }
    if let Some(p) = &s.snapshot {
        field(&mut out, "Snapshot", &printable(p));
    }
    out
}

pub fn render_categories(r: &CategoriesReport) -> String {
    let width = r
        .categories
        .iter()
        .map(|c| c.category.chars().count())
        .chain(["Category".len(), "Total".len()])
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    let mut row = |label: &str, size: &str, share: &str| {
        let _ = writeln!(out, "{label:<width$}  {size:>8}  {share:>6}");
    };
    row("Category", "Size", "Share");
    for c in &r.categories {
        row(
            c.category,
            &fmt_bytes(c.bytes),
            &format!("{:.1}%", c.share * 100.0),
        );
    }
    row("Total", &fmt_bytes(r.total), "100.0%");
    out
}

pub fn render_large(r: &LargeReport) -> String {
    if r.files.is_empty() && (r.top == 0 || r.min == 0) {
        return "No files.\n".to_owned();
    }
    let width = r
        .files
        .iter()
        .map(|f| f.category.chars().count())
        .chain(["Category".len()])
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    let _ = writeln!(out, "{:>8}  {:<width$}  Path", "Size", "Category");
    for f in &r.files {
        let _ = writeln!(
            out,
            "{:>8}  {:<width$}  {}",
            fmt_bytes(f.allocated),
            f.category,
            printable(&f.path)
        );
    }
    if r.files.is_empty() {
        let _ = writeln!(out, "No files of {} or more.", fmt_bytes(r.min));
    }
    out
}

pub fn render_accounting(a: &Accounting) -> String {
    let c = &a.container;
    let mut out = String::new();
    field(
        &mut out,
        "Container",
        &format!("{}, {} free", fmt_bytes(c.capacity), fmt_bytes(c.free)),
    );
    let _ = writeln!(out, "Volumes");
    let names: Vec<Cow<str>> = c
        .volumes
        .iter()
        .map(|v| {
            if v.name.is_empty() {
                Cow::Borrowed("(unnamed)")
            } else {
                printable(&v.name)
            }
        })
        .collect();
    let roles: Vec<String> = c.volumes.iter().map(|v| v.roles.join(", ")).collect();
    let name_w = names.iter().map(|n| n.chars().count()).max().unwrap_or(0);
    let role_w = roles.iter().map(|r| r.chars().count()).max().unwrap_or(0);
    for ((v, name), role) in c.volumes.iter().zip(&names).zip(&roles) {
        let _ = writeln!(
            out,
            "  {name:<name_w$}  {role:<role_w$}  {:>8}",
            fmt_bytes(v.in_use)
        );
    }
    field(&mut out, "Scanned", &fmt_bytes(a.scanned));
    let mut unattributed = fmt_bytes(a.unattributed);
    let n = a.snapshots.len();
    if n > 0 {
        let _ = write!(
            unattributed,
            " (includes {n} local snapshot{})",
            if n == 1 { "" } else { "s" }
        );
    }
    field(&mut out, "Unattributed", &unattributed);
    field(
        &mut out,
        "Purgeable",
        &a.purgeable.map_or_else(|| "unknown".to_owned(), fmt_bytes),
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "System Settings view");
    let s = &a.settings;
    for (label, bytes) in [
        ("macOS", s.macos),
        ("System Data", s.system_data),
        ("Everything else", s.everything_else),
    ] {
        let _ = writeln!(out, "  {label:<15}  {:>8}", fmt_bytes(bytes));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use grain_core::accounting::{Container, SettingsView, Volume};

    fn summary(allocated: u64) -> ScanSummary {
        ScanSummary {
            root: "/tmp/x".into(),
            files: 1_234_567,
            allocated,
            elapsed_ms: 8_340,
            skipped: vec!["/tmp/x/locked".into()],
            dataless_dirs: 0,
            snapshot: None,
        }
    }

    #[test]
    fn human_output_uses_finder_units() {
        let text = render_scan(&summary(4_800_000_000));
        assert!(text.contains("Size           4.8 GB\n"), "{text}");
        assert!(text.contains("Files          1,234,567\n"), "{text}");
        assert!(text.contains("Elapsed        8.3 s\n"), "{text}");
        assert!(text.contains("Unreadable     1 folder\n"), "{text}");

        let cats = render_categories(&CategoriesReport {
            root: "/tmp/x".into(),
            total: 5_000_000_000,
            categories: vec![
                CategoryRow {
                    category: "Videos",
                    bytes: 4_800_000_000,
                    share: 0.96,
                },
                CategoryRow {
                    category: "Caches and temp",
                    bytes: 200_000_000,
                    share: 0.04,
                },
            ],
        });
        assert!(
            cats.contains("Videos             4.8 GB   96.0%\n"),
            "{cats}"
        );
        assert!(
            cats.contains("Caches and temp    200 MB    4.0%\n"),
            "{cats}"
        );
        assert!(
            cats.contains("Total              5.0 GB  100.0%\n"),
            "{cats}"
        );
    }

    #[test]
    fn human_output_escapes_control_characters() {
        let text = render_large(&LargeReport {
            root: "/tmp/x".into(),
            min: 0,
            top: 50,
            files: vec![LargeFile {
                path: "/tmp/x/a\nb.mov".into(),
                name: "a\nb.mov".into(),
                allocated: 1_000_000,
                category: "Videos",
            }],
        });
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains(r"/tmp/x/a\nb.mov"), "{text}");
    }

    #[test]
    fn large_with_no_files_says_so_plainly() {
        let report = |min, top| LargeReport {
            root: "/tmp/x".into(),
            min,
            top,
            files: Vec::new(),
        };
        assert_eq!(render_large(&report(0, 0)), "No files.\n");
        assert_eq!(render_large(&report(500_000_000, 0)), "No files.\n");
        assert_eq!(render_large(&report(0, 50)), "No files.\n");
        let text = render_large(&report(500_000_000, 50));
        assert!(text.ends_with("No files of 500 MB or more.\n"), "{text}");
    }

    #[test]
    fn counts_have_thousands_separators() {
        assert_eq!(fmt_count(0), "0");
        assert_eq!(fmt_count(999), "999");
        assert_eq!(fmt_count(1_000), "1,000");
        assert_eq!(fmt_count(1_234_567), "1,234,567");
    }

    #[test]
    fn accounting_names_snapshots_and_settings_view() {
        const GB: u64 = 1_000_000_000;
        let vol = |name: &str, role: &str, in_use| Volume {
            name: name.into(),
            uuid: format!("uuid-{name}"),
            roles: vec![role.into()],
            in_use,
        };
        let a = Accounting {
            container: Container {
                capacity: 245 * GB,
                free: 40 * GB,
                volumes: vec![vol("Data", "Data", 180 * GB), vol("", "VM", 2 * GB)],
                ..Default::default()
            },
            scanned: 150 * GB,
            unattributed: 30 * GB,
            purgeable: None,
            snapshots: vec!["a.local".into(), "b.local".into()],
            settings: SettingsView {
                macos: 34 * GB,
                system_data: 104 * GB,
                everything_else: 67 * GB,
            },
        };
        let text = render_accounting(&a);
        assert!(
            text.contains("Container      245 GB, 40 GB free\n"),
            "{text}"
        );
        assert!(text.contains("  (unnamed)  VM      2.0 GB\n"), "{text}");
        assert!(
            text.contains("Unattributed   30 GB (includes 2 local snapshots)\n"),
            "{text}"
        );
        assert!(text.contains("Purgeable      unknown\n"), "{text}");
        assert!(text.contains("  System Data        104 GB\n"), "{text}");
    }
}
