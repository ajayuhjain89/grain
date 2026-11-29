import Charts
import SwiftUI
@preconcurrency import GrainFFI

/// Over time › Live activity: the page (mockup "Live activity" and "Live
/// activity, quiet", spec §5.9) with its inspector beside it. It reads
/// while it is shown (`refreshes: false` for previews and the UI audit).
struct ActivityScreen: View {
    let app: AppModel
    let model: ActivityModel
    var windowWidth: CGFloat = 1280
    var refreshes = true

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            ActivityPage(model: model, diskName: app.disk?.name ?? "Macintosh HD", binary: app.settings.binary)
                .overlay(alignment: .trailing) {
                    if case .overlay = placement { panel(placement) }
                }
            if case .docked = placement { panel(placement) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
        .toasts(app.toasts)
        .onAppear { if refreshes { model.start() } }
        .onDisappear { model.stop() }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            ActivityInspector(model: model, binary: app.settings.binary)
        }
    }
}

/// The colours of the live screens (mockup `--c1`…`--c6`).
enum ActivityStyle {
    static func colour(_ slot: Int, _ scheme: ColorScheme) -> Color {
        Color(nsColor: rgba(slot, theme: scheme == .dark ? .dark : .light).nsColor)
    }

    static func rgba(_ slot: Int, theme: ThemeID) -> RGBA {
        let light = ["#4D8EF7", "#3FBF95", "#A07FF0", "#EF8FB1", "#5CC0E0", "#B9B9BF"]
        let dark = ["#5B9BFF", "#45C79C", "#A98BF3", "#EC95B6", "#62C4E3", "#6C6C72"]
        let list = theme == .dark ? dark : light
        return RGBA(hex: list[min(max(slot, 0), list.count - 1)])
    }
}

/// The page: the hero, "Growing now", the timeline and "Recent alerts".
struct ActivityPage: View {
    let model: ActivityModel
    var diskName = "Macintosh HD"
    var binary = false

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let activity = model.activity {
                    hero(activity).padding(.bottom, 28)
                    growingNow(activity).padding(.bottom, 28)
                    ActivityTimeline(model: model, activity: activity, binary: binary).padding(.bottom, 28)
                    alerts
                } else {
                    Text(model.error ?? SidebarModel.loadingText).auditText()
                        .font(.system(size: 26, weight: .semibold))
                        .tracking(-0.5)
                        .foregroundStyle(Tokens.ink3)
                        .padding(.vertical, 6)
                }
            }
            .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    // MARK: hero

    private func hero(_ activity: Activity) -> some View {
        let growing = activity.rows.filter { $0.last10Min > 0 }
        let sum = model.last10Minutes
        let shares = growing.map {
            HeroShare(bytes: UInt64($0.last10Min), colour: model.colour($0.name, scheme))
        }
        return ReclaimHero(
            shares: shares, total: sum == 0 ? 1 : nil, label: "Grew in the last 10 minutes",
            headline: sum == 0 ? "0 KB" : ByteFormat.string(sum, binary: binary),
            key: {
                // Plain figures, like Storage Health's (option A).
                HStack(alignment: .top, spacing: 28) {
                    HeroFact(value: GrowthModel.signed(activity.todayTotal, binary: binary), label: "today")
                    HeroFact(value: diskName, label: activity.liveOff ? "not watching" : "watching")
                }
            },
            side: {
                SegmentedChoice(
                    items: [ActivityBy.app, .folder].map {
                        SegmentedChoice<ActivityBy>.Item(id: $0, title: ActivityModel.title($0), enabled: true,
                                                         hint: nil)
                    },
                    selection: model.by) { by in Task { await model.set(by: by) } }
            })
    }

    // MARK: growing now

    @ViewBuilder private func growingNow(_ activity: Activity) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            GroupHeader(title: "Growing now", note: activity.rows.isEmpty ? nil : "Updates every 1.5 seconds",
                        size: nil) { EmptyView() }
            if activity.liveOff {
                ActivityEmpty(symbol: "pause.fill", title: ActivityModel.offTitle, detail: ActivityModel.offDetail)
            } else if activity.rows.isEmpty {
                ActivityEmpty(symbol: "checkmark", title: ActivityModel.quietTitle,
                              detail: ActivityModel.todayLine(activity, binary: binary))
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(activity.rows.enumerated()), id: \.element.key) { i, row in
                        if i > 0 { CardDivider() }
                        ActivityRowView(row: row, by: model.by, path: model.paths[row.key],
                                        colour: model.colour(row.name, scheme),
                                        binary: binary) { model.open(row) }
                    }
                }
                .well()
            }
        }
    }

    // MARK: recent alerts

    @ViewBuilder private var alerts: some View {
        VStack(alignment: .leading, spacing: 0) {
            GroupHeader(title: "Recent alerts", note: "Last 30 days", size: nil) { EmptyView() }
            if model.alerts.isEmpty {
                Text("No alerts.").auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .frame(maxWidth: .infinity, minHeight: 50)
                    .well()
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(model.alerts.enumerated()), id: \.element.id) { i, alert in
                        if i > 0 { CardDivider() }
                        AlertRowView(alert: alert, binary: binary) { model.open(alert) }
                    }
                }
                .well()
            }
        }
    }
}

