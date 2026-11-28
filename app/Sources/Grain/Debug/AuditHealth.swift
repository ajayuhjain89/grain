#if DEBUG
import Foundation
@preconcurrency import GrainFFI

/// The Storage Health states the UI audit draws (mockup "Storage Health"
/// and "Storage Health, 2 unusual"), over fixed findings: the real engine's
/// answer depends on the fixture's one day of history.
enum AuditHealth: String, CaseIterable, Sendable {
    /// Nothing unusual: "What Grain checks", one resolved finding.
    case normal
    /// Two unusual findings, one dismissed, one resolved; one finding
    /// without a baseline.
    case unusual
    /// Under two weeks of recording: no forecast, no baseline, no ring.
    case noHistory
    /// The unusual page with live updates needing a rescan (the sidebar's
    /// prompt).
    case needsRescan

    var live: LiveState? {
        self == .needsRescan ? .needsRescan(reason: "History unreadable") : nil
    }

    /// The model, seeded.
    @MainActor func model(_ app: AppModel) -> HealthModel {
        let model = HealthModel(app: app)
        model.seed(info, at: Date())
        return model
    }

    var info: HealthInfo {
        switch self {
        case .normal: Self.calm
        case .unusual, .needsRescan: Self.twoUnusual
        case .noHistory: Self.young
        }
    }

    private static let ring = [
        RingSlice(name: "Developer", bytes: 19_000_000_000, colourKey: "category:2"),
        RingSlice(name: "Photos", bytes: 7_000_000_000, colourKey: "category:3"),
        RingSlice(name: "Documents", bytes: 3_000_000_000, colourKey: "category:11"),
        RingSlice(name: "Everything else", bytes: 2_000_000_000, colourKey: "other"),
    ]

    /// "What Grain checks" as the engine words it (mockup "Storage Health").
    private static let checks = [
        HealthCheck(kind: .jump, title: "Sudden jumps", detail: "Every app and top folder grew about as usual",
                    result: "None", flagged: false),
        HealthCheck(kind: .cacheComesBack, title: "Caches that keep coming back",
                    detail: "Checked against 4 cleanups", result: "None", flagged: false),
        HealthCheck(kind: .buildArtifacts, title: "Build artifacts", detail: "Build output and dependencies",
                    result: "+3.1 GB", flagged: true),
        HealthCheck(kind: .freeSpaceFalling, title: "Free space falling", detail: "Falling at its usual pace",
                    result: "\u{2212}4.2 GB a week", flagged: false),
        HealthCheck(kind: .lowSpace, title: "Low space", detail: "Grain tells you below 10%", result: "15% free",
                    flagged: false),
        HealthCheck(kind: .backgroundWriter, title: "Background writers",
                    detail: "Checked against each app's usual pace", result: "Nothing unusual", flagged: false),
    ]

    private static let youngChecks = [
        HealthCheck(kind: .jump, title: "Sudden jumps", detail: "No baseline yet, so Grain uses fixed limits",
                    result: "None", flagged: false),
        HealthCheck(kind: .cacheComesBack, title: "Caches that keep coming back",
                    detail: "No cleanups by Grain to check against yet", result: "None", flagged: false),
        HealthCheck(kind: .buildArtifacts, title: "Build artifacts", detail: "Build output and dependencies",
                    result: "None", flagged: false),
        HealthCheck(kind: .freeSpaceFalling, title: "Free space falling",
                    detail: "Grain needs 2 weeks of recording to know its pace", result: "None", flagged: false),
        HealthCheck(kind: .lowSpace, title: "Low space", detail: "Grain tells you below 10%", result: "15% free",
                    flagged: false),
        HealthCheck(kind: .backgroundWriter, title: "Background writers",
                    detail: "No baseline yet, so Grain uses fixed limits", result: "Nothing unusual", flagged: false),
    ]

    private static let gb: Int64 = 1_000_000_000

    /// The mockup's `evDocker`: 11 usual weeks and this one.
    private static let dockerChart = FindingChart(
        kind: .weeklyBars,
        points: [0.9, 1.2, 0.7, 1.1, 1.0, 0.8, 1.3, 0.9, 1.1, 1.0, 1.2, 15].enumerated().map { i, v in
            FindingChartPoint(bytes: Int64(v * Double(gb)), highlight: i == 11, marker: nil)
        },
        baseline: gb, baselineLabel: "Usual week, about 1 GB", startLabel: "September", endLabel: "This week")

