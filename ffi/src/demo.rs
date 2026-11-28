//! Demo mode (`EngineConfig::demo`): one made-up Mac for the DEBUG app's
//! product screenshots, never the real disk.
//!
//! The index is built in memory at real-looking paths (a home at
//! [`DEMO_HOME`], which doesn't exist on this Mac, so nothing that later
//! reads a path reads a real file), classified as that user; the container
//! is a 494 GB disk with about 72 GB free whose macOS volumes and swap fit
//! the index. Demo mode never scans, saves a snapshot or watches the disk.
//! Only the DEBUG app turns it on (`-GrainDemo YES`); the Release app's
//! launch arguments ignore that key.

#![deny(unsafe_code)]

use grain_core::accounting::{self, Accounting, Container, Volume};
use grain_core::index::{flags, BundleInfo, Index, IndexBuilder, NodeId};
use grain_core::scan::attrs::{ObjType, RawEntry};
use grain_core::{classify, safety};
use std::collections::HashMap;
use std::path::Path;

/// The made-up user's home.
pub(crate) const DEMO_HOME: &str = "/Users/demo";
/// How old the demo "snapshot" is: scanned two hours ago.
pub(crate) const DEMO_AGE_SECS: u64 = 2 * 3_600;

const GB: f64 = 1e9;
const DAY: i64 = 86_400;
/// The disk.
const CAPACITY: u64 = 494_380_000_000;
/// The Data volume's bytes the index doesn't see.
const UNATTRIBUTED: u64 = 1_100_000_000;
/// Purgeable space macOS could free.
const PURGEABLE: u64 = 3_400_000_000;
/// The free space the tree is sized for.
#[cfg(test)]
const FREE: u64 = 72_400_000_000;
/// The macOS volumes (sealed system, Preboot, Recovery) and swap.
const SYSTEM: u64 = 16_500_000_000;
const PREBOOT: u64 = 7_900_000_000;
const RECOVERY: u64 = 1_300_000_000;
const VM: u64 = 2_000_000_000;

/// The demo disk's index, classified and with safety levels, its ages
/// counted back from `now` (Unix seconds).
pub(crate) fn index(now: i64) -> Index {
    let mut t = Tree::new(now);
    t.build();
    t.finish()
}

/// The demo disk's container: its volumes, and the free space left after
/// them and the index's `scanned` bytes.
pub(crate) fn container(scanned: u64) -> Container {
    let volume = |name: &str, uuid: &str, role: &str, in_use: u64| Volume {
        name: name.into(),
        uuid: uuid.into(),
        roles: vec![role.into()],
        in_use,
    };
    let data = scanned.saturating_add(UNATTRIBUTED);
    let used = data + SYSTEM + PREBOOT + RECOVERY + VM;
    Container {
        capacity: CAPACITY,
        free: CAPACITY.saturating_sub(used),
        volumes: vec![
            volume("Macintosh HD", "DEMO-SYSTEM", "System", SYSTEM),
            volume("Macintosh HD - Data", "DEMO-DATA", "Data", data),
            volume("Preboot", "DEMO-PREBOOT", "Preboot", PREBOOT),
            volume("Recovery", "DEMO-RECOVERY", "Recovery", RECOVERY),
            volume("VM", "DEMO-VM", "VM", VM),
        ],
        booted_data_uuid: Some("DEMO-DATA".into()),
        booted_system_uuid: Some("DEMO-SYSTEM".into()),
    }
}

/// The accounting of `index` on the demo disk.
pub(crate) fn accounting(index: &Index) -> Accounting {
    let scanned = crate::checked::root_bytes(index);
    accounting::account(index, container(scanned), Some(PURGEABLE), Vec::new())
}

/// What the tree is sized for, for the test that keeps it so.
#[cfg(test)]
pub(crate) const TARGET_FREE: u64 = FREE;

