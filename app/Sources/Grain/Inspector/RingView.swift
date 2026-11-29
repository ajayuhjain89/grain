import SwiftUI

/// The inspector's rings: arcs over a `line` track, largest first from the
/// top, clockwise. The scan draws the disk ring (mockup `scanInsp`); the
/// whole-disk summary and "What's inside" draw the donut (mockup
/// `P.donut`) with its legend beside it.
enum Ring {
    struct Style: Equatable {
        var size: CGFloat
        var radius: CGFloat
        var lineWidth: CGFloat
        /// The gap after each arc, in points along the circle.
        var gap: CGFloat

        var circumference: Double { 2 * .pi * Double(radius) }
        /// The square the ring takes in a layout: `size`, or for the donut
        /// just what it draws (its stroke's outer edge), so the legend
        /// beside it gets the room the mockup's 140 pt box left empty.
        var frame: CGFloat { self == .donut || self == .compactDonut ? radius * 2 + lineWidth : size }

        /// The scan's disk ring (mockup `scanInsp`): 200 pt, radius 82,
        /// stroke 10, 1.5 pt apart.
        static let disk = Style(size: 200, radius: 82, lineWidth: 10, gap: 1.5)
        /// The donut (mockup `P.donut`): 140 pt, radius 54, stroke 14,
        /// 2 pt apart.
        static let donut = Style(size: 140, radius: 54, lineWidth: 14, gap: 2)
        /// The donut in the 300 pt inspector (text nits): radius 50, stroke
        /// 12, a 112 pt layout square, so the legend beside it shows names
        /// of about 16 characters whole. It draws the arcs made for `donut`
        /// (the gaps come out 1.85 pt instead of 2).
        static let compactDonut = Style(size: 124, radius: 50, lineWidth: 12, gap: 2)
    }

    /// What an arc stands for: a category (or a part of one, in its tone)
    /// and its bytes. `key` names the arc across updates and breaks ties.
    struct Share {
        var key: Int
        var category: GrainCategory?
        var tone = 0
        var bytes: UInt64
        /// Drawn in this safety level's chart colour instead of a category's
        /// (the reclaim screens' safe vs review donut).
        var safety: GrainSafety?
        /// Drawn in exactly this colour (Live activity's owner colours).
        var colour: RGBA? = nil
    }

    /// One arc, in fractions of the circle measured clockwise from the top.
    struct Arc: Equatable, Identifiable {
        var key: Int
        var category: GrainCategory?
        var tone: Int
        var safety: GrainSafety? = nil
        var colour: RGBA? = nil
        var start: Double
        /// Its share of the total, less the gap.
        var length: Double
        /// How much of `length` is filled.
        var filled: Double

        var id: Int { key }
        /// Its share of the total, the gap included.
        func share(_ style: Style) -> Double { length + Double(style.gap) / style.circumference }
    }

    /// Arcs for `shares` of `total`, largest first, each filled to
    /// `fraction` of it; empty shares are left out. Whatever `total` has
    /// beyond the shares stays the bare track.
    static func arcs(_ shares: [Share], total: UInt64, style: Style,
                     fraction: (Share) -> Double = { _ in 1 }) -> [Arc] {
        guard total > 0 else { return [] }
        let gap = Double(style.gap) / style.circumference
        var start = 0.0
        var out: [Arc] = []
        for s in largestFirst(shares) {
            let share = Double(s.bytes) / Double(total)
            let length = max(0, share - gap)
            out.append(Arc(key: s.key, category: s.category, tone: s.tone, safety: s.safety, colour: s.colour,
                           start: start, length: length, filled: length * min(max(fraction(s), 0), 1)))
            start += share
        }
        return out
    }

    /// The non-empty shares, largest first (ties by key): the arcs' order.
    static func largestFirst(_ shares: [Share]) -> [Share] {
        shares.filter { $0.bytes > 0 }.sorted { a, b in a.bytes != b.bytes ? a.bytes > b.bytes : a.key < b.key }
    }

    /// A category tone, grey without a category; a safety level's chart
    /// colour when it has one.
    static func fill(_ category: GrainCategory?, tone: Int, theme: ThemeID, safety: GrainSafety? = nil) -> RGBA {
        if let safety { return Palette.chartSafety(safety, theme: theme) }
        return category.map { Palette.fill($0, tone: tone, theme: theme) } ?? Palette.fill(.gray, tone: tone, theme: theme)
    }

