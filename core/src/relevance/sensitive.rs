//! Is this file sensitive or personal? Decided from what Swift read inside
//! it, its type and its name (spec §6.3).
//!
//! [`text_hits`] turns text (in memory only, never stored) into categories:
//! checked numbers ([`super::ids`]), format-only IDs and whether one of their
//! terms is nearby, and strong and weak terms from the term lists
//! (`terms/*.txt`, every shipped language always, whole words, any case).
//!
//! [`judge`] combines a file's features, in this order:
//!
//! 1. A data file by type or name (keys, certificates, password vaults and
//!    exports, wallets, `.env`, databases and backups, mail and chat
//!    exports) → sensitive.
//! 2. A checked number in its text → sensitive.
//! 3. A format-only ID with one of its terms nearby → sensitive; without →
//!    maybe.
//! 4. A strong term, or terms of two or more categories → sensitive; one
//!    weak term → maybe. Rules 2–4 read the text Grain read, the text Vision
//!    recognised and the file name.
//! 5. Vision says a photo (a camera photo, or a JPEG or HEIC image) shows a
//!    document or card → maybe, labelled by its text or else generically
//!    (final review I3). On a rendered PDF page, a screenshot or a slide it
//!    says nothing.
//! 6. A face → maybe (personal), except in screenshots, screen recordings,
//!    AI images and a document's rendered pages (follow-ups 2026-11-14: a
//!    lecture recording saved as a PDF).
//! 7. Camera photos and videos (a camera make, or a camera's own name such
//!    as `IMG_1234`), media saved from a messaging app (WhatsApp, Signal,
//!    Telegram names and folder: final review I6) and voice recordings
//!    (every `.m4a`, ruling F10) → maybe (personal).
//! 8. An archive listing with a data file or a sensitive name → sensitive;
//!    a weak name or personal media → maybe.
//! 9. Not read yet, unreadable, or missing what its kind needs (an image
//!    with no Vision result, a document with no text, an archive not
//!    listed, or one holding documents or pictures Grain didn't open) →
//!    unknown. A `.dmg` or `.pkg` with a download source is judged from that
//!    alone (ruling F9).
//! 10. Otherwise no.
//!
//! **Long documents** (user decision D2, 2026-11-14): in a text over
//! [`LONG_WORDS`] words a strong term counts only in the first
//! [`TITLE_WORDS`] words or when used [`REPEATED`] times, and a weak term
//! only beside a different weak term of its category (within
//! [`CLUSTER_WORDS`] words). Checked numbers, format-only IDs, short texts
//! and file names keep the strict rules. A "title" term ("Resume", "CV")
//! counts only on a title line near the start, or in the file name.
//!
//! **Schemas, diagrams, papers and projects** (follow-ups, 2026-11-14):
//! in a text that reads as one ([`technical`]), "soft" terms (medical words,
//! "password", "api key") and any term written inside an identifier
//! (`date_of_birth`) don't count; a diagram's file name softens what was
//! read in it the same way. Checked numbers, recovery codes, private-key
//! blocks, a delimited password-export header and a secret written into a
//! config ([`secret_assignment`]) always count. Medical terms need a record:
//! a record title ("discharge summary", "prescription"), or a patient field
//! beside a diagnosis-like term ("person" + "record" strengths).
//!
//! **The label** follows the evidence, never the enum's order (final review
//! I2): the category with the most strong terms, else a checked number's,
//! else a format-only ID's beside its term, else the one category with
//! clearly the most weak terms, else "Looks like it holds personal details"
//! ([`SensitiveCategory::Other`]).
//!
//! The reason names the category and how Grain knows, never what matched.

use super::features::{
    ArchiveSummary, FileFeatures, FileKey, Meta, SensitiveCategory, TextHits, Usage,
};
use super::ids::{self, IdKind};
use super::kind::{kind_of, KindGroup};
use std::collections::HashMap;
use std::sync::OnceLock;

pub use super::ids::{iban_mod97, luhn, verhoeff};

/// How much text is read: the first 1 MB (spec §6.1).
pub const TEXT_CAP: usize = 1 << 20;
/// A format-only ID counts as "next to" a term within this many words.
const NEAR_WORDS: usize = 20;
/// A text longer than this many words is a long document (user decision
/// D2, 2026-11-14): its terms count only where they mean something.
pub const LONG_WORDS: usize = 2_000;
/// A long document's title area: its first this many words. A strong term
/// counts there, or anywhere when it is used [`REPEATED`] times.
pub const TITLE_WORDS: usize = 300;
/// A strong term used this many times in a long document counts anywhere.
pub const REPEATED: usize = 3;
/// In a long document a weak term counts only in a cluster: another weak
/// term of its category within this many words.
pub const CLUSTER_WORDS: usize = 30;
/// A "title" term ("Resume", "CV") counts only on a title line in the first
/// this many words of any text (about 300 characters), or in the file name.
pub const TITLE_ONLY_WORDS: usize = 50;
/// Each category is counted up to this many times (the counts only rank the
/// categories for the label).
const COUNT_CAP: usize = 20;

/// The verdict on one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sensitivity {
    /// Read and judged not sensitive.
    No,
    /// Could be personal: protected.
    Maybe(SensitiveCategory),
    /// Sensitive: protected.
    Sensitive(SensitiveCategory),
    /// Grain couldn't tell (not read yet, or unreadable): never suggested.
    Unknown,
}

impl Sensitivity {
    /// Maybe or Sensitive: the file is protected.
    pub fn protected(self) -> Option<SensitiveCategory> {
        match self {
            Sensitivity::Maybe(c) | Sensitivity::Sensitive(c) => Some(c),
            Sensitivity::No | Sensitivity::Unknown => None,
        }
    }
}

/// The words shown for a category ("Looks like a bank statement" style).
pub fn category_words(c: SensitiveCategory) -> &'static str {
    match c {
        SensitiveCategory::Identity => "Looks like an identity document",
        SensitiveCategory::Financial => "Looks like a financial record",
        SensitiveCategory::Medical => "Looks like a medical record",
        SensitiveCategory::Legal => "Looks like a legal document or contract",
        SensitiveCategory::EducationWork => "Looks like an education or work record",
        SensitiveCategory::Credentials => "Looks like a key, password or secret",
        SensitiveCategory::Communication => "Looks like private messages",
        SensitiveCategory::PersonalMedia => "Looks like a personal photo, video or recording",
        SensitiveCategory::Other => "Looks like it holds personal details",
    }
}

fn because(c: SensitiveCategory, how: &str) -> String {
    format!("{} · {how}", category_words(c))
}

// ---------------------------------------------------------------- words

fn word_char(c: char) -> bool {
    c.is_alphanumeric()
        || (('\u{0900}'..='\u{097F}').contains(&c) && !matches!(c, '\u{0964}' | '\u{0965}'))
        || matches!(c, '\u{200C}' | '\u{200D}')
}

/// The words of `text`, lowercased, with each one's byte offset. An
/// apostrophe inside a word is dropped ("driver's" → "drivers").
fn words(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if word_char(c) {
            if cur.is_empty() {
                start = i;
            }
            cur.extend(c.to_lowercase());
        } else if matches!(c, '\'' | '\u{2019}')
            && !cur.is_empty()
            && chars.peek().is_some_and(|&(_, n)| word_char(n))
        {
            // Inside a word: skip it.
        } else if !cur.is_empty() {
            out.push((start, std::mem::take(&mut cur)));
        }
    }
    if !cur.is_empty() {
        out.push((start, cur));
    }
    out
}

fn phrase(s: &str) -> Vec<String> {
    words(s).into_iter().map(|(_, w)| w).collect()
}