/// An index built from display paths, like the core testkit's
/// `VirtualTree`, without the testkit.
struct Tree {
    builder: IndexBuilder,
    ids: HashMap<String, NodeId>,
    flags: HashMap<NodeId, u16>,
    bundles: Vec<(NodeId, BundleInfo)>,
    now: i64,
    inode: u64,
    /// A small deterministic generator for sizes and ages.
    seed: u64,
}

impl Tree {
    fn new(now: i64) -> Tree {
        let builder = IndexBuilder::new(Path::new("/System/Volumes/Data"));
        let mut ids = HashMap::new();
        ids.insert(String::new(), builder.root());
        Tree {
            builder,
            ids,
            flags: HashMap::new(),
            bundles: Vec::new(),
            now,
            inode: 100,
            seed: 7,
        }
    }

    fn next(&mut self) -> u64 {
        self.seed = self
            .seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.seed >> 33
    }

    /// A factor between 0.6 and 1.4.
    fn jitter(&mut self) -> f64 {
        0.6 + (self.next() % 800) as f64 / 1000.0
    }

    fn key(path: &str) -> String {
        let full = match path.strip_prefix('~') {
            Some(rest) => format!("{DEMO_HOME}{rest}"),
            None => path.to_string(),
        };
        full.trim_matches('/').to_string()
    }

    fn add(&mut self, path: &str, kind: ObjType, bytes: u64, days: u32, bits: u16) -> NodeId {
        let key = Self::key(path);
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let (parent, name) = key.rsplit_once('/').unwrap_or(("", &key));
        let parent_id = match self.ids.get(parent) {
            Some(&id) => id,
            None => self.add(&format!("/{parent}"), ObjType::Dir, 0, days, 0),
        };
        let parent_flags = self.flags.get(&parent_id).copied().unwrap_or(0);
        let inherited = if parent_flags & (flags::PACKAGE | flags::IN_PACKAGE) != 0 {
            flags::IN_PACKAGE
        } else {
            0
        };
        let bits = bits | inherited;
        self.inode += 1;
        let e = RawEntry {
            name: name.as_bytes().to_vec(),
            kind,
            dev: 1,
            inode: self.inode,
            link_count: 1,
            logical: bytes,
            allocated: bytes,
            private_size: None,
            clone_id: None,
            mtime: self.now - i64::from(days) * DAY,
            flags: 0,
            mount_point: false,
        };
        let id = self.builder.add(parent_id, &e, bits);
        self.flags.insert(id, bits);
        self.ids.insert(key, id);
        id
    }

    /// A file of `gb` GB, modified `days` days ago.
    fn file(&mut self, path: &str, gb: f64, days: u32) {
        self.add(path, ObjType::File, (gb * GB) as u64, days, 0);
    }

    /// A package folder (`.photoslibrary`, `.fcpbundle`).
    fn package(&mut self, path: &str) {
        self.add(path, ObjType::Dir, 0, 0, flags::PACKAGE);
    }

    /// `count` files named `name(i)` in `dir`, `gb` GB in all, sizes and
    /// ages spread around their mean (`days` the newest).
    fn spread(&mut self, dir: &str, count: u32, gb: f64, days: u32, name: impl Fn(u32) -> String) {
        let weights: Vec<f64> = (0..count).map(|_| self.jitter()).collect();
        let sum: f64 = weights.iter().sum();
        for (i, w) in (0..count).zip(weights) {
            let age = days + (self.next() % 90) as u32;
            self.file(&format!("{dir}/{}", name(i)), gb * w / sum, age);
        }
    }

    /// An app in /Applications with a bundle id, `gb` GB inside.
    fn app(&mut self, name: &str, bundle_id: &str, gb: f64, days: u32) {
        let path = format!("/Applications/{name}.app");
        let id = self.add(&path, ObjType::Dir, 0, days, flags::PACKAGE);
        self.bundles.push((
            id,
            BundleInfo {
                id: bundle_id.into(),
                name: name.into(),
                display_name: name.into(),
            },
        ));
        self.file(&format!("{path}/Contents/MacOS/{name}"), gb * 0.12, days);
        self.file(
            &format!("{path}/Contents/Frameworks/Frameworks.bin"),
            gb * 0.58,
            days,
        );
        self.file(
            &format!("{path}/Contents/Resources/Assets.car"),
            gb * 0.30,
            days,
        );
    }

