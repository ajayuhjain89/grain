//! Command rules: their items come from the tool they run, not the index
//! (spec §3.3).
//!
//! Each built-in command rule has a lister here that asks its tool what the
//! rule would remove, with the 10 s [`LIST_TIMEOUT`]. A tool that is missing,
//! fails or doesn't answer gives a finding with no items and the reason in
//! [`CommandFinding::skipped`] (Settings › Cleanup shows it), and the other
//! rules of the same tool are skipped with the same reason without running
//! it again, so a hung daemon costs one timeout, not one per rule.

use super::tools::{ToolError, ToolRunner, LIST_TIMEOUT};
use crate::overrides::{ItemKey, Overrides};
use crate::rules::{RuleAction, RuleSet};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// What one command rule found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandFinding {
    pub rule_id: String,
    pub items: Vec<CommandItem>,
    /// Why the rule found nothing: the tool is missing, failed or timed out.
    pub skipped: Option<String>,
    /// The rule's command can't remove single items (`xcrun simctl delete
    /// unavailable`, `docker builder prune`): it removes every item or none,
    /// so items get no tick boxes and planning ignores which are ticked.
    pub all_or_nothing: bool,
}

/// One thing a command rule would remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandItem {
    /// What the command is given to remove it (an image id), or a stable id
    /// for an all-or-nothing item (a simulator's UDID).
    pub id: String,
    pub name: String,
    /// 0 when the tool doesn't say.
    pub bytes: u64,
    /// Unix seconds, when the tool says.
    pub last_used: Option<i64>,
}

/// The overrides key of command item `id` of rule `rule_id`: no path or
/// inode, so `<rule id>:<item id>` stands in for the path.
pub fn item_key(rule_id: &str, id: &str) -> ItemKey {
    ItemKey {
        path: format!("{rule_id}:{id}"),
        inode: 0,
    }
}

/// How a built-in command rule lists its items.
struct Lister {
    rule_id: &'static str,
    tool: &'static str,
    all_or_nothing: bool,
    list: fn(&mut Run) -> Result<Vec<CommandItem>, String>,
}

const LISTERS: &[Lister] = &[
    Lister {
        rule_id: "docker.unused_images",
        tool: "docker",
        all_or_nothing: false,
        list: unused_images,
    },
    Lister {
        rule_id: "docker.build_cache",
        tool: "docker",
        all_or_nothing: true,
        list: build_cache,
    },
    Lister {
        rule_id: "simulators.unavailable",
        tool: "xcrun",
        all_or_nothing: true,
        list: unavailable_simulators,
    },
];

/// One evaluation: the runner and what each tool already said.
struct Run<'t> {
    tools: &'t dyn ToolRunner,
    /// Tool → why it gave nothing, once it has failed.
    failed: HashMap<&'static str, String>,
    tool: &'static str,
}

impl Run<'_> {
    /// Run the current tool with `args`, or the reason it gave nothing.
    fn out(&mut self, args: &[&str]) -> Result<String, String> {
        if let Some(reason) = self.failed.get(self.tool) {
            return Err(reason.clone());
        }
        let tool = self.tool;
        match self.tools.run(tool, args, LIST_TIMEOUT) {
            Ok(out) => Ok(out.stdout),
            Err(e) => {
                let reason = match e {
                    ToolError::Missing => format!("{tool} isn't installed"),
                    ToolError::TimedOut => {
                        format!("{tool} didn't answer within {} s", LIST_TIMEOUT.as_secs())
                    }
                    ToolError::Failed(code, stderr) if stderr.is_empty() => {
                        format!("{tool} failed (exit status {code})")
                    }
                    ToolError::Failed(_, stderr) => format!("{tool} failed: {stderr}"),
                };
                self.failed.insert(tool, reason.clone());
                Err(reason)
            }
        }
    }
}

