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
    /// What macOS can free by itself, and what sits in the Trash.
    var purgeable: UInt64 = 0
    var inTrash: UInt64 = 0
    /// Reads the latest cleanup from the history.
    var engine: (any EngineAPI)? = nil
    /// The disk, for "After this cleanup", and what the suggestions free.
    var disk: DiskInfo? = nil
    var freeing: UInt64 = 0
    /// Cleanup history, from "See cleanup history".
    var openHistory: () -> Void = {}
    @State private var last: LastCleanup?
    @State private var scope: CleanScope = .safe

    enum CleanScope: Hashable { case safe, all }
    @State private var freedSoFar: UInt64?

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
                // The split and the biggest rows are on the page; the
                // inspector shows what the page can't (design 2026-11-20).
                if let status = Self.status(loading: loading, rows: rows) {
                    Text(status).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.bottom, 8)
                }
                if let disk, !loading {
                    VStack(alignment: .leading, spacing: 10) {
                        // Safe items only by default: what people clean
                        // without a second look; Everything adds Review.
                        Picker("Clean", selection: $scope) {
                            Text("Safe items").auditText().tag(CleanScope.safe)
                            Text("Everything").auditText().tag(CleanScope.all)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .help("What the disk looks like after cleaning only the safe items, or everything")
                        AfterCleanupCard(capacity: disk.capacity, free: disk.free,
                                         freeing: scope == .safe ? safeBytes : freeing,
                                         title: scope == .safe ? "After cleaning the safe items"
                                             : "After cleaning everything",
                                         binary: binary)
                    }
                    .padding(.bottom, 28)
                }
                if !rows.isEmpty, !loading { confidence.padding(.bottom, 28) }
                Text("Last cleanup").auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .accessibilityAddTraits(.isHeader)
                    .padding(.bottom, 10)
                LastCleanupCard(last: last, binary: binary)
                if let freedSoFar, freedSoFar > 0 {
                    InspectorFact(title: "Freed with Grain so far", value: format(freedSoFar))
                        .padding(.top, 8)
                }
                Button(action: openHistory) { Text("See cleanup history").auditText() }
                    .buttonStyle(.plain)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Tokens.accentInk)
                    .padding(.top, 8)
                Text("On this disk").auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .accessibilityAddTraits(.isHeader)
                    .padding(.top, 28)
                    .padding(.bottom, 8)
                InspectorFact(title: "Purgeable", note: "macOS frees it by itself", value: format(purgeable))
                InspectorFact(title: "In the Trash", note: "Empty it to get the space back", value: format(inTrash))
                if inTrash > 0 {
                    Button(action: ReclaimHeaderActions.showTrash) { Text("Show Trash").auditText() }
                        .buttonStyle(.plain)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Tokens.accentInk)
                        .help("Open the Trash in Finder")
                        .padding(.top, 6)
                }
                InspectorAbout(title: "How suggestions work", text: Self.howItWorks, heading: Self.decidesTitle,
                               sections: Self.decides, open: aboutOpen)
                    .padding(.top, 28)
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation, value: loading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
        .task(id: purgeable &+ inTrash) {
            guard let engine, let entries = try? await engine.history() else { return }
            last = LastCleanup(entries)
            freedSoFar = try? await engine.freedSince()
        }
    }

    /// What the rows free by how sure Grain is: the part of the page the
    /// rows' confidence words only show one at a time.
    var byConfidence: [(name: String, bytes: UInt64, level: ConfidenceLevel)] {
        let levels: [(String, ConfidenceLevel)] = [("Sure", .high), ("Fairly sure", .medium), ("Not sure", .low)]
        return levels.map { name, level in
            (name, rows.filter { $0.confidence == level }.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }, level)
        }.filter { $0.bytes > 0 }
    }

    @Environment(\.colorScheme) private var colorScheme

    private var confidence: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        func colour(_ level: ConfidenceLevel) -> RGBA {
            switch level {
            case .high: Palette.chartSafety(.safe, theme: theme)
            case .medium: Palette.chartSafety(.review, theme: theme)
            case .low: Tokens.rgba(.line2, theme: theme)
            }
        }
        let parts = byConfidence
        let items = rows.reduce(0) { $0 + Int($1.itemCount) }
        return VStack(alignment: .leading, spacing: 0) {
            Text("How sure Grain is").auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .accessibilityAddTraits(.isHeader)
                .padding(.bottom, 10)
            PanelBar(parts: parts.map { (colour($0.level), $0.bytes) })
                .padding(.bottom, 8)
            ForEach(parts, id: \.name) { part in
                PanelLegendRow(colour: colour(part.level), name: part.name, value: format(part.bytes))
            }
            PanelRow(title: "Suggestions", value: "\(rows.count)", first: false).padding(.top, 6)
            PanelRow(title: "Items in them", value: items.formatted())
        }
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
        // A quiet link at the panel's foot (2026-11-29): grey text and a small
        // chevron that turns, not a bold heading competing with the facts.
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withAnimation(Motion.reduceMotion ? Motion.reduced : .easeOut(duration: 0.18)) { open.toggle() }
            } label: {
                HStack(spacing: 4) {
                    Text(title).auditText()
                        .font(.system(size: 12))
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .rotationEffect(.degrees(open ? 90 : 0))
                        .accessibilityHidden(true)
                }
                .foregroundStyle(Tokens.ink3)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(title)
            .accessibilityValue(open ? "Expanded" : "Collapsed")
            if open { details }
        }
    }

    private var details: some View {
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
        .padding(.top, 8)
    }
}