    fn finish(self) -> Index {
        let mut index = self.builder.finish();
        for (id, info) in self.bundles {
            index.set_bundle(id, info);
        }
        classify::apply_as(&mut index, DEMO_HOME);
        safety::apply_as(&mut index, DEMO_HOME);
        index
    }

    fn build(&mut self) {
        self.apps();
        self.developer();
        self.photos();
        self.videos();
        self.documents();
        self.audio();
        self.projects();
        self.the_rest();
        self.system();
    }

    fn apps(&mut self) {
        let apps: [(&str, &str, f64, u32); 27] = [
            ("Xcode", "com.apple.dt.Xcode", 12.6, 9),
            ("Final Cut Pro", "com.apple.FinalCut", 6.2, 30),
            ("Adobe Photoshop 2026", "com.adobe.Photoshop", 4.8, 21),
            (
                "DaVinci Resolve",
                "com.blackmagic-design.DaVinciResolve",
                4.4,
                250,
            ),
            ("Logic Pro", "com.apple.logic10", 3.1, 45),
            ("iMovie", "com.apple.iMovieApp", 3.0, 120),
            ("Android Studio", "com.google.android.studio", 2.9, 75),
            ("Microsoft Word", "com.microsoft.Word", 2.5, 14),
            (
                "Adobe Lightroom Classic",
                "com.adobe.LightroomClassicCC7",
                2.3,
                18,
            ),
            ("Microsoft Excel", "com.microsoft.Excel", 2.3, 14),
            ("Docker", "com.docker.docker", 2.1, 3),
            ("Microsoft Outlook", "com.microsoft.Outlook", 2.1, 14),
            ("Microsoft PowerPoint", "com.microsoft.Powerpoint", 1.9, 14),
            ("GarageBand", "com.apple.garageband10", 1.6, 200),
            ("Google Chrome", "com.google.Chrome", 1.5, 2),
            ("Blender", "org.blenderfoundation.blender", 1.4, 90),
            ("Keynote", "com.apple.iWork.Keynote", 0.7, 30),
            ("Visual Studio Code", "com.microsoft.VSCode", 0.65, 4),
            ("Pages", "com.apple.iWork.Pages", 0.6, 30),
            ("Figma", "com.figma.Desktop", 0.55, 5),
            ("Slack", "com.tinyspeck.slackmacgap", 0.52, 2),
            ("Numbers", "com.apple.iWork.Numbers", 0.5, 30),
            ("Notion", "notion.id", 0.45, 8),
            ("Spotify", "com.spotify.client", 0.42, 6),
            ("Discord", "com.hnc.Discord", 0.4, 11),
            ("zoom.us", "us.zoom.xos", 0.32, 25),
            ("1Password", "com.1password.1password", 0.3, 10),
        ];
        for (name, id, gb, days) in apps {
            self.app(name, id, gb, days);
        }
        // App data: Apps › App data (System Data in System Settings).
        let support = "~/Library/Application Support";
        self.spread(&format!("{support}/Slack/IndexedDB"), 6, 0.9, 1, |i| {
            format!("data{i}.ldb")
        });
        self.file(
            &format!("{support}/Slack/Service Worker/CacheStorage.db"),
            0.5,
            1,
        );
        self.spread(
            &format!("{support}/Google/Chrome/Default"),
            5,
            1.1,
            1,
            |i| format!("History-{i}"),
        );
        self.file(
            &format!("{support}/Figma/DesktopProfile/v35/blobs.db"),
            0.4,
            3,
        );
        self.file(
            &format!("{support}/Code/User/workspaceStorage/state.vscdb"),
            0.3,
            4,
        );
    }

