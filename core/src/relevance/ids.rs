//! Numbers that identify a person or an account, found in text (spec §6.3).
//!
//! - **Validated:** a check digit says the number is real, not a coincidence:
//!   card numbers ([`luhn`], with a card network's prefix and length), IBANs
//!   ([`iban_mod97`], with the country's length) and India's Aadhaar
//!   ([`verhoeff`], 12 digits). One is enough to call a text sensitive.
//! - **Format only:** the shape fits but there is no check digit: US Social
//!   Security numbers, UK National Insurance numbers and India's PAN. They
//!   count only next to one of their terms ([`IdKind::near`]).
//!
//! Only categories and positions leave this module, never the numbers.

use super::features::SensitiveCategory;

/// One number found in a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IdMatch {
    pub kind: IdKind,
    /// Byte offset of the number's start, for "is a term nearby".
    pub at: usize,
}

/// The identifiers Grain recognises: the locale ID table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdKind {
    /// A payment card number (Luhn, a network's prefix, 13–19 digits).
    Card,
    /// An IBAN (mod-97, the country's length).
    Iban,
    /// India's Aadhaar (Verhoeff, 12 digits, not starting 0 or 1).
    Aadhaar,
    /// A US Social Security number (`123-45-6789`): format only.
    UsSsn,
    /// A UK National Insurance number (`QQ 12 34 56 C`): format only.
    UkNi,
    /// India's Permanent Account Number (`ABCPE1234F`): format only.
    InPan,
}

impl IdKind {
    pub fn category(self) -> SensitiveCategory {
        match self {
            IdKind::Card | IdKind::Iban => SensitiveCategory::Financial,
            IdKind::Aadhaar | IdKind::UsSsn | IdKind::UkNi | IdKind::InPan => {
                SensitiveCategory::Identity
            }
        }
    }

    /// A check digit proves it.
    pub fn validated(self) -> bool {
        matches!(self, IdKind::Card | IdKind::Iban | IdKind::Aadhaar)
    }

    /// The terms that make a format-only match count, in every shipped
    /// language and script (whole words, any case).
    pub fn near(self) -> &'static [&'static str] {
        match self {
            IdKind::UsSsn => &["ssn", "social security", "social security number"],
            IdKind::UkNi => &["national insurance", "ni number", "nino", "ni no"],
            IdKind::InPan => &[
                "pan",
                "pan card",
                "pan no",
                "pan number",
                "permanent account number",
                "income tax",
                "पैन",
                "पैन कार्ड",
                "आयकर",
                "स्थायी खाता संख्या",
                "aaykar",
                "ayakar",
            ],
            IdKind::Card | IdKind::Iban | IdKind::Aadhaar => &[],
        }
    }

    pub const FORMAT_ONLY: [IdKind; 3] = [IdKind::UsSsn, IdKind::UkNi, IdKind::InPan];
}

/// The digits of `s` when it holds only digits, spaces and hyphens.
fn digits_of(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'0'..=b'9' => out.push(b - b'0'),
            b' ' | b'-' => {}
            _ => return None,
        }
    }
    Some(out)
}

/// The Luhn check (card numbers): `s` holds digits, spaces and hyphens, at
/// least two digits.
pub fn luhn(s: &str) -> bool {
    let Some(d) = digits_of(s) else { return false };
    luhn_digits(&d)
}

