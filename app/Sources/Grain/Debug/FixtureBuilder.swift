#if DEBUG
import Foundation

/// Writes the shared test fixture: the mockup's disk (`TREE` in
/// docs/mockups/grain-disk-map.html) as a real folder tree, scaled so that
/// 1 mockup GB is 40 KB (about 36 MB in all). Tests call it directly; the
/// DEBUG app builds it when launched with `-GrainFixture <dir>`.
///
/// Categories come from file extensions and project markers only, never
/// from paths under `$HOME`: Videos, Photos, Documents, Audio, Archives and
/// Projects; every other mockup category ends up as Other. The tree also
/// holds the special cases later tests rely on: a `.photoslibrary` package,
/// one folder of 2,000 files, a hard-linked pair, a symlink, a name with
/// an emoji and a combining accent, and a duplicate group (two identical
/// copies of one 1 MB file, the minimum size).
///
/// The structure and contents are the same on every build; modification
/// dates are the mockup's ages ("months ago") counted back from the build.
/// The builder only ever creates files: it writes into a missing or empty
/// folder and refuses any other.
enum FixtureBuilder {
    enum Failure: Error, CustomStringConvertible {
        /// The folder holds something other than a finished fixture.
        case notAFixture(String)

        var description: String {
            switch self {
            case .notAFixture(let path):
                "\(path) is not empty and is not a Grain fixture; choose an empty or missing folder"
            }
        }
    }

    /// Written last: a folder that has it holds a finished fixture.
    static let markerName = ".grain-fixture"
    /// Bytes per mockup GB.
    static let bytesPerGB = 40_000.0

    /// The special cases, relative to the root.
    static let photosLibrary = "Photos/Photos Library.photoslibrary"
    static let manyFilesFolder = "Photos/Screenshots/2025"
    static let manyFilesCount = 2_000
    static let hardLinkPair = ("Documents/PDFs.pdf", "Documents/PDFs (hard link).pdf")
    static let symlink = "Documents/Latest scan.pdf"
    static let oddNameFolder = "Videos/Camera footage"
    /// "Café" with a combining acute accent (NFD), and an emoji.
    static let oddName = "Cafe\u{0301} 🎬 day.mov"
    /// Identical copies, content unlike any other file's (stage 3c), in
    /// the largest category so the map's blocks barely move.
    static let duplicateCopies = ["Videos/Exports/Tokyo trip export.mov", "Videos/Tokyo trip export.mov"]
    static let duplicateBytes = 1_000_000

    /// Build the fixture at `root` unless a finished one is already there.
    static func buildIfMissing(at root: URL) throws {
        let fm = FileManager.default
        if fm.fileExists(atPath: root.appending(path: markerName).path) { return }
        try build(at: root)
    }

    /// Build the fixture at `root`, which must be missing or empty.
    static func build(at root: URL) throws {
        let fm = FileManager.default
        if let existing = try? fm.contentsOfDirectory(atPath: root.path), !existing.isEmpty {
            throw Failure.notAFixture(root.path)
        }
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        var writer = Writer(root: root, now: Date())
        for item in tree where !item.skip {
            try writer.top(item)
        }
        try writer.specialCases()
        try Data("grain fixture v1\n".utf8).write(to: root.appending(path: markerName))
    }

    // MARK: - writing

    private struct Writer {
        let root: URL
        let now: Date
        let fm = FileManager.default
        /// Leaves written per category, to alternate extensions.
        var counts: [String: Int] = [:]

        init(root: URL, now: Date) {
            self.root = root
            self.now = now
        }

        /// A top-level category: always a folder, named as in the mockup.
        mutating func top(_ item: Item) throws {
            let folder = item.name
            if item.children.isEmpty {
                try leaf(item, in: folder, category: item.name, months: item.months ?? 0)
            } else if item.name == "Projects" {
                for project in item.children {
                    try self.project(project, in: folder)
                }
            } else {
                for child in item.children {
                    try node(child, in: folder, category: item.name, parent: item)
                }
            }
        }

        mutating func node(_ item: Item, in folder: String, category: String, parent: Item) throws {
            let months = item.months ?? parent.months ?? hashMonths(item.name + parent.name)
            if item.package {
                // The Photos library: a protected package of photos.
                try write(FixtureBuilder.photosLibrary + "/originals/IMG_0001.heic", gb: item.gb, months: months)
                return
            }
            if item.children.isEmpty {
                if "\(folder)/\(item.name)" == FixtureBuilder.manyFilesFolder {
                    try manyFiles(gb: item.gb, months: months)
                } else {
                    try leaf(item, in: folder, category: category, months: months)
                }
                return
            }
            var inherited = item
            inherited.months = months
            for child in item.children {
                try node(child, in: "\(folder)/\(item.name)", category: category, parent: inherited)
            }
        }

