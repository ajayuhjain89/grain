#if DEBUG
import Foundation
@preconcurrency import GrainFFI

/// The Live activity states the UI audit draws (mockup "Live activity" and
/// "Live activity, quiet"), over fixed numbers: the fixture has nothing
/// writing to it.
enum AuditActivity: String, CaseIterable, Sendable {
    /// Five folders growing, one fast and one in the background, with a
    /// timeline and two alerts.
    case busy
    /// By folder: long paths and a shrink.
    case byFolder
    /// Nothing growing: the sentence and today's total.
    case quiet
    /// Live updates are off.
    case off

    /// A stable first minute of the timeline (unix seconds).
    private static let first: Int64 = 1_800_000_000

    @MainActor func model(_ app: AppModel) -> ActivityModel {
        let model = ActivityModel(app: app)
        seed(model)
        return model
    }

    /// Seed `model` with this state.
    @MainActor func seed(_ model: ActivityModel) {
        switch self {
        case .busy:
            model.seed(Self.activity(), alerts: Self.alerts, by: .app, range: .hour)
        case .byFolder:
            model.seed(Self.folders(), alerts: Self.alerts, by: .folder, range: .day)
        case .quiet:
            model.seed(Self.quiet(), alerts: Self.alerts, by: .app, range: .hour)
        case .off:
            model.seed(Self.off(), alerts: [], by: .app, range: .hour)
        }
    }

    private static let node = NodeRef(generation: 1, id: 7)

    private static let paths = [
        "owner:docker": "~/Library/Containers/com.docker.docker",
        "owner:xcode": "~/Library/Developer/Xcode/DerivedData",
        "owner:photos": "~/Pictures/Photos Library.photoslibrary",
        "owner:slack": "~/Library/Application Support/Slack/Cache",
        "owner:chrome": "~/Library/Caches/Google/Chrome",
    ]

    private static let bundles = [
        "owner:docker": "com.docker.docker", "owner:xcode": "com.apple.dt.Xcode", "owner:photos": "com.apple.Photos",
        "owner:slack": "com.tinyspeck.slackmacgap", "owner:chrome": "com.google.Chrome",
    ]

    private static func row(_ name: String, _ key: String, _ total: Int64, _ rate: Int64, base: Int64,
                            fast: Bool = false, background: Bool = false, node: NodeRef? = node) -> ActivityRow {
        let path = paths[key].map(OwnerIcon.expand) ?? (key.hasPrefix("/") ? key : nil)
        return ActivityRow(key: key, name: name, node: node, last10Min: total, ratePerMin: rate,
                           sparkline: (0..<30).map { base * (55 + (Int64($0) * 37 + Int64(key.count) * 13) % 90) / 100 },
                           growingFast: fast, background: background, path: path, bundleId: bundles[key])
    }

    private static func timeline(step: Int64, count: Int, quiet: Bool) -> [TimelineColumn] {
        let names = ["Docker", "Xcode", "Photos", "Slack", "Google Chrome", ActivityModel.everythingElse]
        return (0..<count).map { i in
            let live = !quiet || i < count - 10
            let weight: [Int64] = [i > count * 3 / 4 ? 320 : 12, i % 9 < 3 ? 70 : 8, 9, 4, 3, 2]
            return TimelineColumn(
                start: first + Int64(i) * step,
                stacks: live ? zip(names, weight).map { TimelineStack(name: $0, bytes: $1 * 1_000_000) } : [])
        }
    }

    private static func ring(_ total: Int64) -> [RingSlice] {
        [RingSlice(name: "Docker", bytes: UInt64(total * 7 / 10), colourKey: "owner:docker"),
         RingSlice(name: "Xcode", bytes: UInt64(total * 2 / 10), colourKey: "owner:xcode"),
         RingSlice(name: ActivityModel.everythingElse, bytes: UInt64(total / 10), colourKey: "other")]
    }

    private static func activity() -> Activity {
        Activity(
            rows: [row("Docker", "owner:docker", 2_900_000_000, 288_000_000, base: 290_000, fast: true),
                   row("Xcode", "owner:xcode", 512_000_000, 52_200_000, base: 52_000),
                   row("Photos", "owner:photos", 128_000_000, 12_600_000, base: 13_000, background: true),
                   row("Slack", "owner:slack", 46_000_000, 4_600_000, base: 4_600, node: nil),
                   row("Google Chrome", "owner:chrome", 31_000_000, 3_100_000, base: 3_100)],
            timeline: timeline(step: 60, count: 60, quiet: false), todayTotal: 9_400_000_000,
            todayRing: ring(9_400_000_000), liveOff: false)
    }

    private static func folders() -> Activity {
        let home = NSHomeDirectory()
        return Activity(
            rows: [row("com.docker.docker", home + "/Library/Containers/com.docker.docker", 2_900_000_000,
                       288_000_000, base: 290_000, fast: true),
                   row("A very long folder name that needs the middle of it cut to fit in the row",
                       home + "/Documents/Projects/A very long folder name", 640_000_000, 40_000_000, base: 64_000),
                   row("DerivedData", home + "/Library/Developer/Xcode/DerivedData", 120_000_000, 12_000_000,
                       base: 12_000, background: true),
                   row("Downloads", home + "/Downloads", -350_000_000, -20_000_000, base: 0)],
            timeline: timeline(step: 600, count: 144, quiet: false), todayTotal: 9_400_000_000,
            todayRing: ring(9_400_000_000), liveOff: false)
    }

    private static func quiet() -> Activity {
        Activity(rows: [], timeline: timeline(step: 60, count: 60, quiet: true), todayTotal: 9_400_000_000,
                 todayRing: ring(9_400_000_000), liveOff: false)
    }

    private static func off() -> Activity {
        Activity(rows: [], timeline: [], todayTotal: 0, todayRing: [], liveOff: true)
    }

    private static let alerts = [
        AlertInfo(id: "a1", at: 1_795_000_000, folder: "~/Library/Containers/com.docker.docker", name: "Docker",
                  owner: "Docker", bytes: 6_200_000_000, windowSecs: 600,
                  title: "Docker's data grew 6.2 GB in the last 10 minutes.", node: node),
        AlertInfo(id: "a2", at: 1_794_000_000, folder: "~/Library/Developer/Xcode/DerivedData", name: "Xcode",
                  owner: "Xcode", bytes: 5_400_000_000, windowSecs: 600,
                  title: "Xcode's data grew 5.4 GB in the last 10 minutes.", node: nil),
    ]
}
#endif