    fn developer(&mut self) {
        let xcode = "~/Library/Developer/Xcode";
        for (name, gb) in [
            ("Storefront-bxqcjhfwzv", 6.4),
            ("Recipes-gkqzbaxoyl", 5.1),
            ("WeatherKitDemo-dkyhfpqrml", 3.6),
            ("Website-iOS-aqzmnbvcxw", 2.1),
        ] {
            let dir = format!("{xcode}/DerivedData/{name}");
            self.file(
                &format!("{dir}/Build/Intermediates.noindex/data.bin"),
                gb * 0.62,
                6,
            );
            self.file(
                &format!("{dir}/Build/Products/Debug-iphonesimulator/app.bin"),
                gb * 0.2,
                6,
            );
            self.file(
                &format!("{dir}/Index.noindex/DataStore/records.db"),
                gb * 0.18,
                6,
            );
        }
        self.file(
            &format!("{xcode}/iOS DeviceSupport/iPhone17,1 26.1 (23B85)/Symbols.bin"),
            3.9,
            20,
        );
        self.file(
            &format!("{xcode}/iOS DeviceSupport/iPhone16,2 18.6 (22G86)/Symbols.bin"),
            2.4,
            160,
        );
        self.file(
            &format!("{xcode}/Archives/2026-09-14/Recipes 14-09-2026.xcarchive/Products.bin"),
            1.5,
            75,
        );
        for (uuid, gb) in [
            ("4C1E5F0A-7B2D-4E8F-9A3C-1D2E3F4A5B6C", 0.9),
            ("8F2A6B1C-3D4E-4F5A-8B9C-0D1E2F3A4B5C", 0.7),
            ("C3D4E5F6-0718-4293-A4B5-C6D7E8F90A1B", 0.4),
        ] {
            self.file(
                &format!("~/Library/Developer/CoreSimulator/Devices/{uuid}/data/Containers.bin"),
                gb,
                40,
            );
        }
        // Docker's disk: Developer › Docker.
        self.file(
            "~/Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw",
            16.2,
            0,
        );
        self.spread("~/.npm/_cacache/content-v2", 4, 1.3, 7, |i| {
            format!("sha512-{i}")
        });
        self.file("~/Library/Caches/Homebrew/downloads/bottles.tar", 0.9, 12);
        self.file("~/.vscode/extensions/extensions.bin", 0.6, 4);
    }

    fn photos(&mut self) {
        let lib = "~/Pictures/Photos Library.photoslibrary";
        self.package(lib);
        for d in 0..16u32 {
            let dir = format!("{lib}/originals/{d:X}");
            self.spread(&dir, 24, 3.55, 2 + d * 20, |i| {
                format!("IMG_{}.heic", 4000 + d * 24 + i)
            });
        }
        self.file(&format!("{lib}/database/Photos.sqlite"), 0.6, 0);
        self.file(&format!("{lib}/resources/derivatives/thumbs.bin"), 0.4, 0);
        self.spread("~/Pictures/Lightroom/Iceland 2026", 40, 3.4, 95, |i| {
            format!("DSC_{:04}.dng", 1200 + i)
        });
        self.spread("~/Pictures/Exports", 30, 1.4, 20, |i| {
            format!("Export {:03}.jpg", i + 1)
        });
        self.spread("~/Desktop/Screenshots", 60, 0.9, 1, |i| {
            format!(
                "Screenshot 2026-11-{:02} at 10.{:02}.png",
                1 + i % 27,
                i % 60
            )
        });
    }