/// How much one term says (`terms/*.txt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strength {
    /// Alone it makes a text sensitive.
    Strong,
    /// Strong, but only in a title: the file name or the first
    /// [`TITLE_ONLY_WORDS`] words ("Resume", "CV": final review I2).
    Title,
    /// Alone it makes a text "maybe".
    Weak,
    /// Whose record it is (a patient's name field): strong beside a
    /// [`Strength::Record`] term of its category, else nothing.
    Person,
    /// What the record says (a diagnosis): strong beside a
    /// [`Strength::Person`] term of its category, else nothing.
    Record,
}

struct Term {
    rest: Vec<String>,
    category: SensitiveCategory,
    strength: Strength,
    /// Tells two terms apart (a cluster needs two different ones).
    id: usize,
    /// Doesn't count in a [`technical`] text (a schema, a diagram, a paper,
    /// a software project).
    soft: bool,
}

/// First word → the terms starting with it.
type TermIndex = HashMap<String, Vec<Term>>;

const TERM_FILES: [(&str, &str); 2] = [
    ("en.txt", include_str!("terms/en.txt")),
    ("hi.txt", include_str!("terms/hi.txt")),
];

fn category_named(s: &str) -> Option<SensitiveCategory> {
    Some(match s {
        "identity" => SensitiveCategory::Identity,
        "financial" => SensitiveCategory::Financial,
        "medical" => SensitiveCategory::Medical,
        "legal" => SensitiveCategory::Legal,
        "education_work" => SensitiveCategory::EducationWork,
        "credentials" => SensitiveCategory::Credentials,
        "communication" => SensitiveCategory::Communication,
        "personal_media" => SensitiveCategory::PersonalMedia,
        _ => return None,
    })
}

/// One parsed term line: its category, strength, words and whether it is
/// soft.
type TermLine = (SensitiveCategory, Strength, Vec<String>, bool);

/// One line of a term file, or why it is wrong. Blank lines and `#`
/// comments are `Ok(None)`.
fn parse_line(line: &str) -> Result<Option<TermLine>, String> {
    let line = line.trim_end_matches('\r');
    if line.trim().is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let mut parts = line.split('\t');
    let (Some(cat), Some(strength), Some(term), flag, None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return Err(format!(
            "not category<TAB>strength<TAB>term[<TAB>soft]: {line:?}"
        ));
    };
    let soft = match flag {
        None => false,
        Some("soft") => true,
        Some(f) => return Err(format!("unknown flag {f:?}")),
    };
    let category = category_named(cat).ok_or_else(|| format!("unknown category {cat:?}"))?;
    let strength = match strength {
        "strong" => Strength::Strong,
        "title" => Strength::Title,
        "weak" => Strength::Weak,
        "person" => Strength::Person,
        "record" => Strength::Record,
        _ => return Err(format!("unknown strength {strength:?}")),
    };
    let words = phrase(term);
    if words.is_empty() {
        return Err(format!("empty term: {line:?}"));
    }
    Ok(Some((category, strength, words, soft)))
}

fn terms() -> &'static TermIndex {
    static TERMS: OnceLock<TermIndex> = OnceLock::new();
    TERMS.get_or_init(|| {
        let mut idx: TermIndex = HashMap::new();
        let mut id = 0;
        for (_, src) in TERM_FILES {
            // A bad line is skipped here; `term_files_parse` fails on it.
            for (category, strength, mut words, soft) in
                src.lines().filter_map(|l| parse_line(l).ok().flatten())
            {
                let first = words.remove(0);
                idx.entry(first).or_default().push(Term {
                    rest: words,
                    category,
                    strength,
                    id,
                    soft,
                });
                id += 1;
            }
        }
        idx
    })
}

/// The near terms of each format-only ID, as words.
fn near_terms() -> &'static [(IdKind, Vec<Vec<String>>)] {
    static NEAR: OnceLock<Vec<(IdKind, Vec<Vec<String>>)>> = OnceLock::new();
    NEAR.get_or_init(|| {
        IdKind::FORMAT_ONLY
            .iter()
            .map(|&k| (k, k.near().iter().map(|t| phrase(t)).collect()))
            .collect()
    })
}

fn matches_at(ws: &[(usize, String)], i: usize, rest: &[String]) -> bool {
    ws.len() > i + rest.len() && rest.iter().enumerate().all(|(k, w)| ws[i + 1 + k].1 == *w)
}

fn cap(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What `text` holds, as categories only (the text itself is not kept).
/// Only the first [`TEXT_CAP`] bytes are read.
pub fn text_hits(text: &str) -> TextHits {
    hits_in(text, false)
}

/// A line that reads as a title: at most 8 words, each starting with a
/// capital, a digit or a mark, apart from short joining words ("Resume of
/// Anil Kumar", "RESUME", never "Resume execution after the trap").
fn title_line(text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let line = &text[start..end];
    let ws: Vec<&str> = line.split_whitespace().collect();
    ws.len() <= 8
        && ws.iter().all(|w| {
            let first = w.chars().find(|c| c.is_alphanumeric());
            match first {
                Some(c) if c.is_lowercase() => {
                    matches!(
                        *w,
                        "of" | "for" | "and" | "the" | "a" | "an" | "in" | "to" | "-"
                    )
                }
                _ => true,
            }
        })
}

/// Words that say a text describes software or data rather than a person:
/// a schema (column types, keys), a diagram (ER, UML, flowcharts) or a
/// software project (stack, API, repository).
const TECH_WORDS: [&str; 44] = [
    "varchar",
    "nvarchar",
    "varchar2",
    "int",
    "integer",
    "bigint",
    "smallint",
    "tinyint",
    "boolean",
    "bool",
    "datetime",
    "timestamp",
    "uuid",
    "pk",
    "fk",
    "primary key",
    "foreign key",
    "not null",
    "auto increment",
    "autoincrement",
    "erd",
    "er diagram",
    "uml",
    "entity",
    "entities",
    "attribute",
    "attributes",
    "cardinality",
    "schema",
    "class diagram",
    "use case",
    "sequence diagram",
    "flowchart",
    "dfd",
    "api",
    "backend",
    "frontend",
    "database",
    "github",
    "hackathon",
    "tech stack",
    "prototype",
    "architecture",
    "deployment",
];

/// A paper's markers: an abstract, and one of these.
const PAPER_WORDS: [&str; 8] = [
    "references",
    "keywords",
    "et al",
    "doi",
    "proceedings",
    "index terms",
    "arxiv",
    "bibliography",
];

/// Identifier-like tokens: `user_id`, `patient_id` (letters joined by
/// underscores), and UML multiplicities (`1..*`, `0..*`).
fn identifiers(text: &str) -> usize {
    let mut seen: Vec<&str> = Vec::new();
    for tok in text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '*'))) {
        let tok = tok.trim_matches('.');
        let snake = tok.contains('_')
            && tok.split('_').filter(|p| !p.is_empty()).count() >= 2
            && tok
                .split('_')
                .all(|p| p.bytes().all(|b| b.is_ascii_alphanumeric()))
            && tok.bytes().any(|b| b.is_ascii_alphabetic());
        let multiplicity = matches!(
            tok,
            "1..*" | "0..*" | "1..n" | "0..n" | "*..*" | "0..1" | "1..1"
        );
        if (snake || multiplicity) && !seen.contains(&tok) {
            seen.push(tok);
        }
    }
    seen.len()
}

fn has_phrase(ws: &[(usize, String)], p: &[String]) -> bool {
    (0..ws.len()).any(|i| ws[i].1 == p[0] && matches_at(ws, i, &p[1..]))
}

/// Whether `text` reads as a schema, a diagram, a paper or a software
/// project's text (follow-ups, 2026-11-14): three distinct
/// [`TECH_WORDS`], three identifiers ([`identifiers`]), or an abstract with
/// a paper's marker. A record about a person (a lab report, a statement)
/// has none of these.
fn technical(text: &str, ws: &[(usize, String)]) -> bool {
    static TECH: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    static PAPER: OnceLock<Vec<Vec<String>>> = OnceLock::new();
    let tech = TECH.get_or_init(|| TECH_WORDS.iter().map(|t| phrase(t)).collect());
    let paper = PAPER.get_or_init(|| PAPER_WORDS.iter().map(|t| phrase(t)).collect());
    let words = tech.iter().filter(|p| has_phrase(ws, p)).take(3).count();
    words >= 3
        || identifiers(text) >= 3
        || (ws.iter().any(|(_, w)| w == "abstract") && paper.iter().any(|p| has_phrase(ws, p)))
}