/// Every command rule that is on, with its items or the reason it has
/// none. Items the user kept or put off are left out ([`item_key`]). A
/// rule with no items and nothing to report gives no finding. A command
/// rule Grain has no lister for is skipped with a reason.
pub fn evaluate_commands(
    rules: &RuleSet,
    tools: &dyn ToolRunner,
    overrides: &Overrides,
) -> Vec<CommandFinding> {
    let mut run = Run {
        tools,
        failed: HashMap::new(),
        tool: "",
    };
    let mut out = Vec::new();
    for rule in &rules.rules {
        if !matches!(rule.action, RuleAction::Command { .. }) || !overrides.rule_on(&rule.id) {
            continue;
        }
        let Some(lister) = LISTERS.iter().find(|l| l.rule_id == rule.id) else {
            out.push(CommandFinding {
                rule_id: rule.id.clone(),
                items: Vec::new(),
                skipped: Some("Grain can't list what this command would remove".into()),
                all_or_nothing: true,
            });
            continue;
        };
        run.tool = lister.tool;
        let (items, skipped) = match (lister.list)(&mut run) {
            Ok(items) => (items, None),
            Err(reason) => (Vec::new(), Some(reason)),
        };
        let items: Vec<CommandItem> = items
            .into_iter()
            .filter(|it| !overrides.is_hidden(&item_key(&rule.id, &it.id)))
            .collect();
        if items.is_empty() && skipped.is_none() {
            continue;
        }
        out.push(CommandFinding {
            rule_id: rule.id.clone(),
            items,
            skipped,
            all_or_nothing: lister.all_or_nothing,
        });
    }
    out
}

/// Bytes from a size docker prints (`1.2GB`, `245MB`, `12.3kB`, `0B`, maybe
/// followed by ` (100%)`): decimal units, as docker uses. `None` when it
/// isn't one.
fn docker_bytes(s: &str) -> Option<u64> {
    let s = s.split_whitespace().next()?;
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mult = match unit.to_ascii_lowercase().as_str() {
        "b" => 1e0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => return None,
    };
    Some((n * mult).round() as u64)
}

/// The JSON objects of `docker … --format '{{json .}}'`, one per line.
fn json_lines(stdout: &str) -> impl Iterator<Item = Value> + '_ {
    stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Images no container uses, stopped ones included: `docker image ls`
/// minus the images `docker ps -a` names (by `repo:tag`, by a bare repo for
/// `:latest`, or by id). One item per image id; its name lists its tags.
fn unused_images(run: &mut Run) -> Result<Vec<CommandItem>, String> {
    let images = run.out(&["image", "ls", "--format", "{{json .}}"])?;
    let used_out = run.out(&["ps", "-a", "--format", "{{.Image}}"])?;
    let used: HashSet<&str> = used_out
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let used_id = |id: &str| {
        let id = id.trim_start_matches("sha256:");
        used.iter().any(|u| {
            let u = u.trim_start_matches("sha256:");
            !u.is_empty() && (id.starts_with(u) || u.starts_with(id))
        })
    };
    // Image id → (tags, bytes, used).
    let mut by_id: Vec<(String, Vec<String>, u64, bool)> = Vec::new();
    for img in json_lines(&images) {
        let id = field(&img, "ID").to_string();
        if id.is_empty() {
            continue;
        }
        let (repo, tag) = (field(&img, "Repository"), field(&img, "Tag"));
        let tagged = !repo.is_empty() && repo != "<none>";
        let reference = if tagged && !tag.is_empty() && tag != "<none>" {
            Some(format!("{repo}:{tag}"))
        } else if tagged {
            Some(repo.to_string())
        } else {
            None
        };
        let in_use = used_id(&id)
            || reference
                .as_deref()
                .is_some_and(|r| used.contains(r) || (tag == "latest" && used.contains(repo)));
        let bytes = docker_bytes(field(&img, "Size")).unwrap_or(0);
        match by_id.iter_mut().find(|e| e.0 == id) {
            Some(e) => {
                e.1.extend(reference);
                e.3 |= in_use;
            }
            None => by_id.push((id, reference.into_iter().collect(), bytes, in_use)),
        }
    }
    Ok(by_id
        .into_iter()
        .filter(|e| !e.3)
        .map(|(id, tags, bytes, _)| CommandItem {
            name: if tags.is_empty() {
                format!("Untagged image {id}")
            } else {
                tags.join(", ")
            },
            id,
            bytes,
            last_used: None,
        })
        .collect())
}

