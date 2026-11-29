import Charts
import SwiftUI
@preconcurrency import GrainFFI

/// A finding's evidence chart (mockup `evDocker`, `evSlack`), 220 × 74 pt:
/// weekly bars in a neutral colour with this week amber against a dashed
/// "Usual week" line, or a daily line with a soft fill and a dashed rule
/// on each day Grain cleaned; the first and last labels underneath.
struct FindingChartView: View {
    let chart: FindingChart
    /// What it shows, for VoiceOver ("Weekly growth, last 12 weeks").
    var caption = "Evidence"

    static let width: CGFloat = 220
    static let height: CGFloat = 74
    /// The plot above the two labels.
    static let plotHeight: CGFloat = 58

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            plot.frame(width: Self.width, height: Self.plotHeight)
            HStack {
                Text(chart.startLabel).auditText()
                Spacer(minLength: 8)
                Text(chart.endLabel).auditText()
            }
            .font(.system(size: 10))
            .foregroundStyle(Tokens.ink3)
            .lineLimit(1)
        }
        .frame(width: Self.width, height: Self.height, alignment: .top)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Self.accessibilityText(chart, caption: caption))
    }

    @ViewBuilder private var plot: some View {
        switch chart.kind {
        case .weeklyBars: bars
        case .dailyLine: line
        }
    }

    private var theme: ThemeID { scheme == .dark ? .dark : .light }

    /// The neutral bar colour (mockup `--c6`).
    private var neutral: Color { Color(nsColor: ActivityStyle.rgba(5, theme: theme).nsColor) }
    /// The line's colour (mockup `--c4`).
    private var lineColour: Color { Color(nsColor: ActivityStyle.rgba(3, theme: theme).nsColor) }

    @ViewBuilder private var baselineText: some View {
        if let label = chart.baselineLabel {
            Text(label).auditText()
                .font(.system(size: 10))
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
                .fixedSize()
        }
    }

    /// Whether the usual-week line is drawn: only when it is at least a
    /// fifth of the plot's height, clear of the minimum bar.
    nonisolated static func showsRule(_ chart: FindingChart) -> Bool {
        guard let baseline = chart.baseline else { return false }
        return Double(baseline) >= domain(chart).upperBound * 0.2
    }

    /// The y range: from 0 (or the lowest bar) to a little over the highest
    /// bar or the baseline.
    static func domain(_ chart: FindingChart) -> ClosedRange<Double> {
        let values = chart.points.map { Double($0.bytes) } + (chart.baseline.map { [Double($0)] } ?? [])
        let low = min(0, values.min() ?? 0)
        let high = max(values.max() ?? 1, 1)
        // A line with a labelled cleanup keeps the top fifth for the label.
        let room = chart.kind == .dailyLine && chart.points.contains { $0.marker != nil } ? 0.28 : 0.08
        return low...(high + (high - low) * room)
    }

    private var bars: some View {
        let points = Array(chart.points.enumerated())
        return Chart {
            ForEach(points, id: \.offset) { i, p in
                // Never thinner than 8% of the plot, so a usual week reads as a bar
                // and not as part of the dashed line.
                BarMark(x: .value("Week", i), yStart: .value("Base", 0),
                        yEnd: .value("Bytes", max(Double(p.bytes), Self.domain(chart).upperBound * 0.08)), width: 13)
                    .foregroundStyle(p.highlight ? HealthStyle.amber(scheme) : neutral)
                    .clipShape(RoundedRectangle(cornerRadius: 3, style: .continuous))
            }
            // The usual-week line only where it stands clear of the bars; when
            // the usual week is a sliver of this one, the short bars already
            // show it and the label sits in the empty space above them.
            if let baseline = chart.baseline, Self.showsRule(chart) {
                RuleMark(y: .value("Usual week", Double(baseline)))
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [3, 3]))
                    .foregroundStyle(Tokens.ink3)
                    .annotation(position: .top, alignment: .leading, spacing: 2) { baselineText }
            }
        }
        .overlay(alignment: .topLeading) {
            if !Self.showsRule(chart) { baselineText.padding(.top, 2) }
        }
        .chartXScale(domain: -0.6...(Double(max(chart.points.count, 1)) - 0.4))
        .chartYScale(domain: Self.domain(chart))
        .chartXAxis(.hidden)
        .chartYAxis(.hidden)
        .chartLegend(.hidden)
    }

    private var line: some View {
        let points = Array(chart.points.enumerated())
        let low = Self.domain(chart).lowerBound
        return Chart {
            ForEach(points, id: \.offset) { i, p in
                AreaMark(x: .value("Day", i), yStart: .value("Base", low), yEnd: .value("Bytes", Double(p.bytes)))
                    .foregroundStyle(lineColour.opacity(0.16))
                    .interpolationMethod(.linear)
                LineMark(x: .value("Day", i), y: .value("Bytes", Double(p.bytes)))
                    .foregroundStyle(lineColour)
                    .lineStyle(StrokeStyle(lineWidth: 1.8, lineJoin: .round))
                    .interpolationMethod(.linear)
            }
            // A cleanup: a thin dashed rule on its day, like a note on a printout.
            ForEach(points.filter { $0.element.marker != nil }, id: \.offset) { i, _ in
                RuleMark(x: .value("Day", i))
                    .foregroundStyle(Tokens.ink3)
                    .lineStyle(StrokeStyle(lineWidth: 1, dash: [2, 2]))
            }
        }
        .chartXScale(domain: 0...Double(max(chart.points.count - 1, 1)))
        .chartYScale(domain: Self.domain(chart))
        .chartXAxis(.hidden)
        .chartYAxis(.hidden)
        .chartLegend(.hidden)
        .chartOverlay { proxy in
            // Each cleanup's label at the top, beside its rule.
            GeometryReader { geo in
                let frame = proxy.plotFrame.map { geo[$0] } ?? .zero
                ForEach(points.filter { $0.element.marker != nil }, id: \.offset) { i, p in
                    if let at = proxy.position(for: (x: Double(i), y: Double(p.bytes))) {
                        Text(p.marker ?? "").auditText()
                            .font(.system(size: 10))
                            .foregroundStyle(Tokens.ink3)
                            .lineLimit(1)
                            .fixedSize()
                            .position(x: frame.minX + Self.labelX(rule: at.x, width: frame.width,
                                                                  half: Self.labelHalfWidth(p.marker ?? "")),
                                      y: frame.minY + 6)
                    }
                }
            }
        }
    }

    /// The label's centre: just right of its rule, or left of it when the
    /// rule is near the right edge.
    nonisolated static func labelX(rule: CGFloat, width: CGFloat, half: CGFloat) -> CGFloat {
        rule + 4 + half * 2 <= width ? rule + 4 + half : rule - 4 - half
    }

    /// Half a 10 pt label's width, roughly, to set it beside its dot.
    nonisolated static func labelHalfWidth(_ text: String) -> CGFloat { CGFloat(text.count) * 2.7 }

    /// "Weekly growth, last 12 weeks. This week 15 GB. Usual week, about
    /// 1 GB." / "Size, last 21 days. Cleaned on day 10 of 21."
    nonisolated static func accessibilityText(_ chart: FindingChart, caption: String) -> String {
        var parts = [caption]
        switch chart.kind {
        case .weeklyBars:
            if let last = chart.points.last {
                parts.append("This week \(GrowthModel.signed(last.bytes))")
            }
            if let label = chart.baselineLabel { parts.append(label) }
        case .dailyLine:
            if let first = chart.points.first, let last = chart.points.last {
                parts.append("From \(ByteFormat.string(UInt64(max(first.bytes, 0)))) to "
                    + ByteFormat.string(UInt64(max(last.bytes, 0))))
            }
            let n = chart.points.count
            for (i, p) in chart.points.enumerated() {
                if let marker = p.marker { parts.append("\(marker) on day \(i + 1) of \(n)") }
            }
        }
        return parts.joined(separator: ". ")
    }
}
