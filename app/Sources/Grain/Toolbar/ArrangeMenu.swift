import SwiftUI
@preconcurrency import GrainFFI

/// The toolbar's Arrange control (design §15, §29). On the map, "Colour:
/// Type ⌄": what the blocks are coloured by (block size always shows space
/// used). In the list, "Sort: Size ⌄": the sort key and direction.
struct ArrangeMenu: View {
    let map: MapViewModel
    /// The list or the gallery, when one is showing: the control sorts it.
    var list: (any SortableLevel)?
    @State private var open = false

    var body: some View {
        Button { open.toggle() } label: {
            HStack(spacing: 5) {
                Image(systemName: list == nil ? "paintpalette" : "arrow.up.arrow.down")
                    .font(.system(size: list == nil ? 15 : 13))
                    .symbolRenderingMode(.hierarchical)
                Text(list?.sortTitle ?? "Colour: \(map.colorMode.title)").auditText()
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
        .help(list == nil ? "Colour blocks by" : "Sort by")
        .popover(isPresented: $open, arrowEdge: .bottom) {
            if let list {
                SortMenuContent(sort: list.sort, descending: list.descending) { key, descending in
                    Task { await list.setSort(key, descending: descending) }
                    open = false
                }
            } else {
                ArrangeMenuContent(selected: map.colorMode) { mode in
                    map.setColorMode(mode)
                    open = false
                }
            }
        }
    }
}

/// The list's Arrange popover (mockup): "Sort by" Size, Name, Modified,
/// Items, Reclaimable; then the direction.
struct SortMenuContent: View {
    let sort: SortBy
    let descending: Bool
    let choose: (SortBy, Bool) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Sort by").auditText()
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
                .padding(EdgeInsets(top: 8, leading: 10, bottom: 4, trailing: 10))
            ForEach(SortBy.all, id: \.self) { key in
                MenuRow(title: key.title, selected: key == sort) { choose(key, key.startsDescending) }
            }
            Rectangle().fill(Tokens.line2).frame(height: 0.5).padding(.vertical, 4).padding(.horizontal, 8)
            MenuRow(title: "Largest or newest first", selected: descending) { choose(sort, true) }
            MenuRow(title: "Smallest or oldest first", selected: !descending) { choose(sort, false) }
        }
        .padding(6)
        .frame(width: 230)
    }

    private struct MenuRow: View {
        let title: String
        let selected: Bool
        let action: () -> Void
        @State private var hovering = false

        var body: some View {
            Button(action: action) {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark")
                        .font(.system(size: 11, weight: .semibold))
                        .opacity(selected ? 1 : 0)
                        .frame(width: 14)
                    Text(title).auditText().font(.system(size: 13))
                    Spacer(minLength: 0)
                }
                .foregroundStyle(hovering ? Color.white : Tokens.ink)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(hovering ? Tokens.accentFill : .clear, in: RoundedRectangle(cornerRadius: 7))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .onHover { hovering = $0 }
            .accessibilityAddTraits(selected ? .isSelected : [])
        }
    }
}

/// The Arrange popover's rows.
struct ArrangeMenuContent: View {
    let selected: ColorMode
    let choose: (ColorMode) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Colour blocks by").auditText()
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Tokens.ink3)
                .padding(EdgeInsets(top: 8, leading: 10, bottom: 4, trailing: 10))
            ForEach(ColorMode.allCases, id: \.self) { mode in
                Row(mode: mode, selected: mode == selected) { choose(mode) }
            }
            Divider().padding(.vertical, 4)
            Text("Block size always shows space used. Switch to list (⌘2) to sort.").auditText()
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
                        Text(mode.title).auditText().font(.system(size: 13))
                        Text(mode.subtitle).auditText()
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
