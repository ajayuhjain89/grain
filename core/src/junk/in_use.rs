//! Signs that an app is in use whatever Spotlight says (final review I2): it
//! is running now, it starts at login, or it lives in the menu bar or the
//! background. Such an app is never an unused-app candidate.
//!
//! - **Running:** the app passes the running apps' bundle paths
//!   ([`AppsInUse::with_running`]); the CLI reads them from `ps`
//!   ([`running_app_paths`]). A helper running inside an app counts for the
//!   app (the outermost `.app` of its path).
//! - **Login items:** launchd jobs in `~/Library/LaunchAgents`,
//!   `/Library/LaunchAgents` and `/Library/LaunchDaemons` whose program is
//!   inside an app, or which name the app's bundle id
//!   (`AssociatedBundleIdentifiers`); and any app with a login helper of its
//!   own (`Contents/Library/LoginItems`), which Grain can't tell is on.
//! - **Menu-bar and background apps:** `LSUIElement` or `LSBackgroundOnly`
//!   in the app's `Info.plist`. Such an app runs without being "opened", so
//!   Spotlight's last-used date says nothing about it.
//!
//! Every read is best effort: what can't be read adds no sign.

use crate::index::{Index, NodeId};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub struct AppsInUse {
    /// Display paths of the outermost `.app` bundles running now.
    running: HashSet<String>,
    /// Bundle paths a launchd job starts.
    login_paths: HashSet<String>,
    /// Bundle ids (lowercased) a launchd job names.
    login_ids: HashSet<String>,
}

/// The outermost `*.app` bundle in `path` (case-insensitive), with the
/// `/System/Volumes/Data` firmlink dropped as display paths do; `None` when
/// `path` is in no bundle.
pub fn outermost_app(path: &str) -> Option<String> {
    let path = path
        .strip_prefix("/System/Volumes/Data")
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(path);
    let mut end = 0;
    for comp in path.split('/') {
        end += comp.len();
        if comp.len() > 4 && comp.to_ascii_lowercase().ends_with(".app") {
            return Some(path[..end].to_string());
        }
        end += 1;
    }
    None
}

impl AppsInUse {
    /// Nothing known in use.
    pub fn none() -> AppsInUse {
        AppsInUse::default()
    }

    /// The login items of `home` and of this Mac, read now.
    pub fn read(home: &str) -> AppsInUse {
        let mut out = AppsInUse::default();
        for dir in [
            PathBuf::from(format!(
                "{}/Library/LaunchAgents",
                home.trim_end_matches('/')
            )),
            PathBuf::from("/Library/LaunchAgents"),
            PathBuf::from("/Library/LaunchDaemons"),
        ] {
            out.read_launchd(&dir);
        }
        out
    }

    /// These running apps' bundle (or executable) paths too.
    pub fn with_running<'a>(mut self, paths: impl IntoIterator<Item = &'a str>) -> AppsInUse {
        self.running
            .extend(paths.into_iter().filter_map(outermost_app));
        self
    }

    /// Every launchd job in `dir` (`*.plist`): the app its program is in,
    /// and the bundle ids it names.
    pub(crate) fn read_launchd(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "plist") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > 1 << 20 {
                continue;
            }
            let Ok(value) = plist::Value::from_file(&path) else {
                continue;
            };
            let Some(dict) = value.as_dictionary() else {
                continue;
            };
            let program = dict
                .get("Program")
                .and_then(plist::Value::as_string)
                .or_else(|| {
                    dict.get("ProgramArguments")
                        .and_then(plist::Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(plist::Value::as_string)
                });
            if let Some(app) = program.and_then(outermost_app) {
                self.login_paths.insert(app);
            }
            match dict.get("AssociatedBundleIdentifiers") {
                Some(plist::Value::String(id)) => {
                    self.login_ids.insert(id.to_lowercase());
                }
                Some(plist::Value::Array(ids)) => {
                    self.login_ids.extend(
                        ids.iter()
                            .filter_map(plist::Value::as_string)
                            .map(str::to_lowercase),
                    );
                }
                _ => {}
            }
        }
    }

    /// Whether the app with bundle `id` (at display path `path`) is in use
    /// (see the module docs).
    pub fn is_in_use(&self, index: &Index, id: NodeId, path: &str) -> bool {
        if self.running.contains(path) || self.login_paths.contains(path) {
            return true;
        }
        if index
            .bundle(id)
            .is_some_and(|b| !b.id.is_empty() && self.login_ids.contains(&b.id.to_lowercase()))
        {
            return true;
        }
        has_login_helper(index, id) || index.try_path(id).is_some_and(|p| runs_in_background(&p))
    }
}