/// Whether the words `first..=last` of `text` are part of an identifier
/// (`date_of_birth`, `password_hash`): joined to a neighbour by `_`.
fn in_identifier(text: &str, ws: &[(usize, String)], first: usize, last: usize) -> bool {
    let start = ws[first].0;
    let end = word_end(text, ws[last].0);
    let inner = (first..last).any(|i| text[word_end(text, ws[i].0)..ws[i + 1].0].contains('_'));
    inner || text[..start].ends_with('_') || text[end..].starts_with('_')
}

/// The byte offset just past the word starting at `start`.
fn word_end(text: &str, start: usize) -> usize {
    text[start..]
        .char_indices()
        .find(|&(_, c)| !word_char(c))
        .map_or(text.len(), |(i, _)| start + i)
}

/// A secret written into a config: a name holding `key`, `secret`, `token`
/// or `password`, then `=` or `:`, then a value that looks generated (12+
/// characters of letters and digits, both present, no spaces).
fn secret_assignment(text: &str) -> bool {
    text.lines().any(|line| {
        let Some(at) = line.find(['=', ':']) else {
            return false;
        };
        let name = line[..at]
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_ascii_lowercase();
        let named = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            && ["key", "secret", "token", "password", "passwd", "pwd"]
                .iter()
                .any(|w| name.contains(w));
        let value = line[at + 1..]
            .trim()
            .trim_end_matches([',', ';'])
            .trim_matches(|c| c == '"' || c == '\'');
        named
            && value.len() >= 12
            && value.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'/' | b'=' | b'.')
            })
            && value.bytes().any(|b| b.is_ascii_digit())
            && value.bytes().any(|b| b.is_ascii_alphabetic())
    })
}

/// [`text_hits`], or a file name's hits (`name`: a name is a title, so a
/// title term always counts in it).
fn hits_in(text: &str, name: bool) -> TextHits {
    let text = cap(text, TEXT_CAP);
    let ws = words(text);
    let mut hits = TextHits::default();
    let idx = terms();
    // In a schema, a diagram, a paper or a project (never a name), soft
    // terms and terms inside identifiers name fields, not records.
    let tech = !name && technical(text, &ws);
    // Every term found: (word position, category, strength, term id).
    let mut found_terms: Vec<(usize, SensitiveCategory, Strength, usize)> = Vec::new();
    for i in 0..ws.len() {
        if let Some(list) = idx.get(&ws[i].1) {
            for t in list.iter().filter(|t| matches_at(&ws, i, &t.rest)) {
                if tech && (t.soft || in_identifier(text, &ws, i, i + t.rest.len())) {
                    continue;
                }
                found_terms.push((i, t.category, t.strength, t.id));
            }
        }
    }
    let long = ws.len() > LONG_WORDS;
    let uses = |id: usize| found_terms.iter().filter(|t| t.3 == id).count();
    // A person term and a record term of one category, close enough.
    let paired = |pos: usize, category: SensitiveCategory, want: Strength| {
        found_terms.iter().any(|&(p, c, s, _)| {
            s == want && c == category && (!long || p.abs_diff(pos) <= CLUSTER_WORDS)
        })
    };
    for &(pos, category, strength, id) in &found_terms {
        let counts = match strength {
            Strength::Title => name || (pos < TITLE_ONLY_WORDS && title_line(text, ws[pos].0)),
            // D2: in a long document, in the title area or repeated.
            Strength::Strong => !long || pos < TITLE_WORDS || uses(id) >= REPEATED,
            // D2: in a long document, only in a cluster.
            Strength::Weak => {
                !long
                    || found_terms.iter().any(|&(p, c, s, other)| {
                        s == Strength::Weak
                            && c == category
                            && other != id
                            && p.abs_diff(pos) <= CLUSTER_WORDS
                    })
            }
            Strength::Person => paired(pos, category, Strength::Record),
            Strength::Record => paired(pos, category, Strength::Person),
        };
        if !counts {
            continue;
        }
        let list = if strength == Strength::Weak {
            &mut hits.weak_terms
        } else {
            &mut hits.strong_terms
        };
        if list.iter().filter(|&&c| c == category).count() < COUNT_CAP {
            list.push(category);
        }
    }
    // A password export: a first line naming a password column and a user
    // column (spec §6.3). In a technical text only a delimited header (a
    // CSV's), never a diagram's field list.
    if let Some(header) = text.lines().find(|l| !l.trim().is_empty()) {
        let h = phrase(header);
        let has = |w: &str| h.iter().any(|x| x == w);
        let delimited = header.contains([',', ';', '\t']);
        if (has("password") || has("passwd"))
            && (has("username") || has("user") || has("login") || has("email"))
            && (delimited || !tech)
        {
            hits.strong_terms.push(SensitiveCategory::Credentials);
        }
    }
    // A secret written into a config, whatever else the text is.
    if !name && secret_assignment(text) {
        hits.strong_terms.push(SensitiveCategory::Credentials);
    }
    let found = ids::scan(text);
    if !found.is_empty() {
        // Word positions of each format-only ID's terms.
        let near: Vec<(IdKind, Vec<usize>)> = near_terms()
            .iter()
            .map(|(k, phrases)| {
                let at = (0..ws.len())
                    .filter(|&i| {
                        phrases
                            .iter()
                            .any(|p| ws[i].1 == p[0] && matches_at(&ws, i, &p[1..]))
                    })
                    .collect();
                (*k, at)
            })
            .collect();
        for m in found {
            let c = m.kind.category();
            if m.kind.validated() {
                hits.validated.push(c);
                continue;
            }
            let pos = ws.partition_point(|(s, _)| *s < m.at);
            let close = near
                .iter()
                .filter(|(k, _)| *k == m.kind)
                .flat_map(|(_, at)| at)
                .any(|&t| t.abs_diff(pos) <= NEAR_WORDS);
            hits.format_only.push((c, close));
        }
    }
    hits.validated.sort();
    hits.validated.dedup();
    hits.format_only.sort();
    hits.format_only.dedup();
    // Terms keep one entry per use (up to COUNT_CAP): the counts choose the
    // label (final review I2).
    hits.strong_terms.sort();
    hits.weak_terms.sort();
    hits
}

// ---------------------------------------------------------------- judging

