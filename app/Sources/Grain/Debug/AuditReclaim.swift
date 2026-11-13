#if DEBUG
import Foundation
@preconcurrency import GrainFFI

/// A Suggestions state the UI audit shows.
enum AuditSuggestions: String, CaseIterable, Sendable {
    /// The list with its header, pills and the admin-only note.
    case list
    /// Nothing to suggest.
    case empty
    /// "Clean N safe items" asking, with "Frees", "Stays" and what was left
    /// out.
    case confirm
}

/// The audit's suggestions: the m3a mockups' rows (with the real disk's
/// long titles), seeded into a `ReclaimModel` without an engine that has
/// them.
@MainActor
enum AuditReclaim {
    static let gb: UInt64 = 1_000_000_000

    private static func row(_ id: String, _ title: String, _ reason: String, _ claim: String, _ source: String,
                            _ safety: SafetyLevel, _ confidence: ConfidenceLevel, _ reclaimable: Double,
                            onDisk: Double? = nil, items: UInt32 = 3) -> SuggestionRow {
        SuggestionRow(id: id, title: title, reason: reason,
                      topEvidence: EvidenceRec(claim: claim, source: source, reliable: true), safety: safety,
                      confidence: confidence, reclaimable: UInt64(reclaimable * Double(gb)),
                      onDisk: UInt64((onDisk ?? reclaimable) * Double(gb)), itemCount: items)
    }

    static let rows: [SuggestionRow] = [
        row("xcode.derived_data:~/Library/Developer/Xcode/DerivedData", "Xcode DerivedData",
            "Rebuilt on the next build", "Build cache", "Xcode rule · 3 signals agree", .safe, .high, 27, onDisk: 28),
        row("caches.apps:~/Library/Caches", "App caches", "Apps rebuild them when needed", "Cache folders",
            "Caches rule", .safe, .high, 14, onDisk: 15),
        row("docker.unused_images:docker", "Docker images not used by any container",
            "Downloaded again with docker pull", "No container uses them", "docker", .review, .medium, 5.4),
        row("projects.dependencies:~/Developer", "Dependencies in idle projects",
            "Downloaded again with npm install", "Git untouched for 9 months", "git · 14 projects", .review,
            .medium, 11.2, items: 14),
        row("apps.unused:/Applications/MATLAB_R2026b.app", "MATLAB_R2026b",
            "Not opened in 7 months", "Last opened 12 April", "Spotlight · its data folders have no dates",
            .review, .low, 9.7, onDisk: 10.4, items: 1),
        row("apps.extras:/Applications/GarageBand.app", "Slim GarageBand", "Sound library you can download again",
            "Downloadable content", "GarageBand rule", .review, .medium, 0, items: 1),
    ]

    static func page(empty: Bool) -> SuggestionsPage {
        let shown = empty ? [] : rows
        let reclaimable = shown.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let onDisk = shown.reduce(UInt64(0)) { $0 + $1.onDisk }
        let safe = shown.filter { $0.safety == .safe }
        let safeR = safe.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let safeD = safe.reduce(UInt64(0)) { $0 + $1.onDisk }
        return SuggestionsPage(rows: shown, totals: TotalsRec(onDisk: onDisk, reclaimable: reclaimable,
                                                              shared: onDisk - reclaimable),
                               safeTotals: TotalsRec(onDisk: safeD, reclaimable: safeR, shared: safeD - safeR),
                               safeCount: empty ? 0 : 6, purgeable: empty ? 0 : 4 * gb,
                               inTrash: empty ? 0 : 6_200_000_000, needsAdmin: empty ? 0 : 1_700_000_000)
    }

    static func safe() -> SafeClean {
        SafeClean(nodes: (1...6).map { NodeRef(generation: 1, id: UInt32($0)) },
                  frees: TotalsRec(onDisk: 43 * gb, reclaimable: 41 * gb, shared: 2 * gb), openApps: ["Slack"],
                  openAppItems: 1, needsAdminItems: 1,
                  stays: ["Your projects and Xcode", "Your apps and their settings"])
    }

    /// "Clean 6 safe items" asking.
    static func confirmation() -> TrashConfirmation {
        let s = safe()
        return TrashConfirmation(bytes: 43 * gb, names: ["Grain-abcdef", "Signal-ghijkl", "WebKit-mnopqr",
                                                          "com.spotify.client", "com.google.Chrome", "Arc"],
                                 frees: s.frees.reclaimable, onDisk: s.frees.onDisk, stays: s.stays,
                                 leftOut: s.leftOutLine)
    }

    static func seed(_ reclaim: ReclaimModel, _ kind: AuditSuggestions) {
        reclaim.auditSeed(page: page(empty: kind == .empty), safe: kind == .empty ? nil : safe(), detail: nil)
    }
}
#endif
