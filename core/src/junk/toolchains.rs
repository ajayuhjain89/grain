//! Each version manager's default, for `toolchain_not_default` (spec §3.1).
//!
//! - **nvm:** `~/.nvm/alias/default`. A version (`v25.6.0`, `25`, `25.6`)
//!   resolves to the newest installed version it is a prefix of; `node` and
//!   `stable` to the newest installed version; another alias (`lts/*`,
//!   `lts/iron`, a user alias) through its file in `~/.nvm/alias`, and
//!   `lts/*` with no such file to the newest installed even-numbered (LTS)
//!   major.
//! - **rustup:** `default_toolchain` in `~/.rustup/settings.toml`; a short
//!   name (`stable`) resolves to the one installed `stable-<host>` folder.
//! - **pyenv:** the first line of `~/.pyenv/version`, exact or as a prefix
//!   (`3.12` → the newest installed `3.12.x`).
//!
//! The value is the default's folder name in the tool's versions folder, or
//! `system` (nvm and pyenv) when the default is the system's own install, so
//! every managed version is not the default. A default that can't be read,
//! or that names nothing installed, leaves the tool out of the map, and then
//! its matcher matches nothing: never guess which version is in use.

use crate::rules::Toolchain;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Alias files followed before giving up (a loop or a long chain).
const MAX_ALIAS_DEPTH: usize = 8;

/// Where `tool` keeps its version folders, below `home`.
pub fn versions_dir(home: &str, tool: Toolchain) -> PathBuf {
    let rel = match tool {
        Toolchain::Nvm => ".nvm/versions/node",
        Toolchain::Rustup => ".rustup/toolchains",
        Toolchain::Pyenv => ".pyenv/versions",
    };
    Path::new(home).join(rel)
}

/// The default of every tool whose default can be read; see the module docs.
pub fn read_defaults(home: &str) -> HashMap<Toolchain, String> {
    let mut out = HashMap::new();
    for (tool, value) in [
        (Toolchain::Nvm, nvm_default(home)),
        (Toolchain::Rustup, rustup_default(home)),
        (Toolchain::Pyenv, pyenv_default(home)),
    ] {
        if let Some(v) = value {
            out.insert(tool, v);
        }
    }
    out
}

/// The folder names in `dir`, sorted.
fn installed(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// The first non-empty line of `path`, trimmed.
fn first_line(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

/// The numeric parts of a version (`v25.6.0` → `[25, 6, 0]`), `None` when it
/// isn't one.
fn version_parts(s: &str) -> Option<Vec<u64>> {
    let s = s.strip_prefix('v').unwrap_or(s);
    s.split('.').map(|p| p.parse().ok()).collect()
}

/// The newest of `names` (by version) that `pred` accepts.
fn newest(names: &[String], pred: impl Fn(&[u64]) -> bool) -> Option<&String> {
    names
        .iter()
        .filter_map(|n| version_parts(n).map(|v| (v, n)))
        .filter(|(v, _)| pred(v))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, n)| n)
}

/// The installed name equal to `want`, else the newest installed version
/// that `want` (a version) is a prefix of: `25` and `25.6` both name
/// `v25.6.0`.
fn by_version(names: &[String], want: &str) -> Option<String> {
    if let Some(n) = names.iter().find(|n| *n == want) {
        return Some(n.clone());
    }
    let prefix = version_parts(want)?;
    newest(names, |v| {
        v.len() >= prefix.len() && v[..prefix.len()] == prefix[..]
    })
    .cloned()
}

fn nvm_default(home: &str) -> Option<String> {
    let alias_dir = Path::new(home).join(".nvm/alias");
    let names = installed(&versions_dir(home, Toolchain::Nvm));
    let mut value = first_line(&alias_dir.join("default"))?;
    for _ in 0..MAX_ALIAS_DEPTH {
        match value.as_str() {
            "system" => return Some(value),
            "node" | "stable" => return newest(&names, |_| true).cloned(),
            v if v.starts_with('v') || v.starts_with(|c: char| c.is_ascii_digit()) => {
                return by_version(&names, v);
            }
            _ => {}
        }
        // Another alias: follow its file. An alias name never climbs out of
        // the alias folder.
        if value.contains("..") {
            return None;
        }
        match first_line(&alias_dir.join(&value)) {
            Some(next) => value = next,
            None if value == "lts/*" => {
                return newest(&names, |v| v.first().is_some_and(|m| m % 2 == 0 && *m >= 4))
                    .cloned();
            }
            None => return None,
        }
    }
    None
}

