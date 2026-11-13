import SwiftUI
@preconcurrency import GrainFFI

/// The Suggestions list's inspector (spec §5.2; mockup `refinedInsp`
/// "foryou"): the donut of safe vs review with what they free in its
/// centre labelled "frees", "Biggest wins" as bars, and "How suggestions
/// work".
struct SuggestionsInspector: View {
    let rows: [SuggestionRow]
    var binary = false

    static let howItWorks = "Suggestions come from rules for rebuildable data, things you haven’t used in months, "
        + "and leftovers from apps and devices you no longer have. Each rule can be turned off in Settings › "
        + "Cleanup. Everything goes to the Trash."

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// What the safe rows free, and the rest.
    var safeBytes: UInt64 { rows.filter { $0.safety == .safe }.reduce(0) { $0.saturatingAdd($1.reclaimable) } }
    var reviewBytes: UInt64 { rows.filter { $0.safety == .review }.reduce(0) { $0.saturatingAdd($1.reclaimable) } }

    /// The donut's centre: the rows' sum. The headline's total counts a file
    /// two rules share once; rows never share a file (each node belongs to
    /// one rule), so this is the same number.
    var total: UInt64 { safeBytes.saturatingAdd(reviewBytes) }

    /// The five rows that free the most, largest first.
    var biggest: [SuggestionRow] { Array(rows.sorted { $0.reclaimable > $1.reclaimable }.prefix(5)) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text("Suggestions").auditText()
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Tokens.ink3)
                if rows.isEmpty {
                    Text("Nothing to suggest right now.").auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.top, 8)
                } else {
                    donut
                    InspectorHeading("Biggest wins")
                    WinBars(rows: biggest, binary: binary)
                }
                InspectorAbout(title: "How suggestions work", text: Self.howItWorks)
                    .padding(.top, 30)
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    private var donut: some View {
        let shares = [Ring.Share(key: 0, category: nil, bytes: safeBytes, safety: .safe),
                      Ring.Share(key: 1, category: nil, bytes: reviewBytes, safety: .review)]
        let legend = [Ring.LegendItem(name: "Safe to clean", bytes: safeBytes, safety: .safe),
                      Ring.LegendItem(name: "Review first", bytes: reviewBytes, safety: .review)]
            .filter { $0.bytes > 0 }
        return DonutChart(arcs: Ring.arcs(shares, total: total, style: .donut), value: format(total), caption: "frees",
                          legend: legend,
                          accessibilityLabel: "Frees \(format(total)): \(format(safeBytes)) safe to clean, "
                              + "\(format(reviewBytes)) to review first",
                          binary: binary)
    }
}

/// "Biggest wins": a row's title and size over a bar of its share of the
/// largest, in its safety's chart colour (mockup `P.hbars`).
struct WinBars: View {
    let rows: [SuggestionRow]
    var binary = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let top = max(1, rows.map(\.reclaimable).max() ?? 1)
        VStack(alignment: .leading, spacing: 10) {
            ForEach(rows, id: \.id) { row in
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(row.title).auditText()
                            .font(.system(size: 12))
                            .foregroundStyle(Tokens.ink)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        Text(ByteFormat.string(row.reclaimable, binary: binary)).auditText()
                            .font(.system(size: 12, weight: .semibold))
                            .monospacedDigit()
                            .foregroundStyle(Tokens.ink)
                            .fixedSize()
                    }
                    GeometryReader { geo in
                        Capsule().fill(Tokens.hover)
                            .overlay(alignment: .leading) {
                                Capsule()
                                    .fill(Color(nsColor: Palette.chartSafety(row.safety.grain, theme: theme).nsColor))
                                    .frame(width: max(4, geo.size.width * CGFloat(Double(row.reclaimable) / Double(top))))
                            }
                    }
                    .frame(height: 5)
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}

/// A collapsed "How it works" section of an inspector (mockup `.about`).
struct InspectorAbout: View {
    let title: String
    let text: String
    @State private var open = false

    var body: some View {
        DisclosureGroup(isExpanded: $open) {
            Text(text).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 6)
        } label: {
            Text(title).auditText()
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
        }
    }
}
