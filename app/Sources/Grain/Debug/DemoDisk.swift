#if DEBUG
import Foundation
@preconcurrency import GrainFFI

/// The demo disk (`-GrainDemo YES`, and the screenshot renders): one
/// made-up Mac on every screen. The engine builds it (`EngineConfig.demo`):
/// a 494 GB "Macintosh HD" with about 72 GB free, its map, inspector,
/// System Data and macOS. What needs history or tools the engine can't
/// have for a made-up disk (Suggestions, Junk files, Duplicates, Storage
/// Health, Growth, Live activity, the menu bar's week) is seeded here from
/// the same files and sizes, so every screen agrees with the map.
///
/// The home is `/Users/demo`; nothing here names anything on this Mac.
@MainActor
enum DemoDisk {
    static let gb: UInt64 = 1_000_000_000
    static let home = "/Users/demo"

    /// The launch arguments of a demo app with its data in `dataDir`.
    static func launchArgs(dataDir: URL) -> LaunchArgs {
        LaunchArgs(["GrainDataDir": dataDir.path, "GrainDemo": "YES"], release: false)
    }

    /// Seed every model of `sidebar` from the demo disk the app has loaded.
    static func seed(_ sidebar: SidebarModel) async {
        let app = sidebar.app
        guard let engine = app.engine, let disk = app.disk else { return }
        let system = try? await engine.systemData()
        let macos = (try? await engine.macosItems()) ?? []
        let reclaim = sidebar.reclaim
        reclaim.auditSeed(page: suggestionsPage(disk), safe: safeClean(), detail: nil)
        reclaim.auditSeedJunk(junkGroups())
        reclaim.auditSeedSystem(system, macos: macos)
        sidebar.dupes.auditSeed(duplicatesPage())
        sidebar.health.seed(health(disk), at: Date())
        sidebar.growth.seed(growth(disk), since: since, range: .month, by: .app, at: Date())
        sidebar.activity.seed(activity(), alerts: alerts, by: .app, range: .hour)
        sidebar.liveStateOverride = .watching
    }

    /// Seed the menu bar's week.
    static func seed(menu: MenuBarModel, disk: DiskInfo) {
        menu.seed(week: week(disk))
    }

    // MARK: - Suggestions

    private static let lib = "\(home)/Library"
    private static let derived = "\(home)/Library/Developer/Xcode/DerivedData"

    private static func row(_ id: String, _ title: String, _ reason: String, _ claim: String, _ source: String,
                            _ safety: SafetyLevel, _ confidence: ConfidenceLevel, _ gbs: Double,
                            items: UInt32) -> SuggestionRow {
        AuditReclaim.row(id, title, reason, claim, source, safety, confidence, gbs, items: items)
    }

    /// The rows, safe first, from the demo disk's files.
    static let rows: [SuggestionRow] = [
        row("xcode.derived_data:~/Library/Developer/Xcode/DerivedData", "Xcode DerivedData",
            "Rebuilt on the next build", "Build cache", "Xcode rule · 3 signals agree", .safe, .high, 17.2, items: 4),
        row("caches.apps:~/Library/Caches", "App caches", "Apps rebuild them when needed", "Cache folders",
            "Caches rule", .safe, .high, 4.5, items: 5),
        row("xcode.device_support:~/Library/Developer/Xcode/iOS DeviceSupport", "Xcode device support files",
            "Downloaded again when you connect that iPhone", "iOS 18.6, last used 5 months ago", "Xcode rule",
            .safe, .high, 2.4, items: 1),
        row("caches.npm:~/.npm", "npm download cache", "Downloaded again with npm install", "Package cache",
            "npm rule", .safe, .high, 1.3, items: 1),
        row("caches.homebrew:~/Library/Caches/Homebrew", "Homebrew download cache",
            "Downloaded again with brew install", "Package cache", "Homebrew rule", .safe, .high, 0.9, items: 1),
        row("docker.unused_images:docker", "Docker images not used by any container",
            "Downloaded again with docker pull", "No container uses them", "docker", .review, .medium, 5.8, items: 3),
        row("projects.dependencies:~/Projects", "Dependencies in idle projects",
            "Downloaded again with npm install or pip", "Git untouched for 7 months", "git · 2 projects", .review,
            .medium, 5.7, items: 2),
        row("apps.unused:/Applications/DaVinci Resolve.app", "DaVinci Resolve", "Not opened in 8 months",
            "Last opened 22 March", "Spotlight", .review, .low, 4.4, items: 1),
        row("smart.installers_used:installers", "Installers you already used",
            "Disk images in Downloads you already opened", "Opened once, months ago", "Last-opened date", .review,
            .medium, 3.8, items: 3),
        row("apps.unused:/Applications/GarageBand.app", "GarageBand", "Not opened in 7 months",
            "Last opened 12 May", "Spotlight", .review, .low, 1.6, items: 1),
    ]

