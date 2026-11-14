//! Synthetic texts for the sensitivity check (final review I1, I2, D2):
//! study material that must not read as personal, and real-world-shaped
//! personal documents that must, in the right category. Every text here is
//! made up; no user file is read.

use super::features::{Content, FileFeatures, FileKey, Meta, SensitiveCategory, Usage};
use super::kind::kind_of;
use super::sensitive::{judge, text_hits, verhoeff, Sensitivity};

/// A file named `name` whose text Grain read.
pub(crate) fn read(name: &str, text: &str) -> FileFeatures {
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
        content: Some(Content {
            text_hits: Some(text_hits(text)),
            readable: true,
            ..Content::default()
        }),
    }
}

pub(crate) fn verdict_of(name: &str, text: &str) -> (Sensitivity, String) {
    let f = read(name, text);
    judge(&f, kind_of(&f))
}

/// Neutral prose, `n` words, varied so it isn't one repeated line.
fn filler(n: usize, topic: &str) -> String {
    const WORDS: [&str; 24] = [
        "the",
        "circuit",
        "output",
        "value",
        "each",
        "step",
        "we",
        "reduce",
        "expression",
        "using",
        "rules",
        "below",
        "example",
        "shows",
        "how",
        "loop",
        "variable",
        "array",
        "query",
        "table",
        "row",
        "column",
        "simple",
        "form",
    ];
    let mut out = String::new();
    for i in 0..n {
        if i % 40 == 0 {
            out.push_str(&format!("\n{topic} section {}. ", i / 40 + 1));
        }
        out.push_str(WORDS[(i * 7 + i / 3) % WORDS.len()]);
        out.push(' ');
    }
    out
}

fn aadhaar() -> String {
    let base = "23456789012";
    let c = (0..10)
        .find(|c| verhoeff(&format!("{base}{c}")))
        .unwrap_or(0);
    let n = format!("{base}{c}");
    format!("{} {} {}", &n[..4], &n[4..8], &n[8..])
}

