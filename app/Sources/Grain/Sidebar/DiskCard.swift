import SwiftUI

/// Storage › Macintosh HD (mockup `.dcard`): the name, a 5 pt capacity bar
/// in category colours and the free space, or the scan's percentage.
struct DiskCard: View {
    let model: SidebarModel
    @State private var hovered = false

    private var selected: Bool { model.selection == .disk }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "laptopcomputer")
                    .symbolRenderingMode(.hierarchical)
                    .font(.system(size: 16))
                    .foregroundStyle(Tokens.ink2)
                Text(model.diskName).auditText()
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Tokens.ink)
                    .lineLimit(1)
            }
            CapacityBar(segments: model.barSegments)
                .padding(.top, 8)
                .padding(.bottom, 5)
            Text(model.diskSubtitle).auditText()
                .font(.system(size: 11))
                .monospacedDigit()
                .tracking(-0.22)
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
        }
        .padding(.top, 10)
        .padding(.horizontal, 12)
        .padding(.bottom, 12)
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