    static func suggestionsPage(_ disk: DiskInfo) -> SuggestionsPage {
        func totals(_ rows: [SuggestionRow]) -> TotalsRec {
            let r = rows.reduce(UInt64(0)) { $0 + $1.reclaimable }
            let d = rows.reduce(UInt64(0)) { $0 + $1.onDisk }
            return TotalsRec(onDisk: d, reclaimable: r, shared: d - r)
        }
        let all = totals(rows)
        let safe = rows.filter { $0.safety == .safe }
        let dupes = duplicatesPage().totals
        let junk = junkTicked()
        return SuggestionsPage(rows: rows, totals: all, safeTotals: totals(safe), safeCount: UInt32(safe.count),
                               purgeable: disk.purgeable ?? 0, inTrash: 1_300_000_000, needsAdmin: 600_000_000,
                               junkTicked: junk, protectedCount: 0, pendingImages: 0, refreshing: false, stamp: 1,
                               duplicates: dupes,
                               combined: TotalsRec(onDisk: all.onDisk + dupes.onDisk,
                                                   reclaimable: all.reclaimable + dupes.reclaimable,
                                                   shared: all.shared + dupes.shared))
    }

    static func safeClean() -> SafeClean {
        let safe = rows.filter { $0.safety == .safe }
        let r = safe.reduce(UInt64(0)) { $0 + $1.reclaimable }
        return SafeClean(nodes: (1...12).map { NodeRef(generation: 1, id: UInt32($0)) },
                         frees: TotalsRec(onDisk: r, reclaimable: r, shared: 0), openApps: [],
                         stays: ["Your projects and Xcode", "Your apps and their settings"])
    }

    // MARK: - Junk files

    private static func item(_ path: String, _ node: UInt32, _ gbs: Double, daysAgo: Int64?,
                             owner: (String, String)? = nil, ticked: Bool = true) -> DetailItem {
        AuditReclaim.item(path, node: node, gbs, daysAgo: daysAgo, owner: owner, ticked: ticked)
    }