/// `(file name, text, expected category or None for not sensitive)`.
pub(crate) fn cases() -> Vec<(&'static str, String, Option<SensitiveCategory>)> {
    use SensitiveCategory::*;
    let kmap = format!(
        "Karnaugh Map (K-Map) Simplification\nDigital Electronics, Unit 2\n{}\n\
         Identity law: A + 0 = A and A . 1 = A. Results of the K-map grouping are shown.\n\
         Minterms: 0 1 3 5 7 9 11 13 15\n{}\n\
         Truth table\n0000 0001 0011 0111\n1000 1001 1011 1111\n{}\n\
         The identity element of OR is 0. Results match the truth table.\n{}",
        filler(600, "K-map"),
        filler(700, "Grouping"),
        filler(600, "Don't care"),
        filler(500, "Exercises")
    );
    let gates = format!(
        "Logic Gates\nLab manual\n{}\nThe 7408 chip has 14 pins; pin 7 is ground and pin 14 is VCC.\n\
         Identity law and the token passing between stages. A signed result is not used.\n{}\n\
         Truth table of XOR\n0 0 0\n0 1 1\n1 0 1\n1 1 0\n{}\nThe identity element of XOR is 0. \
         Check the pin numbers against the datasheet.\n{}",
        filler(600, "Gates"),
        filler(700, "NAND"),
        filler(600, "XOR"),
        filler(400, "Viva")
    );
    let c_guide = format!(
        "Learn C Programming\nA beginner's guide\n{}\n\
         Signed and unsigned integers: a signed int holds negative values. The function signature \
         declares the types. Each token is a keyword, identifier or operator.\n{}\n\
         struct student {{ char name[50]; int roll; char date_of_birth[11]; }};\n\
         struct account {{ int account_number; float balance; }}; /* a bank example */\n{}\n\
         Powers of two: 1024 2048 4096 8192 16384 32768 65536\n\
         In assembly each instruction has a mnemonic such as MOV or ADD. Resume execution with the \
         continue command after a breakpoint. Keep the secret value in a const.\n{}\n\
         printf(\"Enter password: \"); scanf(\"%s\", pin);\n\
         The account number field is printed with %d.\n{}",
        filler(500, "Basics"),
        filler(600, "Types"),
        filler(600, "Structs"),
        filler(500, "Debugging"),
        filler(400, "Exercises")
    );
    let rdbms = format!(
        "RDBMS Lecture 4: Keys and Constraints\nDatabase Management Systems\n{}\n\
         CREATE TABLE customer (customer_id INT IDENTITY, name VARCHAR(50), date_of_birth DATE, \
         account_number INT, balance DECIMAL(10,2));\n{}\n\
         A university database has student, course and grades tables. The results of the query \
         are shown. An identity column numbers rows.\n{}\n\
         SELECT name FROM customer WHERE date_of_birth > '2000-01-01';\n\
         Each certificate course has a code. The bank schema (branch, account, loan, depositor) \
         follows the same pattern, and the bank example recurs in later lectures.\n{}\n\
         The account number is the primary key of the account table.\n{}",
        filler(500, "Relational model"),
        filler(600, "Keys"),
        filler(600, "Normal forms"),
        filler(500, "Joins"),
        filler(400, "Exercises")
    );
    let itr_short =
        "Income Tax Department\nGovernment of India\nINDIAN INCOME TAX RETURN ACKNOWLEDGEMENT\n\
         Assessment Year 2024-25\nPAN ABCPE1234F\nName A KUMAR\nForm ITR-1 SAHAJ\n\
         Total income 7,50,000\nIncome tax payable 32,500\nRefund 0"
            .to_string();
    let form16_long = format!(
        "FORM NO. 16\n[See rule 31(1)(a)]\nCertificate under section 203 of the Income-tax Act, 1961 \
         for tax deducted at source on salary\nPAN of the Employee ABCPE1234F\n{}\n\
         Gross salary 9,00,000\n{}\nTax payable 45,000\n{}",
        filler(900, "Part B"),
        filler(800, "Deductions"),
        filler(600, "Verification")
    );
    let mut rows = String::new();
    for d in 1..=60 {
        rows.push_str(&format!(
            "{:02}/03/2024 UPI/{:06}/GROCERY 1,{:03}.00 {:02},{:03}.50\n",
            d % 28 + 1,
            d * 7919 % 1_000_000,
            d * 37 % 1000,
            40 + d % 50,
            d * 113 % 1000
        ));
    }
    let statement = format!(
        "XYZ Bank\nStatement of Account\nAccount Number: 001234567890\nIFSC: XYZB0001234\n\
         Period 01/03/2024 to 31/03/2024\nDate Narration Withdrawal Balance\n{rows}{}\n{rows}",
        filler(1500, "Transactions")
    );
    let passport = "REPUBLIC OF INDIA\nPASSPORT\nType P Country Code IND Passport No. K1234567\n\
         Surname KUMAR\nGiven Name(s) ANIL\nNationality INDIAN\nSex M Date of Birth 01/01/1990\n\
         Place of Birth DELHI\nDate of Issue 01/01/2020 Date of Expiry 31/12/2029"
        .to_string();
    let cv = format!(
        "Curriculum Vitae\nAnil Kumar\nanil@example.com · +91 98765 43210\n\nExperience\n{}\n\
         Education\nB.Tech, 2018\n{}",
        filler(1400, "Project"),
        filler(800, "Skills")
    );
    let resume_short = "RESUME\nAnil Kumar\nSoftware engineer with 5 years of experience.\n\
         Skills: Rust, Swift, SQL\nEducation: B.Tech 2018"
        .to_string();
    let medical = "City Hospital\nLaboratory Report\nPatient Name: Anil Kumar Age 34 Sex M\n\
         Referred by Dr. Rao\nBlood Test: Hemoglobin 13.5 g/dL, WBC 7,200 /cumm\nDiagnosis: normal"
        .to_string();
    let aadhaar_letter = format!(
        "Unique Identification Authority of India\nTo, Anil Kumar\nYour Aadhaar No. :\n{}\n\
         मेरा आधार, मेरी पहचान",
        aadhaar()
    );
    let card_stmt =
        "Credit Card Statement\nCard Number 4111 1111 1111 1111\nStatement Date 15/03/2024\n\
         Total Amount Due 12,345.00"
            .to_string();
    vec![
        ("KMAP_notes.pdf", kmap, None),
        ("Logic_Gate.pdf", gates, None),
        ("Learn_C_Programming.pdf", c_guide, None),
        ("RDBMS_lecture_4.pdf", rdbms, None),
        ("ITR-V_2024.pdf", itr_short, Some(Financial)),
        ("Form16.pdf", form16_long, Some(Financial)),
        ("statement_mar.pdf", statement, Some(Financial)),
        ("scan0001.pdf", passport, Some(Identity)),
        ("document.pdf", cv, Some(EducationWork)),
        ("anil.pdf", resume_short, Some(EducationWork)),
        ("report_0423.pdf", medical, Some(Medical)),
        ("letter.pdf", aadhaar_letter, Some(Identity)),
        ("estatement.pdf", card_stmt, Some(Financial)),
    ]
}

/// Every case and its verdict, for the fix report.
#[test]
#[ignore = "prints the verdicts; run with --ignored --nocapture"]
fn print_synthetic_verdicts() {
    for (name, text, _) in cases() {
        let words = text.split_whitespace().count();
        let (v, reason) = verdict_of(name, &text);
        println!("{name} ({words} words): {v:?} · {reason}");
    }
}