/// Docker's build cache, as one item: what `docker builder prune` would
/// free (`docker system df`'s reclaimable build cache). None when that is 0.
fn build_cache(run: &mut Run) -> Result<Vec<CommandItem>, String> {
    let df = run.out(&["system", "df", "--format", "{{json .}}"])?;
    let bytes = json_lines(&df)
        .find(|v| field(v, "Type") == "Build Cache")
        .and_then(|v| docker_bytes(field(&v, "Reclaimable")).or(docker_bytes(field(&v, "Size"))))
        .unwrap_or(0);
    Ok(if bytes == 0 {
        Vec::new()
    } else {
        vec![CommandItem {
            id: "build-cache".into(),
            name: "Build cache".into(),
            bytes,
            last_used: None,
        }]
    })
}

/// Simulators whose runtime is gone: `xcrun simctl list devices unavailable
/// -j`. Bytes from `dataPathSize` when Xcode gives it.
fn unavailable_simulators(run: &mut Run) -> Result<Vec<CommandItem>, String> {
    let out = run.out(&["simctl", "list", "devices", "unavailable", "-j"])?;
    let json: Value = serde_json::from_str(&out)
        .map_err(|e| format!("xcrun gave a list Grain can't read: {e}"))?;
    let mut items = Vec::new();
    let Some(runtimes) = json.get("devices").and_then(Value::as_object) else {
        return Ok(items);
    };
    for (runtime, devices) in runtimes {
        for d in devices.as_array().into_iter().flatten() {
            let udid = field(d, "udid");
            if udid.is_empty() {
                continue;
            }
            let version = runtime
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .replacen('-', " ", 1)
                .replace('-', ".");
            items.push(CommandItem {
                id: udid.to_string(),
                name: format!("{} ({version})", field(d, "name")),
                bytes: d.get("dataPathSize").and_then(Value::as_u64).unwrap_or(0),
                last_used: iso8601(field(d, "lastBootedAt")),
            });
        }
    }
    items.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    Ok(items)
}