    static func junkGroups() -> [JunkGroup] {
        let caches = "\(lib)/Caches"
        let projects = "\(home)/Projects"
        return [
            JunkGroup(tier: .nothingBreaks, rules: [
                AuditReclaim.junkRule("xcode.derived_data", "Xcode DerivedData",
                                      "Build products Xcode makes again on the next build.",
                                      stays: "Your projects and Xcode", [
                                          item("\(derived)/Storefront-bxqcjhfwzv", 11, 6.4, daysAgo: 6),
                                          item("\(derived)/Recipes-gkqzbaxoyl", 12, 5.1, daysAgo: 6),
                                          item("\(derived)/WeatherKitDemo-dkyhfpqrml", 13, 3.6, daysAgo: 6),
                                          item("\(derived)/Website-iOS-aqzmnbvcxw", 14, 2.1, daysAgo: 6),
                                      ]),
                AuditReclaim.junkRule("caches.apps", "App caches", "Data apps keep for speed. Re-created as needed.",
                                      stays: "Your apps and their settings", [
                                          item("\(caches)/com.spotify.client", 21, 2.1, daysAgo: 1),
                                          item("\(caches)/Google/Chrome", 22, 1.2, daysAgo: 0),
                                          item("\(caches)/com.tinyspeck.slackmacgap", 23, 0.6, daysAgo: 0,
                                               owner: ("com.tinyspeck.slackmacgap", "Slack")),
                                          item("\(caches)/com.apple.Safari", 24, 0.3, daysAgo: 2),
                                          item("\(caches)/com.figma.Desktop", 25, 0.3, daysAgo: 5),
                                      ]),
                AuditReclaim.junkRule("xcode.device_support", "Xcode device support files",
                                      "Symbols for iOS versions your devices no longer run.",
                                      stays: "Your projects and Xcode", [
                                          item("\(lib)/Developer/Xcode/iOS DeviceSupport/iPhone16,2 18.6 (22G86)", 31,
                                               2.4, daysAgo: 160),
                                      ]),
                AuditReclaim.junkRule("logs.apps", "Crash and diagnostic reports",
                                      "Reports apps wrote when they crashed. Safe to remove.", stays: nil, [
                                          item("\(lib)/Logs/DiagnosticReports", 41, 0.4, daysAgo: 2),
                                      ]),
                AuditReclaim.junkRule("projects.build_output", "Build output in idle projects",
                                      "target/, build/ and dist/ folders in projects untouched for 6 months.",
                                      stays: "Your source code", [
                                          item("\(projects)/old-portfolio/dist", 51, 0.3, daysAgo: 420),
                                      ]),
            ]),
            JunkGroup(tier: .comesBack, rules: [
                AuditReclaim.junkRule("projects.dependencies", "Dependencies in idle projects",
                                      "Downloaded again with npm install or pip (or your package manager).",
                                      stays: "Your source code", [
                                          item("\(projects)/ml-experiments/.venv", 61, 4.6, daysAgo: 220),
                                          item("\(projects)/old-portfolio/node_modules", 62, 1.1, daysAgo: 420),
                                      ]),
                AuditReclaim.junkRule("caches.npm", "npm download cache", "Packages npm downloads again when needed.",
                                      stays: "Your projects", [item("\(home)/.npm/_cacache", 71, 1.3, daysAgo: 7)]),
                AuditReclaim.junkRule("docker.build_cache", "Docker build cache", "Rebuilt by the next docker build.",
                                      stays: "Images, containers and volumes",
                                      action: .command(tool: "docker", args: ["builder", "prune", "--force"]),
                                      allOrNothing: true, [
                                          AuditReclaim.item("", node: nil, command: "build-cache", 2.1, daysAgo: nil,
                                                            canKeep: false),
                                      ]),
                AuditReclaim.junkRule("caches.homebrew", "Homebrew download cache",
                                      "Bottles Homebrew downloads again when needed.", stays: "Your installed tools",
                                      [item("\(lib)/Caches/Homebrew", 81, 0.9, daysAgo: 12)]),
            ]),
            JunkGroup(tier: .goneForGood, rules: [
                AuditReclaim.junkRule("smart.installers_used", "Installers you already used",
                                      "Disk images and installers in your downloads folder that you already opened.",
                                      stays: "Anything you renamed, tagged, filed or keep opening", [
                                          item("\(home)/Downloads/Xcode_26.1.xip", 91, 3.1, daysAgo: 20, ticked: false),
                                          item("\(home)/Downloads/Blender-4.3-macos-arm64.dmg", 92, 0.4, daysAgo: 90,
                                               ticked: false),
                                          item("\(home)/Downloads/Figma-installer.dmg", 93, 0.3, daysAgo: 160,
                                               ticked: false),
                                      ]),
            ]),
        ]
    }

    /// What Junk files ticks when it opens: every item ticked by default.
    static func junkTicked() -> TotalsRec {
        let items = junkGroups().flatMap(\.rules).flatMap(\.items).filter(\.tickedByDefault)
        let r = items.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let d = items.reduce(UInt64(0)) { $0 + $1.onDisk }
        return TotalsRec(onDisk: d, reclaimable: r, shared: d - r)
    }

    // MARK: - Duplicates

