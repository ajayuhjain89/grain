import SwiftUI
@preconcurrency import GrainFFI

/// The disk summary's numbers and rows (design §8, §22, mockup
/// `diskSummary`), from the loaded index's `DiskInfo`.
struct DiskSummary {
    enum Swatch: Equatable {
        /// The ramp's tone 0.
        case ramp(Ramp)
        /// The `line2` token.
        case line2
    }

    /// A "How System Settings sees it" row.
    struct Row: Equatable, Identifiable {
        var name: String
        var bytes: UInt64
        var swatch: Swatch
        var id: String { name }
    }

    /// One category of the stacked bar.
    struct Segment: Equatable {
        var category: GrainCategory
        var bytes: UInt64
    }

    let title: String
    let used: String
    let usedLine: String
    let accountedLine: String
    let rows: [Row]
    /// Categories largest first, Unattributed left out; free space follows.
    let bar: [Segment]
    let free: UInt64
    let binary: Bool

    init(disk: DiskInfo, binary: Bool = false) {
        func fmt(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }
        self.binary = binary
        title = "\(disk.name) · whole disk"
        used = fmt(disk.used)
        usedLine = "used of \(fmt(disk.capacity)) · \(fmt(disk.free)) free"
        accountedLine = "Every byte accounted for · \(fmt(disk.unattributed)) unattributed"
        rows = [Row(name: "macOS", bytes: disk.macos, swatch: .ramp(.gray)),
                Row(name: "System Data", bytes: disk.systemData, swatch: .ramp(.stone)),
                Row(name: "Your files and apps", bytes: disk.everythingElse, swatch: .line2)]
        bar = disk.categoryBytes.enumerated()
            .compactMap { i, b -> Segment? in
                guard b > 0, let c = GrainCategory(rawValue: UInt8(i + 1)), c != .unattributed else { return nil }
                return Segment(category: c, bytes: b)
            }
            .sorted { $0.bytes != $1.bytes ? $0.bytes > $1.bytes : $0.category.rawValue < $1.category.rawValue }
        free = disk.free
    }
}

/// The inspector at the disk root when nothing is hovered: the used size,
/// the stacked bar with free space hatched, the accounting check and how
/// System Settings splits the disk.
struct DiskSummaryView: View {
    let summary: DiskSummary
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        VStack(alignment: .leading, spacing: 0) {
            Text(summary.title).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink3)
            HeroNumber(text: summary.used)
                .padding(.top, 4)
            Text(summary.usedLine).auditText()
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink2)
            StackedBar(parts: summary.bar.map { .init(bytes: $0.bytes, fill: Palette.fill($0.category, tone: 0,
                                                                                         theme: theme)) }
                + [.init(bytes: summary.free, fill: nil)])
                .padding(.top, 16)
            HStack(spacing: 5) {
                Image(systemName: "checkmark.circle")
                    .symbolRenderingMode(.hierarchical)
                    .foregroundStyle(Tokens.ok)
                Text(summary.accountedLine).auditText()
                    .foregroundStyle(Tokens.ink3)
            }
            .font(.system(size: 11))
            .padding(.top, 8)
            InspectorHeading("How System Settings sees it")
            ForEach(summary.rows) { row in
                InspectorRow(name: row.name, value: ByteFormat.string(row.bytes, binary: summary.binary)) {
                    switch row.swatch {
                    case let .ramp(ramp): InspectorSwatch(colour: Palette.fill(ramp, tone: 0, theme: theme))
                    case .line2: InspectorSwatch(colour: Tokens.rgba(.line2, theme: theme))
                    }
                }
            }
        }
    }
}

/// The inspector's hero number (mockup `.h1n`): 36 pt semibold, tabular,
/// tracking −2 %.
struct HeroNumber: View {
    let text: String

    var body: some View {
        Text(text).auditText()
            .font(.system(size: 36, weight: .semibold))
            .monospacedDigit()
            .tracking(-0.72)
            .foregroundStyle(Tokens.ink)
            .lineLimit(1)
            .minimumScaleFactor(0.6)
    }
}

