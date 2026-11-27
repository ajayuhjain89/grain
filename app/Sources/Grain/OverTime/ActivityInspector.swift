import SwiftUI
@preconcurrency import GrainFFI

/// Live activity's inspector (mockup `data-i="live live0"`): a ring of
/// today's growth by owner, the total today, the alerts today and "How
/// attribution works" collapsed.
struct ActivityInspector: View {
    let model: ActivityModel
    var binary = false

    static let aboutTitle = "How attribution works"
    static let about = "Grain sees which folders change, not which process wrote to them. When a folder belongs to "
        + "an app, like Docker's data or Xcode's build data, Grain names the app; otherwise it names the folder."
    static let aboutSections: [(title: String, text: String)] = [
        ("By app and by folder", "By app adds up the folders each app owns. By folder lists them one by one."),
        ("Background", "A folder is tagged Background when its app isn't the one you're using."),
    ]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text("Today by app").auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .accessibilityAddTraits(.isHeader)
                    .padding(.bottom, 8)
                if let activity = model.activity {
                    ring(activity)
                    InspectorFact(title: "Total today", value: GrowthModel.signed(activity.todayTotal, binary: binary))
                        .padding(.top, 6)
                    let alerts = model.alertsToday()
                    InspectorFact(title: "Alerts today", value: alerts == 0 ? "None" : "\(alerts)")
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

    @ViewBuilder private func ring(_ activity: Activity) -> some View {
        let slices = activity.todayRing
        let total = slices.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        if total == 0 {
            Text("Nothing grew today.").auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            let (arcs, legend) = HealthInspector.arcs(slices)
            let value = ByteFormat.string(total, binary: binary)
            DonutChart(arcs: arcs, value: value, caption: "grew today", legend: legend,
                       accessibilityLabel: "\(value) grew today: "
                           + slices.map { "\($0.name) \(ByteFormat.string($0.bytes, binary: binary))" }
                           .joined(separator: ", "),
                       binary: binary)
        }
    }
}
