//! Grain's own files and the Data volume snapshot, shared by the CLI and the
//! app (through the FFI): where they live, and saving and loading the
//! snapshot the same way, `sudo` included.
//!
//! Everything lives in `<home>/Library/Application Support/Grain`, where the
//! home is the one classification uses ([`classify`]'s `$HOME`, or under
//! `sudo` the home of `SUDO_USER`), so a `sudo grain` reads the user's own
//! snapshot rather than root's. [`SUPPORT_DIR_ENV`] moves the folder (the
//! CLI's tests use it).

use crate::accounting::Container;
use crate::classify::{self, RULES_VERSION};
use crate::index::{snapshot, Index};
use crate::{safety, GrainError, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Grain's folder: `<home>/Library/Application Support/Grain`.
///
/// `Err(NotFound("home directory"))` when there is no home, or it is not an
/// absolute path (the folder would be relative to the current directory).
/// Nothing is created.
pub fn app_support_dir() -> Result<PathBuf> {
    if let Some(dir) = support_override() {
        return Ok(dir);
    }
    app_support_dir_in(classify::home_from_env().as_deref())
}

/// The environment variable that puts Grain's folder somewhere else (an
/// absolute path): the CLI's tests point it at a temp folder, so they never
/// read or write the developer's own overrides, rules, snapshot or history.
pub const SUPPORT_DIR_ENV: &str = "GRAIN_SUPPORT_DIR";

/// [`SUPPORT_DIR_ENV`] when it is set to an absolute path.
fn support_override() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(SUPPORT_DIR_ENV)?);
    dir.is_absolute().then_some(dir)
}

/// Where the snapshot of the Data volume in `c` lives:
/// [`app_support_dir`]`/snapshots/<data volume uuid>.bin`.
///
/// `Err(NotFound("Data volume"))` when `c` has no Data volume, checked
/// before the home. Characters of the uuid other than ASCII letters, digits,
/// `-` and `_` become `_`, so the name cannot point outside `snapshots`.
pub fn snapshot_file(c: &Container) -> Result<PathBuf> {
    if let Some(dir) = support_override() {
        return Ok(dir.join("snapshots").join(snapshot_name(c)?));
    }
    snapshot_file_in(c, classify::home_from_env().as_deref())
}

/// Where the history store of container `c` lives:
/// [`app_support_dir`]`/history-<container uuid>.v1.log`, the uuid being the
/// Data volume's, made safe for a file name like [`snapshot_file`]'s.
///
/// `Err(NotFound("Data volume"))` when `c` has no Data volume.
pub fn history_store_file(c: &Container) -> Result<PathBuf> {
    let name = snapshot_name(c)?;
    let uuid = name.strip_suffix(".bin").unwrap_or(&name);
    let file = format!("history-{uuid}.v1.log");
    if let Some(dir) = support_override() {
        return Ok(dir.join(file));
    }
    Ok(app_support_dir()?.join(file))
}

/// Where the action log lives: [`app_support_dir`]`/history.jsonl`.
pub fn history_file() -> Result<PathBuf> {
    if let Some(dir) = support_override() {
        return Ok(dir.join("history.jsonl"));
    }
    history_file_in(classify::home_from_env().as_deref())
}

fn app_support_dir_in(home: Option<&str>) -> Result<PathBuf> {
    match classify::normalize_home(home) {
        Some(h) if Path::new(h).is_absolute() => {
            Ok(Path::new(h).join("Library/Application Support/Grain"))
        }
        _ => Err(GrainError::NotFound(PathBuf::from("home directory"))),
    }
}

fn snapshot_file_in(c: &Container, home: Option<&str>) -> Result<PathBuf> {
    // The Data volume is checked before the home.
    let name = snapshot_name(c)?;
    let mut path = app_support_dir_in(home)?;
    path.push("snapshots");
    path.push(name);
    Ok(path)
}

/// [`snapshot_file`] under another Grain folder `dir` (the app's own data
/// folder in tests): `dir/snapshots/<data volume uuid>.bin`, with the same
/// errors and the same uuid rule.
pub fn snapshot_file_under(c: &Container, dir: &Path) -> Result<PathBuf> {
    Ok(dir.join("snapshots").join(snapshot_name(c)?))
}

/// `<data volume uuid>.bin`, the uuid made safe for a file name.
fn snapshot_name(c: &Container) -> Result<String> {
    let data = c
        .data_volume()
        .ok_or_else(|| GrainError::NotFound(PathBuf::from("Data volume")))?;
    let name: String = data
        .uuid
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Ok(format!("{name}.bin"))
}

