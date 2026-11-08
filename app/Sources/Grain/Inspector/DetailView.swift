import SwiftUI
@preconcurrency import GrainFFI

/// What the detail of a block shows, worked out from its header and, once
/// it arrives, the engine's `Detail` (design §8, §29, mockup `detail`).
struct DetailLayout {
    enum Section: Equatable {
        /// The icon tile, the title and the path.
        case title
        /// The size and "{pct}% of disk · {items} items".
        case size
        /// The safety tag, its line and "Frees …".
        case safety
        /// "What's inside": the ring and its legend.
        case inside
        /// "Biggest items": 3–4 rows.
        case biggest
        /// "Modified": the age histogram.
        case modified
        /// Open, Reveal in Finder.
        case actions
    }

    let header: DetailHeader
    let detail: Detail?
    /// It is the level the map shows (Open would go nowhere).
    let isLevel: Bool
    let binary: Bool

    /// The file can join the gallery's selection (it is one of the cards
    /// at this level and not protected), and whether it already has.
    let selectable: Bool
    let selected: Bool

    init(header: DetailHeader, detail: Detail?, isLevel: Bool = false, binary: Bool = false,
         selectable: Bool = false, selected: Bool = false) {
        self.header = header
        self.detail = detail
        self.isLevel = isLevel
        self.binary = binary
        self.selectable = selectable
        self.selected = selected
    }

    var title: String { detail?.title ?? header.name }
    var path: String { detail?.path ?? header.path }
    var bytes: UInt64 { detail?.bytes ?? header.bytes }
    var category: GrainCategory? { detail.map { GrainCategory(rawValue: $0.category) } ?? header.category }
    var safety: GrainSafety? { detail.map { GrainSafety(rawValue: $0.safety) } ?? header.safety }

    /// The tile's symbol: a clock for an Age group, a lock when protected
    /// (not for a folder protected only as itself, like the home folder,
    /// whose items can be removed), otherwise the category's.
    var icon: String {
        if header.ageGroup { return "clock" }
        if safety == .protected && detail?.protectsOnlyItself != true { return "lock" }
        return category?.symbol ?? "folder"
    }

    var size: String { ByteFormat.string(bytes, binary: binary) }

    /// "15% of disk · 4.8K items", with one decimal below 1 %; no count
    /// for Unattributed (space no file accounts for).
    var percentLine: String {
        let pct = detail?.percentOfDisk ?? header.percent
        let shown = pct < 1 ? String(format: "%.1f", pct) : "\(Int(pct.rounded()))"
        guard let items = detail?.items ?? header.items, category != .unattributed else { return "\(shown)% of disk" }
        return "\(shown)% of disk · \(SidebarModel.fileCount(items)) item\(items == 1 ? "" : "s")"
    }

    /// The safety tag's text.
    var tag: String? {
        switch safety {
        case .safe: "safe"
        case .review: "review"
        case .managed: "macOS manages"
        case .protected: "protected"
        case nil: nil
        }
    }

    /// Rust's line under the tag ("Look before removing", …), or in its
    /// place where there is no level (what Unattributed is).
    var safetyLine: String? {
        guard let line = detail?.safetyLine, !line.isEmpty else { return nil }
        return line
    }

    /// "Frees {reclaimable} if removed", when removing frees less than its
    /// size (clones, hard links) and it can be removed at all.
    var freesLine: String? {
        guard let d = detail, d.reclaimable < d.bytes, d.canTrash, safety != .protected else { return nil }
        return "Frees \(ByteFormat.string(d.reclaimable, binary: binary)) if removed"
    }

    /// The ring's parts: up to 12 children, when there is more than one.
    var insideParts: [Part] {
        guard let inside = detail?.inside, inside.count > 1 else { return [] }
        return Array(inside.prefix(12))
    }

    /// The legend beside the ring: the 4 largest parts, or 3 and "N more".
    var insideLegend: [Ring.LegendItem] {
        Ring.legend(insideParts.enumerated().map { i, p in
            Ring.LegendItem(name: p.name, bytes: p.bytes, category: GrainCategory(rawValue: p.category),
                            tone: Int(p.tone))
        })
    }

    /// The parts as a full ring: each a share of their sum, in its tone.
    var insideRing: [Ring.Arc] {
        let parts = insideParts
        return Ring.arcs(parts.enumerated().map { i, p in
            Ring.Share(key: i, category: GrainCategory(rawValue: p.category), tone: Int(p.tone), bytes: p.bytes)
        }, total: parts.reduce(0) { $0 + $1.bytes }, style: .donut)
    }

    /// The ring's centre: how many parts it shows ("the largest" when the
    /// engine's 12 may leave some out); the size is the hero number above.
    var insideCount: (value: String, caption: String) {
        let n = insideParts.count
        return ("\(n)", n >= 12 ? "largest parts" : "parts")
    }

    /// The ring read aloud: the parts it shows, largest first, with sizes.
    var insideAccessibilityLabel: String {
        "What's inside: " + insideParts.map { "\($0.name) \(ByteFormat.string($0.bytes, binary: binary))" }
            .joined(separator: ", ")
    }