fn luhn_digits(d: &[u8]) -> bool {
    if d.len() < 2 {
        return false;
    }
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| {
            let x = u32::from(x);
            if i % 2 == 1 {
                let y = x * 2;
                if y > 9 {
                    y - 9
                } else {
                    y
                }
            } else {
                x
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// The IBAN check (ISO 13616): two letters, two check digits, then letters
/// and digits; spaces are ignored, case too. 15 to 34 characters.
pub fn iban_mod97(s: &str) -> bool {
    let compact: Vec<u8> = s
        .bytes()
        .filter(|b| *b != b' ')
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if !(15..=34).contains(&compact.len())
        || !compact[..2].iter().all(u8::is_ascii_uppercase)
        || !compact[2..4].iter().all(u8::is_ascii_digit)
        || !compact.iter().all(u8::is_ascii_alphanumeric)
    {
        return false;
    }
    let mut rem: u32 = 0;
    for &b in compact[4..].iter().chain(&compact[..4]) {
        if b.is_ascii_digit() {
            rem = (rem * 10 + u32::from(b - b'0')) % 97;
        } else {
            let v = u32::from(b - b'A') + 10;
            rem = (rem * 100 + v) % 97;
        }
    }
    rem == 1
}

const VERHOEFF_D: [[u8; 10]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
    [1, 2, 3, 4, 0, 6, 7, 8, 9, 5],
    [2, 3, 4, 0, 1, 7, 8, 9, 5, 6],
    [3, 4, 0, 1, 2, 8, 9, 5, 6, 7],
    [4, 0, 1, 2, 3, 9, 5, 6, 7, 8],
    [5, 9, 8, 7, 6, 0, 4, 3, 2, 1],
    [6, 5, 9, 8, 7, 1, 0, 4, 3, 2],
    [7, 6, 5, 9, 8, 2, 1, 0, 4, 3],
    [8, 7, 6, 5, 9, 3, 2, 1, 0, 4],
    [9, 8, 7, 6, 5, 4, 3, 2, 1, 0],
];

const VERHOEFF_P: [[u8; 10]; 8] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
    [1, 5, 7, 6, 2, 8, 3, 0, 9, 4],
    [5, 8, 0, 3, 7, 9, 6, 1, 4, 2],
    [8, 9, 1, 6, 0, 4, 3, 5, 2, 7],
    [9, 4, 5, 3, 1, 2, 6, 8, 7, 0],
    [4, 2, 8, 6, 5, 7, 3, 9, 0, 1],
    [2, 7, 9, 3, 8, 0, 6, 4, 1, 5],
    [7, 0, 4, 6, 9, 1, 3, 2, 5, 8],
];

/// The Verhoeff check (Aadhaar): `s` holds digits, spaces and hyphens, at
/// least two digits, the last being the check digit.
pub fn verhoeff(s: &str) -> bool {
    let Some(d) = digits_of(s) else { return false };
    verhoeff_digits(&d)
}

fn verhoeff_digits(d: &[u8]) -> bool {
    if d.len() < 2 {
        return false;
    }
    let mut c = 0u8;
    for (i, &x) in d.iter().rev().enumerate() {
        c = VERHOEFF_D[c as usize][VERHOEFF_P[i % 8][x as usize] as usize];
    }
    c == 0
}

/// A card network's prefix and length (Visa, Mastercard, Amex, Discover,
/// Diners, JCB, UnionPay, Maestro, RuPay).
fn card_shape(d: &[u8]) -> bool {
    if !(13..=19).contains(&d.len()) || d.iter().all(|&x| x == d[0]) {
        return false;
    }
    let n = |k: usize| d[..k].iter().fold(0u32, |a, &x| a * 10 + u32::from(x));
    match d[0] {
        4 => true,
        2 => (2221..=2720).contains(&n(4)),
        3 => {
            matches!(n(2), 34 | 36 | 37 | 38 | 39)
                || (300..=305).contains(&n(3))
                || (3528..=3589).contains(&n(4))
        }
        5 => (50..=59).contains(&n(2)),
        6 => true,
        8 => matches!(n(2), 81 | 82),
        _ => false,
    }
}

/// IBAN lengths by country.
const IBAN_LENGTHS: &[(&[u8; 2], usize)] = &[
    (b"AD", 24),
    (b"AE", 23),
    (b"AT", 20),
    (b"BE", 16),
    (b"BG", 22),
    (b"BH", 22),
    (b"CH", 21),
    (b"CY", 28),
    (b"CZ", 24),
    (b"DE", 22),
    (b"DK", 18),
    (b"EE", 20),
    (b"ES", 24),
    (b"FI", 18),
    (b"FO", 18),
    (b"FR", 27),
    (b"GB", 22),
    (b"GI", 23),
    (b"GL", 18),
    (b"GR", 27),
    (b"HR", 21),
    (b"HU", 28),
    (b"IE", 22),
    (b"IL", 23),
    (b"IS", 26),
    (b"IT", 27),
    (b"KW", 30),
    (b"KZ", 20),
    (b"LB", 28),
    (b"LI", 21),
    (b"LT", 20),
    (b"LU", 20),
    (b"LV", 21),
    (b"MC", 27),
    (b"MT", 31),
    (b"MU", 30),
    (b"NL", 18),
    (b"NO", 15),
    (b"PK", 24),
    (b"PL", 28),
    (b"PT", 25),
    (b"QA", 29),
    (b"RO", 24),
    (b"SA", 24),
    (b"SE", 24),
    (b"SI", 19),
    (b"SK", 24),
    (b"SM", 27),
    (b"TN", 24),
    (b"TR", 26),
];

/// Every identifier in `text`, in no particular order.
pub(crate) fn scan(text: &str) -> Vec<IdMatch> {
    let mut out = Vec::new();
    digit_groups(text.as_bytes(), &mut out);
    alnum_ids(text.as_bytes(), &mut out);
    out
}

/// One number as written: digit runs joined by one separator throughout.
struct Group {
    start: usize,
    end: usize,
    /// The length of each run.
    lens: Vec<usize>,
    digits: Vec<u8>,
    /// The line it is on.
    line: usize,
    /// One separator throughout (space or hyphen), or none (one run).
    clean_seps: bool,
}

/// Runs of digits joined by single spaces or hyphens ("4111 1111 1111
/// 1111", "123-45-6789"), checked as cards, Aadhaar numbers and SSNs.
///
/// Final review I1: only a **whole, standalone** group counts, never a slice
/// of one (a random slice passes a check digit one time in ten, and a line
/// of numbers has dozens of slices):
///
/// - The group is the whole number: not glued to a letter, not part of a
///   decimal, a version, a time or a fraction (`3.2048 …`, `1/2048`), not
///   after a `+` (a phone number), with one separator throughout.
/// - Its runs have the number's own grouping: a card `4-4-4-4`, `4-6-5`,
///   `4-6-4`, `4-4-4-4-3` or one run of 13–19 digits; an Aadhaar `4-4-4` or
///   one run of 12 (not `91` and a mobile number); an SSN `3-2-4`.
/// - It isn't in a table: its line holds no two other numbers of 4 or more
///   digits, and the lines next to it aren't rows of numbers (no letters
///   and three or more numbers) or hold a number grouped the same way.
fn digit_groups(b: &[u8], out: &mut Vec<IdMatch>) {
    let groups = all_groups(b);
    let lines = lines_of(b);
    for (gi, g) in groups.iter().enumerate() {
        if !g.clean_seps {
            continue;
        }
        let Some(g) = standalone(b, g) else { continue };
        let g = &g;
        let card = matches!(
            g.lens.as_slice(),
            [4, 4, 4, 4] | [4, 6, 5] | [4, 6, 4] | [4, 4, 4, 4, 3]
        ) || (g.lens.len() == 1 && (13..=19).contains(&g.lens[0]));
        let aadhaar = matches!(g.lens.as_slice(), [4, 4, 4])
            || (g.lens == [12] && !(g.digits[..2] == [9, 1] && g.digits[2] >= 6));
        let ssn = g.lens == [3, 2, 4];
        let mut kinds = Vec::new();
        if card && card_shape(&g.digits) && luhn_digits(&g.digits) {
            kinds.push(IdKind::Card);
        }
        if aadhaar && g.digits[0] >= 2 && verhoeff_digits(&g.digits) {
            kinds.push(IdKind::Aadhaar);
        }
        if ssn && ssn_ok(&g.digits) {
            kinds.push(IdKind::UsSsn);
        }
        if kinds.is_empty() || in_table(&groups, gi, g, &lines, b) {
            continue;
        }
        out.extend(kinds.into_iter().map(|kind| IdMatch { kind, at: g.start }));
    }
}

/// Every digit group in `b`, in order.
fn all_groups(b: &[u8]) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut line = 0;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\n' {
            line += 1;
        }
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut lens = Vec::new();
        let mut digits = Vec::new();
        let mut seps = Vec::new();
        let mut j = i;
        loop {
            let s = j;
            while j < b.len() && b[j].is_ascii_digit() {
                digits.push(b[j] - b'0');
                j += 1;
            }
            lens.push(j - s);
            if j + 1 < b.len() && matches!(b[j], b' ' | b'-') && b[j + 1].is_ascii_digit() {
                seps.push(b[j]);
                j += 1;
            } else {
                break;
            }
        }
        groups.push(Group {
            start,
            end: j,
            clean_seps: seps.windows(2).all(|w| w[0] == w[1]),
            lens,
            digits,
            line,
        });
        i = j;
    }
    groups
}

