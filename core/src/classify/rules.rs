//! Static rule tables for [`super`]: path rules, the group table, project
//! markers and part names, and extension lists.
//!
//! Path rules whose prefix does not start with `/` are relative to a user's
//! home (`~`). All matching is on bytes at path-component boundaries.

use super::Category;

// Group ids: indexes into [`GROUPS`], stored in `Node.group` (0 = none).
pub(super) const NONE: u8 = 0;
pub(super) const DOCKER: u8 = 1;
pub(super) const XCODE: u8 = 2;
pub(super) const SIMULATORS: u8 = 3;
pub(super) const AI_MODELS: u8 = 4;
pub(super) const PACKAGE_MANAGERS: u8 = 5;
pub(super) const TOOLCHAINS: u8 = 6;
pub(super) const EDITORS_AND_TOOLS: u8 = 7;
pub(super) const SWAP: u8 = 8;
pub(super) const SPOTLIGHT: u8 = 9;
pub(super) const FSEVENTS: u8 = 10;
pub(super) const APPLE_INTELLIGENCE: u8 = 11;
pub(super) const LOGS: u8 = 12;
pub(super) const APP_CACHES: u8 = 13;
pub(super) const SYSTEM_CACHES: u8 = 14;
pub(super) const TEMPORARY: u8 = 15;
pub(super) const TRASH: u8 = 16;
pub(super) const IPHONE_BACKUPS: u8 = 17;
pub(super) const IOS_UPDATES: u8 = 18;
pub(super) const ICLOUD_DRIVE: u8 = 19;
pub(super) const PHOTOS_LIBRARY: u8 = 20;
pub(super) const OTHER_ACCOUNTS: u8 = 21;
pub(super) const FINAL_CUT: u8 = 22;
pub(super) const MESSAGES_ATTACHMENTS: u8 = 23;
pub(super) const MAIL: u8 = 24;
pub(super) const WHATSAPP: u8 = 25;
pub(super) const APP_DATA: u8 = 26;
pub(super) const SYSTEM_DATABASES: u8 = 27;

/// Every group label, indexed by group id. Index 0 is "no group".
pub(super) const GROUPS: [&str; 28] = [
    "",
    "Docker",
    "Xcode",
    "Simulators",
    "AI models",
    "Package managers",
    "Toolchains",
    "Editors and tools",
    "Swap and sleep image",
    "Spotlight index",
    "FSEvents history",
    "Apple Intelligence and speech",
    "Logs and diagnostics",
    "App caches",
    "System caches",
    "Temporary files",
    "Trash",
    "iPhone and iPad backups",
    "iOS software updates",
    "iCloud Drive",
    "Photos Library",
    "Other accounts",
    "Final Cut libraries",
    "Messages attachments",
    "Mail",
    "WhatsApp",
    "App data",
    "System databases",
];

/// The owner shown for anything inside a project.
pub(super) const PROJECT_OWNER: &str = "Your projects";

/// One path rule: everything at or below `prefix` is `category` / `group`.
pub(super) struct Rule {
    /// Absolute (`/...`) or relative to a home directory.
    pub prefix: &'static str,
    pub category: Category,
    pub group: u8,
    pub owner: Option<&'static str>,
    /// A broad rule that only claims what nothing else does: below it a file
    /// with a known extension keeps that extension's category, a model file
    /// is an AI model, and a package keeps its package type. Strong rules
    /// claim everything below them.
    pub weak: bool,
    /// The group's usual Safe level does not apply here: the space stays
    /// Review, as it was before this rule existed (see
    /// `safety::safety_for`).
    pub keep_review: bool,
}

impl Rule {
    /// True when the prefix is relative to a home directory.
    pub fn is_home(&self) -> bool {
        !self.prefix.starts_with('/')
    }
}

const fn rule(
    prefix: &'static str,
    category: Category,
    group: u8,
    owner: Option<&'static str>,
) -> Rule {
    Rule {
        prefix,
        category,
        group,
        owner,
        weak: false,
        keep_review: false,
    }
}

const fn dev(prefix: &'static str, group: u8) -> Rule {
    rule(prefix, Category::Developer, group, None)
}

/// `r`, made [`Rule::weak`].
const fn weak(r: Rule) -> Rule {
    Rule { weak: true, ..r }
}

/// `r`, with [`Rule::keep_review`].
const fn review(r: Rule) -> Rule {
    Rule {
        keep_review: true,
        ..r
    }
}

/// App data: weak, owned by the app the path names (see
/// `super::app_data_owner`).
const fn app_data(prefix: &'static str) -> Rule {
    weak(rule(prefix, Category::Apps, APP_DATA, None))
}

const fn system(prefix: &'static str, group: u8) -> Rule {
    rule(prefix, Category::SystemInternals, group, None)
}