    static func duplicatesPage() -> DupesPage {
        let groups = [
            AuditReclaim.dupeGroup("f:xcode", .file, "Xcode_26.1.xip", 3.1, .archives, [
                AuditReclaim.dupeCopy(201, "~/Downloads/Xcode_26.1.xip", keeps: true, daysAgo: 20),
                AuditReclaim.dupeCopy(202, "~/Library/Mobile Documents/com~apple~CloudDocs/Installers/Xcode_26.1.xip",
                                      daysAgo: 24),
            ]),
            AuditReclaim.dupeGroup("f:familytrip", .file, "Family Trip – final.mp4", 2.2, .videos, [
                AuditReclaim.dupeCopy(203, "~/Movies/Exports/Family Trip – final.mp4", keeps: true, daysAgo: 38),
                AuditReclaim.dupeCopy(204, "~/Desktop/Family Trip – final.mp4", daysAgo: 36),
            ]),
            AuditReclaim.dupeGroup("f:brand", .file, "Brand guidelines.pdf", 0.6, .documents, [
                AuditReclaim.dupeCopy(205, "~/Documents/Work/Brand guidelines.pdf", keeps: true, daysAgo: 12),
                AuditReclaim.dupeCopy(206, "~/Downloads/Brand guidelines.pdf", daysAgo: 40),
            ]),
        ]
        let frees = groups.reduce(UInt64(0)) { $0 + $1.frees }
        return DupesPage(groups: groups, similar: [], totals: TotalsRec(onDisk: frees, reclaimable: frees, shared: 0),
                         status: DupesStatus(checking: false, percent: 100, unreadable: 0, stamp: 1),
                         strategy: .recommended)
    }

    // MARK: - Storage Health

    /// Docker's weekly growth: eleven usual weeks, then 14 GB.
    static let dockerChart = FindingChart(
        kind: .weeklyBars,
        points: [0.9, 1.2, 0.7, 1.1, 1.0, 0.8, 1.3, 0.9, 1.1, 1.0, 1.2, 14].enumerated().map { i, v in
            FindingChartPoint(bytes: Int64(v * 1e9), highlight: i == 11, marker: nil)
        },
        baseline: 1_000_000_000, baselineLabel: "Usual week, about 1 GB", startLabel: "September",
        endLabel: "This week")

    static func health(_ disk: DiskInfo) -> HealthInfo {
        let percentFree = Int((Double(disk.free) / Double(disk.capacity) * 100).rounded())
        let checks = [
            HealthCheck(kind: .jump, title: "Sudden jumps", detail: "Docker grew 14 GB in a week", result: "1",
                        flagged: true),
            HealthCheck(kind: .cacheComesBack, title: "Caches that keep coming back",
                        detail: "Checked against 3 cleanups", result: "None", flagged: false),
            HealthCheck(kind: .buildArtifacts, title: "Build artifacts", detail: "Build output and dependencies",
                        result: "+3.1 GB", flagged: true),
            HealthCheck(kind: .freeSpaceFalling, title: "Free space falling", detail: "Falling at its usual pace",
                        result: "\u{2212}3.4 GB a week", flagged: false),
            HealthCheck(kind: .lowSpace, title: "Low space", detail: "Grain tells you below 10%",
                        result: "\(percentFree)% free", flagged: false),
            HealthCheck(kind: .backgroundWriter, title: "Background writers",
                        detail: "Checked against each app's usual pace", result: "Nothing unusual", flagged: false),
        ]
        let docker = FindingInfo(
            id: "j1", kind: .jump, title: "Docker grew much faster than usual",
            explanation: "Docker grew 14 GB since Monday. It usually grows about 1 GB a week.",
            evidence: [
                FindingEvidence(label: "Since Monday", value: "14 GB", source: .dailySizes, window: "12 weeks"),
                FindingEvidence(label: "Usual week", value: "about 1 GB", source: .dailySizes, window: ""),
            ], action: .openSuggestion(id: "docker.unused_images:docker"), hasBaseline: true, chart: dockerChart,
            path: "\(lib)/Containers/com.docker.docker", bundleId: "com.docker.docker")
        let builds = FindingInfo(
            id: "b1", kind: .buildArtifacts, title: "Build artifacts piling up",
            explanation: "Build folders and downloaded dependencies come back when a project needs them.",
            evidence: [FindingEvidence(label: "Grew", value: "3.1 GB", source: .dailySizes, window: "last 30 days")],
            action: .openSuggestions, hasBaseline: true)
        let resolved = FindingInfo(
            id: "r1", kind: .jump, title: "Downloads jumped 6 GB", explanation: "Shrank back to 9.7 GB on 19 November",
            evidence: [], action: .nothing, hasBaseline: true)
        return HealthInfo(
            statusLine: HealthModel.statusLine(unusual: 1), unusual: [docker], other: [builds], dismissed: [],
            resolved: [resolved], forecast: ForecastInfo(text: "Full in about 5 months", days: 150),
            growthRing30d: [
                RingSlice(name: "Developer", bytes: 16_300_000_000, colourKey: "category:2"),
                RingSlice(name: "Photos", bytes: 2_400_000_000, colourKey: "category:3"),
                RingSlice(name: "Videos", bytes: 2_200_000_000, colourKey: "category:1"),
                RingSlice(name: "Everything else", bytes: 1_500_000_000, colourKey: "other"),
            ],
            recordingSince: "2 Sep", weeklyGrowth: 3_400_000_000, checks: checks)
    }

