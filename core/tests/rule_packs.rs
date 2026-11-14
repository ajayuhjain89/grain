//! The built-in rule packs over one in-memory home (`/Users/me`, plus the
//! `/Library` places some packs name): every rule matches what it should and
//! not its near misses, specific rules beat broad ones across packs, and
//! every rule says what it removes, what happens, whether it comes back and
//! what stays.

use grain_core::explain::ComesBack;
use grain_core::index::derived::Derived;
use grain_core::index::{Index, NodeId};
use grain_core::junk::tools::{ToolError, ToolOutput, ToolRunner};
use grain_core::junk::{
    evaluate, evaluate_commands, evaluate_unused_apps, AppsInUse, Context, Finding,
};
use grain_core::lens::{DiskTotals, LensCtx, ProjectionCache};
use grain_core::overrides::{Clock, Overrides};
use grain_core::rules::{self, builtin, glob_specificity, RuleSafety, RuleSet, Toolchain};
use grain_core::testkit::{VirtualTree, VIRTUAL_HOME};
use grain_core::usage::UsageLookup;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// A fixed "now": 2026-10-31T00:00:00Z.
const NOW: i64 = 1_793_404_800;
const DAY: i64 = 86_400;
const KB: u64 = 4096;

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> i64 {
        NOW
    }
}

/// Usage with fixed answers, by display path.
#[derive(Default)]
struct FakeUsage {
    apps: HashMap<String, i64>,
    projects: HashMap<String, i64>,
}

impl UsageLookup for FakeUsage {
    fn app_last_used(&self, app_path: &str) -> Option<i64> {
        self.apps.get(app_path).copied()
    }
    fn app_use_count(&self, app_path: &str) -> Option<u32> {
        self.apps.get(app_path).map(|_| 1)
    }
    fn project_last_active(&self, project_root: &str) -> Option<i64> {
        self.projects.get(project_root).copied()
    }
}

/// `path` with `~` made the home.
fn full(path: &str) -> String {
    match path.strip_prefix('~') {
        Some(rest) => format!("{VIRTUAL_HOME}{rest}"),
        None => path.to_string(),
    }
}

/// Real names from this Mac's `~/Library` that "Leftovers of deleted apps"
/// offered (final review C1). None is a deleted app's: macOS's settings and
/// services, Apple's apps (Shortcuts, TV), data of installed apps under a
/// team id or group name (zoom.us, WhatsApp), and sign-ins.
const NOT_LEFTOVERS: &[&str] = &[
    "Preferences/.GlobalPreferences.plist",
    "Preferences/.GlobalPreferences_m.plist",
    "Preferences/loginwindow.plist",
    "Preferences/pbs.plist",
    "Preferences/corespotlightd.plist",
    "Preferences/systemgroup.com.apple.icloud.searchpartyd.sharedsettings.plist",
    "Application Support/iCloud",
    "Application Support/identityservicesd",
    "Application Support/contactsd",
    "Application Support/icloudmailagent",
    "Application Support/privatecloudcomputed",
    "Application Support/networkserviceproxy",
    "Application Support/ControlCenter",
    "Application Support/Spotlight",
    "Application Support/IntelligenceFlow",
    "Application Support/familycircled",
    "Application Support/tipsd",
    "Application Support/stickersd",
    "Application Support/Caches",
    "Application Support/default.store",
    "Application Support/default.store-wal",
    "Application Support/default.store-shm",
    "Application Support/docker-secrets-engine",
    "Application Support/Requestly",
    "Application Support/.DS_Store",
    "Group Containers/BJ4HAAB9B3.ZoomClient3rd",
    "Group Containers/group.net.whatsapp.family",
    "Group Containers/group.is.workflow.shortcuts",
    "Group Containers/group.is.workflow.my.app",
    "Group Containers/group.tvappservices.container",
    "Group Containers/group.com.apple.notes",
    "Group Containers/UBF8T346G9.com.microsoft.oneauth",
    "Group Containers/.SiriTodayViewExtension",
    "HTTPStorages/us.zoom.updater",
    "HTTPStorages/us.zoom.updater.binarycookies",
    "HTTPStorages/askpermissiond",
    "WebKit/us.zoom.ZoomHybridConf",
    "Containers/.DS_Store",
];

/// Real names from this Mac's `~/Library/Caches` that belong to macOS or
/// Apple's apps (final review I8, user decision D5): never offered.
const MACOS_CACHES: &[&str] = &[
    "com.apple.akd",
    "com.apple.HomeKit",
    "com.apple.cdpd",
    "com.apple.appleaccountd",
    "com.apple.Safari",
    "com.apple.callintelligenced",
    "CloudKit",
    "PassKit",
    "GameKit",
    "GeoServices",
    "familycircled",
    "FamilyCircle",
    "icloudmailagent",
    "askpermissiond",
    "SiriTTS",
    "Animoji",
];