fn rustup_default(home: &str) -> Option<String> {
    let text = fs::read_to_string(Path::new(home).join(".rustup/settings.toml")).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    let want = table.get("default_toolchain")?.as_str()?.trim();
    if want.is_empty() {
        return None;
    }
    let names = installed(&versions_dir(home, Toolchain::Rustup));
    if let Some(n) = names.iter().find(|n| *n == want) {
        return Some(n.clone());
    }
    // `stable` is `stable-<host triple>` on disk; only one may fit.
    let prefix = format!("{want}-");
    let mut fits = names.iter().filter(|n| n.starts_with(&prefix));
    match (fits.next(), fits.next()) {
        (Some(n), None) => Some(n.clone()),
        _ => None,
    }
}

fn pyenv_default(home: &str) -> Option<String> {
    let line = first_line(&Path::new(home).join(".pyenv/version"))?;
    // A line may list several versions; the first one is the default.
    let want = line.split_whitespace().next()?;
    if want == "system" {
        return Some(want.to_string());
    }
    by_version(&installed(&versions_dir(home, Toolchain::Pyenv)), want)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home_with(dirs: &[&str], files: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for d in dirs {
            fs::create_dir_all(tmp.path().join(d)).unwrap();
        }
        for (f, text) in files {
            let p = tmp.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        tmp
    }

    fn nvm(alias: &[(&str, &str)]) -> Option<String> {
        let files: Vec<(String, &str)> = alias
            .iter()
            .map(|(n, t)| (format!(".nvm/alias/{n}"), *t))
            .collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (n.as_str(), *t)).collect();
        let home = home_with(
            &[
                ".nvm/versions/node/v20.11.1",
                ".nvm/versions/node/v23.7.0",
                ".nvm/versions/node/v24.13.0",
                ".nvm/versions/node/v25.6.0",
            ],
            &files,
        );
        read_defaults(home.path().to_str().unwrap()).remove(&Toolchain::Nvm)
    }

    #[test]
    fn nvm_aliases_resolve_to_an_installed_version() {
        assert_eq!(
            nvm(&[("default", "v24.13.0\n")]).as_deref(),
            Some("v24.13.0")
        );
        assert_eq!(nvm(&[("default", "23")]).as_deref(), Some("v23.7.0"));
        assert_eq!(nvm(&[("default", "node")]).as_deref(), Some("v25.6.0"));
        assert_eq!(nvm(&[("default", "stable")]).as_deref(), Some("v25.6.0"));
        assert_eq!(nvm(&[("default", "system")]).as_deref(), Some("system"));
        // lts/* through nvm's alias files, and without them.
        assert_eq!(
            nvm(&[
                ("default", "lts/*"),
                ("lts/*", "lts/iron"),
                ("lts/iron", "v20.11.1")
            ])
            .as_deref(),
            Some("v20.11.1")
        );
        assert_eq!(nvm(&[("default", "lts/*")]).as_deref(), Some("v24.13.0"));
        // Nothing installed fits, an unknown alias, no file, a loop: unknown.
        assert_eq!(nvm(&[("default", "v18")]), None);
        assert_eq!(nvm(&[("default", "work")]), None);
        assert_eq!(nvm(&[]), None);
        assert_eq!(nvm(&[("default", "a"), ("a", "b"), ("b", "a")]), None);
        assert_eq!(nvm(&[("default", "../../etc")]), None);
    }

    #[test]
    fn rustup_and_pyenv_defaults() {
        let home = home_with(
            &[
                ".rustup/toolchains/stable-aarch64-apple-darwin",
                ".rustup/toolchains/nightly-aarch64-apple-darwin",
                ".pyenv/versions/3.11.9",
                ".pyenv/versions/3.12.4",
                ".pyenv/versions/3.12.10",
            ],
            &[
                (
                    ".rustup/settings.toml",
                    "version = \"12\"\ndefault_toolchain = \"stable\"\n",
                ),
                (".pyenv/version", "3.12\n3.11.9\n"),
            ],
        );
        let d = read_defaults(home.path().to_str().unwrap());
        assert_eq!(d[&Toolchain::Rustup], "stable-aarch64-apple-darwin");
        assert_eq!(d[&Toolchain::Pyenv], "3.12.10");
        assert!(!d.contains_key(&Toolchain::Nvm));
    }
}