    /// The largest files: 3 beside "What's inside", 4 on their own.
    var biggestRows: [Part] {
        guard let biggest = detail?.biggest else { return [] }
        return Array(biggest.prefix(insideParts.isEmpty ? 4 : 3))
    }

    /// The five age buckets, unless ages mean nothing here.
    var histogram: [UInt64]? {
        guard let d = detail, d.showAge, d.ageHistogram.count == 5 else { return nil }
        return d.ageHistogram
    }

    /// Open zooms into a level that isn't the one shown.
    var showsOpen: Bool { header.opens && !isLevel }
    /// Reveal needs a real item (a category or virtual group has none).
    var showsReveal: Bool { (detail?.node ?? header.node) != nil }
    /// "Add to selection" (or "Remove from selection") for a file the
    /// gallery's selection can take; never a dead button.
    var showsAddToSelection: Bool { selectable && header.isFile && safety != .protected && safety != .managed }

    var sections: [Section] {
        var out: [Section] = [.title, .size]
        if tag != nil || safetyLine != nil { out.append(.safety) }
        if !insideParts.isEmpty { out.append(.inside) }
        if !biggestRows.isEmpty { out.append(.biggest) }
        if histogram != nil { out.append(.modified) }
        if showsOpen || showsReveal || showsAddToSelection { out.append(.actions) }
        return out
    }
}

/// The inspector's detail of a block, a row or the current level.
struct DetailView: View {
    let layout: DetailLayout
    var onOpen: () -> Void = {}
    var onReveal: () -> Void = {}
    var onAddToSelection: () -> Void = {}
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let sections = layout.sections
        VStack(alignment: .leading, spacing: 0) {
            titleRow(theme)
            HeroNumber(text: layout.size)
                .padding(.top, 14)
            Text(layout.percentLine).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink2)
            if sections.contains(.safety) { safetyRows(theme) }
            if sections.contains(.inside) { inside(theme) }
            if sections.contains(.biggest) { biggest(theme) }
            if let histogram = layout.histogram { modified(histogram, theme) }
            if sections.contains(.actions) { actions }
        }
    }

    private func titleRow(_ theme: ThemeID) -> some View {
        let fill = layout.category.map { Palette.fill($0, tone: 0, theme: theme) }
        let ink = layout.category.map { Palette.ink($0, theme: theme) } ?? Tokens.rgba(.ink2, theme: theme)
        return HStack(alignment: .top, spacing: 10) {
            ZStack {
                RoundedRectangle(cornerRadius: 9)
                    .fill(fill.map { Color(nsColor: $0.nsColor) } ?? Tokens.hover)
                Image(systemName: layout.icon)
                    .symbolRenderingMode(.hierarchical)
                    .font(.system(size: 16))
                    .foregroundStyle(Color(nsColor: ink.nsColor))
            }
            .frame(width: 34, height: 34)
            .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(layout.title).auditText()
                    .font(.system(size: 15, weight: .semibold))
                    .lineSpacing(1)
                    .foregroundStyle(Tokens.ink)
                    .fixedSize(horizontal: false, vertical: true)
                Text(layout.path).auditText()
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func safetyRows(_ theme: ThemeID) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                if let tag = layout.tag, let safety = layout.safety {
                    SafetyTag(text: tag, safety: safety)
                }
                if let line = layout.safetyLine {
                    Text(line).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if let frees = layout.freesLine {
                Text(frees).auditText()
                    .font(.system(size: 12))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink2)
            }
        }
        .padding(.top, 12)
    }

    private func inside(_ theme: ThemeID) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            InspectorHeading("What's inside")
            let count = layout.insideCount
            DonutChart(arcs: layout.insideRing, value: count.value, caption: count.caption,
                       legend: layout.insideLegend, accessibilityLabel: layout.insideAccessibilityLabel,
                       binary: layout.binary)
        }
    }

    private func biggest(_ theme: ThemeID) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            InspectorHeading("Biggest items")
            ForEach(Array(layout.biggestRows.enumerated()), id: \.offset) { _, part in
                let c = GrainCategory(rawValue: part.category)
                InspectorRow(name: part.name, detail: part.context, value: format(part.bytes), centred: true) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 6)
                            .fill(Color(nsColor: partFill(part, theme).nsColor))
                        Image(systemName: c?.symbol ?? "doc")
                            .symbolRenderingMode(.hierarchical)
                            .font(.system(size: 11))
                            .foregroundStyle(Color(nsColor: (c.map { Palette.ink($0, theme: theme) }
                                    ?? Tokens.rgba(.ink2, theme: theme)).nsColor))
                    }
                    .frame(width: 22, height: 22)
                }
            }
        }
    }

    private func modified(_ buckets: [UInt64], _ theme: ThemeID) -> some View {
        let top = Double(max(buckets.max() ?? 0, 1))
        return VStack(alignment: .leading, spacing: 0) {
            InspectorHeading("Modified")
            HStack(alignment: .bottom, spacing: 5) {
                ForEach(0..<buckets.count, id: \.self) { i in
                    UnevenRoundedRectangle(topLeadingRadius: 3, bottomLeadingRadius: 1, bottomTrailingRadius: 1,
                                           topTrailingRadius: 3)
                        .fill(Color(nsColor: Palette.age(i, theme: theme).fill.nsColor))
                        .overlay(UnevenRoundedRectangle(topLeadingRadius: 3, bottomLeadingRadius: 1,
                                                        bottomTrailingRadius: 1, topTrailingRadius: 3)
                            .strokeBorder(Tokens.line, lineWidth: 0.5))
                        .frame(height: max(3, (46 * Double(buckets[i]) / top).rounded()))
                        .frame(maxWidth: .infinity)
                        .help("\(Self.ageLabels[i]) · \(format(buckets[i]))")
                }
            }
            .frame(height: 46, alignment: .bottom)
            HStack {
                Text("This month").auditText()
                Spacer()
                Text("2+ years").auditText()
            }
            .font(.system(size: 10))
            .foregroundStyle(Tokens.ink3)
            .padding(.top, 5)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Modified")
        .accessibilityValue(zip(Self.ageLabels, buckets).map { "\($0): \(format($1))" }.joined(separator: ", "))
    }

    private var actions: some View {
        InspectorActions(layout: layout, onOpen: onOpen, onReveal: onReveal, onAddToSelection: onAddToSelection)
            .padding(.top, 30)
    }

    /// The five buckets, as the Age lens names them.
    static let ageLabels = ["This month", "1–6 months", "6–12 months", "1–2 years", "2+ years"]

    private func partFill(_ part: Part, _ theme: ThemeID) -> RGBA {
        GrainCategory(rawValue: part.category).map { Palette.fill($0, tone: Int(part.tone), theme: theme) }
            ?? Palette.fill(.gray, tone: Int(part.tone), theme: theme)
    }

    private func format(_ bytes: UInt64) -> String { ByteFormat.string(bytes, binary: layout.binary) }
}