/// The home every case below lives in.
fn home_tree() -> Index {
    let mut t = VirtualTree::new(NOW);
    t
        // Caches and logs, and the specific folders inside them.
        .file("~/Library/Caches/com.example.app/Cache.db", KB, 1)
        .file("~/Library/Caches/ms-playwright/chromium-1140/chrome", KB, 1)
        .file("~/Library/Caches/ms-playwright-go/1.50.1/driver", KB, 1)
        .file(
            "~/Library/Caches/Homebrew/downloads/wget.bottle.tar.gz",
            KB,
            1,
        )
        .file("~/Library/Caches/go-build/00/a-d", KB, 1)
        .file("~/Library/Caches/CocoaPods/Pods/Release/x", KB, 1)
        .file("~/Library/Caches/pip/http/x", KB, 1)
        .file("~/Library/Caches/Yarn/v6/x", KB, 1)
        .file("~/Library/Caches/com.example.app.ShipIt/update.zip", KB, 1)
        .file("~/Library/Caches/example-updater/installer.zip", KB, 1)
        .file("~/Library/Logs/SomeApp/app.log", KB, 1)
        .file("~/Library/Logs/DiagnosticReports/SomeApp-2026.ips", KB, 1)
        // Xcode.
        .file(
            "~/Library/Developer/Xcode/DerivedData/App-abc/Build/x",
            KB,
            1,
        )
        .file(
            "~/Library/Developer/Xcode/Archives/2026-01-01/App.xcarchive/Info.plist",
            KB,
            1,
        )
        .file(
            "~/Library/Developer/Xcode/iOS DeviceSupport/17.0 (21A329)/Symbols/x",
            KB,
            1,
        )
        .file(
            "~/Library/Developer/Xcode/watchOS DeviceSupport/10.0 (21R355)/Symbols/x",
            KB,
            1,
        )
        .file("~/Library/Developer/Xcode/UserData/KeyBindings/x", KB, 1)
        // Projects: idle (git 200 days ago), active (10 days), a Podfile one.
        .file("~/code/idle/.git/HEAD", 10, 200)
        .file("~/code/idle/package.json", 10, 200)
        .file("~/code/idle/node_modules/left-pad/index.js", KB, 200)
        .file(
            "~/code/idle/node_modules/left-pad/node_modules/x/index.js",
            KB,
            200,
        )
        .file("~/code/idle/target/debug/app", KB, 200)
        .file("~/code/idle/src/main.rs", KB, 200)
        .file("~/code/idle/src/build/script.sh", KB, 200)
        .file("~/code/idle/src/vendor/lib.js", KB, 200)
        .file("~/code/active/.git/HEAD", 10, 10)
        .file("~/code/active/package.json", 10, 10)
        .file("~/code/active/node_modules/x/index.js", KB, 10)
        .file("~/code/active/target/debug/app", KB, 10)
        .file("~/code/pods/Podfile", 10, 200)
        .file("~/code/pods/Pods/Alamofire/x.swift", KB, 200)
        // Package managers.
        .file("~/.npm/_cacache/index-v5/x", KB, 1)
        .file("~/.npm/_logs/debug.log", KB, 1)
        .file("~/Library/pnpm/store/v3/x", KB, 1)
        .file("~/Library/pnpm/global/5/x", KB, 1)
        .file("~/.pnpm-store/v3/x", KB, 1)
        .file("~/.yarn/berry/cache/x.zip", KB, 1)
        .file("~/.yarnrc", 10, 1)
        .file("~/.cache/uv/wheels/x", KB, 1)
        .file("~/.local/share/uv/python/x", KB, 1)
        .file("~/.bun/install/cache/x", KB, 1)
        .file("~/.bun/bin/bun", KB, 1)
        .file("~/.cargo/registry/cache/x.crate", KB, 1)
        .file("~/.cargo/bin/cargo", KB, 1)
        .file("~/go/pkg/mod/x/y.go", KB, 1)
        .file("~/.gradle/caches/modules-2/x", KB, 1)
        .file("~/.gradle/wrapper/dists/x", KB, 1)
        .file("~/.cocoapods/repos/trunk/x", KB, 1)
        .file("/opt/homebrew/Cellar/wget/1.0/bin/wget", KB, 1)
        // Downloads.
        .file("~/Downloads/Old.dmg", KB, 60)
        .file("~/Downloads/sub/Tool.pkg", KB, 40)
        .file("~/Downloads/New.dmg", KB, 5)
        .file("~/Downloads/notes.txt", KB, 60)
        .file("~/Downloads/talk.mp4", KB, 60)
        .file("~/Downloads/clip.MOV", KB, 40)
        .file("~/Downloads/new.mkv", KB, 3)
        .file("~/Downloads/iPhone_17.0.ipsw", KB, 60)
        .file("~/Desktop/Old.dmg", KB, 60)
        .file("~/Movies/old.mp4", KB, 100)
        // App data: a leftover, installed apps, macOS's own.
        .file("~/Library/Application Support/OldApp/cache/x", KB, 1)
        .file("~/Library/Containers/com.oldvendor.oldapp/Data/x", KB, 1)
        .file("~/Library/Preferences/com.oldvendor.oldapp.plist", KB, 1)
        .file(
            "~/Library/Group Containers/ABCDE12345.group.com.oldvendor.shared/x",
            KB,
            1,
        );
    // What a real Mac holds that is no deleted app's (final review C1):
    // macOS's settings and services, Apple's apps, data of installed apps
    // under another name, and sign-ins.
    for p in NOT_LEFTOVERS {
        t.file(&format!("~/Library/{p}"), KB, 1);
    }
    for c in MACOS_CACHES {
        t.file(&format!("~/Library/Caches/{c}/Cache.db"), KB, 1);
    }
    t.file("~/Library/Preferences/ByHost/com.apple.x.ABCD.plist", KB, 1)
        .file("~/Library/Application Support/Slack/x", KB, 1)
        .file("~/Library/Application Support/CrashReporter/x.plist", KB, 1)
        .file("~/Library/Containers/com.apple.Notes/Data/x", KB, 1)
        .file(
            "~/Library/Application Support/MathWorks/ServiceHost/v2024/x",
            KB,
            1,
        )
        .file(
            "~/Library/Application Support/MathWorks/MATLAB/R2024b/x",
            KB,
            1,
        )
        .file(
            "~/Library/Application Support/Claude/vm_bundles/claudevm.bundle/rootfs.img",
            KB,
            1,
        )
        .file("~/Library/Application Support/Claude/config.json", KB, 1)
        .file(
            "~/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw",
            KB,
            1,
        )
        // iPhone and iPad.
        .file(
            "~/Library/iTunes/iPhone Software Updates/iPhone_17.0.ipsw",
            KB,
            1,
        )
        .file("~/Library/iTunes/iPhone Software Updates/notes.txt", KB, 1)
        .file(
            "~/Library/Application Support/MobileSync/Backup/00008030-ABC/Manifest.db",
            KB,
            1,
        )
        // App extras.
        .file(
            "/Library/Application Support/GarageBand/Instrument Library/x",
            KB,
            1,
        )
        .file("/Library/Application Support/Logic/Alchemy/x", KB, 1)
        .file("/Library/Audio/Apple Loops/Apple/x.caf", KB, 1)
        .file("/Library/Audio/Plug-Ins/Components/x", KB, 1)
        // AI models.
        .file("~/.cache/huggingface/hub/models--bert/blobs/x", KB, 1)
        .file("~/.cache/huggingface/token", 10, 1)
        .file("~/.cache/huggingface/stored_tokens", 10, 1)
        .file("~/.cache/huggingface/xet/chunk", KB, 1)
        .file("~/.lmstudio/models/lmstudio-community/x.gguf", KB, 1)
        .file("~/.lmstudio/bin/lms", KB, 1)
        .file("~/.cache/lattice/models/x.onnx", KB, 1)
        .file("~/.cache/lattice/other/x", KB, 1)
        .file("~/.ollama/models/blobs/x", KB, 1)
        .file("~/.ollama/id_ed25519", 10, 1)
        // Virtual machines.
        .package("~/Library/Containers/com.utmapp.UTM/Data/Documents/Linux.utm")
        .file(
            "~/Library/Containers/com.utmapp.UTM/Data/Documents/Linux.utm/Data/disk.qcow2",
            KB,
            1,
        )
        .file(
            "~/Library/Containers/com.utmapp.UTM/Data/Documents/notes.txt",
            KB,
            1,
        )
        .package("~/Parallels/Windows.pvm")
        .file("~/Parallels/Windows.pvm/disk.hdd", KB, 1)
        .file("~/Parallels/readme.txt", KB, 1)
        // Developer tools.
        .file("~/.cache/puppeteer/chrome/x", KB, 1)
        .file("~/.cache/dotslash/x", KB, 1)
        .file("~/.cache/pip/http/x", KB, 1)
        .file("~/.nvm/versions/node/v18.20.0/bin/node", KB, 1)
        .file("~/.nvm/versions/node/v22.11.0/bin/node", KB, 1)
        .file(
            "~/.rustup/toolchains/1.70.0-aarch64-apple-darwin/bin/rustc",
            KB,
            1,
        )
        .file(
            "~/.rustup/toolchains/stable-aarch64-apple-darwin/bin/rustc",
            KB,
            1,
        )
        .file("~/.pyenv/versions/3.11.9/bin/python", KB, 1)
        .file("~/.pyenv/versions/3.12.4/bin/python", KB, 1)
        // Apps: one unused for 200 days with its data, one used this week.
        .app("/Applications/Unused.app", "com.example.unused", KB)
        .file("~/Library/Application Support/Unused/db", KB, 200)
        .file("~/Library/Containers/com.example.unused/Data/x", KB, 200)
        .app("/Applications/Daily.app", "com.example.daily", KB)
        .file("~/Library/Application Support/Daily/db", KB, 1)
        // AI assistants.
        .file("~/.claude/projects/-Users-me-old/session.jsonl", KB, 120)
        .file("~/.claude/projects/-Users-me-new/session.jsonl", KB, 10)
        .file("~/.claude/settings.json", 10, 120)
        .file("~/.codex/sessions/2025/rollout.jsonl", KB, 120)
        .file("~/.gemini/tmp/abc/chat.json", KB, 120);
    t.finish()
}

