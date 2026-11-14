//! False alarms found on a real Mac after 3b (file names only; every text
//! here is made up): a computer-science project about a clinic, ER and UML
//! diagrams with "password" as a field name, and a lecture recording saved
//! as a PDF. And the true positives that must stay protected.

use super::features::{
    Content, FileFeatures, FileKey, Meta, SensitiveCategory, Usage, VisionResult,
};
use super::kind::kind_of;
use super::sensitive::{judge, text_hits, Sensitivity};
use super::synthetic::verdict_of;
use SensitiveCategory::*;

fn file(name: &str) -> FileFeatures {
    FileFeatures {
        key: FileKey {
            dev: 1,
            inode: 1,
            mtime: 0,
            size: 1,
        },
        path: format!("/Users/me/Documents/Project/{name}"),
        name: name.to_string(),
        usage: Usage::default(),
        meta: Meta::default(),
        content: None,
    }
}

/// An image whose recognised text is `text` (faces: `faces`).
fn image(name: &str, text: &str, faces: u32) -> FileFeatures {
    let mut f = file(name);
    f.content = Some(Content {
        vision: Some(VisionResult {
            document: false,
            faces,
            text_hits: text_hits(text),
        }),
        readable: true,
        ..Content::default()
    });
    f
}

/// A scanned PDF: no text layer, Vision's text and faces on its pages.
fn scanned_pdf(name: &str, text: &str, faces: u32) -> FileFeatures {
    image(name, text, faces)
}

fn verdict(f: &FileFeatures) -> Sensitivity {
    judge(f, kind_of(f)).0
}

const ERD_TEXT: &str = "PATIENT\npatient_id INT PK\nfirst_name VARCHAR(50)\nlast_name VARCHAR(50)\n\
    date_of_birth DATE\nDOCTOR\ndoctor_id INT PK\nspecialization VARCHAR(40)\nAPPOINTMENT\n\
    appointment_id INT PK\npatient_id INT FK\ndoctor_id INT FK\nPRESCRIPTION\nprescription_id INT PK\n\
    diagnosis TEXT\nUSER\nuser_id INT PK\nusername VARCHAR(30)\npassword VARCHAR(255)\ntoken VARCHAR(64)";

const UML_TEXT: &str = "<<entity>> User\n- userId: int\n- email: String\n- password: String\n\
    - authToken: String\n+ login(email, password): bool\nClinic\n- clinicId: int\n- name: String\n\
    Doctor 1..* --- 0..* Patient\nAuthService\n+ verifyToken(token): bool";

fn paper() -> String {
    let mut s = String::from(
        "A Multimodal Clinic Management System for Rural Health Centres\n\
         Abstract\nWe present a clinic management system that helps doctors and patients. \
         The system records each patient visit, the diagnosis and the prescription, and \
         stores medical records securely. Keywords: clinic, healthcare, multimodal interaction\n\
         1 Introduction\n",
    );
    for i in 0..400 {
        s.push_str(&format!(
            "In study {i} the doctor reviewed the prescription and the diagnosis module \
             produced a medical record for the patient at the hospital. "
        ));
    }
    s.push_str("\nReferences\n[1] A. Rao et al. Proceedings of ICMI 2024. doi:10.1145/0000000\n");
    s
}

const HACKATHON: &str = "Google Agentic AI Hackathon\nTeam Byte Healers\nProblem statement: \
    patients wait hours at the clinic and doctors lose track of each prescription.\n\
    Our solution: an agent that books appointments, drafts a prescription summary for the doctor \
    and flags a likely diagnosis for review.\nTech stack: Gemini API, Firebase backend, React \
    frontend, Cloud Run deployment.\nArchitecture: the agent calls the clinic database through \
    a REST API.\nPrototype demo on GitHub.";

#[test]
fn clinic_names_alone_are_not_medical() {
    for n in [
        "clinic-system-erd.png",
        "er-diagram-clinic.png",
        "Clinic notes.pdf",
        "hospital_project.pdf",
        "doctor-dashboard.png",
        "patient-flow.png",
    ] {
        let mut f = file(n);
        f.content = Some(Content {
            text_hits: Some(text_hits("")),
            vision: Some(VisionResult::default()),
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&f), Sensitivity::No, "{n}");
    }
}

#[test]
fn a_clinic_project_is_not_medical() {
    assert_eq!(
        verdict(&image("clinic-system-erd.png", ERD_TEXT, 0)),
        Sensitivity::No
    );
    assert_eq!(
        verdict(&image("er-diagram-clinic.png", UML_TEXT, 0)),
        Sensitivity::No
    );
    assert_eq!(
        verdict_of("Submitted- ICMI 2025- Final Paper- Clinic.pdf", &paper()).0,
        Sensitivity::No
    );
    assert_eq!(
        verdict_of("Google Agentic AI Hackathon.pdf", HACKATHON).0,
        Sensitivity::No
    );
    // Words of the trade in plain prose: no record, no protection.
    assert_eq!(
        verdict_of(
            "notes.pdf",
            "The doctor at the clinic told the patient the hospital is open."
        )
        .0,
        Sensitivity::No
    );
}