// MARK: - pieces

/// The quiet and off states: a tile, the sentence and its line.
struct ActivityEmpty: View {
    let symbol: String
    let title: String
    let detail: String

    var body: some View {
        VStack(spacing: 4) {
            SymbolTile(symbol: symbol, fill: AnyShapeStyle(Tokens.accentFill), size: 52)
                .padding(.bottom, 8)
            Text(title).auditText()
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Tokens.ink)
                .multilineTextAlignment(.center)
            Text(detail).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 360)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(EdgeInsets(top: 26, leading: 24, bottom: 26, trailing: 24))
        .well()
    }
}

/// One growing folder (mockup `.lr`): a tile in the row's colour, the name
/// with its tags over the folder, the sparkline, and the 10-minute total
/// over its rate (under it, so long names aren't cut off).
struct ActivityRowView: View {
    let row: ActivityRow
    let by: ActivityBy
    var path: String?
    let colour: Color
    var binary = false
    let open: () -> Void

    @Environment(\.colorScheme) private var scheme
    @State private var hovered = false

    var body: some View {
        let content = HStack(spacing: 12) {
            OwnerIconView(bundleId: row.bundleId, path: row.path) {
                SymbolTile(symbol: by == .app ? "app.fill" : "folder.fill", fill: AnyShapeStyle(colour),
                           size: 32)
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 7) {
                    Text(row.name).auditText(allowsTruncation: true)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(Tokens.ink)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .layoutPriority(0)
                    if row.growingFast { Tag(title: "growing fast", kind: .fast) }
                    if row.background { Tag(title: "Background", kind: .background) }
                }
                if let sub = row.path.map(ActivityModel.tilde) ?? path
                    ?? (by == .folder ? ActivityModel.tilde(row.key) : nil) {
                    Text(sub).auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Sparkline(values: row.sparkline, colour: colour)
                .frame(width: 104, height: 28)
            VStack(alignment: .trailing, spacing: 1) {
                SizeText(text: ActivityModel.total(row.last10Min, binary: binary), size: 13)
                Text(ActivityModel.rate(row.ratePerMin, binary: binary)).auditText()
                    .font(.system(size: 11))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .fixedSize()
            }
            .frame(width: 96, alignment: .trailing)
            Image(systemName: "chevron.right")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
                .frame(width: 8)
                .opacity(row.node == nil ? 0 : 1)
                .accessibilityHidden(true)
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 54)
        .background(hovered && row.node != nil ? Tokens.hover : .clear)
        .contentShape(Rectangle())
        .onHover { hovered = $0 }
        if row.node != nil {
            Button(action: open) { content }
                .buttonStyle(.plain)
                .accessibilityLabel(label)
                .accessibilityHint("Shows it in the map")
        } else {
            content.accessibilityElement(children: .combine)
        }
    }

    private var label: String {
        var text = "\(row.name), \(ActivityModel.total(row.last10Min, binary: binary)) in 10 minutes, "
            + ActivityModel.rate(row.ratePerMin, binary: binary)
        if row.growingFast { text += ", growing fast" }
        if row.background { text += ", Background" }
        return text
    }

    struct Tag: View {
        enum Kind { case fast, background }
        let title: String
        let kind: Kind
        @Environment(\.colorScheme) private var scheme

        var body: some View {
            Text(title).auditText()
                .font(.system(size: 11, weight: kind == .fast ? .semibold : .medium))
                .foregroundStyle(kind == .fast ? HealthStyle.amberInk(scheme) : Tokens.ink2)
                .fixedSize()
                .padding(.horizontal, 7)
                .padding(.vertical, 1)
                .background(kind == .fast ? HealthStyle.amber(scheme).opacity(0.16) : Tokens.hover, in: Capsule())
        }
    }
}

/// The last 30 minutes as a line over a faint fill (mockup `spark`). Drawn
/// over the values it has: a new reading only moves the line.
struct Sparkline: View {
    let values: [Int64]
    let colour: Color