/// A safety tag (mockup `.tag`): 10 pt semibold in a capsule of the safety
/// colours, padding 2 / 7.
struct SafetyTag: View {
    let text: String
    let safety: GrainSafety
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let colours = Palette.safety(safety, theme: theme)
        Text(text).auditText()
            .font(.system(size: 10, weight: .semibold))
            .foregroundStyle(Color(nsColor: colours.ink.nsColor))
            .padding(.vertical, 2)
            .padding(.horizontal, 7)
            .background(Color(nsColor: colours.fill.nsColor), in: Capsule())
            .fixedSize()
    }
}

/// The inspector's secondary buttons (mockup `.btn2`): 12 pt medium,
/// padding 5 / 12, radius 8, a 0.5 pt `line2` ring, `hover` on hover.
/// Open, Reveal in Finder and Add to (Remove from) selection: in one row
/// when they fit the inspector's width, else one under another. A button
/// never wraps its title.
struct InspectorActions: View {
    let layout: DetailLayout
    var onOpen: () -> Void = {}
    var onReveal: () -> Void = {}
    var onAddToSelection: () -> Void = {}

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { buttons }
            VStack(alignment: .leading, spacing: 8) { buttons }
        }
    }

    @ViewBuilder private var buttons: some View {
        if layout.showsOpen {
            Button(action: onOpen) { Label("Open", systemImage: "arrow.up.right") }
                .buttonStyle(InspectorButtonStyle())
        }
        if layout.showsReveal {
            Button(action: onReveal) { Label("Reveal in Finder", systemImage: "folder") }
                .buttonStyle(InspectorButtonStyle())
        }
        if layout.showsAddToSelection {
            Button(action: onAddToSelection) {
                Label(layout.selected ? "Remove from selection" : "Add to selection",
                      systemImage: layout.selected ? "minus.circle" : "checkmark.circle")
            }
            .buttonStyle(InspectorButtonStyle())
        }
    }
}

struct InspectorButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Styled(configuration: configuration)
    }

    private struct Styled: View {
        let configuration: Configuration
        @State private var hovering = false

        var body: some View {
            configuration.label
                .labelStyle(InspectorButtonLabel())
                .font(.system(size: 12, weight: .medium))
                .lineLimit(1)
                .fixedSize()
                .foregroundStyle(Tokens.ink)
                .padding(.vertical, 5)
                .padding(.horizontal, 12)
                .background(hovering || configuration.isPressed ? Tokens.hover : .clear,
                            in: RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Tokens.line2, lineWidth: 0.5))
                .contentShape(RoundedRectangle(cornerRadius: 8))
                .onHover { hovering = $0 }
        }
    }

    private struct InspectorButtonLabel: LabelStyle {
        func makeBody(configuration: Configuration) -> some View {
            HStack(spacing: 5) {
                configuration.icon.symbolRenderingMode(.hierarchical)
                configuration.title
            }
        }
    }
}