/// A data file by type or name: the category and how to say why.
fn data_file(name: &str, content_type: &str) -> Option<(SensitiveCategory, &'static str)> {
    use SensitiveCategory::{Communication, Credentials};
    let lower = name.to_lowercase();
    let ext = match lower.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    };
    let keynote = content_type.starts_with("com.apple.iwork.keynote");
    let by_type = "its file type";
    match ext {
        "key" if !keynote => return Some((Credentials, by_type)),
        "pem" | "p12" | "pfx" | "p8" | "kdbx" | "kdb" | "1pux" | "1pif" | "agilekeychain"
        | "opvault" | "keychain" | "keychain-db" | "psafe3" | "ppk" | "jks" | "keystore"
        | "gpg" | "pgp" | "asc" | "cer" | "crt" | "der" | "mobileprovision" | "ovpn"
        | "tfstate" | "wallet" | "env" => return Some((Credentials, by_type)),
        "sql" | "sqlite" | "sqlite3" | "db" | "bak" | "dump" => {
            return Some((Credentials, "a database or backup"))
        }
        "mbox" | "eml" | "emlx" | "pst" | "ost" | "olm" | "msg" | "vcf" => {
            return Some((Communication, "a mail or contacts export"))
        }
        _ => {}
    }
    let by_name = "its name";
    let starts = |p: &str| lower.starts_with(p);
    if starts("id_")
        || lower == ".env"
        || starts(".env.")
        || matches!(
            lower.as_str(),
            "credentials"
                | "known_hosts"
                | "authorized_keys"
                | ".netrc"
                | ".npmrc"
                | ".pgpass"
                | "wallet.dat"
                | "keystore"
        )
        || starts("credentials.")
        || starts("client_secret")
        || starts("service-account")
        || starts("service_account")
        || starts("utc--")
        || ((lower.contains("password") || starts("1passwordexport") || starts("bitwarden_export"))
            && matches!(ext, "csv" | "json" | "txt" | "xlsx" | "numbers" | "xml"))
    {
        return Some((Credentials, by_name));
    }
    let message_json = lower
        .strip_prefix("message_")
        .and_then(|r| r.strip_suffix(".json"))
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
    if starts("whatsapp chat")
        || lower == "_chat.txt"
        || starts("chatexport")
        || lower.contains("chat export")
        || lower.contains("chat_export")
        || message_json
    {
        return Some((Communication, "a chat export"));
    }
    None
}

/// A camera's or phone's own file name: `IMG_1234`, `VID_…`, `PXL_…`,
/// `DSC01234`, `MVI_…`, `GOPR…`, `DJI_…`.
fn camera_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    let digits_after = |p: &str| {
        up.strip_prefix(p)
            .is_some_and(|r| r.len() >= 4 && r.as_bytes()[..4].iter().all(u8::is_ascii_digit))
    };
    digits_after("IMG_")
        || digits_after("IMG")
        || up.starts_with("VID_")
        || up.starts_with("PXL_")
        || digits_after("DSC")
        || digits_after("DSCN")
        || digits_after("DSC_")
        || digits_after("MVI_")
        || up.starts_with("GOPR")
        || up.starts_with("DJI_")
}

/// `YYYY-MM-DD` at the start of `s`.
fn starts_with_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// A photo, video or voice note saved from a messaging app, which strips
/// the camera's metadata (final review I6): WhatsApp's `WhatsApp Image …`
/// and `IMG-20230101-WA0001`, Signal's `signal-2023-01-01-…`, Telegram's
/// `photo_2023-01-01_…`, or anything in Telegram's download folder.
fn messaging_media(name: &str, path: &str) -> bool {
    let wa_numbered = ["IMG-", "VID-", "AUD-", "PTT-"].iter().any(|p| {
        name.get(..4).is_some_and(|h| h.eq_ignore_ascii_case(p))
            && name
                .get(4..12)
                .is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit()))
            && name
                .get(12..16)
                .is_some_and(|w| w.eq_ignore_ascii_case("-WA0") || w.eq_ignore_ascii_case("-WA1"))
    });
    let after = |p: &str| name.strip_prefix(p).is_some_and(starts_with_date);
    name.starts_with("WhatsApp Image ")
        || name.starts_with("WhatsApp Video ")
        || name.starts_with("WhatsApp Audio ")
        || name.starts_with("WhatsApp Ptt ")
        || wa_numbered
        || after("signal-")
        || after("photo_")
        || after("video_")
        || path.contains("/Telegram Desktop/")
}

fn is_image(k: KindGroup) -> bool {
    matches!(
        k,
        KindGroup::Screenshots
            | KindGroup::AiImages
            | KindGroup::CameraPhotos
            | KindGroup::OtherImages
    )
}

fn is_voice(name: &str, content_type: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".m4a")
        || lower.ends_with(".qta")
        || content_type == "com.apple.m4a-audio"
        || content_type == "com.apple.quicktime-audio"
}

/// The order a tie between categories is broken in: Identity last among
/// the document kinds, so it labels a file only when it is the only kind of
/// evidence (final review I2).
const LABEL_ORDER: [SensitiveCategory; 9] = [
    SensitiveCategory::Financial,
    SensitiveCategory::Medical,
    SensitiveCategory::Legal,
    SensitiveCategory::EducationWork,
    SensitiveCategory::Credentials,
    SensitiveCategory::Communication,
    SensitiveCategory::PersonalMedia,
    SensitiveCategory::Identity,
    SensitiveCategory::Other,
];

fn label_rank(c: SensitiveCategory) -> usize {
    LABEL_ORDER
        .iter()
        .position(|&x| x == c)
        .unwrap_or(LABEL_ORDER.len())
}

/// The category seen most often in `cats`, ties broken by [`LABEL_ORDER`].
fn most(cats: &[SensitiveCategory]) -> Option<SensitiveCategory> {
    LABEL_ORDER
        .iter()
        .map(|&c| (cats.iter().filter(|&&x| x == c).count(), c))
        .filter(|&(n, _)| n > 0)
        .min_by_key(|&(n, c)| (std::cmp::Reverse(n), label_rank(c)))
        .map(|(_, c)| c)
}

/// The one category seen more often than any other in `cats`, if there is
/// one.
fn clearly_most(cats: &[SensitiveCategory]) -> Option<SensitiveCategory> {
    let mut counts: Vec<usize> = LABEL_ORDER
        .iter()
        .map(|&c| cats.iter().filter(|&&x| x == c).count())
        .collect();
    let best = most(cats)?;
    counts.sort_unstable_by(|a, b| b.cmp(a));
    (counts.len() < 2 || counts[0] > counts[1]).then_some(best)
}

/// The label of a protected text: the category with the most strong terms;
/// else a checked number's; else a format-only ID's beside its term; else
/// the one category with clearly the most weak terms; else
/// [`SensitiveCategory::Other`] ("Looks like it holds personal details").
/// Never the enum's order (final review I2: an income tax return beside a
/// PAN is financial, not identity).
fn label(h: &TextHits) -> SensitiveCategory {
    let near: Vec<SensitiveCategory> = h
        .format_only
        .iter()
        .filter(|(_, n)| *n)
        .map(|(c, _)| *c)
        .collect();
    let alone: Vec<SensitiveCategory> = h.format_only.iter().map(|(c, _)| *c).collect();
    most(&h.strong_terms)
        .or_else(|| most(&h.validated))
        .or_else(|| most(&near))
        .or_else(|| clearly_most(&h.weak_terms))
        .or_else(|| most(&alone))
        .unwrap_or(SensitiveCategory::Other)
}

/// Rules 2–4 on one set of hits: whether they protect the file (decided as
/// before), labelled by [`label`].
fn from_hits(h: &TextHits, how: &str) -> Option<(Sensitivity, String)> {
    let mut cats: Vec<SensitiveCategory> = h.weak_terms.clone();
    cats.sort();
    cats.dedup();
    let sensitive = !h.validated.is_empty()
        || h.format_only.iter().any(|(_, near)| *near)
        || !h.strong_terms.is_empty()
        || cats.len() >= 2;
    if sensitive {
        let c = label(h);
        return Some((Sensitivity::Sensitive(c), because(c, how)));
    }
    if let Some(&(c, _)) = h.format_only.first() {
        return Some((Sensitivity::Maybe(c), because(c, how)));
    }
    cats.first()
        .map(|&c| (Sensitivity::Maybe(c), because(c, how)))
}

fn merge(into: &mut TextHits, h: &TextHits) {
    into.validated.extend(&h.validated);
    into.format_only.extend(&h.format_only);
    into.strong_terms.extend(&h.strong_terms);
    into.weak_terms.extend(&h.weak_terms);
}

/// The kind of a file inside an archive, by its name.
fn inner_kind(name: &str) -> KindGroup {
    kind_of(&FileFeatures {
        key: FileKey {
            dev: 0,
            inode: 0,
            mtime: 0,
            size: 0,
        },
        path: name.to_string(),
        name: name.to_string(),
        usage: Usage::default(),
        meta: Meta::default(),
        content: None,
    })
}

