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
                RingView(arcs: scan.ringArcs, theme: theme, animated: !scan.reduceMotion) {
                    RingCentre(value: ByteFormat.string(scan.bytesRead(at: t)),
                               caption: "of \(ByteFormat.string(scan.capacity)) read")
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
                    .font(.system(size: 11))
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

/// An inspector section heading (mockup `.k`): 11 pt semibold `ink3`, 30 pt
/// above and 10 pt below.
struct InspectorHeading: View {
    let title: String

    init(_ title: String) {
        self.title = title
    }

    var body: some View {
        // The inspectors' one heading style (design 2026-11-20): 13 pt
        // semibold ink, like every reclaim inspector's.
        Text(title).auditText()
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(Tokens.ink)
            .padding(.top, 28)
            .padding(.bottom, 8)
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
