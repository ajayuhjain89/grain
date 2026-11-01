import SwiftUI
@preconcurrency import GrainFFI

/// How a level is shown (design §15, "View"): the map or the list, and at a
/// level of files the grid or the list.
enum ContentStyle: String, Sendable, Hashable, CaseIterable {
    case map, list, grid

    var title: String {
        switch self {
        case .map: "Map"
        case .list: "List"
        case .grid: "Grid"
        }
    }

    var symbol: String {
        switch self {
        case .map: "rectangle.split.2x2"
        case .list: "list.bullet"
        case .grid: "square.grid.2x2"
        }
    }
}

extension ContentStyle {
    /// How a level of files first shows (mockup `gview`): the grid for
    /// Videos, Photos and Messages, the list otherwise.
    static func forFiles(of block: MapBlock?) -> ContentStyle {
        switch block.flatMap({ GrainCategory(rawValue: $0.category) }) {
        case .videos, .photos, .messages: .grid
        default: .list
        }
    }
}

/// The toolbar's view switch (mockup `#viewSeg`): two icon segments, ⌘1 for
/// the first (Map, or Grid at a level of files) and ⌘2 for List.
struct ViewSwitchControl: View {
    let options: [ContentStyle]
    let selected: ContentStyle
    let choose: (ContentStyle) -> Void

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Array(options.enumerated()), id: \.element) { i, style in
                let on = style == selected
                Button { choose(style) } label: {
                    Image(systemName: style.symbol)
                        .font(.system(size: 13))
                        .symbolRenderingMode(.hierarchical)
                        .foregroundStyle(on ? Tokens.ink : Tokens.ink2)
                        .frame(width: 30, height: 22)
                        .background {
                            if on {
                                RoundedRectangle(cornerRadius: 6)
                                    .fill(Tokens.sheet)
                                    .shadow(color: .black.opacity(0.08), radius: 1, y: 1)
                                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(Tokens.line2,
                                                                                            lineWidth: 0.5))
                            }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .keyboardShortcut(i == 0 ? "1" : "2", modifiers: .command)
                .help("\(style.title) (⌘\(i + 1))")
                .accessibilityLabel(style.title)
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .padding(2)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Tokens.line, lineWidth: 0.5))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("View")
    }
}