/// What an archive's file list says: a verdict, and whether it holds
/// files whose contents Grain didn't read (documents, pictures, videos,
/// other archives).
fn archive_verdict(names: &[String]) -> (Option<(Sensitivity, String)>, bool) {
    const HOW: &str = ARCHIVE_HOW;
    let mut maybe = None;
    let mut unread = false;
    for full in names {
        let full = full.trim_end_matches('/');
        if full.is_empty() || full.starts_with("__MACOSX") {
            continue;
        }
        let name = full.rsplit('/').next().unwrap_or(full);
        if name.is_empty() || name == ".DS_Store" {
            continue;
        }
        if let Some((c, _)) = data_file(name, "") {
            return (Some((Sensitivity::Sensitive(c), because(c, HOW))), unread);
        }
        // The whole path: folder names say things too.
        match from_hits(&hits_in(full, true), HOW) {
            Some(v @ (Sensitivity::Sensitive(_), _)) => return (Some(v), unread),
            Some(v) => {
                maybe.get_or_insert(v);
            }
            None => {}
        }
        let k = inner_kind(name);
        let media = is_image(k) || matches!(k, KindGroup::Videos | KindGroup::Audio);
        if (camera_name(name) || messaging_media(name, full)) && media || is_voice(name, "") {
            let c = SensitiveCategory::PersonalMedia;
            maybe.get_or_insert((Sensitivity::Maybe(c), because(c, HOW)));
        }
        // Text-like files (configs, scripts, data) can hold secrets Grain
        // didn't read (final review M6).
        let text_like = matches!(
            name.rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .as_deref(),
            Some(
                "json"
                    | "yaml"
                    | "yml"
                    | "toml"
                    | "ini"
                    | "cfg"
                    | "conf"
                    | "xml"
                    | "plist"
                    | "properties"
                    | "txt"
                    | "csv"
                    | "tsv"
                    | "md"
                    | "log"
                    | "py"
                    | "js"
                    | "ts"
                    | "rb"
                    | "sh"
                    | "zsh"
                    | "ps1"
                    | "php"
                    | "sql"
            )
        );
        if is_image(k)
            || text_like
            || matches!(
                k,
                KindGroup::Videos
                    | KindGroup::ScreenRecordings
                    | KindGroup::Documents
                    | KindGroup::Spreadsheets
                    | KindGroup::Presentations
                    | KindGroup::Archives
            )
        {
            unread = true;
        }
    }
    (maybe, unread)
}

const ARCHIVE_HOW: &str = "names inside the archive";

/// What a `.zip`'s file names say, kept instead of the names (final review
/// I9): a protected verdict and its category, and whether it holds files
/// whose contents Grain didn't read.
pub fn archive_summary(names: &[String]) -> ArchiveSummary {
    let (v, unread_inside) = archive_verdict(names);
    let verdict = v.and_then(|(s, _)| match s {
        Sensitivity::Sensitive(c) => Some((true, c)),
        Sensitivity::Maybe(c) => Some((false, c)),
        Sensitivity::No | Sensitivity::Unknown => None,
    });
    ArchiveSummary {
        verdict,
        unread_inside,
    }
}

/// A stamp of the term lists and judging rules: stored content judged
/// under another stamp is read again (final review M7). Bump
/// [`JUDGING_RULES`] when a change to the code (not the term files) would
/// judge stored hits differently.
pub fn judging_stamp() -> u64 {
    static STAMP: OnceLock<u64> = OnceLock::new();
    *STAMP.get_or_init(|| {
        // FNV-1a: stable across builds and platforms.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        eat(&JUDGING_RULES.to_le_bytes());
        for (name, src) in TERM_FILES {
            eat(name.as_bytes());
            eat(src.as_bytes());
        }
        h
    })
}

/// The judging rules' version (see [`judging_stamp`]).
const JUDGING_RULES: u32 = 2;

/// A diagram's or schema's file name (`clinic-system-erd.png`,
/// `er-diagram-clinic.png`, `class diagram.png`).
fn diagram_name(name: &str) -> bool {
    phrase(name).iter().any(|w| {
        matches!(
            w.as_str(),
            "erd" | "uml" | "diagram" | "diagrams" | "schema" | "flowchart" | "dfd" | "wireframe"
        )
    })
}