/// Every built-in rule evaluated over [`home_tree`].
struct World {
    index: Index,
    set: RuleSet,
    findings: Vec<Finding>,
    _ov_dir: tempfile::TempDir,
}

impl World {
    fn new() -> World {
        let index = home_tree();
        let set = rules::load(builtin(), None);
        assert!(set.errors.is_empty(), "{:?}", set.errors);
        let mut usage = FakeUsage::default();
        for (root, days) in [
            ("~/code/idle", 200),
            ("~/code/active", 10),
            ("~/code/pods", 200),
        ] {
            usage.projects.insert(full(root), NOW - days * DAY);
        }
        usage
            .apps
            .insert("/Applications/Unused.app".into(), NOW - 200 * DAY);
        usage
            .apps
            .insert("/Applications/Daily.app".into(), NOW - 3 * DAY);
        let installed: HashSet<String> = [
            "Slack",
            "MathWorks",
            "Claude",
            "Docker",
            "UTM",
            "GarageBand",
            "Unused",
            "Daily",
            "us.zoom.xos",
            "net.whatsapp.WhatsApp",
            "Requestly API Client",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let defaults: HashMap<Toolchain, String> = [
            (Toolchain::Nvm, "v22.11.0"),
            (Toolchain::Rustup, "stable-aarch64-apple-darwin"),
            (Toolchain::Pyenv, "3.12.4"),
        ]
        .into_iter()
        .map(|(t, v)| (t, v.to_string()))
        .collect();
        let excluded: Vec<PathBuf> = Vec::new();
        let ov_dir = tempfile::tempdir().unwrap();
        let (ov, _) = Overrides::load(ov_dir.path(), Arc::new(FixedClock));
        let cx = Context {
            index: &index,
            home: VIRTUAL_HOME,
            now: NOW,
            usage: &usage,
            installed_apps: &installed,
            excluded: &excluded,
            toolchain_defaults: &defaults,
        };
        let mut findings = evaluate(&set, &cx, &ov);
        // Unused apps come from the App lens.
        let derived = Derived::build(&index);
        let disk = DiskTotals {
            capacity: 0,
            free: 0,
            purgeable: None,
            macos_volumes: Vec::new(),
            vm: 0,
            scanned: 0,
        };
        let cache = ProjectionCache::default();
        let lens = LensCtx {
            index: &index,
            derived: &derived,
            disk: &disk,
            home: Some(VIRTUAL_HOME),
            now: NOW,
            cache: &cache,
        };
        let apps = grain_core::lens::apps::installed(&lens);
        findings.extend(evaluate_unused_apps(
            &set,
            &cx,
            &apps,
            &ov,
            &AppsInUse::none(),
        ));
        World {
            index,
            set,
            findings,
            _ov_dir: ov_dir,
        }
    }

    fn id(&self, path: &str) -> NodeId {
        let p = full(path);
        self.index
            .find(Path::new(&p))
            .unwrap_or_else(|| panic!("no node {p} in the fixture"))
    }

    /// The rule whose finding holds the node at `path`, if any.
    fn rule_of(&self, path: &str) -> Option<&str> {
        let id = self.id(path);
        self.findings
            .iter()
            .find(|f| f.items.iter().any(|it| it.node == id))
            .map(|f| f.rule_id.as_str())
    }

    /// Whether `path` or anything above it is an item of some finding.
    fn covered(&self, path: &str) -> Option<&str> {
        let mut cur = self.id(path).0;
        while cur != u32::MAX {
            let id = NodeId(cur);
            if let Some(f) = self
                .findings
                .iter()
                .find(|f| f.items.iter().any(|it| it.node == id))
            {
                return Some(f.rule_id.as_str());
            }
            cur = self.index.node(id).parent;
        }
        None
    }
}

/// One rule's fixture test: the items it must find, and near misses that
/// must not be its items.
struct Case {
    id: &'static str,
    matches: &'static [&'static str],
    not: &'static [&'static str],
}

