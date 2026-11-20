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

    let title: String
    /// The ring's centre: the used size over "used of {capacity}".
    let used: String
    let usedOf: String
    /// Under the ring: "{free} free", with what macOS can purge on top (the
    /// map's Free block drops that note when it is too narrow).
    let freeLine: String
    /// Then the unattributed bytes (the ring's grey arc) when there are
    /// any, on their own line, so every byte is named.
    let unattributedLine: String?
    let rows: [Row]
    /// One arc per category, largest first, as a share of the capacity
    /// (Unattributed too, in its grey); the bare track is free space.
    let ring: [Ring.Arc]
    /// The largest categories beside the ring, the rest as "N more".
    let legend: [Ring.LegendItem]
    /// The ring read aloud: used, free and the largest categories.
    let accessibilityLabel: String
    let binary: Bool

    init(disk: DiskInfo, binary: Bool = false) {
        func fmt(_ b: UInt64) -> String { ByteFormat.string(b, binary: binary) }
        self.binary = binary
        title = "Whole disk"
        used = fmt(disk.used)
        usedOf = "used of \(fmt(disk.capacity))"
        let purgeable = disk.purgeable ?? 0
        freeLine = "\(fmt(disk.free)) free" + (purgeable > 0 ? " · +\(fmt(purgeable)) purgeable" : "")
        unattributedLine = disk.unattributed > 0 ? "\(fmt(disk.unattributed)) unattributed" : nil
        rows = [Row(name: "macOS", bytes: disk.macos, swatch: .ramp(.gray)),
                Row(name: "System Data", bytes: disk.systemData, swatch: .ramp(.stone)),
                Row(name: "Your files and apps", bytes: disk.everythingElse, swatch: .line2)]
        let shares = disk.categoryBytes.enumerated().compactMap { i, b -> Ring.Share? in
            GrainCategory(rawValue: UInt8(i + 1)).map { Ring.Share(key: Int($0.rawValue), category: $0, bytes: b) }
        }
        ring = Ring.arcs(shares, total: disk.capacity, style: .donut)
        let items = Ring.largestFirst(shares).map { s in
            Ring.LegendItem(name: s.category?.label ?? "", bytes: s.bytes, category: s.category)
        }
        legend = Ring.legend(items)
        let largest = items.prefix(3).map { "\($0.name) \(fmt($0.bytes))" }
        accessibilityLabel = (["\(used) \(usedOf)", "\(fmt(disk.free)) free"] + largest).joined(separator: ", ")
    }
}

/// The inspector at the disk root when nothing is hovered: the donut of
/// categories with the used size in its centre, free space bare and the
/// largest categories beside it, one quiet line naming the free and
/// unattributed bytes, and how System Settings splits the disk.
struct DiskSummaryView: View {
    let summary: DiskSummary
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        VStack(alignment: .leading, spacing: 0) {
            Text(summary.title).auditText()
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            DonutChart(arcs: summary.ring, value: summary.used, caption: summary.usedOf, legend: summary.legend,
                       accessibilityLabel: summary.accessibilityLabel, binary: summary.binary)
                .padding(.top, 10)
            VStack(alignment: .leading, spacing: 2) {
                Text(summary.freeLine).auditText()
                if let line = summary.unattributedLine { Text(line).auditText() }
            }
            .font(.system(size: 12))
            .monospacedDigit()
            .foregroundStyle(Tokens.ink2)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 12)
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

/// A file row of the inspector's "Biggest items": a leading mark, the name
/// on one line (ending in "…"), its folder on one muted line cut in the
/// middle (so both ends of the path show), and the size right-aligned on
/// the name's baseline. Every row is the same height (the folder line
/// keeps its place when there is none); the full name and path are in the
/// tooltip.
struct InspectorFileRow<Mark: View>: View {
    let name: String
    let path: String?
    let value: String
    @ViewBuilder let mark: () -> Mark

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            mark()
            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(name).auditText(allowsTruncation: true)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Text(value).auditText()
                        .font(.system(size: 12))
                        .monospacedDigit()
                        .foregroundStyle(Tokens.ink2)
                        .lineLimit(1)
                        .fixedSize()
                }
                Text(path ?? " ").auditText(allowsTruncation: true)
                    .font(.system(size: 11))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityHidden(path == nil)
            }
        }
        .padding(.vertical, 6)
        .contentShape(Rectangle())
        .help(path.map { "\(name)\n\($0)" } ?? name)
        .accessibilityElement(children: .combine)
    }
}
