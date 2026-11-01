import SwiftUI

/// "Colour: Type ⌄" in the map's toolbar: what the blocks are coloured by
/// (design §29). Block size always shows space used.
struct ArrangeMenu: View {
    let map: MapViewModel
    @State private var open = false

    var body: some View {
        Button { open.toggle() } label: {
            HStack(spacing: 5) {
                Image(systemName: "paintpalette")
                    .font(.system(size: 15))
                    .symbolRenderingMode(.hierarchical)
                Text("Colour: \(map.colorMode.title)")
                Image(systemName: "chevron.down")
                    .font(.system(size: 9, weight: .semibold))
            }
            .font(.system(size: 12))
            .foregroundStyle(Tokens.ink2)
            .padding(.horizontal, 7)
            .frame(height: 28)
            .contentShape(Rectangle())
        }
        .buttonStyle(ToolbarButtonStyle())
        .help("Colour blocks by")
        .popover(isPresented: $open, arrowEdge: .bottom) {
            ArrangeMenuContent(selected: map.colorMode) { mode in
                map.setColorMode(mode)
                open = false
            }
        }
    }
}

/// The Arrange popover's rows.
struct ArrangeMenuContent: View {
    let selected: ColorMode
    let choose: (ColorMode) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Colour blocks by")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
                .padding(EdgeInsets(top: 8, leading: 10, bottom: 4, trailing: 10))
            ForEach(ColorMode.allCases, id: \.self) { mode in
                Row(mode: mode, selected: mode == selected) { choose(mode) }
            }
            Divider().padding(.vertical, 4)
            Text("Block size always shows space used. Switch to list (⌘2) to sort.")
                .font(.system(size: 11))
                .foregroundStyle(Tokens.ink3)
                .fixedSize(horizontal: false, vertical: true)
                .padding(EdgeInsets(top: 2, leading: 10, bottom: 6, trailing: 10))
        }
        .padding(6)
        .frame(width: 260)
    }

    private struct Row: View {
        let mode: ColorMode
        let selected: Bool
        let action: () -> Void
        @State private var hovering = false

        var body: some View {
            Button(action: action) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: "checkmark")
                        .font(.system(size: 11, weight: .semibold))
                        .opacity(selected ? 1 : 0)
                        .frame(width: 14)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(mode.title).font(.system(size: 13))
                        Text(mode.subtitle)
                            .font(.system(size: 11))
                            .foregroundStyle(hovering ? Color.white.opacity(0.8) : Tokens.ink3)
                    }
                    Spacer(minLength: 0)
                }
                .foregroundStyle(hovering ? Color.white : Tokens.ink)
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(hovering ? Tokens.accentFill : .clear, in: RoundedRectangle(cornerRadius: 7))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .onHover { hovering = $0 }
            .accessibilityAddTraits(selected ? .isSelected : [])
        }
    }
}
