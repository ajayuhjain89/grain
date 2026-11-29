import SwiftUI

/// Storage › Macintosh HD (design 2026-11-20): a small ring of what the
/// disk holds by category beside the name and the free space, or the
/// scan's percentage.
struct DiskCard: View {
    let model: SidebarModel
    @State private var hovered = false

    private var selected: Bool { model.selection == .disk }

    var body: some View {
        HStack(spacing: 10) {
            CapacityRing(segments: model.barSegments)
            VStack(alignment: .leading, spacing: 1) {
                Text(model.diskName).auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
                Text(model.diskSubtitle).auditText()
                    .font(.system(size: 11))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink3)
                    .lineLimit(1)
            }
        }
        .padding(.vertical, 9)
        .padding(.horizontal, 9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background {
            RoundedRectangle(cornerRadius: 10)
                .fill(selected ? Tokens.sheet : hovered ? Tokens.hover : .clear)
        }
        .overlay {
            if selected {
                RoundedRectangle(cornerRadius: 10).strokeBorder(Tokens.line, lineWidth: 0.5)
            }
        }
        .contentShape(RoundedRectangle(cornerRadius: 10))
        .onHover { hovered = $0 }
        .onTapGesture { model.selection = .disk }
        // Where "Watching" went (the sidebar line shows only when something
        // needs you).
        .help(model.liveState == .watching ? "Grain is watching for changes" : "")
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}

/// The 5 pt bar: one segment per category, 1 pt apart, each as wide as its
/// share of capacity, in a shade that stands out on the sidebar
/// (`Palette.barFill`); the rest shows the `line` track.
struct CapacityBar: View {
    let segments: [(GrainCategory, Double)]
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        GeometryReader { geo in
            let theme: ThemeID = colorScheme == .dark ? .dark : .light
            HStack(spacing: 1) {
                ForEach(segments, id: \.0) { category, share in
                    Rectangle()
                        .fill(Color(nsColor: Palette.barFill(category, theme: theme).nsColor))
                        .frame(width: max(0, share * geo.size.width - 1))
                }
            }
            .frame(width: geo.size.width, height: geo.size.height, alignment: .leading)
            // During a scan the segments grow with each progress update.
            .animation(Motion.reduceMotion ? nil : .linear(duration: Motion.Scan.tick), value: segments.map(\.1))
        }
        .frame(height: 5)
        .background(Tokens.line)
        .clipShape(RoundedRectangle(cornerRadius: 3))
        .accessibilityHidden(true)
    }
}

/// The disk card's 34 pt ring: an arc per category, each its share of
/// capacity, in a shade that stands out on the sidebar (`Palette.barFill`);
/// the free space shows the `line` track.
struct CapacityRing: View {
    let segments: [(GrainCategory, Double)]
    @Environment(\.colorScheme) private var colorScheme

    static let style = Ring.Style(size: 34, radius: 13.5, lineWidth: 5, gap: 1)

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let style = Self.style
        let scale = 1_000_000.0
        let arcs = Ring.arcs(segments.enumerated().map { i, s in
            Ring.Share(key: i, category: s.0, bytes: UInt64(max(0, s.1) * scale))
        }, total: UInt64(scale), style: style)
        ZStack {
            Circle().stroke(Tokens.line, lineWidth: style.lineWidth)
            ForEach(arcs) { arc in
                Circle()
                    .trim(from: arc.start, to: arc.start + arc.length)
                    .stroke(Color(nsColor: Palette.barFill(segments[arc.key].0, theme: theme).nsColor),
                            lineWidth: style.lineWidth)
                    .rotationEffect(.degrees(-90))
            }
        }
        .frame(width: style.radius * 2, height: style.radius * 2)
        .frame(width: style.size, height: style.size)
        // During a scan the arcs grow with each progress update.
        .animation(Motion.reduceMotion ? nil : .linear(duration: Motion.Scan.tick), value: segments.map(\.1))
        .accessibilityHidden(true)
    }
}