macro_rules! case {
    ($id:literal, matches: [$($m:literal),* $(,)?], not: [$($n:literal),* $(,)?] $(,)?) => {
        Case { id: $id, matches: &[$($m),*], not: &[$($n),*] }
    };
}

const CASES: &[Case] = &[
    case!("caches.app_caches",
        matches: ["~/Library/Caches/com.example.app"],
        not: ["~/Library/Caches/ms-playwright", "~/Library/Caches/Homebrew",
              "~/Library/Caches/com.example.app.ShipIt", "~/Library/Caches/go-build",
              "~/Library/Caches/com.example.app/Cache.db"]),
    case!("caches.logs",
        matches: ["~/Library/Logs/SomeApp"],
        not: ["~/Library/Logs/DiagnosticReports", "~/Library/Logs/DiagnosticReports/SomeApp-2026.ips"]),
    case!("caches.diagnostics",
        matches: ["~/Library/Logs/DiagnosticReports/SomeApp-2026.ips"],
        not: ["~/Library/Logs/SomeApp"]),
    case!("xcode.derived_data",
        matches: ["~/Library/Developer/Xcode/DerivedData/App-abc"],
        not: ["~/Library/Developer/Xcode/Archives/2026-01-01"]),
    case!("xcode.archives",
        matches: ["~/Library/Developer/Xcode/Archives/2026-01-01"],
        not: ["~/Library/Developer/Xcode/DerivedData/App-abc"]),
    case!("xcode.device_support",
        matches: ["~/Library/Developer/Xcode/iOS DeviceSupport/17.0 (21A329)",
                  "~/Library/Developer/Xcode/watchOS DeviceSupport/10.0 (21R355)"],
        not: ["~/Library/Developer/Xcode/UserData"]),
    case!("projects.build_output",
        matches: ["~/code/idle/target"],
        not: ["~/code/active/target", "~/code/idle/src/build", "~/code/idle/src"]),
    case!("projects.dependencies",
        matches: ["~/code/idle/node_modules", "~/code/pods/Pods"],
        not: ["~/code/active/node_modules", "~/code/idle/src", "~/code/idle/src/vendor",
              "~/code/idle/node_modules/left-pad/node_modules"]),
    case!("pkg.npm", matches: ["~/.npm/_cacache"], not: ["~/.npm/_logs"]),
    case!("pkg.pnpm",
        matches: ["~/Library/pnpm/store", "~/.pnpm-store"],
        not: ["~/Library/pnpm/global"]),
    case!("pkg.yarn",
        matches: ["~/Library/Caches/Yarn", "~/.yarn/berry/cache"],
        not: ["~/.yarnrc"]),
    case!("pkg.pip", matches: ["~/Library/Caches/pip"], not: ["~/.cache/pip"]),
    case!("pkg.uv", matches: ["~/.cache/uv"], not: ["~/.local/share/uv"]),
    case!("pkg.bun", matches: ["~/.bun/install/cache"], not: ["~/.bun/bin"]),
    case!("pkg.cargo_registry", matches: ["~/.cargo/registry"], not: ["~/.cargo/bin"]),
    case!("pkg.go_build", matches: ["~/Library/Caches/go-build"], not: ["~/go/pkg/mod"]),
    case!("pkg.gradle", matches: ["~/.gradle/caches"], not: ["~/.gradle/wrapper"]),
    case!("pkg.cocoapods", matches: ["~/Library/Caches/CocoaPods"], not: ["~/.cocoapods/repos"]),
    case!("pkg.homebrew",
        matches: ["~/Library/Caches/Homebrew"],
        not: ["/opt/homebrew/Cellar/wget"]),
    case!("leftovers.deleted_apps",
        matches: ["~/Library/Containers/com.oldvendor.oldapp",
                  "~/Library/Preferences/com.oldvendor.oldapp.plist",
                  "~/Library/Group Containers/ABCDE12345.group.com.oldvendor.shared"],
        not: ["~/Library/Application Support/Slack", "~/Library/Application Support/OldApp",
              "~/Library/Application Support/OldApp/cache",
              "~/Library/Application Support/CrashReporter", "~/Library/Containers/com.apple.Notes",
              "~/Library/Application Support/MobileSync"]),
    case!("ios.software_updates",
        matches: ["~/Library/iTunes/iPhone Software Updates/iPhone_17.0.ipsw"],
        not: ["~/Downloads/iPhone_17.0.ipsw", "~/Library/iTunes/iPhone Software Updates/notes.txt"]),
    case!("extras.garageband_sounds",
        matches: ["/Library/Application Support/GarageBand", "/Library/Application Support/Logic",
                  "/Library/Audio/Apple Loops"],
        not: ["/Library/Audio/Plug-Ins"]),
    case!("extras.matlab_servicehost",
        matches: ["~/Library/Application Support/MathWorks/ServiceHost"],
        not: ["~/Library/Application Support/MathWorks/MATLAB"]),
    case!("models.huggingface",
        matches: ["~/.cache/huggingface/hub/models--bert"],
        not: ["~/.cache/huggingface/token"]),
    case!("models.lmstudio",
        matches: ["~/.lmstudio/models/lmstudio-community"],
        not: ["~/.lmstudio/bin"]),
    case!("models.cache_models",
        matches: ["~/.cache/lattice/models"],
        not: ["~/.cache/lattice/other", "~/.cache/lattice"]),
    case!("models.ollama", matches: ["~/.ollama/models"], not: ["~/.ollama/id_ed25519"]),
    case!("vms.app_managed",
        matches: ["~/Library/Application Support/Claude/vm_bundles/claudevm.bundle"],
        not: ["~/Library/Application Support/Claude/config.json"]),
    case!("vms.user",
        matches: ["~/Library/Containers/com.utmapp.UTM/Data/Documents/Linux.utm",
                  "~/Parallels/Windows.pvm"],
        not: ["~/Library/Containers/com.utmapp.UTM/Data/Documents/notes.txt",
              "~/Parallels/readme.txt"]),
    case!("devtools.browser_binaries",
        matches: ["~/Library/Caches/ms-playwright", "~/Library/Caches/ms-playwright-go",
                  "~/.cache/puppeteer"],
        not: ["~/Library/Caches/com.example.app"]),
    case!("devtools.xdg_cache",
        matches: ["~/.cache/dotslash", "~/.cache/lattice/other", "~/.cache/pip"],
        not: ["~/.cache/uv", "~/.cache/puppeteer", "~/.cache/lattice/models",
              "~/.cache/huggingface/hub/models--bert", "~/.cache/lattice"]),
    case!("devtools.old_node",
        matches: ["~/.nvm/versions/node/v18.20.0"],
        not: ["~/.nvm/versions/node/v22.11.0"]),
    case!("devtools.old_rust",
        matches: ["~/.rustup/toolchains/1.70.0-aarch64-apple-darwin"],
        not: ["~/.rustup/toolchains/stable-aarch64-apple-darwin"]),
    case!("devtools.old_python",
        matches: ["~/.pyenv/versions/3.11.9"],
        not: ["~/.pyenv/versions/3.12.4"]),
    case!("updaters.leftovers",
        matches: ["~/Library/Caches/com.example.app.ShipIt", "~/Library/Caches/example-updater"],
        not: ["~/Library/Caches/com.example.app"]),
    case!("apps.unused",
        matches: ["/Applications/Unused.app", "~/Library/Application Support/Unused",
                  "~/Library/Containers/com.example.unused"],
        not: ["/Applications/Daily.app", "~/Library/Application Support/Daily"]),
];

