//! Parsing rule packs and the load-time checks.
//!
//! A TOML syntax error, or a bad top-level key, skips the whole file. Any
//! other problem skips only the rule it's in. Every problem becomes a
//! [`LoadError`] with the file, the line (the rule's `[[rule]]` line for a rule
//! problem) and the reason.

use super::model::{
    EvidenceKind, LoadError, Matcher, Rule, RuleAction, RuleSafety, RuleSet, SmartGroup, Toolchain,
};
use crate::classify::ProjectPart;
use crate::explain::ComesBack;
use serde::Deserialize;
use std::collections::HashSet;
use std::path::Path;
use toml::{Spanned, Table, Value};

/// One pack file before checks.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPack {
    pack: String,
    #[serde(default)]
    rule: Vec<Spanned<Table>>,
}

/// The keys a rule table may have.
const RULE_KEYS: &[&str] = &[
    "id",
    "title",
    "safety",
    "explanation",
    "consequence",
    "comes_back",
    "evidence",
    "action",
    "stays",
    "match",
];

/// Load the built-in packs, then the user packs in `user_dir` (`*.toml`, in
/// name order). A missing `user_dir` is not an error. When two rules share an
/// id the first loaded wins, so a built-in rule always beats a user rule, and
/// the later one is reported.
pub fn load(builtin: &[(&str, &str)], user_dir: Option<&Path>) -> RuleSet {
    let mut set = RuleSet::default();
    let mut ids = HashSet::new();
    for (name, src) in builtin {
        load_pack(name, src, true, &mut ids, &mut set);
    }
    if let Some(dir) = user_dir {
        for (file, src) in user_files(dir, &mut set.errors) {
            load_pack(&file, &src, false, &mut ids, &mut set);
        }
    }
    set
}

/// `(full path, contents)` of every `*.toml` file in `dir`, sorted by path.
fn user_files(dir: &Path, errors: &mut Vec<LoadError>) -> Vec<(String, String)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            errors.push(LoadError {
                file: dir.display().to_string(),
                line: None,
                reason: format!("couldn't read the folder: {e}"),
            });
            return Vec::new();
        }
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml") && p.is_file())
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for p in paths {
        let file = p.display().to_string();
        match std::fs::read_to_string(&p) {
            Ok(src) => out.push((file, src)),
            Err(e) => errors.push(LoadError {
                file,
                line: None,
                reason: format!("couldn't read the file: {e}"),
            }),
        }
    }
    out
}