    var body: some View {
        GeometryReader { geo in
            let (line, area) = Self.paths(values, in: geo.size)
            ZStack {
                area.fill(colour.opacity(0.14))
                line.stroke(colour, style: StrokeStyle(lineWidth: 1.6, lineJoin: .round))
            }
        }
        .accessibilityHidden(true)
    }

    /// The line and its closed area for `values` in `size`; flat on the
    /// floor when nothing is positive.
    static func paths(_ values: [Int64], in size: CGSize) -> (line: Path, area: Path) {
        let clean = values.map { CGFloat(max($0, 0)) }
        guard clean.count > 1 else { return (Path(), Path()) }
        let top = max(clean.max() ?? 0, 1) * 1.1
        func point(_ i: Int) -> CGPoint {
            CGPoint(x: CGFloat(i) / CGFloat(clean.count - 1) * size.width,
                    y: size.height - 2 - clean[i] / top * (size.height - 4))
        }
        var line = Path()
        line.move(to: point(0))
        for i in 1..<clean.count { line.addLine(to: point(i)) }
        var area = line
        area.addLine(to: CGPoint(x: size.width, y: size.height))
        area.addLine(to: CGPoint(x: 0, y: size.height))
        area.closeSubpath()
        return (line, area)
    }
}

/// One recent alert (mockup `.ls`): a bell, the sentence and its time, the
/// amount.
struct AlertRowView: View {
    let alert: AlertInfo
    var binary = false
    let open: () -> Void

    @Environment(\.colorScheme) private var scheme
    @State private var hovered = false

    var body: some View {
        let content = HStack(spacing: 12) {
            SymbolTile(symbol: "bell.fill", fill: AnyShapeStyle(HealthStyle.amber(scheme)), size: 32)
            VStack(alignment: .leading, spacing: 2) {
                Text(alert.title).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(ActivityModel.when(alert.at)).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            SizeText(text: ByteFormat.string(alert.bytes, binary: binary), size: 13)
                .frame(width: 80, alignment: .trailing)
            Image(systemName: "chevron.right")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
                .frame(width: 8)
                .opacity(alert.node == nil ? 0 : 1)
                .accessibilityHidden(true)
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 54)
        .background(hovered && alert.node != nil ? Tokens.hover : .clear)
        .contentShape(Rectangle())
        .onHover { hovered = $0 }
        if alert.node != nil {
            Button(action: open) { content }
                .buttonStyle(.plain)
                .accessibilityLabel("\(alert.title), \(ActivityModel.when(alert.at)), "
                    + ByteFormat.string(alert.bytes, binary: binary))
                .accessibilityHint("Shows the folder in the map")
        } else {
            content.accessibilityElement(children: .combine)
        }
    }
}

// MARK: - timeline

/// Growth per minute, 10 minutes or hour as columns, stacked by the top 5
/// owners and "Everything else" (mockup `timeline`).
struct ActivityTimeline: View {
    let model: ActivityModel
    let activity: Activity
    var binary = false

    @Environment(\.colorScheme) private var scheme

    /// One stack of one column.
    struct Piece: Identifiable {
        var column: Int
        var name: String
        var bytes: Int64
        var id: String { "\(column):\(name)" }
    }

    /// The pieces of every column; the column's position stands for its
    /// time (a missing minute is a gap, not a squeeze).
    static func pieces(_ columns: [TimelineColumn]) -> [Piece] {
        columns.enumerated().flatMap { i, col in
            col.stacks.filter { $0.bytes > 0 }.map { Piece(column: i, name: $0.name, bytes: $0.bytes) }
        }
    }