#[test]
fn every_builtin_rule_loads_without_errors() {
    let set = rules::load(builtin(), None);
    assert!(set.errors.is_empty(), "{:?}", set.errors);
    assert!(!set.rules.is_empty());
}

#[test]
fn every_builtin_rule_says_what_stays() {
    let set = rules::load(builtin(), None);
    for r in &set.rules {
        assert!(
            r.stays.as_deref().is_some_and(|s| !s.trim().is_empty()),
            "{} has no `stays`",
            r.id
        );
    }
    // A user rule may leave it out.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("mine.toml"),
        "pack = \"Mine\"\n\n[[rule]]\nid = \"mine.one\"\ntitle = \"Mine\"\nsafety = \"review\"\n\
         explanation = \"x\"\nconsequence = \"c\"\ncomes_back = \"no\"\nevidence = [\"rule\"]\n\
         action = \"trash\"\nmatch = { path_glob = \"~/Mine/*\" }\n",
    )
    .unwrap();
    let set = rules::load(builtin(), Some(dir.path()));
    assert!(set.errors.is_empty(), "{:?}", set.errors);
    let mine = set.rules.iter().find(|r| r.id == "mine.one").unwrap();
    assert_eq!(mine.stays, None);
}

#[test]
fn every_rule_has_consequence_comes_back_evidence_and_stays() {
    let set = rules::load(builtin(), None);
    for r in &set.rules {
        let nonempty = |s: &str| !s.trim().is_empty();
        assert!(nonempty(&r.title), "{}", r.id);
        assert!(nonempty(&r.explanation), "{}", r.id);
        assert!(nonempty(&r.consequence), "{}", r.id);
        assert!(!r.evidence.is_empty(), "{}", r.id);
        assert!(r.stays.as_deref().is_some_and(nonempty), "{}", r.id);
        if let ComesBack::ByCommand(cmd) = &r.comes_back {
            assert!(nonempty(cmd), "{}", r.id);
        }
    }
}

#[test]
fn safety_and_comes_back_are_as_the_spec_says() {
    use ComesBack::*;
    use RuleSafety::*;
    let set = rules::load(builtin(), None);
    let by_cmd = |c: &str| ByCommand(c.to_string());
    let want: Vec<(&str, RuleSafety, ComesBack)> = vec![
        ("caches.app_caches", Safe, Automatically),
        ("caches.logs", Safe, Automatically),
        ("caches.diagnostics", Safe, Automatically),
        ("xcode.derived_data", Safe, Automatically),
        ("xcode.archives", Review, No),
        ("xcode.device_support", Review, Automatically),
        ("projects.build_output", Safe, Automatically),
        ("projects.dependencies", Review, by_cmd("npm install")),
        ("pkg.npm", Safe, Automatically),
        // `~/Library/pnpm` and `~/.cache/uv` are kept at review by classify.
        ("pkg.pnpm", Review, Automatically),
        ("pkg.yarn", Safe, Automatically),
        ("pkg.pip", Safe, Automatically),
        ("pkg.uv", Review, Automatically),
        ("pkg.bun", Safe, Automatically),
        ("pkg.cargo_registry", Safe, Automatically),
        ("pkg.go_build", Safe, Automatically),
        ("pkg.gradle", Safe, Automatically),
        ("pkg.cocoapods", Safe, Automatically),
        ("pkg.homebrew", Safe, Automatically),
        ("leftovers.deleted_apps", Review, No),
        ("ios.software_updates", Safe, Automatically),
        ("extras.garageband_sounds", Review, Automatically),
        ("extras.matlab_servicehost", Review, Automatically),
        ("models.huggingface", Review, Automatically),
        ("models.lmstudio", Review, Automatically),
        ("models.cache_models", Review, Automatically),
        ("models.ollama", Review, by_cmd("ollama pull <model>")),
        ("vms.app_managed", Review, Automatically),
        ("vms.user", Review, No),
        (
            "devtools.browser_binaries",
            Review,
            by_cmd("npx playwright install"),
        ),
        ("devtools.xdg_cache", Review, Automatically),
        ("devtools.old_node", Review, by_cmd("nvm install <version>")),
        (
            "devtools.old_rust",
            Review,
            by_cmd("rustup toolchain install <name>"),
        ),
        (
            "devtools.old_python",
            Review,
            by_cmd("pyenv install <version>"),
        ),
        ("updaters.leftovers", Safe, Automatically),
        // Smart groups (stage 3b) replace the age-only installer and
        // download video rules.
        ("smart.screenshots", Review, No),
        ("smart.downloads_unopened", Review, No),
        ("smart.ai_images", Review, No),
        ("smart.videos_unwatched", Review, No),
        ("smart.installers_used", Review, No),
        ("docker.unused_images", Review, by_cmd("docker pull")),
        ("docker.build_cache", Review, Automatically),
        ("simulators.unavailable", Review, No),
        ("apps.unused", Review, No),
    ];
    for (id, safety, comes_back) in want {
        let r = set
            .rules
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("no rule {id}"));
        assert_eq!(r.safety, safety, "{id}");
        assert_eq!(r.comes_back, comes_back, "{id}");
    }
    let homebrew = set.rules.iter().find(|r| r.id == "pkg.homebrew").unwrap();
    assert_eq!(homebrew.title, "Homebrew download cache");
    assert_eq!(
        homebrew.stays.as_deref(),
        Some("Homebrew and the packages you installed with it")
    );
    for (id, app) in [
        ("extras.garageband_sounds", "GarageBand"),
        ("extras.matlab_servicehost", "MATLAB"),
    ] {
        let r = set.rules.iter().find(|r| r.id == id).unwrap();
        assert_eq!(r.title, format!("Slim {app}"));
        assert_eq!(
            r.stays.as_deref(),
            Some(format!("{app} itself, its settings and your projects").as_str())
        );
    }
}