/// 1-based line of byte offset `at` in `src`.
fn line_of(src: &str, at: usize) -> usize {
    src.as_bytes()[..at.min(src.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

fn load_pack(file: &str, src: &str, builtin: bool, ids: &mut HashSet<String>, set: &mut RuleSet) {
    let raw: RawPack = match toml::from_str(src) {
        Ok(r) => r,
        Err(e) => {
            set.errors.push(LoadError {
                file: file.to_string(),
                line: e.span().map(|s| line_of(src, s.start)),
                reason: e.message().trim().to_string(),
            });
            return;
        }
    };
    for spanned in raw.rule {
        let line = Some(line_of(src, spanned.span().start));
        let table = spanned.into_inner();
        match parse_rule(&raw.pack, table, builtin) {
            Ok(rule) => {
                if ids.insert(rule.id.clone()) {
                    set.rules.push(rule);
                } else {
                    set.errors.push(LoadError {
                        file: file.to_string(),
                        line,
                        reason: format!(
                            "rule {:?} is already defined by an earlier pack, so this one is skipped",
                            rule.id
                        ),
                    });
                }
            }
            Err(reasons) => set
                .errors
                .extend(reasons.into_iter().map(|reason| LoadError {
                    file: file.to_string(),
                    line,
                    reason,
                })),
        }
    }
}

/// Collects a rule's problems while its fields are read.
struct Fields {
    table: Table,
    id: String,
    errors: Vec<String>,
}

impl Fields {
    fn fail(&mut self, msg: String) {
        let prefix = if self.id.is_empty() {
            "rule".to_string()
        } else {
            format!("rule {:?}", self.id)
        };
        self.errors.push(format!("{prefix}: {msg}"));
    }

    fn take(&mut self, key: &str) -> Option<Value> {
        let v = self.table.remove(key);
        if v.is_none() {
            self.fail(format!("`{key}` is required"));
        }
        v
    }

    fn string(&mut self, key: &str) -> String {
        match self.take(key) {
            Some(Value::String(s)) if !s.trim().is_empty() => s,
            Some(_) => {
                self.fail(format!("`{key}` must be a non-empty string"));
                String::new()
            }
            None => String::new(),
        }
    }
}

fn parse_rule(pack: &str, table: Table, builtin: bool) -> Result<Rule, Vec<String>> {
    let mut f = Fields {
        table,
        id: String::new(),
        errors: Vec::new(),
    };
    f.id = f.string("id");
    let unknown: Vec<String> = f
        .table
        .keys()
        .filter(|k| !RULE_KEYS.contains(&k.as_str()))
        .cloned()
        .collect();
    for k in unknown {
        f.fail(format!("unknown field `{k}`"));
    }
    let title = f.string("title");
    let explanation = f.string("explanation");
    let consequence = f.string("consequence");
    // Optional: required on built-in rules by a test, not by the loader.
    let stays = match f.table.remove("stays") {
        None => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s),
        Some(_) => {
            f.fail("`stays` must be a non-empty string (leave it out otherwise)".into());
            None
        }
    };
    let safety = match f.take("safety") {
        Some(Value::String(s)) if s == "safe" => Some(RuleSafety::Safe),
        Some(Value::String(s)) if s == "review" => Some(RuleSafety::Review),
        Some(_) => {
            f.fail("`safety` must be \"safe\" or \"review\"".into());
            None
        }
        None => None,
    };
    let comes_back = f.take("comes_back").and_then(|v| match comes_back(v) {
        Ok(c) => Some(c),
        Err(e) => {
            f.fail(e);
            None
        }
    });
    let evidence = f.take("evidence").and_then(|v| match evidence(v) {
        Ok(e) => Some(e),
        Err(e) => {
            f.fail(e);
            None
        }
    });
    let action = f.take("action").and_then(|v| match action(v) {
        Ok(a) => Some(a),
        Err(e) => {
            f.fail(e);
            None
        }
    });
    // A command rule's items come from its tool: it may leave `match` out.
    let is_command = matches!(action, Some(RuleAction::Command { .. }));
    let matchers = if is_command && !f.table.contains_key("match") {
        Some(Vec::new())
    } else {
        f.take("match").and_then(|v| match matchers(v) {
            Ok(m) => Some(m),
            Err(errs) => {
                for e in errs {
                    f.fail(e);
                }
                None
            }
        })
    };
    // `unused_days` picks installed apps (an app rule), not nodes: it can't
    // be narrowed by node matchers.
    if let Some(m) = &matchers {
        if m.len() > 1 && m.iter().any(|m| matches!(m, Matcher::UnusedDays(_))) {
            f.fail(
                "`unused_days` picks unused apps and their data; it can't be combined with other matchers"
                    .into(),
            );
        }
    }

    // A smart group (stage 3b) is code, not a pattern: built-in only, alone,
    // and always review, gone for good, to the Trash (ruling F19).
    if let Some(m) = &matchers {
        if m.iter().any(|m| matches!(m, Matcher::Smart(_))) {
            if !builtin {
                f.fail("`smart` groups are built into Grain; a user pack can't use them".into());
            }
            if m.len() > 1 {
                f.fail("`smart` can't be combined with other matchers".into());
            }
            if safety.is_some_and(|s| s != RuleSafety::Review)
                || comes_back.as_ref().is_some_and(|c| *c != ComesBack::No)
                || action.as_ref().is_some_and(|a| *a != RuleAction::Trash)
            {
                f.fail(
                    "a `smart` rule must be safety = \"review\", comes_back = \"no\" and action = \"trash\""
                        .into(),
                );
            }
        }
    }

    // The safety checks (spec §3.1): age never makes anything safe.
    if safety == Some(RuleSafety::Safe) {
        if let Some(cb) = &comes_back {
            if *cb != ComesBack::Automatically {
                f.fail(
                    "a safe rule must have comes_back = \"automatically\"; \
                     anything that costs effort to get back is at most review"
                        .into(),
                );
            }
        }
        for m in matchers.iter().flatten() {
            let name = match m {
                Matcher::OlderThanDays(_) => "older_than_days",
                Matcher::UnusedDays(_) => "unused_days",
                _ => continue,
            };
            f.fail(format!(
                "a safe rule can't use `{name}`: age never makes anything safe"
            ));
        }
    }

    match (safety, comes_back, evidence, action, matchers) {
        (Some(safety), Some(comes_back), Some(evidence), Some(action), Some(matchers))
            if f.errors.is_empty() =>
        {
            Ok(Rule {
                id: f.id,
                title,
                pack: pack.to_string(),
                safety,
                explanation,
                consequence,
                comes_back,
                evidence,
                action,
                stays,
                matchers,
            })
        }
        _ => Err(f.errors),
    }
}

fn comes_back(v: Value) -> Result<ComesBack, String> {
    const MSG: &str =
        "`comes_back` must be \"automatically\", \"no\" or { by_command = \"<command>\" }";
    match v {
        Value::String(s) if s == "automatically" => Ok(ComesBack::Automatically),
        Value::String(s) if s == "no" => Ok(ComesBack::No),
        Value::Table(t) if t.len() == 1 => match t.get("by_command") {
            Some(Value::String(cmd)) if !cmd.trim().is_empty() => {
                Ok(ComesBack::ByCommand(cmd.clone()))
            }
            _ => Err(MSG.into()),
        },
        _ => Err(MSG.into()),
    }
}

fn evidence(v: Value) -> Result<Vec<EvidenceKind>, String> {
    let Value::Array(items) = v else {
        return Err("`evidence` must be a list of signals".into());
    };
    if items.is_empty() {
        return Err("`evidence` must name at least one signal".into());
    }
    items
        .into_iter()
        .map(|item| match item.as_str() {
            Some("rule") => Ok(EvidenceKind::Rule),
            Some("spotlight") => Ok(EvidenceKind::Spotlight),
            Some("git") => Ok(EvidenceKind::Git),
            Some("tool") => Ok(EvidenceKind::Tool),
            Some("mtime") => Ok(EvidenceKind::Mtime),
            _ => Err(format!(
                "unknown evidence {item}; use rule, spotlight, git, tool or mtime"
            )),
        })
        .collect()
}

fn action(v: Value) -> Result<RuleAction, String> {
    const MSG: &str = "`action` must be \"trash\" or { command = \"<tool>\", args = [\"...\"] }";
    match v {
        Value::String(s) if s == "trash" => Ok(RuleAction::Trash),
        Value::Table(mut t) => {
            let tool = match t.remove("command") {
                Some(Value::String(s)) if !s.trim().is_empty() => s,
                _ => return Err(MSG.into()),
            };
            let args = match t.remove("args") {
                None => Vec::new(),
                Some(Value::Array(a)) => a
                    .into_iter()
                    .map(|x| match x {
                        Value::String(s) => Ok(s),
                        _ => Err(MSG.to_string()),
                    })
                    .collect::<Result<_, _>>()?,
                Some(_) => return Err(MSG.into()),
            };
            if let Some(k) = t.keys().next() {
                return Err(format!("unknown field `{k}` in `action`"));
            }
            Ok(RuleAction::Command { tool, args })
        }
        _ => Err(MSG.into()),
    }
}

/// The matcher keys, in the order matchers are listed on a [`Rule`].
const MATCHER_KEYS: &[&str] = &[
    "path_glob",
    "dir_name",
    "file_ext",
    "inside_project",
    "older_than_days",
    "unused_days",
    "project_untouched_days",
    "app_not_installed",
    "in_downloads",
    "not_macos",
    "toolchain_not_default",
    "project_part",
    "smart",
];

fn matchers(v: Value) -> Result<Vec<Matcher>, Vec<String>> {
    let Value::Table(mut t) = v else {
        return Err(vec!["`match` must be a table of matchers".into()]);
    };
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for &key in MATCHER_KEYS {
        let Some(v) = t.remove(key) else { continue };
        match matcher(key, v) {
            Ok(m) => out.push(m),
            Err(e) => errors.push(e),
        }
    }
    for k in t.keys() {
        errors.push(format!(
            "unknown matcher `{k}`; use one of {}",
            MATCHER_KEYS.join(", ")
        ));
    }
    if out.is_empty() && errors.is_empty() {
        errors.push("`match` needs at least one matcher".into());
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

fn matcher(key: &str, v: Value) -> Result<Matcher, String> {
    match key {
        "path_glob" => {
            let globs = names(key, v)?;
            for g in &globs {
                if let Err(e) = globset::Glob::new(g) {
                    return Err(format!("`path_glob` {g:?} is not a valid glob: {e}"));
                }
            }
            Ok(Matcher::PathGlob(globs))
        }
        "project_part" => match v.as_str() {
            Some("dependencies") => Ok(Matcher::ProjectPart(ProjectPart::Dependencies)),
            Some("build_output") => Ok(Matcher::ProjectPart(ProjectPart::BuildOutput)),
            _ => Err("`project_part` must be \"dependencies\" or \"build_output\"".into()),
        },
        "smart" => v
            .as_str()
            .and_then(SmartGroup::from_name)
            .map(Matcher::Smart)
            .ok_or_else(|| {
                let names: Vec<&str> = SmartGroup::ALL.iter().map(|g| g.name()).collect();
                format!("`smart` must be one of {}", names.join(", "))
            }),
        "dir_name" => names(key, v).map(Matcher::DirName),
        "file_ext" => names(key, v).map(Matcher::FileExt),
        "older_than_days" => days(key, v).map(Matcher::OlderThanDays),
        "unused_days" => days(key, v).map(Matcher::UnusedDays),
        "project_untouched_days" => days(key, v).map(Matcher::ProjectUntouchedDays),
        "toolchain_not_default" => match v.as_str() {
            Some("nvm") => Ok(Matcher::ToolchainNotDefault(Toolchain::Nvm)),
            Some("rustup") => Ok(Matcher::ToolchainNotDefault(Toolchain::Rustup)),
            Some("pyenv") => Ok(Matcher::ToolchainNotDefault(Toolchain::Pyenv)),
            _ => Err("`toolchain_not_default` must be \"nvm\", \"rustup\" or \"pyenv\"".into()),
        },
        "inside_project" | "app_not_installed" | "in_downloads" | "not_macos" => match v {
            Value::Boolean(true) => Ok(match key {
                "inside_project" => Matcher::InsideProject,
                "app_not_installed" => Matcher::AppNotInstalled,
                "not_macos" => Matcher::NotMacos,
                _ => Matcher::InDownloads,
            }),
            _ => Err(format!("`{key}` must be true (leave it out otherwise)")),
        },
        _ => Err(format!("unknown matcher `{key}`")),
    }
}

/// A string or a non-empty list of strings.
fn names(key: &str, v: Value) -> Result<Vec<String>, String> {
    let msg = || format!("`{key}` must be a string or a list of strings");
    let list = match v {
        Value::String(s) => vec![s],
        Value::Array(a) => a
            .into_iter()
            .map(|x| match x {
                Value::String(s) => Ok(s),
                _ => Err(msg()),
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(msg()),
    };
    if list.is_empty() || list.iter().any(|s| s.is_empty()) {
        return Err(msg());
    }
    Ok(list)
}

fn days(key: &str, v: Value) -> Result<u32, String> {
    match v {
        Value::Integer(n) if n > 0 => u32::try_from(n).map_err(|_| format!("`{key}` is too large")),
        _ => Err(format!("`{key}` must be a whole number of days above 0")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::*;
    use super::*;
    use crate::explain::ComesBack;

    const GOOD: &str = r#"
pack = "Xcode"

[[rule]]
id = "xcode.derived_data"
title = "Xcode DerivedData"
safety = "safe"
explanation = "Build products and indexes Xcode makes for each project."
consequence = "The next build of each project takes longer while Xcode rebuilds them."
comes_back = "automatically"
evidence = ["rule"]
action = "trash"
match = { path_glob = "~/Library/Developer/Xcode/DerivedData/*" }

[[rule]]
id = "xcode.simulators"
title = "Unavailable simulators"
safety = "review"
explanation = "Simulators whose runtime is gone."
consequence = "Their data is gone."
comes_back = "no"
evidence = ["tool"]
action = { command = "xcrun", args = ["simctl", "delete", "unavailable"] }
match = { path_glob = "~/Library/Developer/CoreSimulator/Devices/*" }
"#;

    /// A one-rule pack with `fields` as the rule body.
    fn pack(fields: &str) -> String {
        format!("pack = \"Test\"\n\n[[rule]]\nid = \"t.one\"\ntitle = \"One\"\nexplanation = \"x\"\naction = \"trash\"\n{fields}\n")
    }

    const SAFE_BODY: &str = "safety = \"safe\"\nconsequence = \"c\"\ncomes_back = \"automatically\"\nevidence = [\"rule\"]\n";

    fn builtin_only(src: &str) -> RuleSet {
        load(&[("test.toml", src)], None)
    }

    #[test]
    fn a_good_pack_loads_every_field() {
        let set = builtin_only(GOOD);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        assert_eq!(set.rules.len(), 2);
        let dd = &set.rules[0];
        assert_eq!(dd.id, "xcode.derived_data");
        assert_eq!(dd.title, "Xcode DerivedData");
        assert_eq!(dd.pack, "Xcode");
        assert_eq!(dd.safety, RuleSafety::Safe);
        assert_eq!(dd.comes_back, ComesBack::Automatically);
        assert_eq!(dd.evidence, vec![EvidenceKind::Rule]);
        assert_eq!(dd.action, RuleAction::Trash);
        assert_eq!(
            dd.matchers,
            vec![Matcher::PathGlob(vec![
                "~/Library/Developer/Xcode/DerivedData/*".into()
            ])]
        );
        let sim = &set.rules[1];
        assert_eq!(sim.safety, RuleSafety::Review);
        assert_eq!(sim.comes_back, ComesBack::No);
        assert_eq!(
            sim.action,
            RuleAction::Command {
                tool: "xcrun".into(),
                args: vec!["simctl".into(), "delete".into(), "unavailable".into()],
            }
        );
    }

    const SMART_BODY: &str = "safety = \"review\"\nconsequence = \"c\"\ncomes_back = \"no\"\nevidence = [\"spotlight\"]\n";

    #[test]
    fn smart_rules_load_only_as_builtin_review_no_trash_and_alone() {
        let good = pack(&format!(
            "{SMART_BODY}match = {{ smart = \"screenshots\" }}"
        ));
        let set = builtin_only(&good);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        let r = &set.rules[0];
        assert_eq!(r.matchers, vec![Matcher::Smart(SmartGroup::Screenshots)]);
        assert_eq!(r.smart_group(), Some(SmartGroup::Screenshots));
        assert!(r.is_smart());
        for g in SmartGroup::ALL {
            let src = pack(&format!(
                "{SMART_BODY}match = {{ smart = \"{}\" }}",
                g.name()
            ));
            assert_eq!(builtin_only(&src).rules[0].smart_group(), Some(g));
        }
        // Each wrong shape is an error and the rule is skipped.
        for body in [
            format!("{SMART_BODY}match = {{ smart = \"photos\" }}"),
            format!("{SMART_BODY}match = {{ smart = \"screenshots\", in_downloads = true }}"),
            "safety = \"safe\"\nconsequence = \"c\"\ncomes_back = \"automatically\"\nevidence = [\"spotlight\"]\nmatch = { smart = \"screenshots\" }".to_string(),
            "safety = \"review\"\nconsequence = \"c\"\ncomes_back = \"automatically\"\nevidence = [\"spotlight\"]\nmatch = { smart = \"screenshots\" }".to_string(),
        ] {
            let set = builtin_only(&pack(&body));
            assert!(set.rules.is_empty(), "{body}");
            assert!(!set.errors.is_empty(), "{body}");
        }
        let command = "pack = \"T\"\n[[rule]]\nid = \"t.c\"\ntitle = \"C\"\nexplanation = \"x\"\n\
             safety = \"review\"\nconsequence = \"c\"\ncomes_back = \"no\"\nevidence = [\"tool\"]\n\
             action = { command = \"docker\" }\nmatch = { smart = \"screenshots\" }\n";
        assert!(builtin_only(command).rules.is_empty());
        // A user pack can't use it (ruling F19).
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mine.toml"), &good).unwrap();
        let set = load(&[], Some(dir.path()));
        assert!(set.rules.is_empty());
        assert!(
            set.errors[0].reason.contains("built into Grain"),
            "{:?}",
            set.errors
        );
    }

    #[test]
    fn every_matcher_and_by_command_parse() {
        let src = pack(
            "safety = \"review\"\nconsequence = \"c\"\ncomes_back = { by_command = \"npm install\" }\n\
             evidence = [\"rule\", \"spotlight\", \"git\", \"tool\", \"mtime\"]\n\
             match = { path_glob = \"~/x/*\", dir_name = [\"node_modules\", \".venv\"], file_ext = \"dmg\", \
             inside_project = true, older_than_days = 30, project_untouched_days = 183, \
             app_not_installed = true, in_downloads = true, not_macos = true }",
        );
        let set = builtin_only(&src);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        let r = &set.rules[0];
        assert_eq!(r.comes_back, ComesBack::ByCommand("npm install".into()));
        assert_eq!(r.evidence.len(), 5);
        assert!(!EvidenceKind::Mtime.reliable());
        assert!(EvidenceKind::Spotlight.reliable());
        assert_eq!(
            r.matchers,
            vec![
                Matcher::PathGlob(vec!["~/x/*".into()]),
                Matcher::DirName(vec!["node_modules".into(), ".venv".into()]),
                Matcher::FileExt(vec!["dmg".into()]),
                Matcher::InsideProject,
                Matcher::OlderThanDays(30),
                Matcher::ProjectUntouchedDays(183),
                Matcher::AppNotInstalled,
                Matcher::InDownloads,
                Matcher::NotMacos,
            ]
        );
    }

    #[test]
    fn missing_consequence_comes_back_or_evidence_is_an_error() {
        for field in ["consequence", "comes_back", "evidence"] {
            let body: String = SAFE_BODY
                .lines()
                .filter(|l| !l.starts_with(&format!("{field} ")))
                .map(|l| format!("{l}\n"))
                .collect();
            let src = format!("{}match = {{ dir_name = \"x\" }}\n", pack(&body));
            let set = builtin_only(&src);
            assert!(set.rules.is_empty(), "{field}: rule should be skipped");
            assert_eq!(set.errors.len(), 1, "{field}: {:?}", set.errors);
            let e = &set.errors[0];
            assert!(e.reason.contains(field), "{field}: {}", e.reason);
            assert_eq!(e.file, "test.toml");
            assert_eq!(e.line, Some(3), "{field}: the rule's line");
        }
    }

    #[test]
    fn a_safe_rule_cannot_use_older_than_days_or_unused_days() {
        for m in ["older_than_days = 30", "unused_days = 183"] {
            let src = pack(&format!("{SAFE_BODY}match = {{ dir_name = \"x\", {m} }}"));
            let set = builtin_only(&src);
            assert!(set.rules.is_empty(), "{m}");
            assert!(
                set.errors
                    .iter()
                    .any(|e| e.reason.contains("age never makes anything safe")),
                "{m}: {:?}",
                set.errors
            );
        }
        // The same matchers are fine on a review rule.
        let src = pack(
            "safety = \"review\"\nconsequence = \"c\"\ncomes_back = \"no\"\nevidence = [\"mtime\"]\n\
             match = { in_downloads = true, older_than_days = 30 }",
        );
        assert!(builtin_only(&src).errors.is_empty());
    }

    #[test]
    fn a_safe_rule_must_come_back_automatically() {
        for cb in ["\"no\"", "{ by_command = \"npm install\" }"] {
            let body = SAFE_BODY.replace("\"automatically\"", cb);
            let src = pack(&format!("{body}match = {{ dir_name = \"x\" }}"));
            let set = builtin_only(&src);
            assert!(set.rules.is_empty(), "{cb}");
            assert_eq!(set.errors.len(), 1, "{cb}: {:?}", set.errors);
            assert!(set.errors[0].reason.contains("automatically"), "{cb}");
        }
    }

    #[test]
    fn project_untouched_days_is_allowed_on_a_safe_rule_that_comes_back_automatically() {
        let src = pack(&format!(
            "{SAFE_BODY}match = {{ dir_name = [\"target\", \"build\"], inside_project = true, project_untouched_days = 183 }}"
        ));
        let set = builtin_only(&src);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        assert_eq!(set.rules[0].safety, RuleSafety::Safe);
        assert!(set.rules[0]
            .matchers
            .contains(&Matcher::ProjectUntouchedDays(183)));
    }

    #[test]
    fn a_user_rule_with_a_builtin_id_is_reported_and_the_builtin_wins() {
        let dir = tempfile::tempdir().unwrap();
        let user = GOOD
            .replace("pack = \"Xcode\"", "pack = \"Mine\"")
            .replace("title = \"Xcode DerivedData\"", "title = \"Impostor\"");
        std::fs::write(dir.path().join("mine.toml"), user).unwrap();
        let set = load(&[("xcode.toml", GOOD)], Some(dir.path()));
        assert_eq!(set.rules.len(), 2);
        let dd = set
            .rules
            .iter()
            .find(|r| r.id == "xcode.derived_data")
            .unwrap();
        assert_eq!(dd.title, "Xcode DerivedData");
        assert_eq!(dd.pack, "Xcode");
        assert_eq!(set.errors.len(), 2, "{:?}", set.errors);
        for e in &set.errors {
            assert!(e.file.ends_with("mine.toml"), "{}", e.file);
            assert!(e.reason.contains("already"), "{}", e.reason);
            assert!(e.line.is_some());
        }
    }

    #[test]
    fn a_bad_user_file_is_skipped_with_its_line_and_builtins_still_load() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("broken.toml"),
            "pack = \"Broken\"\n\n[[rule\nid = \"b.one\"\n",
        )
        .unwrap();
        // Not a pack: ignored.
        std::fs::write(dir.path().join("notes.txt"), "hello").unwrap();
        let set = load(&[("xcode.toml", GOOD)], Some(dir.path()));
        assert_eq!(set.rules.len(), 2);
        assert_eq!(set.errors.len(), 1, "{:?}", set.errors);
        let e = &set.errors[0];
        assert!(e.file.ends_with("broken.toml"), "{}", e.file);
        assert_eq!(e.line, Some(3), "{}", e.reason);
    }

    #[test]
    fn a_missing_user_dir_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let set = load(&[("xcode.toml", GOOD)], Some(&dir.path().join("rules")));
        assert!(set.errors.is_empty());
        assert_eq!(set.rules.len(), 2);
    }

    #[test]
    fn unknown_matcher_is_an_error() {
        let src = pack(&format!(
            "{SAFE_BODY}match = {{ dir_name = \"x\", size_over = 10 }}"
        ));
        let set = builtin_only(&src);
        assert!(set.rules.is_empty());
        assert_eq!(set.errors.len(), 1, "{:?}", set.errors);
        assert!(set.errors[0].reason.contains("size_over"));
    }

    #[test]
    fn other_bad_rules_are_errors() {
        for (body, want) in [
            // No matcher would match everything.
            (SAFE_BODY.to_string(), "match"),
            (format!("{SAFE_BODY}match = {{}}"), "match"),
            (
                format!("{SAFE_BODY}match = {{ dir_name = \"x\" }}\nconsequense = \"typo\""),
                "consequense",
            ),
            (
                SAFE_BODY.replace("\"safe\"", "\"maybe\"") + "match = { dir_name = \"x\" }",
                "safety",
            ),
            (
                SAFE_BODY.replace("[\"rule\"]", "[\"vibes\"]") + "match = { dir_name = \"x\" }",
                "vibes",
            ),
            (
                SAFE_BODY.replace("[\"rule\"]", "[]") + "match = { dir_name = \"x\" }",
                "evidence",
            ),
            (
                format!("{SAFE_BODY}match = {{ inside_project = false }}"),
                "inside_project",
            ),
            (
                format!("{SAFE_BODY}match = {{ path_glob = \"~/a/[\" }}"),
                "path_glob",
            ),
            (
                format!("{SAFE_BODY}match = {{ older_than_days = -1 }}"),
                "older_than_days",
            ),
        ] {
            let set = builtin_only(&pack(&body));
            assert!(set.rules.is_empty(), "{want}");
            assert!(
                set.errors.iter().any(|e| e.reason.contains(want)),
                "{want}: {:?}",
                set.errors
            );
        }
    }

    #[test]
    fn a_bad_rule_does_not_skip_its_neighbours() {
        let src = format!(
            "{GOOD}\n[[rule]]\nid = \"x.bad\"\ntitle = \"Bad\"\nexplanation = \"x\"\naction = \"trash\"\nsafety = \"review\"\n"
        );
        let set = builtin_only(&src);
        assert_eq!(set.rules.len(), 2);
        assert!(!set.errors.is_empty());
    }

    #[test]
    fn toolchain_not_default_parses_and_rejects_unknown_tools() {
        for (name, tool) in [
            ("nvm", Toolchain::Nvm),
            ("rustup", Toolchain::Rustup),
            ("pyenv", Toolchain::Pyenv),
        ] {
            let src = pack(&format!(
                "safety = \"review\"\nconsequence = \"c\"\ncomes_back = {{ by_command = \"x\" }}\n\
                 evidence = [\"rule\"]\nmatch = {{ toolchain_not_default = \"{name}\" }}"
            ));
            let set = builtin_only(&src);
            assert!(set.errors.is_empty(), "{name}: {:?}", set.errors);
            assert_eq!(
                set.rules[0].matchers,
                vec![Matcher::ToolchainNotDefault(tool)]
            );
            assert_eq!(tool.name(), name);
        }
        let src = pack(&format!(
            "{SAFE_BODY}match = {{ toolchain_not_default = \"conda\" }}"
        ));
        let set = builtin_only(&src);
        assert!(set.rules.is_empty());
        assert!(set.errors[0].reason.contains("toolchain_not_default"));
    }

    #[test]
    fn specificity_counts_literal_path_components() {
        let spec = |glob: Option<&str>| {
            let m = match glob {
                Some(g) => format!("path_glob = \"{g}\""),
                None => "dir_name = \"x\"".into(),
            };
            let set = builtin_only(&pack(&format!("{SAFE_BODY}match = {{ {m} }}")));
            assert!(set.errors.is_empty(), "{:?}", set.errors);
            set.rules[0].specificity()
        };
        assert_eq!(spec(None), 0);
        assert_eq!(spec(Some("~/Library/Caches/*")), 3);
        assert_eq!(spec(Some("~/Library/Caches/ms-playwright")), 4);
        assert_eq!(spec(Some("~/.cache/*")), 2);
        assert_eq!(spec(Some("~/.cache/*/models")), 3);
        assert_eq!(spec(Some("/Library/**/*.log")), 1);
    }

    #[test]
    fn stays_is_optional_but_never_empty() {
        let with = pack(&format!(
            "{SAFE_BODY}stays = \"Homebrew itself\"\nmatch = {{ dir_name = \"x\" }}"
        ));
        let set = builtin_only(&with);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        assert_eq!(set.rules[0].stays.as_deref(), Some("Homebrew itself"));
        let without = pack(&format!("{SAFE_BODY}match = {{ dir_name = \"x\" }}"));
        assert_eq!(builtin_only(&without).rules[0].stays, None);
        for bad in ["stays = \"  \"", "stays = 3"] {
            let set = builtin_only(&pack(&format!(
                "{SAFE_BODY}{bad}\nmatch = {{ dir_name = \"x\" }}"
            )));
            assert!(set.rules.is_empty(), "{bad}");
            assert!(set.errors[0].reason.contains("stays"), "{bad}");
        }
    }

    #[test]
    fn path_glob_takes_a_list_and_each_glob_has_its_own_specificity() {
        let set = builtin_only(&pack(&format!(
            "{SAFE_BODY}match = {{ path_glob = [\"~/Library/Caches/ms-playwright\", \"~/.cache/puppeteer\"] }}"
        )));
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        let r = &set.rules[0];
        assert_eq!(
            r.matchers,
            vec![Matcher::PathGlob(vec![
                "~/Library/Caches/ms-playwright".into(),
                "~/.cache/puppeteer".into()
            ])]
        );
        assert_eq!(
            r.globs().collect::<Vec<_>>(),
            ["~/Library/Caches/ms-playwright", "~/.cache/puppeteer"]
        );
        assert_eq!(r.specificity(), 4);
        assert_eq!(glob_specificity("~/.cache/puppeteer"), 3);
        for bad in ["[]", "[\"~/a/[\"]", "[3]"] {
            let set = builtin_only(&pack(&format!(
                "{SAFE_BODY}match = {{ path_glob = {bad} }}"
            )));
            assert!(set.rules.is_empty(), "{bad}");
            assert!(set.errors[0].reason.contains("path_glob"), "{bad}");
        }
    }

    #[test]
    fn project_part_parses_dependencies_and_build_output_only() {
        for (name, part) in [
            ("dependencies", ProjectPart::Dependencies),
            ("build_output", ProjectPart::BuildOutput),
        ] {
            let set = builtin_only(&pack(&format!(
                "{SAFE_BODY}match = {{ project_part = \"{name}\" }}"
            )));
            assert!(set.errors.is_empty(), "{name}: {:?}", set.errors);
            assert_eq!(set.rules[0].matchers, vec![Matcher::ProjectPart(part)]);
        }
        for bad in ["\"source\"", "true"] {
            let set = builtin_only(&pack(&format!(
                "{SAFE_BODY}match = {{ project_part = {bad} }}"
            )));
            assert!(set.rules.is_empty(), "{bad}");
            assert!(set.errors[0].reason.contains("project_part"), "{bad}");
        }
    }

    #[test]
    fn unused_days_stands_alone_and_command_rules_may_leave_out_match() {
        let alone = pack(
            "safety = \"review\"\nconsequence = \"c\"\ncomes_back = \"no\"\n\
             evidence = [\"spotlight\"]\nmatch = { unused_days = 183 }",
        );
        let set = builtin_only(&alone);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        assert_eq!(set.rules[0].matchers, vec![Matcher::UnusedDays(183)]);
        let combined = alone.replace(
            "{ unused_days = 183 }",
            "{ unused_days = 183, file_ext = \"app\" }",
        );
        let set = builtin_only(&combined);
        assert!(set.rules.is_empty());
        assert!(set.errors[0].reason.contains("unused_days"));

        let command =
            "pack = \"T\"\n\n[[rule]]\nid = \"t.cmd\"\ntitle = \"T\"\nsafety = \"review\"\n\
             explanation = \"x\"\nconsequence = \"c\"\ncomes_back = \"no\"\nevidence = [\"tool\"]\n\
             action = { command = \"docker\", args = [\"builder\", \"prune\", \"-f\"] }\n";
        let set = builtin_only(command);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        assert!(set.rules[0].matchers.is_empty());
        // A trash rule still needs one.
        let trash = command.replace(
            "action = { command = \"docker\", args = [\"builder\", \"prune\", \"-f\"] }",
            "action = \"trash\"",
        );
        let set = builtin_only(&trash);
        assert!(set.rules.is_empty());
        assert!(set.errors[0].reason.contains("match"));
    }

    #[test]
    fn duplicate_ids_in_builtins_keep_the_first() {
        let set = load(&[("a.toml", GOOD), ("b.toml", GOOD)], None);
        assert_eq!(set.rules.len(), 2);
        assert_eq!(set.errors.len(), 2);
        assert!(set.errors.iter().all(|e| e.file == "b.toml"));
    }
}
