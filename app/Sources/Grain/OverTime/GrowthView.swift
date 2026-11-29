import AppKit
import Charts
import SwiftUI
@preconcurrency import GrainFFI

/// Over time › Growth: the page (mockup "Growth" and "Growth, not enough
/// history", spec §5.4) with its inspector beside it.
struct GrowthScreen: View {
    let app: AppModel
    let model: GrowthModel
    let health: HealthModel
    var windowWidth: CGFloat = 1280

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            GrowthPage(model: model, disk: app.disk, lastScanned: app.lastScanned, binary: app.settings.binary)
                .overlay(alignment: .trailing) {
                    if case .overlay = placement { panel(placement) }
                }
            if case .docked = placement { panel(placement) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
        .toasts(app.toasts)
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement, surface: ReclaimStyle.page) {
            GrowthInspector(model: model, forecast: health.info?.forecast.text, binary: app.settings.binary)
        }
    }
}

/// The page: the since card, the hero, the chart and "What grew".
struct GrowthPage: View {
    let model: GrowthModel
    var disk: DiskInfo?
    var lastScanned: Date?
    var binary = false

    @Environment(\.colorScheme) private var scheme
    @State private var showAll = false

    /// Rows shown before "Show N more".
    static let rowLimit = 8

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let notice = model.historyNotice {
                    Text(notice).auditText()
                        .font(.system(size: 13))
                        .foregroundStyle(Tokens.ink2)
                        .padding(.bottom, 16)
                }
                if let since = model.sinceLastOpen {
                    SinceCard(line: since.line) { model.dismissSinceLastOpen() }
                        .padding(.bottom, 24)
                }
                if let growth = model.growth {
                    hero(growth).padding(.bottom, 28)
                    chartSection(growth).padding(.bottom, 28)
                    rowsSection(growth)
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

    private func hero(_ growth: Growth) -> some View {
        let used = disk?.used ?? growth.points.last?.used ?? 0
        let capacity = disk?.capacity ?? growth.points.last.map { $0.used.saturatingAdd($0.free) }
        let freed = GrowthModel.freed(growth)
        return ReclaimHero(
            shares: [HeroShare(bytes: used, colour: Tokens.accent)], total: capacity,
            label: "Used on \(disk?.name ?? "Macintosh HD")", headline: ByteFormat.string(used, binary: binary),
            key: {
                // Plain figures, like Storage Health's (option A).
                HStack(alignment: .top, spacing: 28) {
                    if model.notEnoughHistory {
                        HeroFact(value: GrowthModel.signed(growth.change, binary: binary), label: "since the last scan")
                    } else {
                        HeroFact(value: GrowthModel.signed(growth.change, binary: binary),
                                 label: (growth.change < 0 ? "shrank" : "grew") + " in " + GrowthModel.span(model.range))
                        if freed > 0 {
                            HeroFact(value: ByteFormat.string(freed, binary: binary), label: "freed with Grain")
                        }
                    }
                }
            },
            side: {
                if !model.notEnoughHistory {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.triangle.2.circlepath").font(.system(size: 11))
                        Text("Recorded daily").auditText()
                    }
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize()
                }
            })
    }

    // MARK: used space

