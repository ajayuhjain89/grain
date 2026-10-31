//! Grain's own files and the Data volume snapshot, shared by the CLI and the
//! app (through the FFI): where they live, and saving and loading the
//! snapshot the same way, `sudo` included.
//!
//! Everything lives in `<home>/Library/Application Support/Grain`, where the
//! home is the one classification uses ([`classify`]'s `$HOME`, or under
//! `sudo` the home of `SUDO_USER`), so a `sudo grain` reads the user's own
//! snapshot rather than root's.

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
    app_support_dir_in(classify::home_from_env().as_deref())
}

/// Where the snapshot of the Data volume in `c` lives:
/// [`app_support_dir`]`/snapshots/<data volume uuid>.bin`.
///
/// `Err(NotFound("Data volume"))` when `c` has no Data volume, checked
/// before the home. Characters of the uuid other than ASCII letters, digits,
/// `-` and `_` become `_`, so the name cannot point outside `snapshots`.
pub fn snapshot_file(c: &Container) -> Result<PathBuf> {
    snapshot_file_in(c, classify::home_from_env().as_deref())
}

/// Where the action log lives: [`app_support_dir`]`/history.jsonl`.
pub fn history_file() -> Result<PathBuf> {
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
    let mut path = app_support_dir_in(home)?;
    path.push("snapshots");
    path.push(format!("{name}.bin"));
    Ok(path)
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
    /// Whether the snapshot was saved with other rules and so was classified
    /// and safety-levelled again on load.
    pub reclassified: bool,
}

/// Load the snapshot at `path` ([`snapshot::load_with_meta`], so its errors)
/// ready to show: an index saved with the current [`RULES_VERSION`] is used
/// as saved; one saved with other rules gets [`classify::apply`] and
/// [`safety::apply`] again (about 1 s at 2.5M nodes), so a snapshot from an
/// older binary never shows stale categories or levels.
pub fn load_classified(path: &Path) -> Result<LoadedVolume> {
    let snap = snapshot::load_with_meta(path)?;
    let mut index = snap.index;
    let reclassified = snap.rules_version != RULES_VERSION;
    if reclassified {
        classify::apply(&mut index);
        safety::apply(&mut index);
    }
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

    #[test]
    fn load_classified_reapplies_only_on_rules_change() {
        let idx = unclassified_fixture();
        let tmp = tempfile::tempdir().unwrap();

        // Saved with the current rules: loaded as it is, so still unclassified.
        let current = tmp.path().join("current.bin");
        snapshot::save(&idx, 11, &current).unwrap();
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
        assert!(loaded
            .index
            .ids()
            .all(|i| loaded.index.node(i).category == 0));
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
        let facts = |x: &Index| {
            x.ids()
                .map(|i| {
                    let n = x.node(i);
                    (n.category, n.group, n.part, n.safety)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(facts(&loaded.index), facts(&expected));

        // A missing file is NotFound, as from `snapshot::load`.
        assert!(matches!(
            load_classified(&tmp.path().join("none.bin")),
            Err(GrainError::NotFound(_))
        ));
    }
}