    /// The names in the legend: by colour slot, the ones present.
    static func names(_ pieces: [Piece], slot: (String) -> Int) -> [String] {
        Array(Set(pieces.map(\.name))).sorted { (slot($0), $0) < (slot($1), $1) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            GroupHeader(title: "Timeline", note: ActivityModel.note(model.range), size: nil) {
                SegmentedChoice(
                    items: [ActivityRange.hour, .day, .week].map {
                        SegmentedChoice<ActivityRange>.Item(id: $0, title: ActivityModel.title($0), enabled: true,
                                                            hint: nil)
                    },
                    selection: model.range) { range in Task { await model.set(range: range) } }
            }
            VStack(alignment: .leading, spacing: 8) {
                chart
                legend
            }
            .padding(EdgeInsets(top: 16, leading: 16, bottom: 12, trailing: 16))
            .well()
        }
    }

    private var chart: some View {
        GeometryReader { geo in chart(width: geo.size.width) }
            .frame(height: 150)
    }

    private func chart(width: CGFloat) -> some View {
        let columns = activity.timeline
        let pieces = Self.pieces(columns)
        let names = Self.names(pieces) { model.slot($0) }
        let peak = columns.map { $0.stacks.reduce(Int64(0)) { $0 + max($1.bytes, 0) } }.max() ?? 0
        let top = max(Double(peak) * 1.15, 1_000_000)
        let ticks = Self.ticks(columns.count)
        return Chart(pieces) { piece in
            BarMark(x: .value("Time", piece.column), y: .value("Growth", Double(piece.bytes)), width: .fixed(max(1, (width - 56) / CGFloat(max(columns.count, 1)) * 0.8)))
                .foregroundStyle(by: .value("Owner", piece.name))
        }
        .chartForegroundStyleScale(domain: names, range: names.map { model.colour($0, scheme) })
        .chartLegend(.hidden)
        .chartXScale(domain: -1...max(columns.count, 1))
        .chartYScale(domain: 0...top)
        .chartYAxis {
            AxisMarks(position: .leading, values: .automatic(desiredCount: 3)) { value in
                AxisGridLine().foregroundStyle(Tokens.line)
                AxisValueLabel {
                    if let v = value.as(Double.self) {
                        Text(v <= 0 ? "0" : ByteFormat.string(UInt64(v), binary: binary)).auditText()
                            .font(.system(size: 10)).foregroundStyle(Tokens.ink3)
                    }
                }
            }
        }
        .chartXAxis {
            AxisMarks(values: ticks) { value in
                AxisValueLabel(anchor: .top) {
                    if let i = value.as(Int.self), columns.indices.contains(i) {
                        Text(i == columns.count - 1 ? "Now"
                                : ActivityModel.axisLabel(columns[i].start, range: model.range)).auditText()
                            .font(.system(size: 10)).foregroundStyle(Tokens.ink3)
                            .fixedSize()
                    }
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(summary(pieces))
    }

    /// Five labels along the axis, the last on the newest column.
    static func ticks(_ count: Int) -> [Int] {
        guard count > 1 else { return [] }
        return (0..<5).map { Int((Double($0) / 4 * Double(count - 1)).rounded()) }
    }

    private var legend: some View {
        let pieces = Self.pieces(activity.timeline)
        let names = Self.names(pieces) { model.slot($0) }
        // One line when it fits (a grid left "Everything else" alone on a
        // second row); a grid only in a narrow window.
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 16) {
                ForEach(names, id: \.self) { legendItem($0).fixedSize() }
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 110, maximum: 220), spacing: 12, alignment: .leading)],
                      alignment: .leading, spacing: 6) {
                ForEach(names, id: \.self) { legendItem($0) }
            }
        }
        .padding(.leading, 4)
    }

    private func legendItem(_ name: String) -> some View {
        HStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 2).fill(model.colour(name, scheme))
                .frame(width: 8, height: 8)
                .accessibilityHidden(true)
            Text(name).auditText(allowsTruncation: true)
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
        }
    }

    private func summary(_ pieces: [Piece]) -> String {
        let total = pieces.reduce(UInt64(0)) { $0.saturatingAdd(UInt64($1.bytes)) }
        return "Timeline, \(ActivityModel.note(model.range).lowercased()): "
            + (total == 0 ? "nothing grew" : "\(ByteFormat.string(total, binary: binary)) grew")
    }
}