const fn audio(prefix: &'static str) -> Rule {
    rule(prefix, Category::Audio, NONE, None)
}

/// The home rule whose app data areas are named by their first component
/// (`~/Library/<area>/<app>`), unlike the other app data rules
/// (`<prefix>/<app>`).
pub(super) const LIBRARY: &str = "Library";

/// The fallback for a hidden folder directly in a home (`~/.<name>`) that no
/// rule in [`RULES`] claims; see `super::match_rule`.
pub(super) const HIDDEN_HOME: Rule = weak(dev("", EDITORS_AND_TOOLS));

/// Extensions (lower case, with the dot) of machine learning model files and
/// packages: Developer › AI models wherever no strong rule claims them.
pub(super) const MODEL_EXTENSIONS: [&str; 6] = [
    ".onnx",
    ".onnx_data",
    ".gguf",
    ".safetensors",
    ".mlmodel",
    ".mlpackage",
];

/// All path rules. Order does not matter: the longest matching prefix wins.
pub(super) const RULES: &[Rule] = &[
    // Developer.
    rule(
        "Library/Containers/com.docker.docker",
        Category::Developer,
        DOCKER,
        Some("Docker"),
    ),
    rule(
        "Library/Developer/Xcode",
        Category::Developer,
        XCODE,
        Some("Xcode"),
    ),
    rule(
        "Library/Developer/CoreSimulator",
        Category::Developer,
        SIMULATORS,
        Some("Xcode"),
    ),
    dev(".ollama", AI_MODELS),
    dev(".cache/huggingface", AI_MODELS),
    dev(".lmstudio", AI_MODELS),
    dev(".npm", PACKAGE_MANAGERS),
    dev(".cargo/registry", PACKAGE_MANAGERS),
    dev("Library/Caches/Homebrew", PACKAGE_MANAGERS),
    dev("Library/Caches/pip", PACKAGE_MANAGERS),
    dev(".pnpm-store", PACKAGE_MANAGERS),
    dev("go/pkg/mod", PACKAGE_MANAGERS),
    dev("Library/Caches/CocoaPods", PACKAGE_MANAGERS),
    dev(".gradle/caches", PACKAGE_MANAGERS),
    dev(".rustup", TOOLCHAINS),
    dev(".nvm", TOOLCHAINS),
    dev(".pyenv", TOOLCHAINS),
    dev("Library/Java/JavaVirtualMachines", TOOLCHAINS),
    dev(".vscode/extensions", EDITORS_AND_TOOLS),
    dev("Library/Caches/JetBrains", EDITORS_AND_TOOLS),
    // System internals.
    rule("/private/var/vm", Category::SystemInternals, SWAP, None),
    rule(
        "/.Spotlight-V100",
        Category::SystemInternals,
        SPOTLIGHT,
        None,
    ),
    rule("/.fseventsd", Category::SystemInternals, FSEVENTS, None),
    rule(
        "/System/Library/AssetsV2",
        Category::SystemInternals,
        APPLE_INTELLIGENCE,
        None,
    ),
    rule("/private/var/log", Category::SystemInternals, LOGS, None),
    rule("Library/Logs", Category::SystemInternals, LOGS, None),
    // Caches and temp.
    rule("Library/Caches", Category::CachesTemp, APP_CACHES, None),
    rule("/Library/Caches", Category::CachesTemp, SYSTEM_CACHES, None),
    rule(
        "/private/var/folders",
        Category::CachesTemp,
        TEMPORARY,
        None,
    ),
    rule(".Trash", Category::CachesTemp, TRASH, None),
    // Backups.
    rule(
        "Library/Application Support/MobileSync/Backup",
        Category::Backups,
        IPHONE_BACKUPS,
        None,
    ),
    rule(
        "Library/iTunes/iPhone Software Updates",
        Category::Backups,
        IOS_UPDATES,
        None,
    ),
    // Messages.
    rule(
        "Library/Messages/Attachments",
        Category::Messages,
        MESSAGES_ATTACHMENTS,
        None,
    ),
    rule("Library/Mail", Category::Messages, MAIL, None),
    rule(
        "Library/Containers/net.whatsapp.WhatsApp",
        Category::Messages,
        WHATSAPP,
        None,
    ),
    // Cloud.
    rule(
        "Library/Mobile Documents",
        Category::Cloud,
        ICLOUD_DRIVE,
        None,
    ),
    rule("Library/CloudStorage", Category::Cloud, NONE, None),
    // Apps. The owner is the app name, see `super::app_name`.
    rule("/Applications", Category::Apps, NONE, None),
    rule("Applications", Category::Apps, NONE, None),
    // Rules version 2.
    // App data. The owner is the app the path names, see
    // `super::app_data_owner`; `LIBRARY` is the fallback for the rest of
    // `~/Library`.
    app_data(LIBRARY),
    app_data("Library/Application Support"),
    app_data("Library/Containers"),
    app_data("Library/Group Containers"),
    app_data("Library/Saved Application State"),
    app_data("Library/WebKit"),
    app_data("Library/HTTPStorages"),
    app_data("Library/Preferences"),
    app_data("/Library/Application Support"),
    rule("Library/Messages", Category::Messages, NONE, None),
    rule(
        "Library/Group Containers/group.net.whatsapp.WhatsApp.shared",
        Category::Messages,
        WHATSAPP,
        None,
    ),
    // Developer tools.
    rule(
        "Library/Developer",
        Category::Developer,
        XCODE,
        Some("Xcode"),
    ),
    dev("/opt/homebrew", TOOLCHAINS),
    dev("/usr/local/Homebrew", TOOLCHAINS),
    dev("/usr/local/Cellar", TOOLCHAINS),
    dev("/usr/local/Caskroom", TOOLCHAINS),
    dev("/Library/Developer", TOOLCHAINS),
    dev("/Library/Frameworks/Python.framework", TOOLCHAINS),
    dev("/Library/Java", TOOLCHAINS),
    review(dev("Library/pnpm", PACKAGE_MANAGERS)),
    review(dev(".cache/uv", PACKAGE_MANAGERS)),
    review(dev(".cache/pip", PACKAGE_MANAGERS)),
    weak(review(rule(
        ".cache",
        Category::CachesTemp,
        APP_CACHES,
        None,
    ))),
    // System folders.
    system("/private/var", SYSTEM_DATABASES),
    system("/private/var/db", SYSTEM_DATABASES),
    system("/private/var/db/diagnostics", LOGS),
    system("/private/var/db/uuidtext", LOGS),
    review(system("/Library/Logs", LOGS)),
    system("Library/Metadata/CoreSpotlight", SYSTEM_DATABASES),
    system("Library/Biome", SYSTEM_DATABASES),
    system("Library/DuetExpertCenter", SYSTEM_DATABASES),
    weak(rule("/private/tmp", Category::CachesTemp, TEMPORARY, None)),
    // Audio: Logic and GarageBand sounds, sample libraries.
    audio("/Library/Application Support/Logic"),
    audio("/Library/Application Support/GarageBand"),
    audio("Library/Application Support/Logic"),
    audio("Library/Application Support/GarageBand"),
    audio("/Library/Audio"),
    audio("Library/Audio"),
];