    /// A row of the donut's legend: a swatch and a name over the size.
    struct LegendItem: Equatable, Identifiable {
        var name: String
        var bytes: UInt64
        var category: GrainCategory?
        var tone = 0
        var safety: GrainSafety?
        /// Its swatch in exactly this colour.
        var colour: RGBA? = nil
        /// "N more": the smaller arcs folded together, a `line2` swatch.
        var isRest = false

        var id: String { isRest ? "\u{0}rest" : name }
    }

    /// `items` (largest first) as the legend: all of them when they fit in
    /// `limit` rows, else the largest `limit − 1` and "N more".
    static func legend(_ items: [LegendItem], limit: Int = 4) -> [LegendItem] {
        guard items.count > limit else { return items }
        let rest = items.dropFirst(limit - 1)
        return Array(items.prefix(limit - 1))
            + [LegendItem(name: "\(rest.count) more", bytes: rest.reduce(0) { $0 + $1.bytes }, isRest: true)]
    }
}

/// A ring with its centre label. With an `accessibilityLabel` it is one
/// accessibility element; without, it is hidden (its numbers are read
/// elsewhere).
struct RingView<Centre: View>: View {
    let arcs: [Ring.Arc]
    var style = Ring.Style.disk
    let theme: ThemeID
    /// Each arc moves on a 0.35 s spring as it changes.
    var animated = false
    var accessibilityLabel: String?
    @ViewBuilder let centre: () -> Centre

    var body: some View {
        let diameter = style.radius * 2
        ZStack {
            Circle()
                .stroke(Tokens.line, lineWidth: style.lineWidth)
                .frame(width: diameter, height: diameter)
            ForEach(arcs) { arc in
                Circle()
                    .trim(from: arc.start, to: arc.start + arc.filled)
                    .stroke(Color(nsColor: (arc.colour
                        ?? Ring.fill(arc.category, tone: arc.tone, theme: theme, safety: arc.safety)).nsColor),
                            style: StrokeStyle(lineWidth: style.lineWidth, lineCap: .butt))
                    .rotationEffect(.degrees(-90))
                    .frame(width: diameter, height: diameter)
            }
            // Inside the hole, 4 pt clear of the stroke.
            centre()
                .frame(maxWidth: style.radius * 2 - style.lineWidth - 8)
        }
        .frame(width: style.frame, height: style.frame)
        .animation(animated ? Motion.Scan.ring : nil, value: arcs)
        .accessibilityHidden(accessibilityLabel == nil)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel ?? "")
    }
}

/// A ring's centre: a number (semibold, tabular, tracking −2 %) over an
/// 11 pt `ink3` caption.
struct RingCentre: View {
    let value: String
    let caption: String
    var size: CGFloat = 30

