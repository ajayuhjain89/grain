import SwiftUI
@preconcurrency import GrainFFI

/// Live activity's inspector (mockup `data-i="live live0"`): a ring of
/// today's growth by owner, the total today, the alerts today and "How
/// attribution works" collapsed.
struct ActivityInspector: View {
    let model: ActivityModel
    var binary = false
    @Environment(\.colorScheme) private var scheme

    static let aboutTitle = "How attribution works"
    static let about = "Grain sees which folders change, not which process wrote to them. When a folder belongs to "
        + "an app, like Docker's data or Xcode's build data, Grain names the app; otherwise it names the folder."
    static let aboutSections: [(title: String, text: String)] = [
        ("By app and by folder", "By app adds up the folders each app owns. By folder lists them one by one."),
        ("Background", "A folder is tagged Background when its app isn't the one you're using."),
    ]

    nonisolated static func columnTotal(_ c: TimelineColumn) -> Int64 {
        c.stacks.reduce(Int64(0)) { $0 &+ max($1.bytes, 0) }
    }

    /// "14:05" for a column's start (seconds since the epoch, local).
    nonisolated static func clock(_ secs: Int64) -> String {
        Date(timeIntervalSince1970: TimeInterval(secs)).formatted(date: .omitted, time: .shortened)
    }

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
                    PanelRow(title: "Total today", value: GrowthModel.signed(activity.todayTotal, binary: binary))
                        .padding(.top, 6)
                    let alerts = model.alertsToday()
                    PanelRow(title: "Alerts today", value: alerts == 0 ? "None" : "\(alerts)")
                    // What the timeline and rows only show piece by piece.
                    let writing = activity.rows.filter { $0.last10Min > 0 }
                    InspectorHeading("Right now")
                    PanelRow(title: "Writing in the last 10 minutes",
                             value: writing.isEmpty ? "None" : "\(writing.count)", first: true)
                    if let fastest = writing.max(by: { $0.ratePerMin < $1.ratePerMin }) {
                        PanelRow(title: "Fastest, " + fastest.name, value: ActivityModel.rate(fastest.ratePerMin, binary: binary))
                    }
                    PanelRow(title: "In the background", value: "\(activity.rows.filter(\.background).count)",
                             detail: "Apps writing while they aren't in front or have no window")
                    if let peak = activity.timeline.max(by: { Self.columnTotal($0) < Self.columnTotal($1) }),
                       Self.columnTotal(peak) > 0 {
                        PanelRow(title: "Busiest minute, " + Self.clock(peak.start),
                                 value: GrowthModel.signed(Self.columnTotal(peak), binary: binary))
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

    /// Today's ring in the owners' own colours (`ActivityModel.rgba`), the
    /// same as the hero, the timeline and the rows.
    static func arcs(_ slices: [RingSlice], model: ActivityModel,
                     theme: ThemeID) -> (arcs: [Ring.Arc], legend: [Ring.LegendItem]) {
        var shares: [Ring.Share] = []
        var legend: [Ring.LegendItem] = []
        for (i, s) in slices.enumerated() where s.bytes > 0 {
            let colour = model.rgba(s.name, theme: theme)
            shares.append(Ring.Share(key: i, category: nil, bytes: s.bytes, colour: colour))
            legend.append(Ring.LegendItem(name: s.name, bytes: s.bytes, colour: colour))
        }
        let total = shares.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        return (Ring.arcs(shares, total: total, style: .donut), Ring.legend(legend.sorted { $0.bytes > $1.bytes }))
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
            let (arcs, legend) = Self.arcs(slices, model: model, theme: scheme == .dark ? .dark : .light)
            let value = ByteFormat.string(total, binary: binary)
            DonutChart(arcs: arcs, value: value, caption: "grew today", legend: legend,
                       accessibilityLabel: "\(value) grew today: "
                           + slices.map { "\($0.name) \(ByteFormat.string($0.bytes, binary: binary))" }
                           .joined(separator: ", "),
                       binary: binary)
        }
    }
}