/// Names that make a directory a project root (besides `*.xcodeproj`).
pub(super) const PROJECT_MARKERS: [&str; 12] = [
    ".git",
    "Cargo.toml",
    "package.json",
    "go.mod",
    "pyproject.toml",
    "requirements.txt",
    "Gemfile",
    "pom.xml",
    "build.gradle",
    "Package.swift",
    "CMakeLists.txt",
    // CocoaPods: `Pods/` beside it is dependencies (`pod install`).
    "Podfile",
];

/// Folder names that are dependencies when a direct child of a project root.
pub(super) const DEPENDENCY_DIRS: [&str; 5] = ["node_modules", ".venv", "venv", "Pods", "vendor"];

/// Folder names that are build output when a direct child of a project root.
pub(super) const BUILD_DIRS: [&str; 7] = [
    "target",
    "build",
    "dist",
    ".next",
    "DerivedData",
    "__pycache__",
    ".gradle",
];

/// Extension lists (lower case, no dot) per category.
pub(super) const EXTENSIONS: [(Category, &[&str]); 5] = [
    (
        Category::Videos,
        &[
            "mov", "mp4", "m4v", "mkv", "avi", "webm", "mts", "braw", "r3d",
        ],
    ),
    (
        Category::Photos,
        &[
            "jpg", "jpeg", "heic", "heif", "png", "gif", "tiff", "webp", "raw", "cr2", "cr3",
            "nef", "arw", "dng", "raf", "orf", "psd", "sketch", "afphoto",
        ],
    ),
    (
        Category::Audio,
        &[
            "mp3", "m4a", "aac", "wav", "aiff", "aif", "flac", "alac", "ogg", "logicx", "band",
        ],
    ),
    (
        Category::Documents,
        &[
            "pdf", "doc", "docx", "pages", "key", "numbers", "xls", "xlsx", "ppt", "pptx", "txt",
            "md", "rtf", "epub", "csv",
        ],
    ),
    (
        Category::Archives,
        &[
            "zip", "7z", "rar", "tar", "gz", "tgz", "xz", "bz2", "dmg", "pkg", "iso", "ipsw", "xip",
        ],
    ),
];