    private func chartSection(_ growth: Growth) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            GroupHeader(title: "Used space", note: model.notEnoughHistory ? nil : "One point a day", size: nil) {
                SegmentedChoice(
                    items: [GrowthRange.week, .month, .threeMonths, .year].map { range in
                        SegmentedChoice<GrowthRange>.Item(
                            id: range, title: GrowthModel.title(range), enabled: model.isAvailable(range),
                            hint: growth.recordingSince.map(GrowthModel.recordingLine))
                    },
                    selection: model.range) { range in Task { await model.set(range: range) } }
            }
            if model.notEnoughHistory {
                emptyChart(growth)
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    GrowthChart(points: growth.points, capacity: chartCapacity(growth), binary: binary)
                        .frame(height: 228)
                    legend
                }
                .padding(EdgeInsets(top: 16, leading: 16, bottom: 10, trailing: 16))
                .well()
            }
        }
    }

    private func chartCapacity(_ growth: Growth) -> UInt64 {
        disk?.capacity ?? growth.points.last.map { $0.used.saturatingAdd($0.free) } ?? 0
    }

    private var legend: some View {
        HStack(spacing: 14) {
            legendItem(Tokens.accent, "Used")
            legendItem(Tokens.line2, "Free")
            legendItem(SafetyTint.color(.safe, scheme), "Freed with Grain", round: true)
        }
        .padding(.leading, 4)
    }

    private func legendItem(_ colour: Color, _ title: String, round: Bool = false) -> some View {
        HStack(spacing: 6) {
            RoundedRectangle(cornerRadius: round ? 4 : 2).fill(colour).frame(width: 8, height: 8)
                .accessibilityHidden(true)
            Text(title).auditText()
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
        }
        .fixedSize()
    }

    /// Under two recorded days: when recording began, and the sentence.
    private func emptyChart(_ growth: Growth) -> some View {
        VStack(spacing: 4) {
            SymbolTile(symbol: "chart.line.uptrend.xyaxis",
                       fill: AnyShapeStyle(LinearGradient(colors: [Color(nsColor: RGBA(hex: "#5AA2FF").nsColor),
                                                                    Color(nsColor: RGBA(hex: "#0A66E4").nsColor)],
                                                           startPoint: .top, endPoint: .bottom)), size: 52)
                .padding(.bottom, 8)
            if let since = growth.recordingSince {
                Text(GrowthModel.recordingLine(since)).auditText()
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .multilineTextAlignment(.center)
            }
            Text("Grain will chart your disk as it records it.").auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 340)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(EdgeInsets(top: 26, leading: 24, bottom: 26, trailing: 24))
        .well()
    }

    // MARK: what grew

    @ViewBuilder private func rowsSection(_ growth: Growth) -> some View {
        let rows = growth.rows
        let shown = showAll ? rows : Array(rows.prefix(Self.rowLimit))
        let widest = max(rows.map { $0.delta.magnitude }.max() ?? 1, 1)
        VStack(alignment: .leading, spacing: 0) {
            if model.notEnoughHistory {
                GroupHeader(title: "Since the last scan", note: Self.scanNote(lastScanned), size:
                                GrowthModel.signed(growth.change, binary: binary))
            } else {
                GroupHeader(title: "What grew", note: Self.rangeNote(growth.points), size: nil) {
                    SegmentedChoice(
                        items: [GrowthBy.app, .folder, .category].map {
                            SegmentedChoice<GrowthBy>.Item(id: $0, title: GrowthModel.title($0), enabled: true, hint: nil)
                        },
                        selection: model.by) { by in Task { await model.set(by: by) } }
                }
            }
            if rows.isEmpty {
                Text("Nothing grew or shrank.").auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .frame(maxWidth: .infinity, minHeight: 50)
                    .well()
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(shown.enumerated()), id: \.element.key) { i, row in
                        if i > 0 { CardDivider() }
                        GrowthRowView(row: row, by: model.by, widest: widest, binary: binary,
                                      showsRange: !model.notEnoughHistory) { model.open(row) }
                    }
                    if rows.count > Self.rowLimit {
                        CardFooterButton(title: showAll ? "Show fewer" : "Show \(rows.count - Self.rowLimit) more",
                                         expanded: showAll) { showAll.toggle() }
                    }
                }
                .well()
            }
        }
    }

    /// "28 October to today": from the range's first recorded day.
    static func rangeNote(_ points: [GrowthPoint]) -> String? {
        points.min { $0.day < $1.day }.map { "\(GrowthChart.dayName($0.day, "d MMMM")) to today" }
    }

    /// "Wednesday 10:02 to now".
    static func scanNote(_ scanned: Date?) -> String? {
        scanned.map { "\($0.formatted(.dateTime.weekday(.wide).hour().minute())) to now" }
    }
}