    /// The mockup's `evSlack`: 21 days, cleaned on the tenth.
    private static let slackChart = FindingChart(
        kind: .dailyLine,
        points: (0..<21).map { i in
            let v = i < 9 ? 2.2 + Double(i) * 0.045 : (i == 9 ? 0.05 : min(2.2, 0.05 + Double(i - 9) * 0.25))
            return FindingChartPoint(bytes: Int64(v * Double(gb)), highlight: false, marker: i == 9 ? "Cleaned" : nil)
        },
        baseline: nil, baselineLabel: nil, startLabel: "5 Nov", endLabel: "Today")

    private static let resolved = FindingInfo(
        id: "r1", kind: .jump, title: "Downloads jumped 12 GB", explanation: "Shrank back to 8.1 GB on 20 November",
        evidence: [], action: .nothing, hasBaseline: true)

    private static let calm = HealthInfo(
        statusLine: "Storage is behaving normally", unusual: [],
        other: [FindingInfo(
            id: "b1", kind: .buildArtifacts, title: "Build artifacts piling up",
            explanation: "Build folders and downloaded dependencies come back when a project needs them.",
            evidence: [FindingEvidence(label: "Grew", value: "3.1 GB", source: .dailySizes, window: "last 30 days")],
            action: .openSuggestions, hasBaseline: true)],
        dismissed: [], resolved: [resolved], forecast: ForecastInfo(text: "Full in about 4 months", days: 120),
        growthRing30d: ring, recordingSince: "2 Sep", weeklyGrowth: 4_200_000_000, checks: checks)

    private static let twoUnusual = HealthInfo(
        statusLine: "2 things look unusual",
        unusual: [
            FindingInfo(
                id: "j1", kind: .jump, title: "Docker grew much faster than usual",
                explanation: "Docker grew 15 GB since Tuesday. It usually grows about 1 GB a week.",
                evidence: [
                    FindingEvidence(label: "Since Tuesday", value: "15 GB", source: .dailySizes, window: "12 weeks"),
                    FindingEvidence(label: "Usual week", value: "about 1 GB", source: .dailySizes, window: ""),
                ], action: .openSuggestion(id: "docker.unused_images:docker"), hasBaseline: true,
                chart: dockerChart, bundleId: "com.docker.docker"),
            FindingInfo(
                id: "c1", kind: .cacheComesBack, title: "Slack's cache keeps coming back",
                explanation: "Grain cleaned 2.6 GB on 14 November, and it was back to 2.2 GB within 9 days. Slack "
                    + "makes it again as you use it.",
                evidence: [
                    FindingEvidence(label: "Cleaned", value: "2.6 GB", source: .cleanupHistory,
                                    window: "14 November"),
                    FindingEvidence(label: "Back by 23 November", value: "2.2 GB", source: .dailySizes, window: ""),
                ], action: .showInMap(path: "/Users/me/Library/Application Support/Slack", node: nil),
                hasBaseline: false, chart: slackChart, path: "/Users/me/Library/Application Support/Slack",
                bundleId: "com.tinyspeck.slackmacgap"),
        ],
        other: [],
        dismissed: [FindingInfo(
            id: "f1", kind: .freeSpaceFalling, title: "Free space falling faster than usual", explanation: "",
            evidence: [], action: .nothing, hasBaseline: true, dismissedAt: 1_795_000_000,
            dismissedText: "Dismissed on Wednesday")],
        resolved: [resolved], forecast: ForecastInfo(text: "Full in about 4 months", days: 120),
        growthRing30d: ring, recordingSince: "2 Sep", weeklyGrowth: 4_200_000_000, checks: checks)

    private static let young = HealthInfo(
        statusLine: "Storage is behaving normally", unusual: [], other: [], dismissed: [], resolved: [],
        forecast: ForecastInfo(text: "Forecast after 2 weeks of recording", days: nil), growthRing30d: [],
        recordingSince: "25 Nov", checks: youngChecks)
}
#endif