    // MARK: - Growth

    /// Today as a day number.
    private static var today: UInt32 { UInt32(Date().timeIntervalSince1970 / 86_400) }

    static let since = SinceLastOpen(line: "Since Wednesday: +3.1 GB, mostly Docker (+2.6 GB)",
                                     delta: 3_100_000_000)

    private static let bundles = [
        "Docker": "com.docker.docker", "Photos": "com.apple.Photos", "Messages": "com.apple.MobileSMS",
        "Mail": "com.apple.mail", "Spotify": "com.spotify.client", "Visual Studio Code": "com.microsoft.VSCode",
    ]

    private static func growthRow(_ name: String, _ start: Double, _ end: Double) -> GrowthRow {
        GrowthRow(key: "owner:" + name.lowercased(), name: name, node: nil, start: UInt64(start * 1e9),
                  end: UInt64(end * 1e9), delta: Int64((end - start) * 1e9), bundleId: bundles[name])
    }

    /// Thirty days ending today at the disk's used space: steady growth, a
    /// cleanup by Grain on day 17, Docker's jump in the last week.
    static func growth(_ disk: DiskInfo) -> Growth {
        let change = 18_400_000_000.0, freed = 4_200_000_000.0
        let shape = (0..<29).map { i in i >= 24 ? 4.0 : 1.0 + Double(i % 3) * 0.3 }
        let unit = (change + freed) / shape.reduce(0, +)
        var used = Double(disk.used) - change
        var points: [GrowthPoint] = []
        for i in 0..<30 {
            if i > 0 { used += shape[i - 1] * unit }
            if i == 17 { used -= freed }
            let u = UInt64(i == 29 ? Double(disk.used) : used)
            points.append(GrowthPoint(day: today - UInt32(29 - i), used: u, free: disk.capacity - u,
                                      freedByGrain: i == 17 ? UInt64(freed) : 0))
        }
        let rows = [growthRow("Docker", 2.2, 16.2), growthRow("Photos", 61.1, 63.5), growthRow("Messages", 7.4, 9.0),
                    growthRow("Mail", 2.3, 2.6), growthRow("Spotify", 3.1, 2.5)]
        return Growth(points: points, change: Int64(change), rows: rows, recordingSince: "2 Sep",
                      availableRanges: [.week, .month, .threeMonths],
                      byCategoryRing: [RingSlice(name: "Developer", bytes: 16_300_000_000, colourKey: "category:2"),
                                       RingSlice(name: "Photos", bytes: 2_400_000_000, colourKey: "category:3"),
                                       RingSlice(name: "Everything else", bytes: 3_700_000_000, colourKey: "other")],
                      dailySamples: 86)
    }

    // MARK: - Live activity

