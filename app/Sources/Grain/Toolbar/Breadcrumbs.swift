import SwiftUI

/// "Macintosh HD › Videos › Screen recordings" (mockup `toolbar()`): each
/// crumb but the last goes back to its level.
struct Breadcrumbs: View {
    let titles: [String]
    /// Called with the crumb's index: 0 is the disk.
    let select: (Int) -> Void

    /// The crumb titles: the root, then each level's name; a level named
    /// like the one before it becomes "{name} · {parent}", its parent
    /// folder's name from Rust's context ("~/Library/Developer" →
    /// "Developer").
    nonisolated static func titles(root: String, path: [Crumb]) -> [String] {
        var out = [root]
        var previous = root
        for crumb in path {
            if crumb.name == previous, let context = crumb.context, !context.isEmpty {
                out.append("\(crumb.name) · \((context as NSString).lastPathComponent)")
            } else {
                out.append(crumb.name)
            }
            previous = crumb.name
        }
        return out
    }

    var body: some View {
        HStack(spacing: 2) {
            ForEach(Array(titles.enumerated()), id: \.offset) { i, title in
                if i > 0 {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                        .accessibilityHidden(true)
                }
                CrumbButton(title: title, current: i == titles.count - 1) { select(i) }
            }
        }
        .lineLimit(1)
    }

    private struct CrumbButton: View {
        let title: String
        let current: Bool
        let action: () -> Void
        @State private var hovering = false

        var body: some View {
            // Long names give way in the middle; the full name is in the
            // tooltip.
            let text = Text(title).auditText(allowsTruncation: true)
                .font(.system(size: 13, weight: current ? .semibold : .regular))
                .foregroundStyle(current ? Tokens.ink : Tokens.ink2)
                .truncationMode(.middle)
                .padding(.vertical, 3)
                .padding(.horizontal, 6)
            if current {
                text.help(title)
            } else {
                Button(action: action) {
                    text.background(hovering ? Tokens.hover : .clear, in: RoundedRectangle(cornerRadius: 6))
                }
                .buttonStyle(.plain)
                .onHover { hovering = $0 }
                .help(title)
            }
        }
    }
}