        /// A leaf: one file named after it, with its category's extension.
        mutating func leaf(_ item: Item, in folder: String, category: String, months: Int) throws {
            let exts = FixtureBuilder.extensions[category] ?? ["data"]
            let n = counts[category, default: 0]
            counts[category] = n + 1
            try write("\(folder)/\(item.name).\(exts[n % exts.count])", gb: item.gb, months: months)
        }

        /// A project folder: its markers make it a project root, and its
        /// parts are the folders the classifier knows.
        mutating func project(_ item: Item, in folder: String) throws {
            let dir = "\(folder)/\(item.name)"
            let months = item.months ?? 0
            let parts = Set(item.children.map(\.name))
            if parts.contains("Build output") {
                try write("\(dir)/Cargo.toml", bytes: Self.text("[package]\nname = \"\(item.name)\"\n"), months: months)
            }
            if parts.contains("Dependencies") {
                try write("\(dir)/package.json", bytes: Self.text("{ \"name\": \"\(item.name)\" }\n"), months: months)
            }
            for part in item.children {
                let path = switch part.name {
                case "Dependencies": "node_modules/left-pad/index.js"
                case "Build output": "target/release/\(item.name)"
                case "Source": "src/main.rs"
                default: ".git/objects/pack/pack-0001.pack"
                }
                try write("\(dir)/\(path)", gb: part.gb, months: part.months ?? months)
            }
        }

        /// The gallery folder: 2,000 small screenshots.
        func manyFiles(gb: Double, months: Int) throws {
            let each = max(1, Int(gb * FixtureBuilder.bytesPerGB) / FixtureBuilder.manyFilesCount)
            for i in 1...FixtureBuilder.manyFilesCount {
                let name = String(format: "Screenshot %04d.png", i)
                try write("\(FixtureBuilder.manyFilesFolder)/\(name)", bytes: Self.pattern(each), months: months)
            }
        }

        func specialCases() throws {
            let (file, link) = FixtureBuilder.hardLinkPair
            try fm.linkItem(at: root.appending(path: file), to: root.appending(path: link))
            try fm.createSymbolicLink(atPath: root.appending(path: FixtureBuilder.symlink).path,
                                      withDestinationPath: "Scans.pdf")
            try write("\(FixtureBuilder.oddNameFolder)/\(FixtureBuilder.oddName)", gb: 1, months: 3)
            // Offset into the pattern, so no other leaf matches them.
            let copy = Data(Self.buffer[17..<(17 + FixtureBuilder.duplicateBytes)])
            for (i, path) in FixtureBuilder.duplicateCopies.enumerated() {
                try write(path, bytes: copy, months: 2 + i)
            }
        }

        func write(_ path: String, gb: Double, months: Int) throws {
            try write(path, bytes: Self.pattern(max(1, Int((gb * FixtureBuilder.bytesPerGB).rounded()))),
                      months: months)
        }

        func write(_ path: String, bytes: Data, months: Int) throws {
            let url = root.appending(path: path)
            try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try bytes.write(to: url)
            let date = now.addingTimeInterval(-Double(months) * 30 * 86_400)
            try fm.setAttributes([.modificationDate: date], ofItemAtPath: url.path)
        }

        /// `count` bytes of a fixed, non-zero pattern.
        static func pattern(_ count: Int) -> Data {
            Data(Self.buffer.prefix(count))
        }

        static func text(_ s: String) -> Data { Data(s.utf8) }

        /// Long enough for the largest leaf (the 78 GB Photos library).
        static let buffer: Data = {
            let bytes = (0..<4_000_000).map { UInt8(truncatingIfNeeded: $0 % 251 + 1) }
            return Data(bytes)
        }()

        /// The mockup's age for a leaf without one: its `hsh(name) % 30`.
        func hashMonths(_ s: String) -> Int {
            Int(s.utf16.reduce(UInt32(7)) { $0 &* 31 &+ UInt32($1) } % 30)
        }
    }

    // MARK: - the mockup's tree