    private static let activityPaths = [
        "owner:docker": "\(home)/Library/Containers/com.docker.docker",
        "owner:visual studio code": "\(home)/Library/Application Support/Code",
        "owner:photos": "\(home)/Pictures/Photos Library.photoslibrary",
        "owner:spotify": "\(home)/Library/Caches/com.spotify.client",
        "owner:messages": "\(home)/Library/Messages",
    ]

    private static func activityRow(_ name: String, _ total: Int64, _ rate: Int64, base: Int64, fast: Bool = false,
                                    background: Bool = false) -> ActivityRow {
        let key = "owner:" + name.lowercased()
        let path = activityPaths[key].map { $0.replacingOccurrences(of: home, with: "~") }
        return ActivityRow(key: key, name: name, node: NodeRef(generation: 1, id: 7), last10Min: total,
                           ratePerMin: rate,
                           sparkline: (0..<30).map { base * (55 + (Int64($0) * 37 + Int64(key.count) * 13) % 90) / 100 },
                           growingFast: fast, background: background, path: path, bundleId: bundles[name])
    }

    /// Docker writing fast, an editor, Photos in the background.
    static func activity() -> Activity {
        let names = ["Docker", "Visual Studio Code", "Photos", "Spotify", "Messages", ActivityModel.everythingElse]
        let first = Int64(Date().timeIntervalSince1970 / 60) * 60 - 59 * 60
        let timeline = (0..<60).map { i in
            let weight: [Int64] = [i > 45 ? 320 : 12, i % 9 < 3 ? 70 : 8, 9, 4, 3, 2]
            return TimelineColumn(start: first + Int64(i) * 60,
                                  stacks: zip(names, weight).map { TimelineStack(name: $0, bytes: $1 * 1_000_000) })
        }
        let total: Int64 = 9_400_000_000
        return Activity(
            rows: [activityRow("Docker", 2_900_000_000, 288_000_000, base: 290_000, fast: true),
                   activityRow("Visual Studio Code", 512_000_000, 52_200_000, base: 52_000),
                   activityRow("Photos", 128_000_000, 12_600_000, base: 13_000, background: true),
                   activityRow("Spotify", 46_000_000, 4_600_000, base: 4_600),
                   activityRow("Messages", 31_000_000, 3_100_000, base: 3_100)],
            timeline: timeline, todayTotal: total,
            todayRing: [RingSlice(name: "Docker", bytes: UInt64(total * 7 / 10), colourKey: "owner:docker"),
                        RingSlice(name: "Visual Studio Code", bytes: UInt64(total * 2 / 10),
                                  colourKey: "owner:visual studio code"),
                        RingSlice(name: ActivityModel.everythingElse, bytes: UInt64(total / 10), colourKey: "other")],
            liveOff: false)
    }

    static let alerts = [
        AlertInfo(id: "a1", at: Int64(Date().timeIntervalSince1970) - 3 * 86_400,
                  folder: "~/Library/Containers/com.docker.docker", name: "Docker", owner: "Docker",
                  bytes: 6_200_000_000, windowSecs: 600, title: "Docker's data grew 6.2 GB in the last 10 minutes.",
                  node: NodeRef(generation: 1, id: 7)),
    ]

    /// The menu bar's week: +15.6 GB, mostly Docker (+14 GB).
    static func week(_ disk: DiskInfo) -> Growth {
        let change: UInt64 = 15_600_000_000
        let start = disk.used - change
        return Growth(points: [GrowthPoint(day: today - 7, used: start, free: disk.capacity - start, freedByGrain: 0),
                               GrowthPoint(day: today, used: disk.used, free: disk.capacity - disk.used,
                                           freedByGrain: 0)],
                      change: Int64(change),
                      rows: [GrowthRow(key: "owner:docker", name: "Docker", node: nil, start: 2_200_000_000,
                                       end: 16_200_000_000, delta: 14_000_000_000, bundleId: "com.docker.docker")],
                      recordingSince: "2 Sep", availableRanges: [.week, .month], byCategoryRing: [])
    }
}
#endif
