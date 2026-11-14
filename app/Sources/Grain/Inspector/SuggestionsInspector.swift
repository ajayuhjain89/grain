import SwiftUI
@preconcurrency import GrainFFI

/// The Suggestions list's inspector (spec §5.2; mockup `refinedInsp`
/// "foryou"): the donut of safe vs review with what they free in its
/// centre labelled "frees", "Biggest wins" as a donut of the largest rows
/// (user decision D2: proportions in the right panel are rings), and "How
/// suggestions work".
struct SuggestionsInspector: View {
    let rows: [SuggestionRow]
    var binary = false
    /// Before the first page: a grey ring and "Finding suggestions…",
    /// never "Nothing to suggest right now".
    var loading = false
    /// "How suggestions work" starts open.
    var aboutOpen = false

    static let loadingText = "Finding suggestions…"
    static let emptyText = "Nothing to suggest right now."

    /// The line under the heading instead of the donuts: while loading, or
    /// when the page really is empty; `nil` when there are rows.
    static func status(loading: Bool, rows: [SuggestionRow]) -> String? {
        if loading { return loadingText }
        return rows.isEmpty ? emptyText : nil
    }

    static let howItWorks = "Suggestions come from rules for rebuildable data, things you haven’t used in months, "
        + "and leftovers from apps and devices you no longer have. Each rule can be turned off in Settings › "
        + "Cleanup. Everything goes to the Trash."

    /// "How Grain decides" (spec §6.2–§6.4), inside "How suggestions
    /// work": one short paragraph each.
    static let decidesTitle = "How Grain decides"
    static let decides: [(title: String, text: String)] = [
        ("Your usual window",
         "Grain learns how long you keep going back to each kind of file, from when you open them. It suggests a "
            + "file only once it has gone unused for twice that long, and never just because it is old."),
        ("What counts as personal",
         "Grain reads text and images on this Mac to spot IDs, money and tax papers, medical and legal documents, "
            + "CVs and results, passwords, private messages and personal photos. Those are never suggested, and "
            + "when Grain isn't sure, it keeps the file out. It reads the first 20 pages of a long document, and "
            + "keeps a scan out when it can't read every scanned page. Nothing leaves your Mac."),
        ("Learning from your choices",
         "What you move to the Trash, keep or put back changes what Grain suggests next, and old choices fade "
            + "over a few months. Turn it off or reset it in Settings › Cleanup."),
    ]

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// What the safe rows free, and the rest.
    var safeBytes: UInt64 { rows.filter { $0.safety == .safe }.reduce(0) { $0.saturatingAdd($1.reclaimable) } }
    var reviewBytes: UInt64 { rows.filter { $0.safety == .review }.reduce(0) { $0.saturatingAdd($1.reclaimable) } }

    /// The donut's centre: the rows' sum. The headline's total counts a file
    /// two rules share once; rows never share a file (each node belongs to
    /// one rule), so this is the same number.
    var total: UInt64 { safeBytes.saturatingAdd(reviewBytes) }

    /// How many rows "Biggest wins" names; the rest are one "N more" arc.
    static let winsShown = 4

    /// The rows that free the most, largest first.
    var biggest: [SuggestionRow] {
        Array(rows.sorted { $0.reclaimable > $1.reclaimable }.prefix(Self.winsShown))
    }

    /// What the other rows free together.
    var restBytes: UInt64 {
        let shown = Set(biggest.map(\.id))
        return rows.filter { !shown.contains($0.id) }.reduce(0) { $0.saturatingAdd($1.reclaimable) }
    }

    /// "Biggest wins": an arc per row in its safety's ramp, one tone per
    /// row so neighbours stay apart, and a grey "N more"; the centre is
    /// the largest row's share of everything.
    var wins: (arcs: [Ring.Arc], legend: [Ring.LegendItem]) {
        var shares: [Ring.Share] = []
        var legend: [Ring.LegendItem] = []
        var tones: [SafetyLevel: Int] = [:]
        for (i, row) in biggest.enumerated() {
            let category = Self.winCategory(row.safety)
            let tone = tones[row.safety, default: 0]
            tones[row.safety] = tone + 1
            shares.append(Ring.Share(key: i, category: category, tone: tone, bytes: row.reclaimable))
            legend.append(Ring.LegendItem(name: row.title, bytes: row.reclaimable, category: category, tone: tone))
        }
        let others = rows.count - biggest.count
        if restBytes > 0 {
            shares.append(Ring.Share(key: Self.winsShown, category: nil, tone: 2, bytes: restBytes))
            legend.append(Ring.LegendItem(name: "\(others) more", bytes: restBytes, isRest: true))
        }
        return (Ring.arcs(shares, total: total, style: .donut), legend)
    }

    /// The ramp a row's arc takes: teal for safe, amber for review (the
    /// categories whose ramps those are).
    static func winCategory(_ safety: SafetyLevel) -> GrainCategory {
        safety == .safe ? .photos : .projects
    }

    /// "38%": the largest row's share of what every row frees.
    var topShare: String {
        guard let top = biggest.first, total > 0 else { return "0%" }
        return "\(Int((Double(top.reclaimable) / Double(total) * 100).rounded()))%"
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text("Suggestions").auditText()
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Tokens.ink3)
                if let status = Self.status(loading: loading, rows: rows) {
                    Text(status).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.top, 8)
                    if loading {
                        Circle()
                            .stroke(Tokens.hover, lineWidth: Ring.Style.donut.lineWidth)
                            .frame(width: Ring.Style.donut.frame, height: Ring.Style.donut.frame)
                            .padding(.top, 18)
                            .accessibilityHidden(true)
                            .transition(.opacity)
                    }
                } else {
                    Group {
                        donut
                        InspectorHeading("Biggest wins")
                        winsDonut
                    }
                    .transition(.opacity)
                }
                InspectorAbout(title: "How suggestions work", text: Self.howItWorks, heading: Self.decidesTitle,
                               sections: Self.decides, open: aboutOpen)
                    .padding(.top, 30)
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation, value: loading)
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

    private var winsDonut: some View {
        let w = wins
        let label = "Biggest wins: " + w.legend.map { "\($0.name) \(format($0.bytes))" }.joined(separator: ", ")
        return DonutChart(arcs: w.arcs, value: topShare, caption: "the biggest", legend: w.legend,
                          accessibilityLabel: label, binary: binary)
    }
}

/// A collapsed "How it works" section of an inspector (mockup `.about`).
struct InspectorAbout: View {
    let title: String
    let text: String
    /// A sub-heading over `sections` ("How Grain decides").
    var heading: String?
    /// Short titled paragraphs after `text`.
    var sections: [(title: String, text: String)] = []
    @State private var open: Bool

    init(title: String, text: String, heading: String? = nil, sections: [(title: String, text: String)] = [],
         open: Bool = false) {
        self.title = title
        self.text = text
        self.heading = heading
        self.sections = sections
        _open = State(initialValue: open)
    }

    var body: some View {
        DisclosureGroup(isExpanded: $open) {
            VStack(alignment: .leading, spacing: 8) {
                Text(text).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                if let heading, !sections.isEmpty {
                    Text(heading).auditText()
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Tokens.ink3)
                        .padding(.top, 6)
                        .accessibilityAddTraits(.isHeader)
                }
                ForEach(sections, id: \.title) { section in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(section.title).auditText()
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Tokens.ink)
                        Text(section.text).auditText()
                            .font(.system(size: 12))
                            .foregroundStyle(Tokens.ink2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .padding(.top, 6)
        } label: {
            Text(title).auditText()
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
        }
    }
}