/// The child of `parent` named `name`, if live.
fn child(index: &Index, parent: NodeId, name: &[u8]) -> Option<NodeId> {
    index
        .children(parent)
        .find(|&c| index.name(c) == name && index.is_live(c))
}

/// The bundle holds a login helper (`Contents/Library/LoginItems/*`).
fn has_login_helper(index: &Index, app: NodeId) -> bool {
    child(index, app, b"Contents")
        .and_then(|c| child(index, c, b"Library"))
        .and_then(|l| child(index, l, b"LoginItems"))
        .is_some_and(|items| index.children(items).next().is_some())
}

/// The bundle at `app` says it runs in the menu bar or the background:
/// `LSUIElement` or `LSBackgroundOnly` set in its `Contents/Info.plist`.
pub(crate) fn runs_in_background(app: &Path) -> bool {
    let plist = app.join("Contents/Info.plist");
    let Ok(meta) = std::fs::symlink_metadata(&plist) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 1 << 20 {
        return false;
    }
    let Ok(value) = plist::Value::from_file(&plist) else {
        return false;
    };
    let Some(dict) = value.as_dictionary() else {
        return false;
    };
    ["LSUIElement", "LSBackgroundOnly"]
        .iter()
        .any(|k| match dict.get(k) {
            Some(plist::Value::Boolean(b)) => *b,
            Some(plist::Value::String(s)) => {
                matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "yes" | "true")
            }
            Some(plist::Value::Integer(i)) => i.as_signed() == Some(1),
            _ => false,
        })
}

/// The outermost app bundle of every process running now, from
/// `/bin/ps -axo comm=` (macOS prints each executable's full path). Empty
/// when `ps` can't run.
pub fn running_app_paths() -> HashSet<String> {
    let Ok(out) = std::process::Command::new("/bin/ps")
        .args(["-axo", "comm="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return HashSet::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| outermost_app(l.trim()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outermost_app_of_a_path() {
        assert_eq!(
            outermost_app("/Applications/Foo.app/Contents/MacOS/Foo").as_deref(),
            Some("/Applications/Foo.app")
        );
        assert_eq!(
            outermost_app(
                "/Applications/Foo.app/Contents/Library/LoginItems/Helper.app/Contents/MacOS/H"
            )
            .as_deref(),
            Some("/Applications/Foo.app")
        );
        assert_eq!(
            outermost_app("/System/Volumes/Data/Applications/Bar.app").as_deref(),
            Some("/Applications/Bar.app")
        );
        assert_eq!(outermost_app("/usr/bin/login"), None);
        assert_eq!(outermost_app("/opt/.app/x"), None);
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>"#;

    #[test]
    fn menu_bar_and_background_apps_by_info_plist() {
        let dir = tempfile::tempdir().unwrap();
        let app = |name: &str, body: &str| {
            let p = dir.path().join(format!("{name}.app"));
            write(
                &p.join("Contents/Info.plist"),
                &format!("{HEAD}{body}</dict></plist>"),
            );
            p
        };
        assert!(runs_in_background(&app(
            "Rectangle",
            "<key>LSUIElement</key><true/>"
        )));
        assert!(runs_in_background(&app(
            "Amphetamine",
            "<key>LSUIElement</key><string>1</string>"
        )));
        assert!(runs_in_background(&app(
            "Daemonish",
            "<key>LSBackgroundOnly</key><true/>"
        )));
        assert!(!runs_in_background(&app(
            "Plain",
            "<key>CFBundleIdentifier</key><string>com.example.plain</string>"
        )));
        assert!(!runs_in_background(&app(
            "Off",
            "<key>LSUIElement</key><false/>"
        )));
        assert!(!runs_in_background(&dir.path().join("Missing.app")));
    }

    #[test]
    fn login_items_from_launchd_jobs() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &dir.path().join("com.example.a.plist"),
            &format!(
                "{HEAD}<key>Label</key><string>a</string><key>ProgramArguments</key>\
                 <array><string>/Applications/A.app/Contents/MacOS/A</string></array></dict></plist>"
            ),
        );
        write(
            &dir.path().join("com.example.b.plist"),
            &format!(
                "{HEAD}<key>Program</key><string>/usr/local/bin/b</string>\
                 <key>AssociatedBundleIdentifiers</key><string>com.example.B</string></dict></plist>"
            ),
        );
        write(&dir.path().join("broken.plist"), "not a plist");
        let mut in_use = AppsInUse::none();
        in_use.read_launchd(dir.path());
        assert!(in_use.login_paths.contains("/Applications/A.app"));
        assert!(in_use.login_ids.contains("com.example.b"));
        assert_eq!(in_use.login_paths.len(), 1);
    }
}