    fn videos(&mut self) {
        let lib = "~/Movies/Family Trip 2026.fcpbundle";
        self.package(lib);
        self.spread(&format!("{lib}/Original Media"), 18, 21.0, 40, |i| {
            format!("C{:04}.mov", 100 + i)
        });
        self.file(&format!("{lib}/Render Files/render.mov"), 6.4, 40);
        self.spread("~/Movies/Drone footage", 14, 12.5, 120, |i| {
            format!("DJI_{:04}.mp4", 300 + i)
        });
        self.spread("~/Movies/Screen Recordings", 22, 7.8, 3, |i| {
            format!("Screen Recording 2026-10-{:02}.mov", 1 + i)
        });
        let imovie = "~/Movies/iMovie Library.imovielibrary";
        self.package(imovie);
        self.spread(
            &format!("{imovie}/Birthday/Original Media"),
            9,
            9.5,
            300,
            |i| format!("clip-{i}.mov"),
        );
        self.spread("~/Movies/Exports", 6, 6.2, 30, |i| {
            format!("Final cut v{}.mp4", i + 1)
        });
        self.file("~/Downloads/Conference keynote 2026.mp4", 2.4, 50);
        // A copy the Duplicates screen finds.
        self.file("~/Movies/Exports/Family Trip – final.mp4", 2.2, 38);
        self.file("~/Desktop/Family Trip – final.mp4", 2.2, 36);
    }

    fn documents(&mut self) {
        let docs = "~/Documents";
        self.spread(&format!("{docs}/Taxes 2025"), 14, 0.35, 200, |i| {
            format!("Statement {:02}.pdf", i + 1)
        });
        for (name, gb) in [
            ("Quarterly review.key", 1.4),
            ("Roadmap 2027.key", 0.9),
            ("Brand guidelines.pdf", 0.6),
            ("Budget 2026.numbers", 0.2),
            ("Research notes.pages", 0.3),
        ] {
            self.file(&format!("{docs}/Work/{name}"), gb, 12);
        }
        self.spread(&format!("{docs}/Books"), 48, 3.2, 300, |i| {
            format!("Book {:02}.epub", i + 1)
        });
        self.spread(&format!("{docs}/Scans"), 80, 1.6, 150, |i| {
            format!("Scan {:03}.pdf", i + 1)
        });
        self.spread(&format!("{docs}/Design/Mockups"), 24, 6.8, 30, |i| {
            format!("Mockup {:02}.pdf", i + 1)
        });
        self.spread(&format!("{docs}/Course material"), 36, 5.4, 400, |i| {
            format!("Lecture {:02}.pptx", i + 1)
        });
        self.spread(&format!("{docs}/Archive"), 120, 1.6, 700, |i| {
            format!("Report {:03}.docx", i + 1)
        });
    }

    fn audio(&mut self) {
        let music = "~/Music/Music/Media.localized/Music";
        for (artist, gb) in [
            ("Nils Frahm", 1.6),
            ("Khruangbin", 1.4),
            ("Bonobo", 1.9),
            ("Radiohead", 2.6),
            ("Fleetwood Mac", 1.3),
            ("Various Artists", 2.2),
        ] {
            self.spread(&format!("{music}/{artist}"), 30, gb, 500, |i| {
                format!("{:02} Track {:02}.m4a", i + 1, i + 1)
            });
        }
        self.spread(
            "/Library/Application Support/Logic/Sampler Instruments",
            40,
            7.2,
            400,
            |i| format!("Instrument {:02}.aif", i + 1),
        );
        self.spread(
            "/Library/Application Support/GarageBand/Instrument Library",
            20,
            2.1,
            600,
            |i| format!("Loop {:02}.aif", i + 1),
        );
        self.spread("~/Music/Logic", 8, 3.6, 60, |i| {
            format!("Song idea {}.logicx", i + 1)
        });
        self.spread("~/Music/Podcasts", 30, 0.9, 30, |i| {
            format!("Episode {:03}.mp3", 100 + i)
        });
    }