fn history_file_in(home: Option<&str>) -> Result<PathBuf> {
    Ok(app_support_dir_in(home)?.join("history.jsonl"))
}

/// What [`save_snapshot`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    /// Running as root under `sudo` (see [`classify::sudo_user`]): nothing
    /// was written, since the file would be owned by root inside `user`'s
    /// Library, where `user`'s own Grain couldn't replace it.
    SkippedUnderSudo {
        user: String,
    },
}

/// Save a whole-volume `index` and the FSEvents id from just before its scan
/// to `path` with [`snapshot::save`], unless this process runs under `sudo`.
pub fn save_snapshot(index: &Index, fsevents_id: u64, path: &Path) -> Result<SaveOutcome> {
    save_snapshot_as(index, fsevents_id, path, classify::sudo_user())
}

fn save_snapshot_as(
    index: &Index,
    fsevents_id: u64,
    path: &Path,
    sudo_user: Option<String>,
) -> Result<SaveOutcome> {
    if let Some(user) = sudo_user {
        return Ok(SaveOutcome::SkippedUnderSudo { user });
    }
    snapshot::save(index, fsevents_id, path)?;
    Ok(SaveOutcome::Saved)
}

/// A snapshot as [`load_classified`] returns it.
#[derive(Debug)]
pub struct LoadedVolume {
    /// Classified and with safety levels.
    pub index: Index,
    /// The FSEvents id from just before the scan.
    pub fsevents_id: u64,
    /// How long ago the file was written (its mtime); `None` when unknown or
    /// in the future.
    pub age: Option<Duration>,
    /// Whether [`classify::apply`] ran again on load: the snapshot was saved
    /// with other rules, or never classified.
    pub reclassified: bool,
}

