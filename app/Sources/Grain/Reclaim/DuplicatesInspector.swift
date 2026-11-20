import SwiftUI
@preconcurrency import GrainFFI

/// Duplicates' inspector (spec §A6, mockup `sc==='dupes'` and `dupInsp`):
/// a donut of what the groups free by category, with the total in its
/// centre over "N extra copies"; "Largest groups" as a donut too (rings,
/// never bars: user decision D2); and "How duplicates are found", open,
/// with the three steps, the copy always kept and what clones free.
struct DuplicatesInspector: View {
    let model: DuplicatesModel
    var binary = false

    static let steps: [(title: String, text: String)] = [
        ("Same size", "Files are grouped by exact size, which is instant."),
        ("Same start and end", "The first and last 16 KB are compared."),
        ("Same content", "A full fingerprint (BLAKE3) confirms they are identical."),
    ]
    static let always = "Grain always keeps one copy. Click any copy to keep that one instead. APFS clones share "
        + "their space, so removing one frees only what it doesn't share."

    /// How many groups and categories the donuts name; the rest are one
    /// "N more" arc.
    static let shown = 4

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }

    /// What the groups free, by their keeper's category, largest first.
    static func byCategory(_ groups: [DupeGroupRow]) -> [(GrainCategory, UInt64)] {
        var sums: [GrainCategory: UInt64] = [:]
        for g in groups where g.frees > 0 {
            let c = GrainCategory(rawValue: g.category) ?? .other
            sums[c, default: 0] = sums[c, default: 0].saturatingAdd(g.frees)
        }
        return sums.sorted { $0.value != $1.value ? $0.value > $1.value : $0.key.rawValue < $1.key.rawValue }
            .map { ($0.key, $0.value) }
    }

    /// Extra copies: every removable copy of every group.
    static func extraCopies(_ groups: [DupeGroupRow]) -> Int {
        groups.reduce(0) { $0 + $1.copies.filter { $0.canRemove && !$0.keeps }.count }
    }

    /// Arcs and legend for `items` (largest first) of `total`: the first
    /// `shown − 1` by name when there are more, then "N more".
    static func ring(_ items: [(name: String, bytes: UInt64, category: GrainCategory, tone: Int)],
                     total: UInt64) -> (arcs: [Ring.Arc], legend: [Ring.LegendItem]) {
        let named = items.count > shown ? Array(items.prefix(shown - 1)) : items
        var shares = named.enumerated().map { i, it in
            Ring.Share(key: i, category: it.category, tone: it.tone, bytes: it.bytes)
        }
        var legend = named.map { Ring.LegendItem(name: $0.name, bytes: $0.bytes, category: $0.category, tone: $0.tone) }
        let rest = items.dropFirst(named.count)
        let restBytes = rest.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        if restBytes > 0 {
            shares.append(Ring.Share(key: shown, category: nil, tone: 2, bytes: restBytes))
            legend.append(Ring.LegendItem(name: "\(rest.count) more", bytes: restBytes, isRest: true))
        }
        return (Ring.arcs(shares, total: total, style: .donut), legend)
    }

    var body: some View {
        let groups = model.groups
        let loading = model.state == .loading
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if loading {
                    Text(model.checkingLine ?? DuplicatesText.checking(0)).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.top, 8)
                    Circle()
                        .stroke(Tokens.hover, lineWidth: Ring.Style.donut.lineWidth)
                        .frame(width: Ring.Style.donut.frame, height: Ring.Style.donut.frame)
                        .padding(.top, 18)
                        .accessibilityHidden(true)
                } else if groups.isEmpty {
                    Text(DuplicatesText.emptyTitle).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.top, 8)
                } else {
                    if let disk = model.app.disk {
                        AfterCleanupCard(capacity: disk.capacity, free: disk.free,
                                         freeing: model.page?.totals.reclaimable ?? 0, binary: binary)
                            .padding(.bottom, 28)
                    }
                    Text("By kind").auditText()
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Tokens.ink)
                        .accessibilityAddTraits(.isHeader)
                    // The groups are the page's file list, largest first;
                    // no "Largest groups" here (design 2026-11-20).
                    categories(groups)
                }
                InspectorAbout(title: DuplicatesText.howFound, text: Self.always, heading: nil,
                               sections: Self.steps, open: true)
                    .padding(.top, 30)
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(Motion.Rows.animation, value: loading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    private func categories(_ groups: [DupeGroupRow]) -> some View {
        let sums = Self.byCategory(groups)
        let total = sums.reduce(UInt64(0)) { $0.saturatingAdd($1.1) }
        let ring = Self.ring(sums.map { (name: $0.0.label, bytes: $0.1, category: $0.0, tone: 0) }, total: total)
        let extra = Self.extraCopies(groups)
        let caption = extra == 1 ? "1 extra copy" : "\(extra) extra copies"
        return DonutChart(arcs: ring.arcs, value: format(total), caption: caption, legend: ring.legend,
                          accessibilityLabel: "Duplicates free \(format(total)) in \(caption): "
                              + ring.legend.map { "\($0.name) \(format($0.bytes))" }.joined(separator: ", "),
                          binary: binary)
    }

    private func largest(_ groups: [DupeGroupRow]) -> some View {
        let sorted = groups.filter { $0.frees > 0 }.sorted { $0.frees > $1.frees }
        let total = sorted.reduce(UInt64(0)) { $0.saturatingAdd($1.frees) }
        var tones: [GrainCategory: Int] = [:]
        let items = sorted.map { g -> (name: String, bytes: UInt64, category: GrainCategory, tone: Int) in
            let c = GrainCategory(rawValue: g.category) ?? .other
            let tone = tones[c, default: 0]
            tones[c] = tone + 1
            return (g.name, g.frees, c, min(tone, 2))
        }
        let ring = Self.ring(items, total: total)
        let top = sorted.first.map { total > 0 ? Int((Double($0.frees) / Double(total) * 100).rounded()) : 0 } ?? 0
        return DonutChart(arcs: ring.arcs, value: "\(top)%", caption: "the largest", legend: ring.legend,
                          accessibilityLabel: "Largest groups: "
                              + ring.legend.map { "\($0.name) \(format($0.bytes))" }.joined(separator: ", "),
                          binary: binary)
    }
}