/// The latest cleanup: what one trash freed, when, and from where.
struct LastCleanup: Equatable {
    var bytes: UInt64
    var date: Date
    var source: String

    /// The newest trash not put back, with everything trashed in the same
    /// second from the same place (one action).
    init?(_ entries: [HistoryEntry]) {
        let trashes = entries.filter { $0.kind == .trash && $0.putBackAt == nil }
        guard let newest = trashes.max(by: { $0.time < $1.time }) else { return nil }
        let same = trashes.filter { $0.time == newest.time && $0.source == newest.source }
        bytes = same.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
        date = Date(timeIntervalSince1970: TimeInterval(newest.time))
        source = newest.source
    }

    /// "14 November, from Junk files"
    var line: String {
        "\(date.formatted(.dateTime.day().month(.wide))), from \(source)"
    }
}

/// The last cleanup as a small panel: a green tick, what it freed and when;
/// "Nothing cleaned yet" before the first.
struct LastCleanupCard: View {
    let last: LastCleanup?
    var binary = false
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        if last == nil {
            // Nothing to show yet: a plain line, not an empty card.
            Text("Nothing cleaned yet").auditText()
                .font(.system(size: 12.5))
                .foregroundStyle(Tokens.ink3)
        } else {
            card
        }
    }

    private var card: some View {
        HStack(spacing: 12) {
            if last != nil {
                SymbolTile(symbol: "checkmark", fill: AnyShapeStyle(SafetyTint.gradient(.safe, scheme)), size: 30)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(last.map { "\(ByteFormat.string($0.bytes, binary: binary)) freed" } ?? "Nothing cleaned yet")
                    .auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                Text(last?.line ?? "Your first cleanup shows up here").auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(12)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Tokens.line, lineWidth: 0.5))
        .accessibilityElement(children: .combine)
    }
}

/// A fact in an inspector: a name over a quiet note, its value at the right.
struct InspectorFact: View {
    let title: String
    var note: String? = nil
    let value: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 1) {
                Text(title).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink)
                if let note {
                    Text(note).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            // "Zero KB" reads as a measurement of nothing; "None" says it.
            Text(value == "Zero KB" ? "None" : value).auditText()
                .font(.system(size: 12, weight: .medium))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .fixedSize()
        }
        .padding(.vertical, 5)
        .accessibilityElement(children: .combine)
    }
}