/// The group as a number on its own, or `None` when it is part of a word or
/// a phone number. A first or last run glued to a decimal, a version, a
/// time or a date (`3.2048 …`, `… 1111 01/25`) belongs to that, so it is
/// left out of the group.
fn standalone(b: &[u8], g: &Group) -> Option<Group> {
    let joins = |c: u8| matches!(c, b'.' | b',' | b'/' | b':');
    let (mut lens, mut digits, mut start, mut end) =
        (g.lens.clone(), g.digits.clone(), g.start, g.end);
    if start > 0 {
        let p = b[start - 1];
        if p.is_ascii_alphabetic() || p == b'+' || p == b'_' {
            return None;
        }
        if joins(p) && start > 1 && b[start - 2].is_ascii_digit() {
            if lens.len() < 2 {
                return None;
            }
            let first = lens.remove(0);
            digits.drain(..first);
            start += first + 1;
        }
    }
    if let Some(&n) = b.get(end) {
        if n.is_ascii_alphabetic() || n == b'_' {
            return None;
        }
        if joins(n) && b.get(end + 1).is_some_and(u8::is_ascii_digit) {
            if lens.len() < 2 {
                return None;
            }
            let last = lens.pop().unwrap_or(0);
            digits.truncate(digits.len() - last);
            end -= last + 1;
        }
    }
    (!lens.is_empty()).then_some(Group {
        start,
        end,
        lens,
        digits,
        line: g.line,
        clean_seps: g.clean_seps,
    })
}