    /// Extensions per mockup category; the rest get `.data` (Other).
    static let extensions: [String: [String]] = [
        "Videos": ["mov", "mp4"],
        "Photos": ["heic", "png"],
        "Documents": ["pdf"],
        "Audio": ["m4a"],
        "Archives": ["dmg", "zip"],
    ]

    struct Item {
        var name: String
        var gb: Double
        var months: Int?
        var children: [Item]
        var package = false
        /// Not files on disk (the mockup's Unattributed).
        var skip = false
    }

    private static func L(_ name: String, _ gb: Double, m: Int? = nil, package: Bool = false,
                          skip: Bool = false) -> Item {
        Item(name: name, gb: gb, months: m, children: [], package: package, skip: skip)
    }

    private static func L(_ name: String, _ children: [Item], m: Int? = nil) -> Item {
        Item(name: name, gb: children.reduce(0) { $0 + $1.gb }, months: m, children: children)
    }

    /// The mockup's `TREE`, flags other than age and package left out.
    static let tree: [Item] = [
        L("Videos", [
            L("Final Cut libraries", [
                L("Tokyo trip.fcpbundle", [L("Media", 14), L("Render files", 6), L("Proxy media", 3),
                                           L("Optimized media", 2)]),
                L("Wedding edit.fcpbundle", [L("Media", 11), L("Render files", 4), L("Optimized media", 3)]),
                L("Client reel 2026.fcpbundle", [L("Media", 9), L("Render files", 5), L("Proxy media", 2)]),
                L("Short film.fcpbundle", [L("Media", 5), L("Render files", 2)]),
            ]),
            L("Screen recordings", [L("2026", 18, m: 2), L("2025", 22, m: 9), L("2024", 12, m: 20)]),
            L("Camera footage", [L("2026", 9, m: 3), L("2025", 7, m: 14)]),
            L("Downloaded video", 11, m: 16),
            L("Movies and TV", 6, m: 5),
        ]),
        L("Developer", [
            L("Docker", [L("Images", 41, m: 4), L("Volumes", 15, m: 2), L("Build cache", 8, m: 5),
                         L("Containers", 2, m: 1)]),
            L("Xcode", [
                L("DerivedData", [L("ios-habits", 9.1, m: 3), L("storefront-ios", 7.4, m: 7), L("Grain", 6.2, m: 0),
                                  L("Old projects", 4.3, m: 19)]),
                L("Device support", [L("iOS 26.1", 4.8, m: 1), L("iOS 18.5", 4.6, m: 11), L("iOS 17.5", 4.2, m: 22)]),
                L("Archives", 6, m: 8), L("Previews", 3.1, m: 2), L("Documentation", 1.2, m: 6),
            ]),
            L("AI models", [
                L("Ollama", [L("qwen3 32B", 19, m: 5), L("deepseek-r1 14B", 9, m: 7), L("llama3.1 8B", 4.7, m: 1)]),
                L("Hugging Face cache", 5.1, m: 9),
            ]),
            L("Simulators", [
                L("Runtimes", [L("iOS 26.1", 7.9, m: 1), L("iOS 18.5", 7.2, m: 10), L("watchOS 11", 3.1, m: 13)]),
                L("Devices", [L("Available", 2.4, m: 1), L("Unavailable", 3.8, m: 15)]),
            ]),
            L("Package managers", [L("npm", 6.1, m: 1), L("Cargo", 5.2, m: 0), L("Homebrew", 3.4, m: 1),
                                   L("pip and uv", 2.8, m: 3), L("pnpm", 2.3, m: 2), L("CocoaPods", 1.9, m: 8),
                                   L("Go modules", 1.1, m: 12)]),
            L("Toolchains", [L("rustup", 4.6, m: 0), L("Node versions", 2.9, m: 2), L("Python versions", 2.2, m: 4),
                             L("JDKs", 1.8, m: 16)]),
            L("Editors and tools", [L("JetBrains caches", 2.6, m: 6), L("VS Code extensions", 1.4, m: 0)]),
        ]),
        L("Photos", [
            L("Photos Library", 78, m: 0, package: true),
            L("RAW files", [L("2025", 11, m: 8), L("2024", 7, m: 19)]),
            L("Screenshots", [L("2026", 1.8, m: 1), L("2025", 2.6, m: 9), L("2024", 1.1, m: 21)]),
            L("Design files", [L("Photoshop", 3.2, m: 6), L("Sketch", 1.1, m: 26), L("Affinity", 0.9, m: 4)]),
        ]),
        L("System internals", [
            L("Local snapshots", [L("Time Machine", 31, m: 0), L("Software update", 7, m: 1)]),
            L("Sleep image", 16, m: 0), L("Apple Intelligence models", 7.2, m: 0), L("Swap", 6, m: 0),
            L("Staged updates", 5.8, m: 1), L("Spotlight index", 3.4, m: 0), L("Logs and diagnostics", 2.4, m: 0),
            L("APFS metadata", 2.1, m: 0), L("Speech and dictation", 1.6, m: 3), L("FSEvents history", 0.4, m: 0),
        ]),
        L("Projects", [
            L("storefront-web", [L("Dependencies", 9.8), L("Build output", 5), L("Source", 1.2), L("Git history", 0.6)],
              m: 7),
            L("ml-experiments", [L("Dependencies", 8.1), L("Build output", 3.2), L("Source", 2.9), L("Git history", 0.9)],
              m: 11),
            L("ios-habits", [L("Build output", 7.4), L("Source", 0.8), L("Git history", 0.3)], m: 3),
            L("grain", [L("Build output", 6.1), L("Source", 0.4), L("Git history", 0.1)], m: 0),
            L("game-jam-2025", [L("Build output", 3.1), L("Source", 1.6), L("Git history", 0.2)], m: 13),
            L("blog", [L("Dependencies", 1.9), L("Build output", 0.3), L("Source", 0.3)], m: 2),
        ]),
        L("Apps", [
            L("Steam", [L("Games data", 14.2), L("App bundle", 0.3)], m: 6),
            L("Xcode", [L("App bundle", 11.8), L("Support data", 1.1), L("Caches", 0.6)], m: 0),
            L("Final Cut Pro", [L("App bundle", 6.1), L("Support data", 3.2), L("Caches", 1.4)], m: 1),
            L("Logic Pro", [L("App bundle", 2.1), L("Support data", 0.4)], m: 9),
            L("Blender", 1.3, m: 17), L("Other apps", 8.4, m: 4),
        ]),
        L("Backups", [L("iPhone 17 Pro", 24, m: 1), L("iPad Air", 9, m: 14), L("iOS software updates", 7.8, m: 11)]),
        L("Caches and temp", [
            L("Temporary files", 11.3, m: 0),
            L("App caches", [L("Spotify", 3.9), L("Slack", 1.8), L("Other apps", 6.2)], m: 0),
            L("Browser caches", [L("Chrome", 4.6), L("Arc", 3.2), L("Safari", 2.1)], m: 0),
            L("Trash", 4.2, m: 1), L("System caches", 2.8, m: 0),
        ]),
        L("Archives", [L("macOS installers", 13.1, m: 12), L("Disk images", 12.4, m: 10),
                       L("Compressed archives", 9.6, m: 18), L("Installers", 4.1, m: 15)]),
        L("macOS", [
            L("Sealed system volume", [L("System frameworks", 6.1), L("Built-in apps", 3.2),
                                       L("Fonts and languages", 1.9), L("iPhone and iPad app support", 1.4),
                                       L("Drivers and extensions", 0.9), L("Other system files", 0.7)]),
            L("Preboot", [L("Boot files", 4.5), L("Cryptexes", 2.1), L("Rapid Security Responses", 0.5)]),
            L("Recovery", 1.3),
        ], m: 0),
        L("Documents", [L("PDFs", 8.2, m: 7), L("Office and iWork", 6.1, m: 5), L("Scans", 4.4, m: 20),
                        L("Ebooks", 1.9, m: 30)]),
        L("Audio", [
            L("Music library", 9.4, m: 2),
            L("Logic and GarageBand", [L("Content packs", 6.8, m: 9), L("Projects", 3.1, m: 11)]),
            L("Voice memos", 0.6, m: 4),
        ]),
        L("Messages", [
            L("Messages attachments", [L("2026", 2.1, m: 1), L("2025", 4.4, m: 8), L("2024", 3, m: 20)]),
            L("Mail attachments", 2.6, m: 10), L("WhatsApp", 1.9, m: 3),
        ]),
        L("Cloud", [L("iCloud Drive", 9.2, m: 7), L("Dropbox", 4.1, m: 12)]),
        L("Other", 9, m: 8),
        L("Other accounts", 6.3, m: 4),
        L("Unattributed", 1.2, m: 0, skip: true),
    ]
}
#endif