/// An inspector list row (mockup `.ir`): a leading mark, the name (which
/// wraps), an optional muted second line, and the value right-aligned.
struct InspectorRow<Mark: View>: View {
    let name: String
    var detail: String?
    let value: String
    /// Centre the mark on the text (a 22 pt tile) instead of aligning it
    /// with the first line (an 8 pt square).
    var centred = false
    @ViewBuilder let mark: () -> Mark

    var body: some View {
        HStack(alignment: centred ? .center : .top, spacing: 10) {
            mark()
                .padding(.top, centred ? 0 : 4)
            VStack(alignment: .leading, spacing: 1) {
                Text(name).auditText()
                    .foregroundStyle(Tokens.ink)
                    .fixedSize(horizontal: false, vertical: true)
                if let detail {
                    Text(detail).auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 8)
            Text(value).auditText()
                .monospacedDigit()
                .foregroundStyle(Tokens.ink2)
                .fixedSize()
        }
        .font(.system(size: 12))
        .lineSpacing(2)
        .padding(.vertical, 7)
        .accessibilityElement(children: .combine)
    }
}

/// An 8 pt bar of parts side by side, 2 pt apart, radius 4, each as wide as
/// its bytes; a part without a fill is hatched (free space).
struct StackedBar: View {
    struct Part {
        var bytes: UInt64
        /// `nil`: hatched.
        var fill: RGBA?
    }

    let parts: [Part]
    static let height: CGFloat = 8
    static let gap: CGFloat = 2

    var body: some View {
        GeometryReader { geo in
            let widths = Self.widths(parts.map(\.bytes), in: geo.size.width)
            HStack(spacing: Self.gap) {
                ForEach(Array(zip(parts.indices, widths)), id: \.0) { i, w in
                    if w > 0 {
                        if let fill = parts[i].fill {
                            Rectangle().fill(Color(nsColor: fill.nsColor)).frame(width: w)
                        } else {
                            Hatching().frame(width: w)
                        }
                    }
                }
            }
        }
        .frame(height: Self.height)
        .clipShape(RoundedRectangle(cornerRadius: 4))
        .accessibilityHidden(true)
    }

    /// Each part's width in `total` points after the gaps; parts that would
    /// be under half a point are dropped (0) and take no gap.
    static func widths(_ bytes: [UInt64], in total: CGFloat) -> [CGFloat] {
        let sum = Double(bytes.reduce(0, +))
        guard sum > 0, total > 0 else { return bytes.map { _ in 0 } }
        var keep = bytes.map { $0 > 0 }
        for _ in 0..<2 {
            let n = keep.filter { $0 }.count
            let room = max(0, total - gap * CGFloat(max(n - 1, 0)))
            let kept = Double(zip(bytes, keep).filter(\.1).map(\.0).reduce(0, +))
            keep = zip(bytes, keep).map { b, k in k && CGFloat(Double(b) / kept) * room >= 0.5 }
        }
        let n = keep.filter { $0 }.count
        let room = max(0, total - gap * CGFloat(max(n - 1, 0)))
        let kept = Double(zip(bytes, keep).filter(\.1).map(\.0).reduce(0, +))
        return zip(bytes, keep).map { b, k in k && kept > 0 ? CGFloat(Double(b) / kept) * room : 0 }
    }
}

/// Free space in bars: 1 pt `line2` strokes at 135°, every 5 pt.
struct Hatching: View {
    var body: some View {
        Canvas { context, size in
            var path = Path()
            var c: CGFloat = 0
            while c < size.width + size.height {
                path.move(to: CGPoint(x: c, y: 0))
                path.addLine(to: CGPoint(x: c - size.height, y: size.height))
                c += 5
            }
            context.stroke(path, with: .color(Tokens.line2), lineWidth: 1)
        }
    }
}