// MARK: - pieces

/// "Since Monday: +3.2 GB, mostly Xcode (+2.1 GB)", with its close button
/// (mockup `.since`).
struct SinceCard: View {
    let line: String
    let dismiss: () -> Void

    var body: some View {
        // A quiet line (2026-11-29), like Storage Health's notification offer:
        // it was a blue banner that outweighed the page it introduces.
        HStack(spacing: 8) {
            Image(systemName: "chart.line.uptrend.xyaxis")
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
                .accessibilityHidden(true)
            Text(line).auditText()
                .font(.system(size: 12.5))
                .foregroundStyle(Tokens.ink2)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button(action: dismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(Tokens.ink3)
                    .frame(width: 22, height: 22)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss")
            .help("Dismiss")
        }
        .padding(.horizontal, 2)
        .accessibilityElement(children: .contain)
    }
}

/// A row of choices in one capsule (mockup `.seg`): the chosen one raised;
/// one without history yet greyed and not pressable.
struct SegmentedChoice<ID: Hashable>: View {
    struct Item {
        var id: ID
        var title: String
        var enabled: Bool
        /// Said on hover over a greyed one ("Grain started recording on 2 Sep").
        var hint: String?
    }

    let items: [Item]
    let selection: ID
    let choose: (ID) -> Void

    var body: some View {
        HStack(spacing: 2) {
            ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                let chosen = item.id == selection
                Button { choose(item.id) } label: {
                    Text(item.title).auditText()
                        .font(.system(size: 12, weight: chosen ? .semibold : .medium))
                        .foregroundStyle(chosen || item.enabled ? Tokens.ink : Tokens.ink3.opacity(0.7))
                        .fixedSize()
                        .padding(.horizontal, 10)
                        .frame(height: 22)
                        .background {
                            if chosen {
                                RoundedRectangle(cornerRadius: 6, style: .continuous).fill(ReclaimStyle.well)
                                    .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .strokeBorder(Tokens.line, lineWidth: 0.5))
                                    .shadow(color: .black.opacity(0.08), radius: 1.5, y: 1)
                            }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!item.enabled)
                .help(item.enabled ? "" : (item.hint ?? ""))
                .accessibilityAddTraits(chosen ? .isSelected : [])
            }
        }
        .padding(2)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}

/// One row of "What grew" (mockup `.gw`): a tile, the name and its start to
/// end, the change as a bar either side of a centre line, and the figure.
struct GrowthRowView: View {
    let row: GrowthRow
    let by: GrowthBy
    /// The biggest change of the list: the bar's full half.
    let widest: UInt64
    var binary = false
    /// Whether the range's start is a recorded day (else "since the last scan").
    var showsRange = true
    let open: () -> Void

    @Environment(\.colorScheme) private var scheme
    @State private var hovered = false