/// Each line's byte range.
fn lines_of(b: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut s = 0;
    for (i, &c) in b.iter().enumerate() {
        if c == b'\n' {
            out.push((s, i));
            s = i + 1;
        }
    }
    out.push((s, b.len()));
    out
}

/// The group at `gi` sits in a table of numbers (see [`digit_groups`]).
fn in_table(groups: &[Group], gi: usize, g: &Group, lines: &[(usize, usize)], b: &[u8]) -> bool {
    let others_on_line = groups
        .iter()
        .enumerate()
        .filter(|&(k, o)| k != gi && o.line == g.line && o.digits.len() >= 4)
        .count();
    if others_on_line >= 2 {
        return true;
    }
    // The nearest non-blank line above and below.
    let blank = |l: usize| {
        let (s, e) = lines[l];
        b[s..e].iter().all(u8::is_ascii_whitespace)
    };
    let above = (0..g.line).rev().find(|&l| !blank(l));
    let below = (g.line + 1..lines.len()).find(|&l| !blank(l));
    for l in [above, below].into_iter().flatten() {
        let (s, e) = lines[l];
        let text = String::from_utf8_lossy(&b[s..e]);
        let on_line: Vec<&Group> = groups.iter().filter(|o| o.line == l).collect();
        if !text.chars().any(char::is_alphabetic) && on_line.len() >= 3 {
            return true;
        }
        // The same grouping again, with other digits: a column.
        if on_line
            .iter()
            .any(|o| o.lens == g.lens && o.digits != g.digits)
        {
            return true;
        }
    }
    false
}

/// The SSA's rules: no area 000, 666 or 9xx; no group 00; no serial 0000.
fn ssn_ok(d: &[u8]) -> bool {
    let area = u32::from(d[0]) * 100 + u32::from(d[1]) * 10 + u32::from(d[2]);
    let group = d[3] * 10 + d[4];
    let serial = &d[5..9];
    area != 0 && area != 666 && area < 900 && group != 0 && serial.iter().any(|&x| x != 0)
}

/// Words of ASCII letters and digits, with their byte offsets.
fn ascii_words(b: &[u8]) -> Vec<(usize, usize)> {
    let mut words = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphanumeric() {
            let s = i;
            while i < b.len() && b[i].is_ascii_alphanumeric() {
                i += 1;
            }
            // A word glued to a non-ASCII letter is part of another word.
            words.push((s, i));
        } else {
            i += 1;
        }
    }
    words
}

/// IBANs, NI numbers and PANs: letters and digits, maybe spaced in groups.
fn alnum_ids(b: &[u8], out: &mut Vec<IdMatch>) {
    let words = ascii_words(b);
    for (k, &(s, e)) in words.iter().enumerate() {
        let w = &b[s..e];
        if w.len() == 10 && pan_shape(w) {
            out.push(IdMatch {
                kind: IdKind::InPan,
                at: s,
            });
        }
        // Words joined by single spaces, from this one on.
        let mut joined: Vec<u8> = Vec::new();
        let mut end = e;
        for (n, &(s2, e2)) in words[k..].iter().enumerate() {
            if n > 0 && !(s2 == end + 1 && b[end] == b' ') {
                break;
            }
            joined.extend_from_slice(&b[s2..e2]);
            end = e2;
            if joined.len() > 34 {
                break;
            }
            if ni_shape(&joined) {
                out.push(IdMatch {
                    kind: IdKind::UkNi,
                    at: s,
                });
            }
            // The whole group (final review I1): the next word, if it
            // carries on the grouping, makes it longer than this.
            let carries_on = words.get(k + n + 1).is_some_and(|&(s3, e3)| {
                s3 == end + 1
                    && b[end] == b' '
                    && e3 - s3 <= 4
                    && b[s3..e3].iter().all(u8::is_ascii_digit)
            });
            if iban_candidate(&joined) && !carries_on {
                let text = String::from_utf8_lossy(&joined);
                if iban_mod97(&text) {
                    out.push(IdMatch {
                        kind: IdKind::Iban,
                        at: s,
                    });
                }
            }
        }
    }
}