#[test]
fn every_builtin_rule_has_a_fixture_test() {
    let set = rules::load(builtin(), None);
    // Smart rules match nothing here; `tests/smart.rs` covers them.
    let builtin_ids: HashSet<&str> = set
        .rules
        .iter()
        .filter(|r| !r.is_smart())
        .map(|r| r.id.as_str())
        .collect();
    let ids = || {
        CASES
            .iter()
            .map(|c| c.id)
            .chain(COMMAND_CASES.iter().map(|c| c.0))
    };
    let cased: HashSet<&str> = ids().collect();
    assert_eq!(ids().count(), cased.len(), "a rule has two cases");
    let untested: Vec<_> = builtin_ids.difference(&cased).collect();
    let unknown: Vec<_> = cased.difference(&builtin_ids).collect();
    assert!(untested.is_empty(), "rules without a case: {untested:?}");
    assert!(unknown.is_empty(), "cases for no rule: {unknown:?}");
}

/// Answers by `(tool, args joined by spaces)`, like a docker with two
/// images (one used by a container) and an xcrun with one unavailable
/// simulator; anything else is missing.
struct FakeTools;

impl ToolRunner for FakeTools {
    fn run(&self, tool: &str, args: &[&str], _: Duration) -> Result<ToolOutput, ToolError> {
        let stdout = match (tool, args.join(" ").as_str()) {
            ("docker", "image ls --format {{json .}}") => concat!(
                r#"{"ID":"aaa111","Repository":"node","Tag":"20","Size":"1.1GB"}"#,
                "\n",
                r#"{"ID":"bbb222","Repository":"postgres","Tag":"16","Size":"420MB"}"#,
            ),
            ("docker", "ps -a --format {{.Image}}") => "postgres:16\n",
            ("docker", "system df --format {{json .}}") => {
                r#"{"Reclaimable":"850MB","Size":"850MB","Type":"Build Cache"}"#
            }
            ("xcrun", "simctl list devices unavailable -j") => {
                r#"{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-16-4":[{"udid":"A1","name":"iPhone 14"}]}}"#
            }
            _ => return Err(ToolError::Missing),
        };
        Ok(ToolOutput {
            stdout: stdout.into(),
            status: 0,
        })
    }
}

/// Each command rule's case: the item ids it lists from [`FakeTools`], and
/// whether its command takes them all or none.
const COMMAND_CASES: &[(&str, &[&str], bool)] = &[
    ("docker.unused_images", &["aaa111"], false),
    ("docker.build_cache", &["build-cache"], true),
    ("simulators.unavailable", &["A1"], true),
];

#[test]
fn every_command_rule_lists_its_items_from_its_tool() {
    let set = rules::load(builtin(), None);
    let dir = tempfile::tempdir().unwrap();
    let (ov, _) = Overrides::load(dir.path(), Arc::new(FixedClock));
    let found = evaluate_commands(&set, &FakeTools, &ov);
    for &(id, items, all_or_nothing) in COMMAND_CASES {
        let f = found
            .iter()
            .find(|f| f.rule_id == id)
            .unwrap_or_else(|| panic!("no finding for {id}"));
        let got: Vec<&str> = f.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(got, items, "{id}");
        assert_eq!(f.all_or_nothing, all_or_nothing, "{id}");
        assert_eq!(f.skipped, None, "{id}");
        let rule = set.rules.iter().find(|r| r.id == id).unwrap();
        assert!(
            matches!(rule.action, rules::RuleAction::Command { .. }),
            "{id}"
        );
        assert!(rule.evidence.contains(&rules::EvidenceKind::Tool), "{id}");
    }
}