/// Load the snapshot at `path` ([`snapshot::load_with_meta`], so its errors)
/// ready to show: an index saved with the current [`RULES_VERSION`] keeps
/// its classification as saved; one saved with other rules, or never
/// classified (its root has category 0), gets [`classify::apply`] again
/// (about 1 s at 2.5M nodes), so a snapshot from an older binary never shows
/// stale categories. [`safety::apply`] always runs again: levels depend on
/// the running app and the home, which differ between the process that
/// saved (the CLI, say) and this one. A snapshot from before bundle infos
/// (format 2) gets its bundles' Info.plists read now
/// ([`crate::scan::bundles`], a few hundred small files), as a scan would
/// have.
pub fn load_classified(path: &Path) -> Result<LoadedVolume> {
    let snap = snapshot::load_with_meta(path)?;
    let mut index = snap.index;
    if !snap.has_bundles {
        crate::scan::bundles::read_bundle_infos(&mut index);
    }
    let reclassified =
        snap.rules_version != RULES_VERSION || index.builtin_category(index.root()) == 0;
    if reclassified {
        classify::apply(&mut index);
    }
    safety::apply(&mut index);
    let age = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok());
    Ok(LoadedVolume {
        index,
        fsevents_id: snap.fsevents_id,
        age,
        reclassified,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounting::Volume;
    use crate::scan::{scan, CancelToken, NoProgress, ScanOptions};
    use crate::testkit::Fixture;
    use std::time::SystemTime;

    /// A scan of a small tree, not classified: every node has category 0.
    fn unclassified_fixture() -> Index {
        let mut f = Fixture::new();
        f.file("a/big.bin", 100_000)
            .file("a/b/small.txt", 10)
            .dir("empty");
        scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index
    }

    fn not_found(r: Result<PathBuf>, what: &str) -> bool {
        matches!(r, Err(GrainError::NotFound(p)) if p == Path::new(what))
    }

    #[test]
    fn app_support_dir_needs_an_absolute_home() {
        assert!(not_found(app_support_dir_in(None), "home directory"));
        assert!(not_found(app_support_dir_in(Some("")), "home directory"));
        assert!(not_found(app_support_dir_in(Some("rel")), "home directory"));
        assert!(not_found(
            app_support_dir_in(Some("rel/me")),
            "home directory"
        ));
        assert_eq!(
            app_support_dir_in(Some("/Users/me")).unwrap(),
            Path::new("/Users/me/Library/Application Support/Grain")
        );
        assert_eq!(
            app_support_dir_in(Some("/Users/me/")).unwrap(),
            Path::new("/Users/me/Library/Application Support/Grain")
        );
        assert_eq!(
            history_file_in(Some("/Users/me")).unwrap(),
            Path::new("/Users/me/Library/Application Support/Grain/history.jsonl")
        );
        assert!(not_found(history_file_in(None), "home directory"));
    }

    #[test]
    fn app_support_dir_uses_the_sudo_users_home() {
        let lookup = |u: &str| (u == "me").then(|| "/Users/me".to_owned());
        let root_home = Some("/var/root".to_owned());
        let home = classify::select_home(Some("me".into()), root_home.clone(), lookup);
        assert_eq!(
            app_support_dir_in(home.as_deref()).unwrap(),
            Path::new("/Users/me/Library/Application Support/Grain")
        );
        // An unknown sudo user has no home: never root's.
        let home = classify::select_home(Some("ghost".into()), root_home.clone(), lookup);
        assert!(not_found(
            app_support_dir_in(home.as_deref()),
            "home directory"
        ));
        // Without sudo, `$HOME` as it is.
        let home = classify::select_home(None, root_home, lookup);
        assert_eq!(
            app_support_dir_in(home.as_deref()).unwrap(),
            Path::new("/var/root/Library/Application Support/Grain")
        );
    }

    #[test]
    fn snapshot_file_is_under_application_support() {
        let volume = |uuid: &str, role: &str| Volume {
            name: "Data".into(),
            uuid: uuid.into(),
            roles: vec![role.into()],
            in_use: 0,
        };
        let mut c = Container {
            volumes: vec![volume("ABCD-1234", "Data")],
            ..Container::default()
        };
        assert_eq!(
            snapshot_file_in(&c, Some("/Users/me")).unwrap(),
            Path::new("/Users/me/Library/Application Support/Grain/snapshots/ABCD-1234.bin")
        );
        assert!(not_found(snapshot_file_in(&c, None), "home directory"));
        // A uuid cannot escape the snapshots directory.
        c.volumes = vec![volume("../../etc/passwd", "Data")];
        assert_eq!(
            snapshot_file_in(&c, Some("/Users/me")).unwrap(),
            Path::new("/Users/me/Library/Application Support/Grain/snapshots/______etc_passwd.bin")
        );
        // No Data volume, home or not.
        c.volumes = vec![volume("SYS", "System")];
        assert!(not_found(
            snapshot_file_in(&c, Some("/Users/me")),
            "Data volume"
        ));
        assert!(not_found(snapshot_file_in(&c, None), "Data volume"));
        assert!(snapshot_file_under(&c, Path::new("/tmp/g")).is_err());
        c.volumes = vec![volume("../x", "Data")];
        assert_eq!(
            snapshot_file_under(&c, Path::new("/tmp/g")).unwrap(),
            Path::new("/tmp/g/snapshots/___x.bin")
        );
    }

    #[test]
    fn save_under_sudo_is_skipped() {
        let idx = unclassified_fixture();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("snapshots/v.bin");
        let outcome = save_snapshot_as(&idx, 7, &path, Some("me".into())).unwrap();
        assert_eq!(outcome, SaveOutcome::SkippedUnderSudo { user: "me".into() });
        // Nothing written, not even the directory.
        assert!(!path.parent().unwrap().exists());

        assert_eq!(
            save_snapshot_as(&idx, 7, &path, None).unwrap(),
            SaveOutcome::Saved
        );
        assert_eq!(snapshot::load(&path).unwrap().1, 7);
    }

    /// Every node's (category, group, part, safety).
    fn facts(x: &Index) -> Vec<(u8, u8, u8, u8)> {
        x.ids()
            .map(|i| {
                let n = x.node(i);
                (n.category, n.group, n.part, n.safety)
            })
            .collect()
    }

    #[test]
    fn load_classified_derives_safety_for_this_process() {
        let mut idx = unclassified_fixture();
        classify::apply(&mut idx);
        safety::apply(&mut idx);
        let expected = facts(&idx);
        // Levels as another process saved them: that process's running app
        // was `a/big.bin`, so it marked the file and its folders Protected.
        let big = idx.find(&idx.root_path().join("a/big.bin")).unwrap();
        for id in idx.lineage(big) {
            idx.node_mut(id).safety = safety::Safety::Protected as u8;
        }
        assert_ne!(facts(&idx), expected);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v.bin");
        snapshot::save(&idx, 5, &path).unwrap();

        let loaded = load_classified(&path).unwrap();
        // Same rules, so classify did not run; the levels are this process's.
        assert!(!loaded.reclassified);
        assert_eq!(facts(&loaded.index), expected);
    }

    /// A snapshot from before bundle infos (format 2) loads: its bundles'
    /// Info.plists are read on load, and every node's category, group, part
    /// and safety are those of a fresh scan (bundle infos change no level).
    #[test]
    fn load_classified_reads_bundle_infos_of_a_format_2_snapshot() {
        let mut f = Fixture::new();
        f.file("Applications/Claude.app/Contents/MacOS/Claude", 10_000)
            .file("a/big.bin", 100_000);
        std::fs::write(
            f.root().join("Applications/Claude.app/Contents/Info.plist"),
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>"#,
                "<key>CFBundleIdentifier</key><string>com.anthropic.claudefordesktop</string>",
                "<key>CFBundleName</key><string>Claude</string></dict></plist>"
            ),
        )
        .unwrap();
        let mut fresh = scan(
            &ScanOptions::new(f.root()),
            &NoProgress,
            &CancelToken::new(),
        )
        .unwrap()
        .index;
        classify::apply(&mut fresh);
        safety::apply(&mut fresh);
        let app = fresh
            .find(&fresh.root_path().join("Applications/Claude.app"))
            .unwrap();
        assert!(fresh.bundle(app).is_some());

        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v2.bin");
        snapshot::save_format_2(&fresh, 4, RULES_VERSION, &path);
        assert_eq!(
            snapshot::load_with_meta(&path)
                .unwrap()
                .index
                .bundles()
                .count(),
            0
        );
        let loaded = load_classified(&path).unwrap();
        assert_eq!(loaded.fsevents_id, 4);
        assert_eq!(
            loaded.index.bundle(app).map(|b| b.id.as_str()),
            Some("com.anthropic.claudefordesktop")
        );
        assert_eq!(facts(&loaded.index), facts(&fresh));
    }

    #[test]
    fn load_classified_classifies_a_never_classified_snapshot() {
        // Stamped with the current rules, but saved before classify ran.
        let idx = unclassified_fixture();
        assert_eq!(idx.node(idx.root()).category, 0);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("raw.bin");
        snapshot::save(&idx, 13, &path).unwrap();
        assert_eq!(
            snapshot::load_with_meta(&path).unwrap().rules_version,
            RULES_VERSION
        );

        let loaded = load_classified(&path).unwrap();

        assert!(loaded.reclassified);
        let mut expected = idx;
        classify::apply(&mut expected);
        safety::apply(&mut expected);
        assert_eq!(facts(&loaded.index), facts(&expected));
    }

    #[test]
    fn load_classified_reapplies_only_on_rules_change() {
        let idx = unclassified_fixture();
        let tmp = tempfile::tempdir().unwrap();

        // Saved classified with the current rules: classification as saved.
        let mut classified = unclassified_fixture();
        classify::apply(&mut classified);
        safety::apply(&mut classified);
        // A category only this snapshot has: kept, since classify doesn't run.
        let big = classified
            .find(&classified.root_path().join("a/big.bin"))
            .unwrap();
        let marked = classify::Category::Messages as u8;
        assert_ne!(classified.node(big).category, marked);
        classified.node_mut(big).category = marked;
        let current = tmp.path().join("current.bin");
        snapshot::save(&classified, 11, &current).unwrap();
        let two_h_ago = SystemTime::now() - Duration::from_secs(7200);
        std::fs::File::options()
            .write(true)
            .open(&current)
            .and_then(|f| f.set_modified(two_h_ago))
            .unwrap();
        let loaded = load_classified(&current).unwrap();
        assert!(!loaded.reclassified);
        assert_eq!(loaded.fsevents_id, 11);
        assert_eq!(loaded.index.len(), idx.len());
        assert_eq!(loaded.index.node(big).category, marked);
        let age = loaded.age.expect("age from the mtime");
        assert!(
            (Duration::from_secs(7190)..Duration::from_secs(7300)).contains(&age),
            "{age:?}"
        );

        // Saved with other rules: classified and safety-levelled again.
        let old = tmp.path().join("old.bin");
        snapshot::save_with_rules_version(&idx, 12, &old, 0).unwrap();
        assert_eq!(snapshot::load_with_meta(&old).unwrap().rules_version, 0);
        let loaded = load_classified(&old).unwrap();
        assert!(loaded.reclassified);
        assert_eq!(loaded.fsevents_id, 12);
        assert!(loaded
            .index
            .ids()
            .all(|i| loaded.index.node(i).category != 0));
        let mut expected = idx;
        classify::apply(&mut expected);
        safety::apply(&mut expected);
        assert_eq!(facts(&loaded.index), facts(&expected));

        // A missing file is NotFound, as from `snapshot::load`.
        assert!(matches!(
            load_classified(&tmp.path().join("none.bin")),
            Err(GrainError::NotFound(_))
        ));
    }
}
