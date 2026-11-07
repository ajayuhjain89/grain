import SwiftUI

/// The inspector while a scan runs (design §27, mockup `scanInsp`): "Reading
/// the whole disk", the ring of categories with the bytes read in its
/// centre, the file and category counts, the folder being read, and the
/// categories list.
struct ScanInspectorView: View {
    let scan: ScanAnimationModel
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        TimelineView(.animation(minimumInterval: 1 / 30, paused: scan.finished || scan.reduceMotion)) { context in
            let t = context.date.timeIntervalSinceReferenceDate
            VStack(alignment: .leading, spacing: 0) {
                Text("Reading the whole disk").auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                ScanRingView(arcs: scan.ringArcs, theme: theme, animated: !scan.reduceMotion) {
                    VStack(spacing: 0) {
                        Text(ByteFormat.string(scan.bytesRead(at: t))).auditText()
                            .font(.system(size: 30, weight: .semibold))
                            .monospacedDigit()
                            .tracking(-0.6)
                            .foregroundStyle(Tokens.ink)
                        Text("of \(ByteFormat.string(scan.capacity)) read").auditText()
                            .font(.system(size: 11))
                            .foregroundStyle(Tokens.ink3)
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.top, 14)
                .padding(.bottom, 6)
                Text(scan.countsLine).auditText()
                    .font(.system(size: 12))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink2)
                    .frame(maxWidth: .infinity)
                // Cut from the left, so the folder's own name stays.
                Text(scan.currentPath).auditText(allowsTruncation: true)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
                    .truncationMode(.head)
                    .help(scan.currentPath)
                    .frame(maxWidth: .infinity)
                    .padding(.top, 6)
                InspectorHeading("Categories")
                ForEach(scan.categoryRows(at: t)) { row in
                    HStack(spacing: 10) {
                        InspectorSwatch(colour: Palette.fill(row.category, tone: 0, theme: theme))
                        Text(row.category.label).auditText()
                            .foregroundStyle(Tokens.ink)
                        Spacer(minLength: 8)
                        Text(row.value).auditText()
                            .monospacedDigit()
                            .foregroundStyle(row.settled ? Tokens.ink : Tokens.ink3)
                    }
                    .font(.system(size: 12))
                    .padding(.vertical, 3)
                    .opacity(row.started ? 1 : 0.45)
                    .animation(Motion.reduceMotion ? nil : .easeOut(duration: 0.3), value: row.started)
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Scan")
    }
}

/// The 200 pt ring: a `line` track and one arc per category, starting at
/// the top, each moving on a 0.35 s spring as it fills.
struct ScanRingView<Centre: View>: View {
    let arcs: [ScanRing.Arc]
    let theme: ThemeID
    var animated = true
    @ViewBuilder let centre: () -> Centre

    var body: some View {
        let diameter = ScanRing.radius * 2
        ZStack {
            Circle()
                .stroke(Tokens.line, lineWidth: ScanRing.lineWidth)
                .frame(width: diameter, height: diameter)
            ForEach(arcs) { arc in
                Circle()
                    .trim(from: arc.start, to: arc.start + arc.filled)
                    .stroke(Color(nsColor: Palette.fill(arc.category, tone: 0, theme: theme).nsColor),
                            style: StrokeStyle(lineWidth: ScanRing.lineWidth, lineCap: .butt))
                    .rotationEffect(.degrees(-90))
                    .frame(width: diameter, height: diameter)
            }
            centre()
        }
        .frame(width: ScanRing.size, height: ScanRing.size)
        .animation(animated ? Motion.Scan.ring : nil, value: arcs)
        .accessibilityHidden(true)
    }
}

/// An inspector section heading (mockup `.k`): 11 pt semibold `ink3`, 30 pt
/// above and 10 pt below.
struct InspectorHeading: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        Text(title).auditText()
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(Tokens.ink3)
            .padding(.top, 30)
            .padding(.bottom, 10)
            .accessibilityAddTraits(.isHeader)
    }
}

/// The 8 pt colour square of an inspector row (mockup `.sq`): radius 2 with
/// a 0.5 pt `line` ring.
struct InspectorSwatch: View {
    let colour: RGBA

    var body: some View {
        RoundedRectangle(cornerRadius: 2)
            .fill(Color(nsColor: colour.nsColor))
            .overlay(RoundedRectangle(cornerRadius: 2).strokeBorder(Tokens.line, lineWidth: 0.5))
            .frame(width: 8, height: 8)
            .accessibilityHidden(true)
    }
}