#[test]
fn every_rule_matches_its_fixtures_and_not_its_near_misses() {
    let w = World::new();
    let mut failures = Vec::new();
    for c in CASES {
        for m in c.matches {
            let got = w.rule_of(m);
            if got != Some(c.id) {
                failures.push(format!("{}: {m} should be its item, is {got:?}", c.id));
            }
        }
        for n in c.not {
            let got = w.rule_of(n);
            if got == Some(c.id) {
                failures.push(format!("{}: {n} should not be its item", c.id));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn smart_rules_match_nothing_in_rule_evaluation_and_old_age_rules_are_gone() {
    let w = World::new();
    assert!(w.findings.iter().all(|f| !f.rule_id.starts_with("smart.")));
    for gone in ["installers.old", "downloads.videos"] {
        assert!(w.set.rules.iter().all(|r| r.id != gone), "{gone}");
    }
    // Nothing offers old installers or videos in Downloads by age any more.
    for path in ["~/Downloads/Old.dmg", "~/Downloads/talk.mp4"] {
        assert_eq!(w.covered(path), None, "{path}");
    }
    let smart: Vec<&str> = w
        .set
        .rules
        .iter()
        .filter(|r| r.is_smart())
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(
        smart,
        [
            "smart.screenshots",
            "smart.downloads_unopened",
            "smart.ai_images",
            "smart.videos_unwatched",
            "smart.installers_used"
        ]
    );
}

#[test]
fn no_byte_is_in_two_findings() {
    let w = World::new();
    let mut items: HashMap<NodeId, &str> = HashMap::new();
    for f in &w.findings {
        for it in &f.items {
            if let Some(other) = items.insert(it.node, &f.rule_id) {
                panic!(
                    "{} is in {other} and {}",
                    w.index.display_path(it.node),
                    f.rule_id
                );
            }
        }
    }
    // No item is inside another.
    for (&id, rule) in &items {
        let mut cur = w.index.node(id).parent;
        while cur != u32::MAX {
            if let Some(outer) = items.get(&NodeId(cur)) {
                panic!(
                    "{} ({rule}) is inside {} ({outer})",
                    w.index.display_path(id),
                    w.index.display_path(NodeId(cur))
                );
            }
            cur = w.index.node(NodeId(cur)).parent;
        }
    }
}

#[test]
fn docker_raw_matches_no_rule() {
    let w = World::new();
    assert_eq!(
        w.covered("~/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw"),
        None
    );
}

/// "Leftovers of deleted apps" offers only folders named by the bundle id
/// of an app that is gone: never macOS's settings, its services, Apple's
/// apps, an installed app's data under a team id or group name, nor
/// sign-ins (final review C1). When unsure, it doesn't offer.
#[test]
fn leftovers_never_offer_macos_settings_or_installed_apps_data() {
    let w = World::new();
    for p in NOT_LEFTOVERS
        .iter()
        .map(|p| format!("~/Library/{p}"))
        .chain(["~/Library/Preferences/ByHost/com.apple.x.ABCD.plist".to_string()])
    {
        assert_eq!(w.covered(&p), None, "{p}");
    }
}

/// macOS's and Apple's own caches are never App caches, nor in any rule
/// (user decision D5), while a third-party app's cache is.
#[test]
fn apple_daemon_caches_are_left_out() {
    let w = World::new();
    for c in MACOS_CACHES {
        let p = format!("~/Library/Caches/{c}");
        assert_eq!(w.covered(&p), None, "{p}");
    }
    assert_eq!(
        w.rule_of("~/Library/Caches/com.example.app"),
        Some("caches.app_caches")
    );
}

/// Device backups and AI assistants' histories have no rule (user decision
/// "protect completely"; `safety.rs` protects them too).
#[test]
fn device_backups_and_assistant_histories_match_no_rule() {
    let w = World::new();
    for p in [
        "~/Library/Application Support/MobileSync/Backup/00008030-ABC/Manifest.db",
        "~/.claude/projects/-Users-me-old/session.jsonl",
        "~/.claude/projects/-Users-me-new/session.jsonl",
        "~/.codex/sessions/2025/rollout.jsonl",
        "~/.gemini/tmp/abc/chat.json",
    ] {
        assert_eq!(w.covered(p), None, "{p}");
    }
    for id in ["ios.device_backups", "assistants.histories"] {
        assert!(w.set.rules.iter().all(|r| r.id != id), "{id} is back");
    }
}

#[test]
fn playwright_is_review_not_an_app_cache() {
    let w = World::new();
    for (folder, inside) in [
        (
            "~/Library/Caches/ms-playwright",
            "~/Library/Caches/ms-playwright/chromium-1140/chrome",
        ),
        (
            "~/Library/Caches/ms-playwright-go",
            "~/Library/Caches/ms-playwright-go/1.50.1/driver",
        ),
    ] {
        assert_eq!(w.rule_of(folder), Some("devtools.browser_binaries"));
        assert_eq!(w.covered(inside), Some("devtools.browser_binaries"));
    }
    let rule = w
        .set
        .rules
        .iter()
        .find(|r| r.id == "devtools.browser_binaries")
        .unwrap();
    assert_eq!(rule.safety, RuleSafety::Review);
    // App caches keeps the other cache folders.
    assert_eq!(
        w.rule_of("~/Library/Caches/com.example.app"),
        Some("caches.app_caches")
    );
}

#[test]
fn cache_models_take_their_folder_from_xdg() {
    let w = World::new();
    assert_eq!(
        w.rule_of("~/.cache/lattice/models"),
        Some("models.cache_models")
    );
    assert_eq!(
        w.rule_of("~/.cache/lattice/other"),
        Some("devtools.xdg_cache")
    );
    // The folder itself isn't an item: it was narrowed to what's left.
    assert_eq!(w.rule_of("~/.cache/lattice"), None);
}

#[test]
fn credential_files_in_the_cache_folder_are_never_offered() {
    let w = World::new();
    for secret in [
        "~/.cache/huggingface/token",
        "~/.cache/huggingface/stored_tokens",
    ] {
        assert_eq!(w.covered(secret), None, "{secret}");
    }
    // What is left of the folder is still other caches.
    assert_eq!(
        w.rule_of("~/.cache/huggingface/xet"),
        Some("devtools.xdg_cache")
    );
}

#[test]
fn credential_files_stay_when_the_whole_folder_matches() {
    // No `hub`: `devtools.xdg_cache` matches `~/.cache/huggingface` itself,
    // and must leave the token out.
    let mut t = VirtualTree::new(NOW);
    t.file("~/.cache/huggingface/token", 10, 1)
        .file("~/.cache/huggingface/stored_tokens", 10, 1)
        .file("~/.cache/huggingface/xet/chunk", KB, 1);
    let index = t.finish();
    let set = rules::load(builtin(), None);
    let usage = FakeUsage::default();
    let installed = HashSet::new();
    let defaults = HashMap::new();
    let ov_dir = tempfile::tempdir().unwrap();
    let (ov, _) = Overrides::load(ov_dir.path(), Arc::new(FixedClock));
    let cx = Context {
        index: &index,
        home: VIRTUAL_HOME,
        now: NOW,
        usage: &usage,
        installed_apps: &installed,
        excluded: &[],
        toolchain_defaults: &defaults,
    };
    let findings = evaluate(&set, &cx, &ov);
    let items: Vec<String> = findings
        .iter()
        .flat_map(|f| f.items.iter().map(|it| index.display_path(it.node)))
        .collect();
    assert_eq!(items, [full("~/.cache/huggingface/xet")], "{findings:?}");
}

#[test]
fn credential_looking_files_anywhere_in_the_cache_folder_stay() {
    // `devtools.xdg_cache` matches `~/.cache/gh` and `~/.cache/tool` whole;
    // their sign-in files are cut out, the rest is still offered.
    let mut t = VirtualTree::new(NOW);
    t.file("~/.cache/gh/token", 10, 1)
        .file("~/.cache/gh/blobs/a", KB, 1)
        .file("~/.cache/tool/deep/credentials.json", 10, 1)
        .file("~/.cache/tool/deep/client.pem", 10, 1)
        .file("~/.cache/tool/deep/auth.json", 10, 1)
        .file("~/.cache/tool/deep/data.bin", KB, 1);
    let index = t.finish();
    let set = rules::load(builtin(), None);
    let usage = FakeUsage::default();
    let installed = HashSet::new();
    let defaults = HashMap::new();
    let ov_dir = tempfile::tempdir().unwrap();
    let (ov, _) = Overrides::load(ov_dir.path(), Arc::new(FixedClock));
    let cx = Context {
        index: &index,
        home: VIRTUAL_HOME,
        now: NOW,
        usage: &usage,
        installed_apps: &installed,
        excluded: &[],
        toolchain_defaults: &defaults,
    };
    let findings = evaluate(&set, &cx, &ov);
    let mut items: Vec<String> = findings
        .iter()
        .flat_map(|f| f.items.iter().map(|it| index.display_path(it.node)))
        .collect();
    items.sort();
    assert_eq!(
        items,
        [
            full("~/.cache/gh/blobs"),
            full("~/.cache/tool/deep/data.bin")
        ],
        "{findings:?}"
    );
}

/// Folders below `~/Library/Caches` and `~/.cache` that a specific rule
/// owns, and the rule. Some tie with the broad rule on specificity, so this
/// pins the load order too.
const SPECIFIC_UNDER_BROAD: &[(&str, &str)] = &[
    (
        "~/Library/Caches/com.example.app.ShipIt",
        "updaters.leftovers",
    ),
    ("~/Library/Caches/example-updater", "updaters.leftovers"),
    (
        "~/Library/Caches/ms-playwright",
        "devtools.browser_binaries",
    ),
    (
        "~/Library/Caches/ms-playwright-go",
        "devtools.browser_binaries",
    ),
    ("~/Library/Caches/Homebrew", "pkg.homebrew"),
    ("~/Library/Caches/go-build", "pkg.go_build"),
    ("~/Library/Caches/CocoaPods", "pkg.cocoapods"),
    ("~/Library/Caches/pip", "pkg.pip"),
    ("~/Library/Caches/Yarn", "pkg.yarn"),
    (
        "~/Library/Logs/DiagnosticReports/SomeApp-2026.ips",
        "caches.diagnostics",
    ),
    ("~/.cache/uv", "pkg.uv"),
    ("~/.cache/puppeteer", "devtools.browser_binaries"),
    (
        "~/.cache/huggingface/hub/models--bert",
        "models.huggingface",
    ),
    ("~/.cache/lattice/models", "models.cache_models"),
];

#[test]
fn specific_folders_land_in_their_own_rule_not_app_caches_or_xdg() {
    let w = World::new();
    for (path, rule) in SPECIFIC_UNDER_BROAD {
        assert_eq!(w.rule_of(path), Some(*rule), "{path}");
    }
}

#[test]
fn broad_cache_rules_load_after_every_rule_inside_their_folders() {
    let set = rules::load(builtin(), None);
    let pos = |id: &str| set.rules.iter().position(|r| r.id == id).unwrap();
    for (broad, folder) in [
        ("caches.app_caches", "~/Library/Caches/"),
        ("caches.logs", "~/Library/Logs/"),
        ("devtools.xdg_cache", "~/.cache/"),
    ] {
        for r in &set.rules {
            if r.id != broad && r.globs().any(|g| g.starts_with(folder)) {
                assert!(pos(&r.id) < pos(broad), "{} must load before {broad}", r.id);
            }
        }
    }
}

/// The slow glob shape: no literal folder to start from and no literal last
/// component (or `*.ext`), so the rule is checked on every node.
fn slow_shape(glob: &str) -> bool {
    let comps: Vec<&str> = glob.split('/').filter(|c| !c.is_empty()).collect();
    let literal = |c: &str| !c.contains(['*', '?', '[', '{']);
    let leading = comps.first().is_some_and(|c| literal(c));
    let last = comps.last().is_some_and(|c| {
        literal(c)
            || c.strip_prefix("*.")
                .is_some_and(|e| !e.is_empty() && literal(e))
    });
    !leading && !last
}

#[test]
fn no_builtin_glob_has_the_slow_shape() {
    assert!(slow_shape("/**/foo*"));
    assert!(!slow_shape("~/Library/Caches/*"));
    assert!(!slow_shape("/**/*.ipsw"));
    let set = rules::load(builtin(), None);
    for r in &set.rules {
        for g in r.globs() {
            assert!(!slow_shape(g), "{}: {g} is checked on every node", r.id);
        }
    }
}

#[test]
fn specific_globs_outscore_the_broad_ones_they_sit_in() {
    // Ties are allowed only where the order test above covers them.
    assert_eq!(glob_specificity("~/Library/Caches/*"), 3);
    assert_eq!(glob_specificity("~/Library/Caches/ms-playwright"), 4);
    assert_eq!(glob_specificity("~/.cache/*"), 2);
    assert_eq!(glob_specificity("~/.cache/*/models"), 3);
}
