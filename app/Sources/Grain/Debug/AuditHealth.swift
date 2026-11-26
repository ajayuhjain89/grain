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
        growthRing30d: ring, recordingSince: "2 Sep")

    private static let twoUnusual = HealthInfo(
        statusLine: "2 things look unusual",
        unusual: [
            FindingInfo(
                id: "j1", kind: .jump, title: "Docker grew much faster than usual",
                explanation: "Docker grew 15 GB since Tuesday. It usually grows about 1 GB a week.",
                evidence: [
                    FindingEvidence(label: "Since Tuesday", value: "15 GB", source: .dailySizes, window: "12 weeks"),
                    FindingEvidence(label: "Usual week", value: "about 1 GB", source: .dailySizes, window: ""),
                ], action: .openSuggestion(id: "docker.unused_images:docker"), hasBaseline: true),
            FindingInfo(
                id: "c1", kind: .cacheComesBack, title: "Slack's cache keeps coming back",
                explanation: "Grain cleaned 2.6 GB on 14 November, and it was back to 2.2 GB within 9 days. Slack "
                    + "makes it again as you use it.",
                evidence: [
                    FindingEvidence(label: "Cleaned", value: "2.6 GB", source: .cleanupHistory,
                                    window: "14 November"),
                    FindingEvidence(label: "Back by 23 November", value: "2.2 GB", source: .dailySizes, window: ""),
                ], action: .showInMap(path: "/Users/me/Library/Application Support/Slack", node: nil),
                hasBaseline: false),
        ],
        other: [],
        dismissed: [FindingInfo(
            id: "f1", kind: .freeSpaceFalling, title: "Free space falling faster than usual", explanation: "",
            evidence: [], action: .nothing, hasBaseline: true)],
        resolved: [resolved], forecast: ForecastInfo(text: "Full in about 4 months", days: 120),
        growthRing30d: ring, recordingSince: "2 Sep")

    private static let young = HealthInfo(
        statusLine: "Storage is behaving normally", unusual: [], other: [], dismissed: [], resolved: [],
        forecast: ForecastInfo(text: "Forecast after 2 weeks of recording", days: nil), growthRing30d: [],
        recordingSince: "25 Nov")
}
#endif
