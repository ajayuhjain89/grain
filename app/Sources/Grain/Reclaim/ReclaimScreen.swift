import SwiftUI
@preconcurrency import GrainFFI

/// The detail of the sidebar's "Free up space" and "Your Mac" rows.
/// Placeholders for now: Suggestions (Task 15–16), Junk files (Task 18)
/// and System Data and macOS (Task 19) replace them with their screens.
struct ReclaimScreen: View {
    let screen: DetailScreen
    let reclaim: ReclaimModel

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).auditText()
                .font(.system(size: 20, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            if let line {
                Text(line).auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink2)
            }
            if let error = reclaim.error, screen == .suggestions {
                Text(error).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Tokens.sheet)
    }

    private var title: String {
        switch screen {
        case .suggestions: "Suggestions"
        case .junk: "Junk files"
        case .macOS: "macOS"
        case .systemData: "System Data"
        case .map, .history: ""
        }
    }

    private func format(_ bytes: UInt64) -> String {
        ByteFormat.string(bytes, binary: reclaim.app.settings.binary)
    }

    /// "You could free 58 GB", or the screen's size.
    private var line: String? {
        switch screen {
        case .suggestions: reclaim.page.map { "You could free \(format($0.totals.reclaimable))" }
        case .junk: reclaim.junkTotals.map { "You could free \(format($0.reclaimable))" }
        case .systemData: reclaim.systemData.map { format($0.total) }
        case .macOS:
            reclaim.macos.isEmpty ? nil : format(reclaim.macos.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) })
        case .map, .history: nil
        }
    }
}