    var body: some View {
        let content = HStack(spacing: 12) {
            tile
            VStack(alignment: .leading, spacing: 2) {
                Text(row.name).auditText(allowsTruncation: true)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help(row.name)
                Text(GrowthModel.fromTo(row, binary: binary)).auditText(allowsTruncation: true)
                    .font(.system(size: 12))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            bar.frame(width: 120)
            SizeText(text: GrowthModel.signed(row.delta, binary: binary), size: 13)
                .frame(width: 72, alignment: .trailing)
            Image(systemName: "chevron.right")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
                .frame(width: 8)
                .opacity(row.node == nil ? 0 : 1)
                .accessibilityHidden(true)
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 50)
        .background(hovered && row.node != nil ? Tokens.hover : .clear)
        .contentShape(Rectangle())
        .onHover { hovered = $0 }
        if row.node != nil {
            Button(action: open) { content }
                .buttonStyle(.plain)
                .accessibilityLabel("\(row.name), \(GrowthModel.signed(row.delta, binary: binary)), \(GrowthModel.fromTo(row, binary: binary))")
                .accessibilityHint("Shows it in the map")
        } else {
            content.accessibilityElement(children: .combine)
        }
    }

    /// The change against the list's biggest, from the centre line: growth
    /// to the right in amber, a shrink to the left in green.
    private var bar: some View {
        GeometryReader { geo in
            let half = geo.size.width / 2
            let fraction = min(CGFloat(row.delta.magnitude) / CGFloat(max(widest, 1)), 1)
            let width = max(fraction * half, 3)
            ZStack(alignment: .leading) {
                RoundedRectangle(cornerRadius: 3).fill(Tokens.line)
                Rectangle().fill(Tokens.line2).frame(width: 1, height: 12).offset(x: half)
                RoundedRectangle(cornerRadius: 3)
                    .fill(row.delta < 0 ? SafetyTint.color(.safe, scheme) : HealthStyle.amber(scheme))
                    .frame(width: width)
                    .offset(x: row.delta < 0 ? half - width : half)
            }
        }
        .frame(height: 6)
        .accessibilityHidden(true)
    }

    @ViewBuilder private var tile: some View {
        switch by {
        case .category:
            if let cat = Self.category(row) {
                let rgba = Ring.fill(cat, tone: 0, theme: scheme == .dark ? .dark : .light)
                SymbolTile(symbol: cat.symbol, fill: AnyShapeStyle(Color(nsColor: rgba.nsColor)), size: 32)
            } else {
                SymbolTile(symbol: "square.grid.2x2.fill", fill: AnyShapeStyle(Tokens.line2), size: 32)
            }
        case .folder:
            OwnerIconView(bundleId: row.bundleId, path: row.path) {
                SymbolTile(symbol: "folder.fill", fill: AnyShapeStyle(Tokens.accent), size: 32)
            }
        case .app:
            // An owner without an app of its own ("Caches", "You", "Other
            // apps") gets a quiet symbol for what it is, not a blank app tile.
            OwnerIconView(bundleId: row.bundleId, path: row.path) {
                if row.key.contains(".") {
                    // An app that isn't installed here: macOS's own generic app icon.
                    Image(nsImage: NSWorkspace.shared.icon(for: .applicationBundle))
                        .resizable().frame(width: 32, height: 32).accessibilityHidden(true)
                } else {
                    SymbolTile(symbol: Self.ownerSymbol(row.name), fill: AnyShapeStyle(Tokens.ink3), size: 32)
                }
            }
        }
    }

    /// The symbol for an owner with no app icon of its own.
    nonisolated static func ownerSymbol(_ name: String) -> String {
        switch name {
        case "You": "person.fill"
        case "Caches": "archivebox.fill"
        case "Your projects": "hammer.fill"
        case "Developer tools": "wrench.and.screwdriver.fill"
        case "Everything else", "Other apps": "square.grid.2x2.fill"
        default: "folder.fill"
        }
    }

    /// A category row's category (its key is `category:<n>`).
    private static func category(_ row: GrowthRow) -> GrainCategory? {
        guard row.key.hasPrefix("category:"), let n = UInt8(row.key.dropFirst("category:".count)) else {
            return nil
        }
        return GrainCategory(rawValue: n)
    }
}

// MARK: - the chart

/// Used space, one point a day: the line, free space as the shaded gap up
/// to a dashed capacity line, and a marker on each day Grain freed space
/// (hover: "Freed 6.1 GB with Grain"). A missing day is a gap, never
/// interpolated.
struct GrowthChart: View {
    let points: [GrowthPoint]
    let capacity: UInt64
    var binary = false

    @Environment(\.colorScheme) private var scheme
    @State private var hovered: GrowthPoint?

    /// `day` (days since the epoch, local) as text in `format`.
    static func dayName(_ day: UInt32, _ format: String) -> String {
        let f = DateFormatter()
        f.dateFormat = format
        f.timeZone = TimeZone(secondsFromGMT: 0)
        return f.string(from: dayDate(day))
    }

