import SwiftUI
@preconcurrency import GrainFFI

/// Growth's inspector (mockup `data-i="growth"` and `"growth0"`): a ring of
/// growth by category over the range, what shrank, the biggest grower and
/// when recording began. With under two recorded days: the ring of the
/// since-the-last-scan comparison and the forecast's wait.
struct GrowthInspector: View {
    let model: GrowthModel
    /// The forecast's text ("Forecast after 2 weeks of recording").
    var forecast: String?
    var binary = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let growth = model.growth {
                    content(growth)
                } else {
                    Text(SidebarModel.loadingText).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                }
            }
            .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Inspector")
    }

    @ViewBuilder private func content(_ growth: Growth) -> some View {
        let young = model.notEnoughHistory
        Text(young ? "Since the last scan" : "Growth by category").auditText()
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(Tokens.ink)
            .accessibilityAddTraits(.isHeader)
            .padding(.bottom, 8)
        ring(growth, young: young)
        if young {
            InspectorHeading("Forecast")
            Text(forecast ?? "Forecast after 2 weeks of recording").auditText()
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            let shrank = GrowthModel.shrank(growth.rows)
            PanelRow(title: "Shrank", value: GrowthModel.signed(-Int64(clamping: shrank), binary: binary))
                .padding(.top, 6)
            PanelRow(title: "Overall", value: GrowthModel.signed(growth.change, binary: binary))
            if let top = GrowthModel.biggestGrower(growth.rows) {
                InspectorHeading("Biggest grower")
                VStack(alignment: .leading, spacing: 2) {
                    Text("\(top.name), \(GrowthModel.signed(top.delta, binary: binary))").auditText()
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Tokens.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    Text("\(GrowthModel.fromTo(top, binary: binary)) in \(GrowthModel.span(model.range))").auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        if !young, let facts = GrowthModel.dayFacts(growth.points) {
            InspectorHeading("Day by day")
            PanelRow(title: "An average day", value: GrowthModel.signed(facts.perDay, binary: binary), first: true)
            if let busiest = facts.busiest {
                PanelRow(title: "Busiest, " + GrowthChart.dayName(busiest.day, "d MMM"),
                         value: GrowthModel.signed(busiest.grew, binary: binary))
            }
            PanelRow(title: "Free then", value: ByteFormat.string(facts.freeThen, binary: binary))
            PanelRow(title: "Free now", value: ByteFormat.string(facts.freeNow, binary: binary))
        }
        if let since = growth.recordingSince {
            InspectorHeading("Recording")
            PanelRow(title: "Since", value: since, first: true)
            PanelRow(title: "Daily samples", value: "\(growth.dailySamples)")
        }
    }

    @ViewBuilder private func ring(_ growth: Growth, young: Bool) -> some View {
        let slices = growth.byCategoryRing
        let total = slices.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        if total == 0 {
            Text("Grain will chart your disk as it records it.").auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            let (arcs, legend) = HealthInspector.arcs(slices)
            let value = ByteFormat.string(total, binary: binary)
            let caption = young ? "grew since the last scan" : "grew in \(GrowthModel.span(model.range))"
            DonutChart(arcs: arcs, value: value, caption: caption, legend: legend,
                       accessibilityLabel: "\(value) \(caption): "
                           + slices.map { "\($0.name) \(ByteFormat.string($0.bytes, binary: binary))" }
                           .joined(separator: ", "),
                       binary: binary)
        }
    }
}