    fn projects(&mut self) {
        let p = "~/Projects";
        // A web app: dependencies and build output beside the source.
        self.file(&format!("{p}/Website/package.json"), 0.000_002, 2);
        self.dir_files(&format!("{p}/Website/node_modules"), 1.9, 2);
        self.dir_files(&format!("{p}/Website/.next"), 0.8, 2);
        self.dir_files(&format!("{p}/Website/src"), 0.12, 1);
        self.dir_files(&format!("{p}/Website/public"), 0.6, 9);
        // An iOS app.
        self.file(
            &format!("{p}/Recipes/Recipes.xcodeproj/project.pbxproj"),
            0.000_1,
            3,
        );
        self.dir_files(&format!("{p}/Recipes/build"), 1.2, 3);
        self.dir_files(&format!("{p}/Recipes/Recipes"), 0.5, 3);
        // Machine learning experiments.
        self.file(
            &format!("{p}/ml-experiments/pyproject.toml"),
            0.000_002,
            220,
        );
        self.dir_files(&format!("{p}/ml-experiments/.venv"), 4.6, 220);
        self.dir_files(&format!("{p}/ml-experiments/checkpoints"), 8.4, 220);
        self.dir_files(&format!("{p}/ml-experiments/data"), 9.4, 240);
        // A game in Rust.
        self.file(&format!("{p}/game-engine/Cargo.toml"), 0.000_002, 14);
        self.dir_files(&format!("{p}/game-engine/target"), 7.6, 14);
        self.dir_files(&format!("{p}/game-engine/assets"), 1.4, 40);
        self.dir_files(&format!("{p}/game-engine/src"), 0.08, 14);
        // An old site no one has touched in a year.
        self.file(&format!("{p}/old-portfolio/package.json"), 0.000_002, 420);
        self.dir_files(&format!("{p}/old-portfolio/node_modules"), 1.1, 420);
        self.dir_files(&format!("{p}/old-portfolio/dist"), 0.3, 420);
    }

    /// A few files of `gb` GB in all in `dir`, named for what they are.
    fn dir_files(&mut self, dir: &str, gb: f64, days: u32) {
        let base = dir.rsplit('/').next().unwrap_or_default().to_string();
        let names: &[&str] = match base.as_str() {
            "node_modules" => &[
                "next",
                "react-dom",
                "typescript",
                "@swc",
                "esbuild",
                "sharp",
            ],
            ".next" | "dist" | "build" | "target" => &["cache", "static", "server", "debug"],
            ".venv" => &["torch", "numpy", "transformers", "pandas"],
            "checkpoints" => &["epoch-10.pt", "epoch-20.pt", "epoch-30.pt", "best.pt"],
            "data" => &["train.parquet", "validation.parquet", "images.tar"],
            "assets" => &["textures", "models", "sounds"],
            "public" => &["images", "videos", "fonts"],
            _ => &["main", "views", "models", "resources"],
        };
        let n = names.len() as u32;
        let names: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        self.spread(dir, n, gb, days, |i| names[i as usize].clone());
    }