/// Whether `f` (of kind `kind`) is sensitive, maybe, unknown or not, and
/// the reason, naming the category and never the matched text. See the
/// module docs for the rules.
pub fn judge(f: &FileFeatures, kind: KindGroup) -> (Sensitivity, String) {
    let mut maybe: Option<(Sensitivity, String)> = None;
    let mut note = |v: (Sensitivity, String)| -> Option<(Sensitivity, String)> {
        match v.0 {
            Sensitivity::Sensitive(_) => Some(v),
            _ => {
                maybe.get_or_insert(v);
                None
            }
        }
    };
    // 1. Data files.
    if let Some((c, how)) = data_file(&f.name, &f.meta.content_type) {
        return (Sensitivity::Sensitive(c), because(c, how));
    }
    let content = f.content.as_ref();
    let vision = content.and_then(|c| c.vision.as_ref());
    // A diagram by its name: what was read in it names fields, so its
    // medical words and weak secret words ("password") don't count.
    let diagram = diagram_name(&f.name);
    let soften = |h: &TextHits| -> TextHits {
        if !diagram {
            return h.clone();
        }
        let mut h = h.clone();
        h.strong_terms.retain(|&c| c != SensitiveCategory::Medical);
        h.weak_terms.retain(|&c| {
            !matches!(
                c,
                SensitiveCategory::Medical | SensitiveCategory::Credentials
            )
        });
        h
    };
    let text_soft = content.and_then(|c| c.text_hits.as_ref()).map(soften);
    let vision_soft = vision.map(|v| soften(&v.text_hits));
    let text = text_soft.as_ref();
    // 2–4 on what was read, what was recognised and the name, then across
    // them (terms of two categories from two sources).
    let name_hits = hits_in(&f.name, true);
    let mut all = TextHits::default();
    let sources = [
        (text, "text read on the Mac"),
        (vision_soft.as_ref(), "text recognised on the Mac"),
        (Some(&name_hits), "its name"),
    ];
    for (h, how) in sources {
        let Some(h) = h else { continue };
        merge(&mut all, h);
        if let Some(s) = from_hits(h, how).and_then(&mut note) {
            return s;
        }
    }
    if let Some(s) = from_hits(&all, "text read on the Mac").and_then(&mut note) {
        return s;
    }
    // 5. A photo of a document or card: only in a photo (final review I3).
    // A rendered PDF page, a screenshot or a slide image is a page, so the
    // flag says nothing there. Its text, read above, says what it is;
    // without telling text it is labelled generically, never "identity".
    let ext = f.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let photo = kind == KindGroup::CameraPhotos
        || (kind == KindGroup::OtherImages
            && (matches!(ext.as_deref(), Some("jpg" | "jpeg" | "heic" | "heif"))
                || matches!(
                    f.meta.content_type.as_str(),
                    "public.jpeg" | "public.heic" | "public.heif"
                )));
    if photo && vision.is_some_and(|v| v.document) {
        let c = SensitiveCategory::Other;
        note((
            Sensitivity::Maybe(c),
            because(c, "a photo of a document, recognised on the Mac"),
        ));
    }
    let personal = SensitiveCategory::PersonalMedia;
    // 6. Faces. Not in screenshots, recordings, AI images, or a document's
    // rendered pages (a lecture's video frames saved as a PDF): there a face
    // is on a page, and the page's text says what it is.
    let face_kind = !matches!(
        kind,
        KindGroup::Screenshots
            | KindGroup::ScreenRecordings
            | KindGroup::AiImages
            | KindGroup::Documents
            | KindGroup::Presentations
            | KindGroup::Spreadsheets
    );
    if face_kind && vision.is_some_and(|v| v.faces > 0) {
        note((
            Sensitivity::Maybe(personal),
            because(personal, "a face in the picture"),
        ));
    }
    // 7. Camera media and voice recordings.
    let make = f
        .meta
        .camera_make
        .as_deref()
        .is_some_and(|m| !m.trim().is_empty());
    let media = is_image(kind) || matches!(kind, KindGroup::Videos | KindGroup::ScreenRecordings);
    if kind == KindGroup::CameraPhotos || make || (media && camera_name(&f.name)) {
        note((
            Sensitivity::Maybe(personal),
            because(personal, "made by a camera or phone"),
        ));
    }
    let saved_media = media || kind == KindGroup::Audio;
    if saved_media && messaging_media(&f.name, &f.path) {
        note((
            Sensitivity::Maybe(personal),
            because(personal, "saved from a messaging app"),
        ));
    }
    if is_voice(&f.name, &f.meta.content_type) {
        note((
            Sensitivity::Maybe(personal),
            because(personal, "a voice recording"),
        ));
    }
    // 8. Archive listings (what the names said when they arrived).
    let mut unread_inside = false;
    if let Some(a) = content.and_then(|c| c.archive) {
        unread_inside = a.unread_inside;
        if let Some((sensitive, c)) = a.verdict {
            let how = because(c, ARCHIVE_HOW);
            let v = if sensitive {
                Sensitivity::Sensitive(c)
            } else {
                Sensitivity::Maybe(c)
            };
            if let Some(s) = note((v, how)) {
                return s;
            }
        }
    }
    if let Some(m) = maybe {
        return m;
    }
    // 9. Unknown. An installer from the web is judged from that (F9).
    let downloaded_installer = kind == KindGroup::Installers
        && matches!(ext.as_deref(), Some("dmg" | "pkg"))
        && f.usage
            .where_from
            .as_deref()
            .is_some_and(|w| !w.trim().is_empty());
    if downloaded_installer {
        return (
            Sensitivity::No,
            "An installer downloaded from the web".to_string(),
        );
    }
    let Some(c) = content else {
        return (
            Sensitivity::Unknown,
            "Grain hasn't read what's inside yet".to_string(),
        );
    };
    if !c.readable {
        return (
            Sensitivity::Unknown,
            "Grain couldn't read what's inside".to_string(),
        );
    }
    let missing = match kind {
        KindGroup::Screenshots
        | KindGroup::ScreenRecordings
        | KindGroup::AiImages
        | KindGroup::CameraPhotos
        | KindGroup::OtherImages => c.vision.is_none(),
        KindGroup::Documents => c.text_hits.is_none() && c.vision.is_none(),
        KindGroup::Spreadsheets | KindGroup::Presentations | KindGroup::Other => {
            c.text_hits.is_none()
        }
        KindGroup::Archives => c.archive.is_none() || unread_inside,
        KindGroup::Videos | KindGroup::Audio | KindGroup::Installers => false,
    };
    if missing {
        return (
            Sensitivity::Unknown,
            "Grain hasn't read what's inside yet".to_string(),
        );
    }
    // Only part of it was read, and that part said nothing (final review
    // C1): never "not sensitive".
    if c.partial {
        return (
            Sensitivity::Unknown,
            "Grain could read only part of it".to_string(),
        );
    }
    // 10.
    (Sensitivity::No, "Content checked on this Mac".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relevance::features::{Content, VisionResult};
    use SensitiveCategory::*;

    fn file(name: &str) -> FileFeatures {
        FileFeatures {
            key: FileKey {
                dev: 1,
                inode: 1,
                mtime: 0,
                size: 1,
            },
            path: format!("/Users/me/Downloads/{name}"),
            name: name.to_string(),
            usage: Usage::default(),
            meta: Meta::default(),
            content: None,
        }
    }

    fn read(name: &str, text: &str) -> FileFeatures {
        let mut f = file(name);
        f.content = Some(Content {
            text_hits: Some(text_hits(text)),
            readable: true,
            ..Content::default()
        });
        f
    }

    fn seen(name: &str, v: VisionResult) -> FileFeatures {
        let mut f = file(name);
        f.content = Some(Content {
            vision: Some(v),
            readable: true,
            ..Content::default()
        });
        f
    }

    fn verdict(f: &FileFeatures) -> Sensitivity {
        judge(f, kind_of(f)).0
    }

    /// A valid Aadhaar-shaped number: `base` and its Verhoeff digit.
    fn aadhaar(base: &str) -> String {
        let c = (0..10).find(|c| verhoeff(&format!("{base}{c}"))).unwrap();
        let n = format!("{base}{c}");
        format!("{} {} {}", &n[..4], &n[4..8], &n[8..])
    }

    #[test]
    fn term_files_parse() {
        for (file, src) in TERM_FILES {
            let mut n = 0;
            for (i, line) in src.lines().enumerate() {
                match parse_line(line) {
                    Ok(Some(_)) => n += 1,
                    Ok(None) => {}
                    Err(e) => panic!("{file}:{}: {e}", i + 1),
                }
            }
            assert!(n > 20, "{file} has only {n} terms");
        }
        // Every category has a term.
        for c in [
            Identity,
            Financial,
            Medical,
            Legal,
            EducationWork,
            Credentials,
            Communication,
            PersonalMedia,
        ] {
            assert!(terms().values().flatten().any(|t| t.category == c), "{c:?}");
        }
    }

    #[test]
    fn validators() {
        assert!(luhn("79927398713"));
        assert!(luhn("4111 1111 1111 1111"));
        assert!(!luhn("79927398710"));
        assert!(!luhn("4111 1111 1111 1112"));
        assert!(!luhn("4111x1111"));
        assert!(iban_mod97("GB82 WEST 1234 5698 7654 32"));
        assert!(iban_mod97("de89370400440532013000"));
        assert!(!iban_mod97("GB82 WEST 1234 5698 7654 33"));
        assert!(!iban_mod97("GB82"));
        assert!(verhoeff("2363"));
        assert!(!verhoeff("2364"));
        assert!(verhoeff(&aadhaar("23456789012")));
    }

    #[test]
    fn random_digit_runs_are_not_cards() {
        // A seeded LCG (no property-test crate): 16-digit runs that fail
        // Luhn, or pass it with no card network's prefix, are never cards.
        let mut seed: u64 = 0x5eed;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        for _ in 0..2000 {
            let mut d: Vec<u8> = (0..16).map(|_| (next() % 10) as u8).collect();
            let s: String = d.iter().map(|x| char::from(b'0' + x)).collect();
            if luhn(&s) {
                // Make it a Luhn-valid number with no network prefix.
                d[0] = 9;
                let fixed: String = d.iter().map(|x| char::from(b'0' + x)).collect();
                let t = text_hits(&format!("order {fixed}"));
                assert!(t.validated.is_empty(), "{fixed}");
                continue;
            }
            let t = text_hits(&format!("ref {s} total"));
            assert!(!t.validated.contains(&Financial), "{s}");
        }
        // Too long, all the same digit, or a card inside a longer run.
        for s in [
            "41111111111111111111111",
            "0000 0000 0000 0000",
            "44444444444444444444",
            "Call +91 98765 43210 now",
            "Order 123456789012345678901234",
        ] {
            assert!(text_hits(s).validated.is_empty(), "{s}");
        }
        // A real test card number is.
        assert_eq!(text_hits("4111 1111 1111 1111").validated, [Financial]);
    }

    #[test]
    fn pan_needs_a_term() {
        let alone = text_hits("Reference ABCPE1234F");
        assert_eq!(alone.format_only, [(Identity, false)]);
        let near = text_hits("Your PAN is ABCPE1234F");
        assert_eq!(near.format_only, [(Identity, true)]);
        let hindi = text_hits("आयकर विभाग ABCPE1234F");
        assert!(hindi.format_only.contains(&(Identity, true)));
        assert_eq!(
            verdict(&read("a.txt", "Reference ABCPE1234F")),
            Sensitivity::Maybe(Identity)
        );
        assert_eq!(
            verdict(&read("a.txt", "Your PAN is ABCPE1234F")),
            Sensitivity::Sensitive(Identity)
        );
        // An SSN works the same way.
        assert_eq!(text_hits("no 123-45-6789").format_only, [(Identity, false)]);
        assert_eq!(
            text_hits("SSN: 123-45-6789").format_only,
            [(Identity, true)]
        );
    }

    #[test]
    fn hindi_terms_match_both_scripts() {
        for text in ["पासपोर्ट संख्या: K1234567", "Passport Sankhya K1234567"]
        {
            assert_eq!(text_hits(text).strong_terms, [Identity], "{text}");
        }
        assert_eq!(text_hits("आधार कार्ड").strong_terms, [Identity]);
        assert_eq!(text_hits("बायोडाटा").strong_terms, [EducationWork]);
        assert_eq!(text_hits("biodata").strong_terms, [EducationWork]);
        assert_eq!(text_hits("खाता विवरण").strong_terms, [Financial]);
        assert_eq!(text_hits("khata vivaran").strong_terms, [Financial]);
        // English and Hindi are both always on.
        let both = text_hits("Curriculum Vitae — वसीयत");
        assert_eq!(both.strong_terms, [Legal, EducationWork]);
    }

    #[test]
    fn whole_words_only() {
        assert!(text_hits("a passportable design").weak_terms.is_empty());
        assert!(text_hits("passports").weak_terms.is_empty());
        assert_eq!(text_hits("my PASSPORT.").weak_terms, [Identity]);
        assert!(text_hits("curriculum vitaes").strong_terms.is_empty());
        assert_eq!(text_hits("Curriculum\nVitae").strong_terms, [EducationWork]);
        // An apostrophe stays inside its word.
        assert_eq!(text_hits("Driver's License").strong_terms, [Identity]);
    }

    #[test]
    fn data_files_are_credentials() {
        for name in [
            "server.pem",
            "cert.p12",
            "me.pfx",
            "id_ed25519",
            "id_rsa.pub",
            "vault.kdbx",
            "export.1pux",
            "Old.agilekeychain",
            "wallet.dat",
            ".env",
            ".env.local",
            "Chrome Passwords.csv",
            "dump.sql",
            "signing.key",
        ] {
            assert!(
                matches!(verdict(&file(name)), Sensitivity::Sensitive(Credentials)),
                "{name}"
            );
        }
        for name in [
            "WhatsApp Chat with Mum.txt",
            "_chat.txt",
            "inbox.mbox",
            "message_1.json",
        ] {
            assert!(
                matches!(verdict(&file(name)), Sensitivity::Sensitive(Communication)),
                "{name}"
            );
        }
        // A Keynote file is not a key.
        let mut deck = read("Talk.key", "slides");
        deck.meta.content_type = "com.apple.iwork.keynote.key".into();
        assert_eq!(verdict(&deck), Sensitivity::No);
        // A CSV with password and username columns, whatever its name.
        assert_eq!(
            verdict(&read("export.csv", "name,url,username,password\na,b,c,d\n")),
            Sensitivity::Sensitive(Credentials)
        );
    }

    #[test]
    fn document_photo_is_maybe_and_with_a_number_sensitive() {
        let doc = |text: &str| VisionResult {
            document: true,
            faces: 0,
            text_hits: text_hits(text),
        };
        let photo = seen("scan.jpeg", doc("hello"));
        assert_eq!(verdict(&photo), Sensitivity::Maybe(Other));
        let card = seen("scan.jpeg", doc(&format!("No {}", aadhaar("23456789012"))));
        assert_eq!(verdict(&card), Sensitivity::Sensitive(Identity));
        let strong = seen("scan.jpeg", doc("Account Statement"));
        assert_eq!(verdict(&strong), Sensitivity::Sensitive(Financial));
        // Not a document and no hits: clean.
        let plain = seen("cat.png", VisionResult::default());
        assert_eq!(verdict(&plain), Sensitivity::No);
    }

    #[test]
    fn a_document_photo_is_maybe_only_for_photos_and_labelled_generically() {
        let doc = VisionResult {
            document: true,
            faces: 0,
            text_hits: text_hits("hello"),
        };
        // A photo: maybe, with no category it can't tell (final review I3).
        let photo = seen("IMG-0001.jpeg", doc.clone());
        assert_eq!(kind_of(&photo), KindGroup::OtherImages);
        assert_eq!(verdict(&photo), Sensitivity::Maybe(Other));
        let mut camera = seen("beach.heic", doc.clone());
        camera.meta.camera_make = Some("Apple".into());
        assert!(verdict(&camera).protected().is_some());
        // Its text says what it is.
        let statement = seen(
            "scan.jpeg",
            VisionResult {
                text_hits: text_hits("an invoice"),
                ..doc.clone()
            },
        );
        assert_eq!(verdict(&statement), Sensitivity::Maybe(Financial));
        // A rendered PDF page, a screenshot or a slide image: the flag alone
        // says nothing.
        let page = seen("lecture.pdf", doc.clone());
        assert_eq!(kind_of(&page), KindGroup::Documents);
        assert_eq!(verdict(&page), Sensitivity::No);
        let mut shot = seen("Screenshot 2026-01-01 at 10.00.00.png", doc.clone());
        shot.meta.is_screen_capture = true;
        assert_eq!(verdict(&shot), Sensitivity::No);
        let slide = seen("Slide1.png", doc);
        assert_eq!(verdict(&slide), Sensitivity::No);
    }

    #[test]
    fn messaging_app_media_is_personal() {
        let readable = |name: &str| {
            let mut f = file(name);
            f.content = Some(Content {
                vision: Some(VisionResult::default()),
                readable: true,
                ..Content::default()
            });
            f
        };
        for name in [
            "WhatsApp Image 2023-01-01 at 10.00.00.jpeg",
            "WhatsApp Video 2023-01-01 at 10.00.00.mp4",
            "WhatsApp Audio 2023-01-01 at 10.00.00.ogg",
            "IMG-20230101-WA0001.jpg",
            "VID-20230101-WA0001.mp4",
            "PTT-20230101-WA0001.opus",
            "AUD-20230101-WA0001.m4a",
            "signal-2023-01-01-100000.jpg",
            "signal-2023-01-01-10-00-00-123.mp4",
            "photo_2023-01-01_10-00-00.jpg",
            "video_2023-01-01_10-00-00.mp4",
        ] {
            assert_eq!(
                verdict(&readable(name)),
                Sensitivity::Maybe(PersonalMedia),
                "{name}"
            );
        }
        // Anything in Telegram's download folder.
        let mut tg = readable("clip.mp4");
        tg.path = "/Users/me/Downloads/Telegram Desktop/clip.mp4".into();
        assert_eq!(verdict(&tg), Sensitivity::Maybe(PersonalMedia));
        // Not media, or not the pattern.
        for name in [
            "photo_booth_tips.jpg",
            "video_tutorial.mp4",
            "signal-flow.png",
        ] {
            assert_eq!(verdict(&readable(name)), Sensitivity::No, "{name}");
        }
        let doc = read("WhatsApp Image guide.pdf", "hello");
        assert_eq!(verdict(&doc), Sensitivity::No);
    }

    #[test]
    fn faces_are_personal_except_screenshots_and_ai() {
        let face = VisionResult {
            faces: 1,
            ..VisionResult::default()
        };
        let mut f = seen("party.png", face.clone());
        assert_eq!(verdict(&f), Sensitivity::Maybe(PersonalMedia));
        f.meta.is_screen_capture = true;
        assert_eq!(kind_of(&f), KindGroup::Screenshots);
        assert_eq!(verdict(&f), Sensitivity::No);
        let ai = seen("ChatGPT Image Nov 1, 2026.png", face);
        assert_eq!(kind_of(&ai), KindGroup::AiImages);
        assert_eq!(verdict(&ai), Sensitivity::No);
    }

    #[test]
    fn camera_media_and_voice_memos_are_personal() {
        let mut photo = seen("beach.heic", VisionResult::default());
        photo.meta.camera_make = Some("Apple".into());
        assert_eq!(kind_of(&photo), KindGroup::CameraPhotos);
        assert_eq!(verdict(&photo), Sensitivity::Maybe(PersonalMedia));
        let mut video = file("trip.mov");
        video.content = Some(Content {
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&video), Sensitivity::No);
        video.meta.camera_make = Some("Apple".into());
        assert_eq!(verdict(&video), Sensitivity::Maybe(PersonalMedia));
        // A camera's own name without metadata.
        let named = seen("IMG_1234.PNG", VisionResult::default());
        assert_eq!(verdict(&named), Sensitivity::Maybe(PersonalMedia));
        // Every .m4a (ruling F10), read or not.
        let mut memo = file("New Recording 3.m4a");
        assert_eq!(verdict(&memo), Sensitivity::Maybe(PersonalMedia));
        memo.meta.content_type = "com.apple.m4a-audio".into();
        memo.content = Some(Content {
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&memo), Sensitivity::Maybe(PersonalMedia));
        let mut song = file("song.mp3");
        song.content = Some(Content {
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&song), Sensitivity::No);
    }

    #[test]
    fn unreadable_and_encrypted_are_unknown() {
        // Not read yet.
        assert_eq!(verdict(&file("report.pdf")), Sensitivity::Unknown);
        // Encrypted or corrupt.
        let mut locked = file("report.pdf");
        locked.content = Some(Content {
            readable: false,
            ..Content::default()
        });
        assert_eq!(verdict(&locked), Sensitivity::Unknown);
        // An image with no Vision result (F8).
        let mut img = file("photo.png");
        img.content = Some(Content {
            text_hits: Some(TextHits::default()),
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&img), Sensitivity::Unknown);
        // A PDF with neither text nor Vision (F8).
        let mut pdf = file("scan.pdf");
        pdf.content = Some(Content {
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&pdf), Sensitivity::Unknown);
        // An archive that couldn't be listed, or holds documents.
        let mut zip = file("stuff.zip");
        zip.content = Some(Content {
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&zip), Sensitivity::Unknown);
        zip.content.as_mut().unwrap().archive = Some(archive_summary(&["a/notes.pdf".into()]));
        assert_eq!(verdict(&zip), Sensitivity::Unknown);
        zip.content.as_mut().unwrap().archive = Some(archive_summary(&[
            "font/".into(),
            "font/Inter.ttf".into(),
            "LICENSE".into(),
        ]));
        assert_eq!(verdict(&zip), Sensitivity::No);
        zip.content.as_mut().unwrap().archive = Some(archive_summary(&["keys/id_rsa".into()]));
        assert_eq!(verdict(&zip), Sensitivity::Sensitive(Credentials));
        zip.content.as_mut().unwrap().archive =
            Some(archive_summary(&["Bank Statement 2024/".into()]));
        assert_eq!(verdict(&zip), Sensitivity::Sensitive(Financial));
        // A downloaded installer is judged from its source (F9); one with
        // no source isn't.
        let mut dmg = file("Tool.dmg");
        assert_eq!(verdict(&dmg), Sensitivity::Unknown);
        dmg.usage.where_from = Some("https://example.com/Tool.dmg".into());
        assert_eq!(verdict(&dmg), Sensitivity::No);
        // But a sensitive name still wins.
        let mut named = file("Passport Number.dmg");
        named.usage.where_from = Some("https://example.com/x.dmg".into());
        assert_eq!(verdict(&named), Sensitivity::Sensitive(Identity));
    }

    #[test]
    fn a_partial_read_is_unknown_unless_it_protects() {
        // A PDF with more scanned pages than Vision reads (final review C1).
        let mut pdf = read("scan.pdf", "Scanned with CamScanner");
        pdf.content.as_mut().unwrap().partial = true;
        assert_eq!(verdict(&pdf), Sensitivity::Unknown);
        let mut statement = read("scan.pdf", "Bank Statement");
        statement.content.as_mut().unwrap().partial = true;
        assert_eq!(verdict(&statement), Sensitivity::Sensitive(Financial));
    }

    #[test]
    fn archives_keep_a_summary_never_the_names() {
        let s = archive_summary(&["keys/id_rsa".into(), "notes.txt".into()]);
        assert_eq!(s.verdict, Some((true, Credentials)));
        let s = archive_summary(&["WhatsApp Image 2023-01-01 at 10.00.00.jpeg".into()]);
        assert_eq!(s.verdict, Some((false, PersonalMedia)));
        assert!(s.unread_inside);
        // Config and script files can hold secrets: unread (M6).
        for name in ["config.json", "settings.yaml", "deploy.sh", "app.py"] {
            let s = archive_summary(&[name.into()]);
            assert_eq!(s.verdict, None, "{name}");
            assert!(s.unread_inside, "{name}");
        }
        let fonts = archive_summary(&["font/Inter.ttf".into(), "LICENSE".into()]);
        assert_eq!(fonts, ArchiveSummary::default());
    }

    #[test]
    fn names_count_but_absence_never_clears() {
        // A clean read file whose name is sensitive is protected.
        assert_eq!(
            verdict(&read("Bank Statement March.pdf", "hello")),
            Sensitivity::Sensitive(Financial)
        );
        assert_eq!(
            verdict(&read("CV_2024.pdf", "hello")),
            Sensitivity::Sensitive(EducationWork)
        );
        // Weak terms from two categories are sensitive, labelled with no
        // one category when neither is clear; one is maybe.
        assert_eq!(
            verdict(&read("a.txt", "the contract invoice")),
            Sensitivity::Sensitive(Other)
        );
        assert_eq!(
            verdict(&read("a.txt", "the contract invoice and receipt")),
            Sensitivity::Sensitive(Financial)
        );
        assert_eq!(
            verdict(&read("a.txt", "an invoice")),
            Sensitivity::Maybe(Financial)
        );
        assert_eq!(verdict(&read("a.txt", "a cat sat")), Sensitivity::No);
    }

    #[test]
    fn reason_never_contains_the_matched_text() {
        let number = aadhaar("23456789012");
        let secret_words = ["passport number", "K7654321", "account statement"];
        let text = format!("Passport Number K7654321, account statement, Aadhaar {number}");
        let f = read("x.pdf", &text);
        let (v, reason) = judge(&f, kind_of(&f));
        assert!(v.protected().is_some());
        let lower = reason.to_lowercase();
        for w in secret_words {
            assert!(!lower.contains(&w.to_lowercase()), "{reason}");
        }
        assert!(!reason.contains(&number) && !reason.contains(&number.replace(' ', "")));
        assert!(reason.starts_with("Looks like"), "{reason}");
        // Every verdict's reason, for a range of files.
        for f in [
            file("id_rsa"),
            read("Bank Statement.pdf", "x"),
            seen("IMG_1234.PNG", VisionResult::default()),
            file("report.pdf"),
        ] {
            let (_, r) = judge(&f, kind_of(&f));
            assert!(!r.contains(&f.name), "{r}");
        }
        // Text hits hold categories only.
        let hits = text_hits(&text);
        let dbg = format!("{hits:?}");
        assert!(!dbg.contains("K7654321") && !dbg.to_lowercase().contains("passport"));
    }

    #[test]
    fn text_is_capped_at_one_megabyte() {
        let mut text = "a ".repeat(TEXT_CAP / 2);
        text.push_str("curriculum vitae");
        assert!(text_hits(&text).strong_terms.is_empty());
        assert_eq!(cap("ab€", 3), "ab");
    }
}