#[test]
fn field_names_in_diagrams_are_not_secrets() {
    for (n, t) in [
        ("users-schema.png", "users\nuser_id PK\nemail VARCHAR\npassword_hash VARCHAR\napi_key VARCHAR\ncreated_at TIMESTAMP"),
        ("architecture.png", "Client -> API Gateway -> Auth Service\naccess_token refresh_token\nsecret_key stored in vault\nuser_id session_id"),
        ("class-diagram.png", UML_TEXT),
        ("er.png", ERD_TEXT),
    ] {
        assert_eq!(verdict(&image(n, t, 0)), Sensitivity::No, "{n}");
    }
    // A diagram named as one: its recognised "password" is a field name.
    assert_eq!(
        verdict(&image(
            "login ER diagram.png",
            "User\nName\nEmail\nPassword\nRole",
            0
        )),
        Sensitivity::No
    );
}

#[test]
fn a_lecture_recording_pdf_is_not_personal_media() {
    let n = "1  Lct 1 CS &  DA_Introduction of RDBMS Recording (2)_compressed.pdf";
    // Video frames saved as pages: slide text and the lecturer's face.
    let f = scanned_pdf(
        n,
        "Introduction to RDBMS\nA relation is a table of rows and columns\nKeys and constraints",
        1,
    );
    assert_eq!(verdict(&f), Sensitivity::No);
    // Its name alone says nothing either.
    let mut g = file(n);
    g.content = Some(Content {
        text_hits: Some(text_hits("Relational algebra")),
        readable: true,
        ..Content::default()
    });
    assert_eq!(verdict(&g), Sensitivity::No);
    for n in [
        "Recording 3.pdf",
        "Meeting Recording notes.docx",
        "Lecture recording.pptx",
    ] {
        let mut h = file(n);
        h.content = Some(Content {
            text_hits: Some(text_hits("slides")),
            readable: true,
            ..Content::default()
        });
        assert_eq!(verdict(&h), Sensitivity::No, "{n}");
    }
}

#[test]
fn real_records_stay_protected() {
    let medical = Sensitivity::Sensitive(Medical);
    for (n, t) in [
        (
            "report.pdf",
            "City Diagnostics\nPatient Name: Anil Kumar  Age/Sex: 34/M\nTest: Haemoglobin 13.5 g/dL \
             Reference Range 13.0-17.0\nDiagnosis: iron deficiency",
        ),
        ("scan.pdf", "DISCHARGE SUMMARY\nAdmitted 02/03/2024, discharged 06/03/2024"),
        ("a.pdf", "Prescription\nTab. Paracetamol 500 mg 1-0-1 for 5 days\nDr. Mehta"),
        ("b.pdf", "Lab Report\nFasting glucose 92 mg/dL"),
        ("c.pdf", "Name of patient: S. Rao\nDiagnosis: type 2 diabetes"),
    ] {
        assert_eq!(verdict_of(n, t).0, medical, "{n}");
    }
    assert_eq!(verdict_of("Prescription March.pdf", "hello").0, medical);
    // Secrets.
    let creds = Sensitivity::Sensitive(Credentials);
    assert_eq!(
        verdict_of(
            "github-recovery-codes.txt",
            "Recovery codes\n1a2b3-c4d5e\n6f7g8-h9i0j"
        )
        .0,
        creds
    );
    assert_eq!(
        verdict_of("codes.txt", "Backup codes\n1234 5678\n9012 3456").0,
        creds
    );
    assert_eq!(
        verdict_of("key.txt", "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n-----END PRIVATE KEY-----").0,
        creds
    );
    assert_eq!(verdict_of(".env", "DB_HOST=localhost").0, creds);
    // A config with real-looking secrets, even among snake_case names.
    assert_eq!(
        verdict_of(
            "settings.txt",
            "db_host=localhost\ndb_user=admin\nAPI_KEY=sk_live_4f9a8b7c6d5e4f3a2b1c\nDB_PASSWORD=Xk29vLq81mZr"
        )
        .0,
        creds
    );
    assert_eq!(
        verdict_of(
            "export.csv",
            "login_uri,login_username,login_password\nhttps://a.example,anil,hunter2\n"
        )
        .0,
        creds
    );
    // A screenshot of a login form with a filled password field: kept.
    assert!(verdict(&image(
        "Screenshot 2026-11-01 at 10.00.00.png",
        "Sign in\nEmail anil@example.com\nPassword ••••••••",
        0
    ))
    .protected()
    .is_some());
    // Personal media.
    let mut memo = file("New Recording 3.m4a");
    memo.content = Some(Content {
        readable: true,
        ..Content::default()
    });
    assert_eq!(verdict(&memo), Sensitivity::Maybe(PersonalMedia));
    let mut video = file("IMG_4021.MOV");
    video.meta.camera_make = Some("Apple".into());
    video.content = Some(Content {
        readable: true,
        ..Content::default()
    });
    assert_eq!(verdict(&video), Sensitivity::Maybe(PersonalMedia));
    let mut wa = file("AUD-20240102-WA0003.opus");
    wa.content = Some(Content {
        readable: true,
        ..Content::default()
    });
    assert_eq!(verdict(&wa), Sensitivity::Maybe(PersonalMedia));
    // A face in a real photo still counts.
    assert_eq!(
        verdict(&image("family.jpg", "", 2)),
        Sensitivity::Maybe(PersonalMedia)
    );
    // An identity number in a diagram is still a number.
    assert!(verdict(&image(
        "er.png",
        &format!("{ERD_TEXT}\nCard 4111 1111 1111 1111"),
        0
    ))
    .protected()
    .is_some());
}