    var body: some View {
        VStack(spacing: 0) {
            Text(value).auditText()
                .font(.system(size: size, weight: .semibold))
                .monospacedDigit()
                .tracking(-0.02 * size)
                .foregroundStyle(Tokens.ink)
                .lineLimit(1)
                .minimumScaleFactor(0.6)
            // Two lines when it must ("100 extra copies" in the compact
            // ring), never cut off.
            Text(caption).auditText()
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
                .multilineTextAlignment(.center)
                .lineLimit(2)
                .minimumScaleFactor(0.8)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// The donut (mockup `P.donut`): the 140 pt ring with a 22 pt number over
/// a caption in its centre, and the legend to its right, 16 pt apart, the
/// two centred on each other (`align-items: center`) and, as a block, in
/// the inspector. Each legend row is a swatch and a 12 pt name on one line
/// (ending in "…" when it doesn't fit; the full name in its tooltip) over
/// the size, 14 pt semibold, under the name; rows 6 pt apart. The legend
/// column is at most as wide as the ring.
///
/// Text nits: where that leaves the legend less than `legendMinWidth` (the
/// 300 pt inspector), the ring is the compact one, 12 pt from the legend,
/// so names of about 16 characters still show whole.
struct DonutChart: View {
    let arcs: [Ring.Arc]
    let value: String
    let caption: String
    let legend: [Ring.LegendItem]
    let accessibilityLabel: String
    var binary = false
    @Environment(\.colorScheme) private var colorScheme

    /// The ring and its gap to the legend.
    struct Geometry: Equatable {
        var style: Ring.Style
        var spacing: CGFloat

        static let regular = Geometry(style: .donut, spacing: 16)
        static let compact = Geometry(style: .compactDonut, spacing: 12)

        /// The room a legend name gets beside the ring in `width`: the
        /// legend column less the swatch (8 pt) and its 6 pt gap.
        func nameWidth(in width: CGFloat) -> CGFloat {
            min(DonutChart.legendMaxWidth, width - style.frame - spacing) - DonutChart.swatchAndGap
        }
    }

    /// The legend column's widest.
    static let legendMaxWidth = Ring.Style.donut.size
    /// The legend column's narrowest beside the regular ring: below it,
    /// the compact ring.
    static let legendMinWidth: CGFloat = 124
    static let swatchAndGap: CGFloat = 14

    /// The geometry the chart takes in `width` (what its `ViewThatFits`
    /// picks: the regular ring while the legend keeps `legendMinWidth`).
    static func geometry(forWidth width: CGFloat) -> Geometry {
        Geometry.regular.style.frame + Geometry.regular.spacing + legendMinWidth <= width ? .regular : .compact
    }

    // The inspector's breakdown (design 2026-11-29, option A): the total and
    // what it is, one thin bar, and a plain legend of name and size. One ring
    // per page is the page's own; a second ring here read as a dashboard.
    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(value).auditText()
                    .font(.system(size: 20, weight: .semibold))
                    .monospacedDigit()
                    .tracking(-0.4)
                    .foregroundStyle(Tokens.ink)
                    .fixedSize()
                Text(caption).auditText(allowsTruncation: true)
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
            PanelBar(parts: legend.map { (colour(of: $0, theme), $0.bytes) })
                .padding(.top, 10)
                .padding(.bottom, 8)
            ForEach(legend) { item in
                PanelLegendRow(colour: colour(of: item, theme), name: item.name,
                               value: ByteFormat.string(item.bytes, binary: binary))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, 2)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
    }

    private func colour(of item: Ring.LegendItem, _ theme: ThemeID) -> RGBA {
        item.isRest ? Tokens.rgba(.line2, theme: theme)
            : item.colour ?? Ring.fill(item.category, tone: item.tone, theme: theme, safety: item.safety)
    }
}

/// A thin bar split into parts by size, each in its colour, with hairline
/// gaps between them.
struct PanelBar: View {
    let parts: [(RGBA, UInt64)]
    var height: CGFloat = 8

    var body: some View {
        GeometryReader { geo in
            let shown = parts.filter { $0.1 > 0 }
            let total = Double(shown.reduce(UInt64(0)) { $0.saturatingAdd($1.1) })
            let gaps = CGFloat(max(shown.count - 1, 0)) * 2
            HStack(spacing: 2) {
                ForEach(Array(shown.enumerated()), id: \.offset) { _, part in
                    Rectangle()
                        .fill(Color(nsColor: part.0.nsColor))
                        .frame(width: total > 0
                            ? max(2, (geo.size.width - gaps) * CGFloat(Double(part.1) / total)) : 0)
                }
            }
            .frame(width: geo.size.width, alignment: .leading)
            .clipShape(RoundedRectangle(cornerRadius: height / 2, style: .continuous))
        }
        .frame(height: height)
        .accessibilityHidden(true)
    }
}

/// A legend row: a small square swatch, the name, and its size on the right.
struct PanelLegendRow: View {
    let colour: RGBA
    let name: String
    let value: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            RoundedRectangle(cornerRadius: 2, style: .continuous)
                .fill(Color(nsColor: colour.nsColor))
                .frame(width: 8, height: 8)
                .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 0.5 }
            Text(name).auditText(allowsTruncation: true)
                .font(.system(size: 12.5))
                .foregroundStyle(Tokens.ink2)
                .lineLimit(1)
                .truncationMode(.tail)
                .help(name)
            Spacer(minLength: 8)
            Text(value).auditText()
                .font(.system(size: 12.5, weight: .medium))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .fixedSize()
        }
        .padding(.vertical, 3.5)
    }
}

/// A plain fact row of the inspector: the label in `ink2`, the value in
/// medium weight (amber when it flags something), a hairline above every
/// row but the first of its group. The detail, if any, shows on hover.
struct PanelRow: View {
    let title: String
    let value: String
    var flagged = false
    var detail: String? = nil
    var first = false
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(title).auditText(allowsTruncation: true)
                .font(.system(size: 12.5))
                .foregroundStyle(Tokens.ink2)
                .lineLimit(1)
            Spacer(minLength: 8)
            Text(value == "Zero KB" ? "None" : value).auditText()
                .font(.system(size: 12.5, weight: .medium))
                .monospacedDigit()
                .foregroundStyle(flagged ? HealthStyle.amber(scheme) : Tokens.ink)
                .fixedSize()
        }
        .padding(.vertical, 7)
        .overlay(alignment: .top) {
            if !first { Rectangle().fill(Tokens.line).frame(height: 0.5) }
        }
        .help(detail ?? "")
        .accessibilityElement(children: .combine)
    }
}