    fn the_rest(&mut self) {
        // Messages and Mail.
        self.spread("~/Library/Messages/Attachments", 40, 6.4, 10, |i| {
            format!("{:02}/IMG_{i}.heic", i % 16)
        });
        self.spread("~/Library/Mail/V10/Mailboxes", 12, 2.6, 1, |i| {
            format!("Inbox {i}.mbox")
        });
        // iCloud Drive.
        let cloud = "~/Library/Mobile Documents/com~apple~CloudDocs";
        self.spread(&format!("{cloud}/Shared"), 30, 7.4, 40, |i| {
            format!("Shared {:02}.pdf", i + 1)
        });
        self.spread(&format!("{cloud}/Family photos"), 60, 6.1, 200, |i| {
            format!("Photo {:03}.jpg", i + 1)
        });
        // An iPhone backup.
        self.spread(
            "~/Library/Application Support/MobileSync/Backup/00008120-001A2B3C4D5E801E",
            16,
            17.2,
            9,
            |i| format!("{:02x}", i * 16),
        );
        // Downloads.
        for (name, gb, days) in [
            ("Xcode_26.1.xip", 3.1, 20),
            ("ubuntu-24.04-desktop-arm64.iso", 2.9, 140),
            ("Photos export.zip", 2.4, 60),
            ("Blender-4.3-macos-arm64.dmg", 0.4, 90),
            ("Figma-installer.dmg", 0.3, 160),
            ("Fonts.zip", 0.2, 300),
        ] {
            self.file(&format!("~/Downloads/{name}"), gb, days);
        }
        // Copies the Duplicates screen finds.
        self.file(&format!("{cloud}/Installers/Xcode_26.1.xip"), 3.1, 24);
        self.file("~/Downloads/Brand guidelines.pdf", 0.6, 40);
        // Caches and temp.
        let caches = "~/Library/Caches";
        self.spread(
            &format!("{caches}/com.spotify.client/Data"),
            8,
            2.1,
            1,
            |i| format!("{i:02x}.file"),
        );
        self.spread(
            &format!("{caches}/Google/Chrome/Default/Cache"),
            6,
            1.2,
            0,
            |i| format!("data_{i}"),
        );
        self.file(
            &format!("{caches}/com.tinyspeck.slackmacgap/Cache.db"),
            0.6,
            0,
        );
        self.file(&format!("{caches}/com.apple.Safari/WebKitCache.db"), 0.3, 2);
        self.file(&format!("{caches}/com.figma.Desktop/Cache.db"), 0.3, 5);
        self.file(
            "/private/var/folders/q8/7k2m9x1n5d3f_b8w4c6h0000gn/T/TemporaryItems.bin",
            1.4,
            1,
        );
        self.file("/Library/Caches/com.apple.iconservices.store", 0.6, 30);
        self.spread("~/.Trash", 5, 1.3, 4, |i| {
            format!("Old draft {}.mov", i + 1)
        });
        // Other.
        self.file("~/Downloads/router-firmware-v2.bin", 0.4, 200);
    }

    fn system(&mut self) {
        self.file("/.Spotlight-V100/Store-V2/index.db", 1.4, 0);
        self.file("/private/var/db/uuidtext/dsc.bin", 0.8, 0);
        self.file("/private/var/db/analyticsd/store.db", 0.7, 0);
        self.file("/private/var/log/system.log", 0.3, 0);
        self.file("~/Library/Logs/DiagnosticReports/reports.bin", 0.4, 2);
        self.file("/.fseventsd/events.bin", 0.2, 0);
        self.file("~/Library/Biome/streams/biome.db", 0.5, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_795_000_000;

    fn gb(b: u64) -> f64 {
        b as f64 / GB
    }

    #[test]
    fn the_demo_disk_adds_up_to_a_494_gb_mac_with_about_72_gb_free() {
        let index = index(NOW);
        let acc = accounting(&index);
        let s = &acc.settings;
        eprintln!(
            "scanned {:.1} free {:.1} macos {:.1} system data {:.1} else {:.1}",
            gb(acc.scanned),
            gb(acc.container.free),
            gb(s.macos),
            gb(s.system_data),
            gb(s.everything_else)
        );
        for (cat, bytes) in classify::category_totals(&index) {
            eprintln!("  {:?} {:.1}", cat, gb(bytes));
        }
        assert_eq!(acc.container.capacity, CAPACITY);
        let free = gb(acc.container.free);
        assert!(
            (70.0..75.0).contains(&free),
            "free {free:.1} GB, want about {:.0}",
            gb(TARGET_FREE)
        );
        assert!(
            (24.0..28.0).contains(&gb(s.macos)),
            "macOS {:.1}",
            gb(s.macos)
        );
        assert!(
            (35.0..41.0).contains(&gb(s.system_data)),
            "System Data {:.1}",
            gb(s.system_data)
        );
        assert_eq!(acc.unattributed, UNATTRIBUTED);
    }

    #[test]
    fn the_demo_home_is_not_this_macs() {
        assert!(!Path::new(DEMO_HOME).exists());
    }
}