#[test]
fn study_material_is_not_sensitive_and_personal_documents_are() {
    for (name, text, want) in cases() {
        let (v, reason) = verdict_of(name, &text);
        match want {
            None => assert_eq!(v, Sensitivity::No, "{name}: {reason}"),
            Some(c) => assert_eq!(v, Sensitivity::Sensitive(c), "{name}: {reason}"),
        }
    }
}

#[test]
fn the_reviews_one_line_texts() {
    use SensitiveCategory::*;
    // Final review I2's table, kind Documents. Short texts keep the strict
    // rules (D2), so a strong term still protects; the label follows the
    // evidence, never the enum's order.
    for (text, want) in [
        (
            "Identity law: A + 0 = A. Results of the K-map are below.",
            Sensitivity::No,
        ),
        (
            "The 7408 chip has 14 pins; pin 7 is ground. Identity law holds.",
            Sensitivity::No,
        ),
        (
            "signed and unsigned integers; the token stream. Identity element of XOR.",
            Sensitivity::No,
        ),
        (
            "Each opcode has a mnemonic such as MOV. Resume execution after the trap.",
            Sensitivity::No,
        ),
        (
            "struct student { char name[20]; char date of birth[11]; }",
            Sensitivity::Sensitive(Identity),
        ),
        (
            "CREATE TABLE account (account number INT, balance INT, date of birth DATE)",
            Sensitivity::Sensitive(Financial),
        ),
        (
            "Income Tax Department. PAN ABCPE1234F. Total income tax payable 32,500.",
            Sensitivity::Sensitive(Financial),
        ),
    ] {
        assert_eq!(verdict_of("notes.pdf", text).0, want, "{text}");
    }
}

#[test]
fn long_documents_count_terms_only_where_they_mean_something() {
    use SensitiveCategory::*;
    let body = |n: usize| filler(n, "Chapter");
    // A strong term once, deep in a long text: not counted.
    let deep = format!("{}\nthe date of birth column\n{}", body(1200), body(1200));
    assert_eq!(verdict_of("notes.pdf", &deep).0, Sensitivity::No);
    // In the title area, or used three times: counted.
    let titled = format!("Bank Statement\n{}", body(2500));
    assert_eq!(
        verdict_of("notes.pdf", &titled).0,
        Sensitivity::Sensitive(Financial)
    );
    let thrice = format!(
        "{}\ndate of birth\n{}\ndate of birth\n{}\ndate of birth\n",
        body(900),
        body(900),
        body(900)
    );
    assert_eq!(
        verdict_of("notes.pdf", &thrice).0,
        Sensitivity::Sensitive(Identity)
    );
    // A lone weak term: not counted; two different ones of a category close
    // together: counted.
    let lone = format!("{}\nthe contract\n{}", body(1200), body(1200));
    assert_eq!(verdict_of("notes.pdf", &lone).0, Sensitivity::No);
    let cluster = format!("{}\nthe contract agreement\n{}", body(1200), body(1200));
    assert_eq!(
        verdict_of("notes.pdf", &cluster).0,
        Sensitivity::Maybe(Legal)
    );
    // The same weak term twice is not a cluster.
    let twice = format!("{}\nthe contract, the contract\n{}", body(1200), body(1200));
    assert_eq!(verdict_of("notes.pdf", &twice).0, Sensitivity::No);
    // The file name keeps the strict rules.
    assert_eq!(
        verdict_of("Contract invoice.pdf", &body(2500)).0,
        Sensitivity::Sensitive(Other)
    );
    // Checked numbers count anywhere.
    let card = format!("{}\nCard 4111 1111 1111 1111\n{}", body(1200), body(1200));
    assert_eq!(
        verdict_of("notes.pdf", &card).0,
        Sensitivity::Sensitive(Financial)
    );
}

#[test]
fn resume_and_cv_count_only_as_a_title() {
    use SensitiveCategory::*;
    let edu = Sensitivity::Sensitive(EducationWork);
    assert_eq!(verdict_of("a.pdf", "Resume\nAnil Kumar\nSkills").0, edu);
    assert_eq!(verdict_of("Resume 2024.pdf", "hello").0, edu);
    assert_eq!(verdict_of("CV_2024.pdf", "hello").0, edu);
    let later = format!(
        "{}\nResume execution with continue.",
        filler(80, "Debugging")
    );
    assert_eq!(verdict_of("a.pdf", &later).0, Sensitivity::No);
    // Curriculum vitae stays strong anywhere in a short text.
    let cv = format!("{}\nCurriculum vitae attached.", filler(80, "Letter"));
    assert_eq!(verdict_of("a.pdf", &cv).0, edu);
}