/// Unix seconds from `YYYY-MM-DDTHH:MM:SSZ` (UTC, as simctl prints it).
fn iso8601(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days from 1970-01-01 to y-m-d (civil calendar).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3_600 + mm * 60 + ss)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::junk::tools::ToolOutput;
    use crate::overrides::{Clock, Overrides};
    use crate::rules;
    use std::sync::Arc;
    use std::time::Duration;

    struct FixedClock;
    impl Clock for FixedClock {
        fn now(&self) -> i64 {
            1_793_404_800
        }
    }

    /// Answers by `(tool, args joined by spaces)`; anything else is missing.
    #[derive(Default)]
    struct FakeTools {
        answers: HashMap<(String, String), Result<ToolOutput, ToolError>>,
        calls: std::cell::RefCell<Vec<String>>,
    }

    impl FakeTools {
        fn ok(mut self, tool: &str, args: &str, stdout: &str) -> Self {
            self.answers.insert(
                (tool.into(), args.into()),
                Ok(ToolOutput {
                    stdout: stdout.into(),
                    status: 0,
                }),
            );
            self
        }
        fn err(mut self, tool: &str, args: &str, e: ToolError) -> Self {
            self.answers.insert((tool.into(), args.into()), Err(e));
            self
        }
    }

    impl ToolRunner for FakeTools {
        fn run(
            &self,
            tool: &str,
            args: &[&str],
            timeout: Duration,
        ) -> Result<ToolOutput, ToolError> {
            assert_eq!(timeout, Duration::from_secs(10));
            let key = (tool.to_string(), args.join(" "));
            self.calls.borrow_mut().push(format!("{} {}", key.0, key.1));
            self.answers
                .get(&key)
                .cloned()
                .unwrap_or(Err(ToolError::Missing))
        }
    }

    const IMAGES: &str = "docker image ls --format {{json .}}";
    const PS: &str = "docker ps -a --format {{.Image}}";
    const DF: &str = "docker system df --format {{json .}}";
    const SIMS: &str = "xcrun simctl list devices unavailable -j";

    fn tool_args(key: &str) -> (&str, &str) {
        key.split_once(' ').unwrap()
    }

    fn builtin() -> RuleSet {
        let set = rules::load(rules::builtin(), None);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        set
    }

    fn overrides() -> (tempfile::TempDir, Overrides) {
        let dir = tempfile::tempdir().unwrap();
        let (ov, _) = Overrides::load(dir.path(), Arc::new(FixedClock));
        (dir, ov)
    }

    fn finding<'a>(found: &'a [CommandFinding], id: &str) -> &'a CommandFinding {
        found
            .iter()
            .find(|f| f.rule_id == id)
            .unwrap_or_else(|| panic!("no finding {id}: {found:?}"))
    }

    fn docker_ok() -> FakeTools {
        let images = [
            r#"{"ID":"aaa111","Repository":"node","Tag":"20","Size":"1.1GB"}"#,
            r#"{"ID":"bbb222","Repository":"postgres","Tag":"16","Size":"420MB"}"#,
            r#"{"ID":"ccc333","Repository":"redis","Tag":"latest","Size":"140MB"}"#,
            r#"{"ID":"ddd444","Repository":"<none>","Tag":"<none>","Size":"12.5kB"}"#,
            r#"{"ID":"eee555","Repository":"old","Tag":"1","Size":"2GB"}"#,
            r#"{"ID":"eee555","Repository":"old","Tag":"latest","Size":"2GB"}"#,
            r#"{"ID":"fff666","Repository":"gone","Tag":"2","Size":"5MB"}"#,
        ]
        .join("\n");
        // postgres:16 runs, redis is named bare (:latest), fff666's tag was
        // removed so the container names its id.
        let ps = "postgres:16\nredis\nfff666\n";
        let df = [
            r#"{"Active":"1","Reclaimable":"1.2GB (40%)","Size":"3.1GB","TotalCount":"6","Type":"Images"}"#,
            r#"{"Active":"0","Reclaimable":"850MB","Size":"850MB","TotalCount":"31","Type":"Build Cache"}"#,
        ]
        .join("\n");
        let t = FakeTools::default();
        let (tool, a) = tool_args(IMAGES);
        let t = t.ok(tool, a, &images);
        let (tool, a) = tool_args(PS);
        let t = t.ok(tool, a, ps);
        let (tool, a) = tool_args(DF);
        t.ok(tool, a, &df)
    }

    #[test]
    fn docker_lists_only_images_no_container_uses() {
        let (_d, ov) = overrides();
        let found = evaluate_commands(&builtin(), &docker_ok(), &ov);
        let images = finding(&found, "docker.unused_images");
        assert_eq!(images.skipped, None);
        assert!(!images.all_or_nothing);
        let got: Vec<(&str, &str, u64)> = images
            .items
            .iter()
            .map(|i| (i.id.as_str(), i.name.as_str(), i.bytes))
            .collect();
        assert_eq!(
            got,
            [
                ("aaa111", "node:20", 1_100_000_000),
                ("ddd444", "Untagged image ddd444", 12_500),
                ("eee555", "old:1, old:latest", 2_000_000_000),
            ]
        );
        let cache = finding(&found, "docker.build_cache");
        assert!(cache.all_or_nothing);
        assert_eq!(cache.items.len(), 1);
        assert_eq!(cache.items[0].bytes, 850_000_000);
    }

    #[test]
    fn a_missing_tool_skips_the_rule_with_a_reason() {
        let (_d, ov) = overrides();
        let tools = FakeTools::default();
        let found = evaluate_commands(&builtin(), &tools, &ov);
        for id in ["docker.unused_images", "docker.build_cache"] {
            let f = finding(&found, id);
            assert!(f.items.is_empty());
            assert_eq!(f.skipped.as_deref(), Some("docker isn't installed"), "{id}");
        }
        assert_eq!(
            finding(&found, "simulators.unavailable").skipped.as_deref(),
            Some("xcrun isn't installed")
        );
        // A missing tool is asked once, not once per rule.
        let docker_calls = tools
            .calls
            .borrow()
            .iter()
            .filter(|c| c.starts_with("docker"))
            .count();
        assert_eq!(docker_calls, 1);
    }

    #[test]
    fn a_failing_tool_skips_with_its_message() {
        let (_d, ov) = overrides();
        let (tool, a) = tool_args(IMAGES);
        let msg = "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?";
        let tools = FakeTools::default().err(tool, a, ToolError::Failed(1, msg.into()));
        let found = evaluate_commands(&builtin(), &tools, &ov);
        for id in ["docker.unused_images", "docker.build_cache"] {
            let f = finding(&found, id);
            assert!(f.items.is_empty());
            assert!(
                f.skipped.as_deref().is_some_and(|s| s.contains(msg)),
                "{id}: {:?}",
                f.skipped
            );
        }
    }

    #[test]
    fn a_timeout_skips() {
        let (_d, ov) = overrides();
        let (tool, a) = tool_args(IMAGES);
        let tools = FakeTools::default().err(tool, a, ToolError::TimedOut);
        let found = evaluate_commands(&builtin(), &tools, &ov);
        for id in ["docker.unused_images", "docker.build_cache"] {
            assert_eq!(
                finding(&found, id).skipped.as_deref(),
                Some("docker didn't answer within 10 s"),
                "{id}"
            );
        }
        // One timeout per tool, not one per rule.
        assert_eq!(tools.calls.borrow().len(), 2, "{:?}", tools.calls.borrow());
    }

    #[test]
    fn unavailable_simulators_are_listed_all_or_nothing() {
        let (_d, ov) = overrides();
        let json = r#"{
          "devices" : {
            "com.apple.CoreSimulator.SimRuntime.iOS-16-4" : [
              { "udid" : "A1", "name" : "iPhone 14", "isAvailable" : false,
                "availabilityError" : "runtime profile not found",
                "dataPathSize" : 1500000000, "lastBootedAt" : "2024-03-01T10:00:00Z" }
            ],
            "com.apple.CoreSimulator.SimRuntime.watchOS-9-1" : [
              { "udid" : "B2", "name" : "Apple Watch Ultra", "isAvailable" : false }
            ]
          }
        }"#;
        let (tool, a) = tool_args(SIMS);
        let tools = FakeTools::default().ok(tool, a, json);
        let found = evaluate_commands(&builtin(), &tools, &ov);
        let sims = finding(&found, "simulators.unavailable");
        assert!(sims.all_or_nothing);
        assert_eq!(sims.skipped, None);
        let got: Vec<(&str, &str, u64, Option<i64>)> = sims
            .items
            .iter()
            .map(|i| (i.id.as_str(), i.name.as_str(), i.bytes, i.last_used))
            .collect();
        assert_eq!(
            got,
            [
                ("B2", "Apple Watch Ultra (watchOS 9.1)", 0, None),
                (
                    "A1",
                    "iPhone 14 (iOS 16.4)",
                    1_500_000_000,
                    Some(1_709_287_200)
                ),
            ]
        );
        // xcrun with no unavailable simulators: nothing to show, no reason.
        let tools = FakeTools::default().ok(tool, a, r#"{"devices":{}}"#);
        let found = evaluate_commands(&builtin(), &tools, &ov);
        assert!(found.iter().all(|f| f.rule_id != "simulators.unavailable"));
    }

    #[test]
    fn kept_items_and_rules_turned_off_are_left_out() {
        let (_d, mut ov) = overrides();
        ov.keep(&item_key("docker.unused_images", "aaa111"));
        ov.set_rule("docker.build_cache", false);
        let found = evaluate_commands(&builtin(), &docker_ok(), &ov);
        let ids: Vec<&str> = finding(&found, "docker.unused_images")
            .items
            .iter()
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(ids, ["ddd444", "eee555"]);
        assert!(found.iter().all(|f| f.rule_id != "docker.build_cache"));
    }

    #[test]
    fn docker_sizes_and_dates_parse() {
        assert_eq!(docker_bytes("0B"), Some(0));
        assert_eq!(docker_bytes("12.3kB"), Some(12_300));
        assert_eq!(docker_bytes("1.2GB (40%)"), Some(1_200_000_000));
        assert_eq!(docker_bytes("N/A"), None);
        assert_eq!(iso8601("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso8601("2024-03-01T10:00:00Z"), Some(1_709_287_200));
        assert_eq!(iso8601("yesterday"), None);
    }
}
