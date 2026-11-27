#if DEBUG
import Foundation
@preconcurrency import GrainFFI

/// The Growth states the UI audit draws (mockup "Growth" and "Growth, not
/// enough history"), over fixed numbers: the real engine's answer depends on
/// the fixture's one day of history.
enum AuditGrowth: String, CaseIterable, Sendable {
    /// A month recorded: the chart with a cleanup marker and a gap, rows
    /// that grew and shrank, the since-last-opened card.
    case month
    /// The same by category.
    case byCategory
    /// One recorded day: the snapshot comparison and the sentence.
    case noHistory

    /// 28 October 2026 as a day number.
    private static let first: UInt32 = 20_754

    @MainActor func model(_ app: AppModel) -> GrowthModel {
        let model = GrowthModel(app: app)
        switch self {
        case .month:
            model.seed(Self.month(by: .app), since: Self.since, range: .month, by: .app, at: Date())
        case .byCategory:
            model.seed(Self.month(by: .category), range: .month, by: .category, at: Date())
        case .noHistory:
            model.seed(Self.young, range: .week, by: .app, at: Date())
        }
        return model
    }

    private static let since = SinceLastOpen(line: "Since Wednesday: +6.4 GB, mostly Docker (+5.8 GB)",
                                             delta: 6_400_000_000)

    private static func month(by: GrowthBy) -> Growth {
        var points: [GrowthPoint] = []
        var used = 396_000_000_000.0
        for i in 0..<30 {
            used += 600_000_000 + (i % 3 == 0 ? 150_000_000 : -100_000_000)
            if i == 17 { used -= 6_100_000_000 }
            if i >= 27 { used += 4_000_000_000 }
            // Days 8 and 9 were not recorded: a gap, not a line through it.
            if i == 8 || i == 9 { continue }
            let u = UInt64(used)
            points.append(GrowthPoint(day: first + UInt32(i), used: u, free: 494_000_000_000 - u,
                                      freedByGrain: i == 17 ? 6_100_000_000 : 0))
        }
        let rows: [GrowthRow]
        switch by {
        case .app:
            rows = [row("Docker", 31_000_000_000, 50_000_000_000), row("Xcode", 38_000_000_000, 44_200_000_000),
                    row("Photos", 61_000_000_000, 64_400_000_000), row("Slack", 6_000_000_000, 4_600_000_000),
                    row("Chrome", 9_000_000_000, 5_400_000_000)]
        case .folder:
            rows = [row("Library", 120_000_000_000, 140_000_000_000)]
        case .category:
            rows = [GrowthRow(key: "category:2", name: "Developer", node: nil, start: 70_000_000_000,
                              end: 89_000_000_000, delta: 19_000_000_000),
                    GrowthRow(key: "category:3", name: "Photos", node: nil, start: 61_000_000_000,
                              end: 64_400_000_000, delta: 3_400_000_000),
                    GrowthRow(key: "category:1", name: "Videos", node: nil, start: 40_000_000_000,
                              end: 35_200_000_000, delta: -4_800_000_000)]
        }
        return Growth(points: points, change: 26_000_000_000, rows: rows, recordingSince: "2 Sep",
                      availableRanges: [.week, .month, .threeMonths],
                      byCategoryRing: [RingSlice(name: "Developer", bytes: 19_000_000_000, colourKey: "category:2"),
                                       RingSlice(name: "Photos", bytes: 4_000_000_000, colourKey: "category:3"),
                                       RingSlice(name: "Everything else", bytes: 3_000_000_000, colourKey: "other")],
                      dailySamples: 86)
    }

    /// Bundle ids of the rows' apps: the real icon when the app is
    /// installed, the symbol when not.
    private static let bundles = [
        "Docker": "com.docker.docker", "Xcode": "com.apple.dt.Xcode", "Photos": "com.apple.Photos",
        "Slack": "com.tinyspeck.slackmacgap", "Chrome": "com.google.Chrome",
    ]

    private static func row(_ name: String, _ start: UInt64, _ end: UInt64) -> GrowthRow {
        GrowthRow(key: "owner:" + name.lowercased(), name: name, node: nil, start: start, end: end,
                  delta: Int64(end) - Int64(start), bundleId: bundles[name])
    }

    private static let young = Growth(
        points: [GrowthPoint(day: first + 29, used: 420_000_000_000, free: 74_000_000_000, freedByGrain: 0)],
        change: 2_300_000_000,
        rows: [row("Docker", 48_600_000_000, 50_000_000_000), row("Xcode", 43_600_000_000, 44_200_000_000),
               row("Photos", 64_000_000_000, 64_400_000_000)],
        recordingSince: "25 Nov", availableRanges: [.week],
        byCategoryRing: [RingSlice(name: "Developer", bytes: 2_000_000_000, colourKey: "category:2"),
                         RingSlice(name: "Photos", bytes: 400_000_000, colourKey: "category:3")],
        dailySamples: 1)
}
#endif
