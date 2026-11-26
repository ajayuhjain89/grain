import SwiftUI
@preconcurrency import GrainFFI

/// Storage Health's inspector (mockup `data-i="health"`): a ring of where
/// the last 30 days' growth went, the forecast detail, and "How Storage
/// Health works" collapsed.
struct HealthInspector: View {
    let model: HealthModel
    var disk: DiskInfo?
    var binary = false

    static let aboutTitle = "How Storage Health works"
    static let about = "Grain records your disk's size once a day and watches for change while it's open. It "
        + "compares what each app and folder grew with its own usual pace, and only speaks up when something "
        + "is well beyond it."
    static let aboutSections: [(title: String, text: String)] = [
        ("Baselines", "A usual pace needs 14 days of recording. Until then Grain uses fixed limits and says "
            + "\"No baseline yet\"."),
        ("Dismissing", "A dismissed finding stays quiet until its numbers get another 50% worse."),
    ]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text("Where the growth went").auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .accessibilityAddTraits(.isHeader)
                    .padding(.bottom, 8)
                growth
                InspectorHeading("Forecast")
                if let info = model.info {
                    Text(info.forecast.text).auditText()
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(Tokens.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.bottom, 6)
                    if let disk {
                        InspectorFact(title: "Free now", note: "Not counting purgeable",
                                      value: ByteFormat.string(disk.free, binary: binary))
                    }
                    if let since = info.recordingSince {
                        InspectorFact(title: "Recording since", value: since)
                    }
                } else {
                    Text(SidebarModel.loadingText).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                }
                InspectorAbout(title: Self.aboutTitle, text: Self.about, heading: nil, sections: Self.aboutSections)
                    .padding(.top, 30)
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    // MARK: the ring

    /// The slices as arcs: a category in its colour, an app or folder in a
    /// colour no category slice uses, "Everything else" on the quiet one.
    static func arcs(_ slices: [RingSlice]) -> (arcs: [Ring.Arc], legend: [Ring.LegendItem]) {
        let spare: [GrainCategory] = [.developer, .photos, .videos, .documents, .audio, .projects, .archives, .apps]
        var used = Set(slices.compactMap { s in category(s).map { $0 } })
        var shares: [Ring.Share] = []
        var legend: [Ring.LegendItem] = []
        for (i, s) in slices.enumerated() where s.bytes > 0 {
            var cat = category(s)
            let rest = s.colourKey == "other"
            if cat == nil, !rest {
                cat = spare.first { !used.contains($0) } ?? spare[i % spare.count]
                if let cat { used.insert(cat) }
            }
            shares.append(Ring.Share(key: i, category: rest ? nil : cat, tone: rest ? 1 : 0, bytes: s.bytes))
            legend.append(Ring.LegendItem(name: s.name, bytes: s.bytes, category: rest ? nil : cat, isRest: rest))
        }
        let total = shares.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        return (Ring.arcs(shares, total: total, style: .donut),
                Ring.legend(legend.sorted { $0.bytes > $1.bytes }))
    }

    private static func category(_ s: RingSlice) -> GrainCategory? {
        guard s.colourKey.hasPrefix("category:"), let n = UInt8(s.colourKey.dropFirst("category:".count)) else {
            return nil
        }
        return GrainCategory(rawValue: n)
    }

    @ViewBuilder private var growth: some View {
        let slices = model.info?.growthRing30d ?? []
        let total = slices.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        if total == 0 {
            Text(model.info == nil ? SidebarModel.loadingText : "Grain will chart your disk as it records it.")
                .auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            let (arcs, legend) = Self.arcs(slices)
            let value = ByteFormat.string(total, binary: binary)
            DonutChart(arcs: arcs, value: value, caption: "grew in 30 days", legend: legend,
                       accessibilityLabel: "\(value) grew in 30 days: "
                           + slices.map { "\($0.name) \(ByteFormat.string($0.bytes, binary: binary))" }
                           .joined(separator: ", "),
                       binary: binary)
        }
    }
}