    /// Midnight of `day` as a date, in the time zone `dayName` reads it in.
    static func dayDate(_ day: UInt32) -> Date {
        Date(timeIntervalSince1970: Double(day) * 86_400)
    }

    private static func gb(_ bytes: UInt64) -> Double { Double(bytes) / 1e9 }

    /// The y axis: from a little under the lowest used up to the capacity.
    static func domain(_ points: [GrowthPoint], capacity: UInt64) -> ClosedRange<Double> {
        let used = points.map { gb($0.used) }
        let low = used.min() ?? 0, high = max(used.max() ?? 1, gb(capacity))
        let pad = max((high - low) * 0.1, 1)
        let top = capacity > 0 ? gb(capacity) + pad * 0.1 : high + pad
        return max(low - pad, 0)...max(top, low + 1)
    }

    var body: some View {
        let runs = GrowthModel.runs(points)
        let domain = Self.domain(points, capacity: capacity)
        let cap = Self.gb(capacity)
        let safe = SafetyTint.color(.safe, scheme)
        Chart {
            ForEach(Array(runs.enumerated()), id: \.offset) { n, run in
                ForEach(run, id: \.day) { p in
                    if capacity > 0 {
                        AreaMark(x: .value("Day", Self.dayDate(p.day)), yStart: .value("Used", Self.gb(p.used)),
                                 yEnd: .value("Capacity", cap), series: .value("Run", "free\(n)"))
                            .foregroundStyle(Tokens.line2.opacity(0.45))
                    }
                    AreaMark(x: .value("Day", Self.dayDate(p.day)), yStart: .value("Floor", domain.lowerBound),
                             yEnd: .value("Used", Self.gb(p.used)), series: .value("Run", "area\(n)"))
                        .foregroundStyle(LinearGradient(colors: [Tokens.accent.opacity(0.22), Tokens.accent.opacity(0.02)],
                                                        startPoint: .top, endPoint: .bottom))
                    LineMark(x: .value("Day", Self.dayDate(p.day)), y: .value("Used", Self.gb(p.used)),
                             series: .value("Run", "line\(n)"))
                        .foregroundStyle(Tokens.accent)
                        .lineStyle(StrokeStyle(lineWidth: 2.2, lineCap: .round, lineJoin: .round))
                }
            }
            if capacity > 0 {
                RuleMark(y: .value("Capacity", cap))
                    .foregroundStyle(Tokens.ink3)
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [4, 4]))
                    // Under the line, inside the plot: the plot clips what lies outside it.
                    .annotation(position: .bottom, alignment: .leading, spacing: 3) {
                        Text("Capacity, \(ByteFormat.string(capacity, binary: binary))").auditText()
                            .font(.system(size: 10))
                            .foregroundStyle(Tokens.ink3)
                            .fixedSize()
                    }
            }
            // A day alone in its run draws no line: a dot.
            ForEach(runs.filter { $0.count == 1 }.compactMap(\.first), id: \.day) { p in
                PointMark(x: .value("Day", Self.dayDate(p.day)), y: .value("Used", Self.gb(p.used)))
                    .foregroundStyle(Tokens.accent)
                    .symbolSize(30)
            }
            if let last = points.max(by: { $0.day < $1.day }) {
                PointMark(x: .value("Day", Self.dayDate(last.day)), y: .value("Used", Self.gb(last.used)))
                    .foregroundStyle(Tokens.accent)
                    .symbolSize(48)
            }
            ForEach(points.filter { $0.freedByGrain > 0 }, id: \.day) { p in
                RuleMark(x: .value("Day", Self.dayDate(p.day)), yStart: .value("Floor", domain.lowerBound),
                         yEnd: .value("Used", Self.gb(p.used)))
                    .foregroundStyle(safe.opacity(0.7))
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 3]))
                PointMark(x: .value("Day", Self.dayDate(p.day)), y: .value("Used", Self.gb(p.used)))
                    .foregroundStyle(safe)
                    .symbolSize(70)
                    .accessibilityLabel(Self.dayName(p.day, "EEEE d MMMM"))
                    .accessibilityValue(GrowthModel.freedText(p.freedByGrain, binary: binary))
            }
        }
        .chartYScale(domain: domain)
        // A day outside the range (another disk, a resized volume) stays
        // inside the plot instead of drawing over the page.
        .chartPlotStyle { $0.clipped() }
        .chartYAxis {
            AxisMarks(position: .leading, values: .automatic(desiredCount: 4)) { value in
                AxisGridLine().foregroundStyle(Tokens.line)
                AxisValueLabel {
                    if let v = value.as(Double.self) {
                        Text("\(Int(v.rounded())) GB").font(.system(size: 10)).foregroundStyle(Tokens.ink3)
                    }
                }
            }
        }
        .chartXAxis {
            AxisMarks(values: .automatic(desiredCount: 5)) { _ in
                AxisValueLabel(format: .dateTime.day().month(.abbreviated).locale(Locale(identifier: "en_GB")),
                               anchor: .top)
                    .font(.system(size: 10))
                    .foregroundStyle(Tokens.ink3)
            }
        }
        .chartOverlay { proxy in
            GeometryReader { geo in
                Rectangle().fill(.clear).contentShape(Rectangle())
                    .onContinuousHover { phase in
                        switch phase {
                        case let .active(at):
                            hovered = marker(near: at, proxy: proxy, geo: geo)
                        case .ended:
                            hovered = nil
                        }
                    }
                if let hovered, let frame = proxy.plotFrame.map({ geo[$0] }),
                   let x = proxy.position(forX: Self.dayDate(hovered.day)),
                   let y = proxy.position(forY: Self.gb(hovered.used)) {
                    tooltip(hovered)
                        .position(x: min(max(frame.minX + x, frame.minX + 80), frame.maxX - 80),
                                  y: max(frame.minY + y - 40, frame.minY + 26))
                        .allowsHitTesting(false)
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(summary)
    }

    /// The cleanup marker within reach of the pointer.
    private func marker(near at: CGPoint, proxy: ChartProxy, geo: GeometryProxy) -> GrowthPoint? {
        guard let frame = proxy.plotFrame.map({ geo[$0] }) else { return nil }
        var best: (GrowthPoint, CGFloat)?
        for p in points where p.freedByGrain > 0 {
            guard let x = proxy.position(forX: Self.dayDate(p.day)),
                  let y = proxy.position(forY: Self.gb(p.used)) else { continue }
            let d = hypot(frame.minX + x - at.x, frame.minY + y - at.y)
            if d < 14, d < (best?.1 ?? .infinity) { best = (p, d) }
        }
        return best?.0
    }

    private func tooltip(_ p: GrowthPoint) -> some View {
        VStack(spacing: 2) {
            Text(GrowthModel.freedText(p.freedByGrain, binary: binary)).auditText()
                .font(.system(size: 11.5, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            Text(Self.dayName(p.day, "EEEE d MMMM")).auditText()
                .font(.system(size: 10.5))
                .foregroundStyle(Tokens.ink3)
        }
        .fixedSize()
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(ReclaimStyle.well, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Tokens.line, lineWidth: 0.5))
        .shadow(color: .black.opacity(0.15), radius: 5, y: 3)
    }

    private var summary: String {
        guard let first = points.min(by: { $0.day < $1.day }), let last = points.max(by: { $0.day < $1.day }) else {
            return "Used space"
        }
        var text = "Used space, from \(ByteFormat.string(first.used, binary: binary)) on "
            + "\(Self.dayName(first.day, "d MMMM")) to \(ByteFormat.string(last.used, binary: binary)) on "
            + Self.dayName(last.day, "d MMMM")
        for p in points where p.freedByGrain > 0 {
            text += ". \(GrowthModel.freedText(p.freedByGrain, binary: binary)) on \(Self.dayName(p.day, "d MMMM"))"
        }
        return text
    }
}