/// `ABCPE1234F`: five capitals (the fourth the holder type), four digits,
/// one capital.
fn pan_shape(w: &[u8]) -> bool {
    w[..5].iter().all(u8::is_ascii_uppercase)
        && b"ABCFGHLJPTK".contains(&w[3])
        && w[5..9].iter().all(u8::is_ascii_digit)
        && w[9].is_ascii_uppercase()
}

/// `QQ123456C`: the HMRC prefix rules, six digits, a suffix A–D.
fn ni_shape(w: &[u8]) -> bool {
    if w.len() != 9 {
        return false;
    }
    let (a, c) = (w[0], w[1]);
    let first_ok = a.is_ascii_uppercase() && !b"DFIQUV".contains(&a);
    let second_ok = c.is_ascii_uppercase() && !b"DFIOQUV".contains(&c);
    let banned = [b"BG", b"GB", b"NK", b"KN", b"TN", b"NT", b"ZZ"]
        .iter()
        .any(|p| &w[..2] == *p);
    first_ok
        && second_ok
        && !banned
        && w[2..8].iter().all(u8::is_ascii_digit)
        && (b'A'..=b'D').contains(&w[8])
}

/// The country's IBAN length is exactly reached.
fn iban_candidate(w: &[u8]) -> bool {
    if w.len() < 15 {
        return false;
    }
    let cc = [w[0].to_ascii_uppercase(), w[1].to_ascii_uppercase()];
    IBAN_LENGTHS
        .iter()
        .any(|(c, len)| **c == cc && *len == w.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<IdKind> {
        let mut v: Vec<IdKind> = scan(text).into_iter().map(|m| m.kind).collect();
        v.dedup();
        v
    }

    #[test]
    fn finds_each_kind_in_text() {
        assert_eq!(kinds("card 4111 1111 1111 1111 ok"), [IdKind::Card]);
        assert_eq!(kinds("4111-1111-1111-1111"), [IdKind::Card]);
        assert_eq!(kinds("IBAN GB82 WEST 1234 5698 7654 32"), [IdKind::Iban]);
        assert_eq!(kinds("DE89370400440532013000"), [IdKind::Iban]);
        assert_eq!(kinds("SSN 123-45-6789"), [IdKind::UsSsn]);
        assert_eq!(kinds("NI AB 12 34 56 C"), [IdKind::UkNi]);
        assert!(kinds("QQ 12 34 56 C").is_empty());
        assert_eq!(kinds("PAN ABCPE1234F"), [IdKind::InPan]);
        assert!(kinds("on 2026-11-14 at 10:00").is_empty());
        assert!(kinds("SSN 000-12-3456 and 666-12-3456").is_empty());
    }

    #[test]
    fn aadhaar_needs_its_check_digit_and_shape() {
        // 2345 6789 012 + its Verhoeff digit.
        let base = "23456789012";
        let check = (0..10).find(|c| verhoeff(&format!("{base}{c}"))).unwrap();
        let good = format!("{base}{check}");
        assert_eq!(
            kinds(&format!("{} {} {}", &good[..4], &good[4..8], &good[8..])),
            [IdKind::Aadhaar]
        );
        let bad = format!("{base}{}", (check + 1) % 10);
        assert!(!kinds(&bad).contains(&IdKind::Aadhaar));
        // Not starting 0 or 1.
        let low = "01234567890";
        if let Some(c) = (0..10).find(|c| verhoeff(&format!("{low}{c}"))) {
            assert!(!kinds(&format!("{low}{c}")).contains(&IdKind::Aadhaar));
        }
    }

    /// A seeded LCG: no property-test crate.
    fn lcg(seed: u64) -> impl FnMut() -> u32 {
        let mut s = seed;
        move || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 33) as u32
        }
    }

    /// `base` and the check digit that makes `valid` pass.
    fn with_check(base: &str, valid: fn(&str) -> bool) -> String {
        let c = (0..10).find(|c| valid(&format!("{base}{c}"))).unwrap();
        format!("{base}{c}")
    }

    fn spaced4(d: &str) -> String {
        d.as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn rows_of_four_digit_numbers_are_not_ids() {
        // Final review I1: 1,000 lines of eight 4-digit numbers gave a false
        // Aadhaar in 425 and a false card in 228.
        let mut next = lcg(0x1d5);
        let mut hits = 0;
        for _ in 0..1000 {
            let line: Vec<String> = (0..8).map(|_| format!("{:04}", next() % 10_000)).collect();
            if !scan(&line.join(" ")).is_empty() {
                hits += 1;
            }
        }
        assert_eq!(hits, 0);
        // A table: rows of three or four 4-digit numbers, one per line.
        for cols in [3, 4] {
            let mut next = lcg(0x7ab + cols as u64);
            let rows: Vec<String> = (0..400)
                .map(|_| {
                    (0..cols)
                        .map(|_| format!("{:04}", 2000 + next() % 8000))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            let found = scan(&rows.join("\n"));
            assert!(found.is_empty(), "{cols} columns: {found:?}");
            // With labels on each row too.
            let labelled: Vec<String> = rows
                .iter()
                .enumerate()
                .map(|(i, r)| format!("Row {i}: {r}"))
                .collect();
            let found = scan(&labelled.join("\n"));
            assert!(found.is_empty(), "{cols} labelled columns: {found:?}");
        }
        assert!(kinds("Powers: 2048 4096 8192 1024 3072 6144 12288").is_empty());
    }

    #[test]
    fn timestamps_decimals_and_phone_numbers_are_not_ids() {
        let mut next = lcg(0x71e);
        for _ in 0..2000 {
            let ms = 1_600_000_000_000u64 + u64::from(next()) * 97;
            let secs = 1_600_000_000u64 + u64::from(next() % 100_000_000);
            let phone = 6_000_000_000u64 + u64::from(next()) % 4_000_000_000;
            for text in [
                format!("at {ms} ms"),
                format!("t={secs}"),
                format!("2026-11-14 10:{:02}:{:02}", next() % 60, next() % 60),
                format!("20261114 {:06}", next() % 1_000_000),
                format!("Call +91 {phone}"),
                format!("Call 91{phone}"),
                format!("Call +91{phone}"),
                format!(
                    "pi 3.{:04} {:04} {:04}",
                    next() % 10_000,
                    next() % 10_000,
                    next() % 10_000
                ),
                format!(
                    "v1.{:04}.{:04}.{:04}",
                    next() % 10_000,
                    next() % 10_000,
                    next() % 10_000
                ),
            ] {
                let found: Vec<IdKind> =
                    kinds(&text).into_iter().filter(|k| k.validated()).collect();
                assert!(found.is_empty(), "{text}: {found:?}");
            }
        }
    }

    #[test]
    fn real_numbers_alone_or_labelled_still_count() {
        let aadhaar = spaced4(&with_check("23456789012", verhoeff));
        let card = "4111 1111 1111 1111";
        for text in [
            format!("Aadhaar No.: {aadhaar}"),
            format!("{aadhaar}\nमेरा आधार, मेरी पहचान"),
            format!("Name: A Kumar\nDOB: 01/01/1990\n{aadhaar}\nVID : 9123 4567 8901 2345"),
            format!("{}", aadhaar.replace(' ', "")),
            format!("{}", aadhaar.replace(' ', "-")),
        ] {
            assert!(kinds(&text).contains(&IdKind::Aadhaar), "{text}");
        }
        for text in [
            format!("Card Number: {card}"),
            format!("{card} 01/25 $500.00"),
            card.replace(' ', "-"),
            card.replace(' ', ""),
            "Amex 3782 822463 10005".to_string(),
        ] {
            assert!(kinds(&text).contains(&IdKind::Card), "{text}");
        }
        assert!(kinds("IBAN: GB82 WEST 1234 5698 7654 32\nSort code").contains(&IdKind::Iban));
        // A slice of a longer run is not one: whole groups only.
        assert!(!kinds(&format!("{card} 1111")).contains(&IdKind::Card));
        assert!(!kinds(&format!("1 {aadhaar}")).contains(&IdKind::Aadhaar));
        assert!(!kinds("IBAN GB82 WEST 1234 5698 7654 32 1234").contains(&IdKind::Iban));
        // Mixed separators are not one number.
        assert!(!kinds("4111 1111-1111 1111").contains(&IdKind::Card));
    }
}
