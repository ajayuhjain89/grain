import SwiftUI

/// The active filters under the toolbar (mockup `#chips`), each removable;
/// in the map, then "Items that don't match are dimmed, not moved".
struct FilterChips: View {
    let model: FilterModel
    /// The map is showing (it dims instead of hiding).
    let dimsInPlace: Bool

    var body: some View {
        if model.isActive {
            ChipFlow(spacing: 6) {
                ForEach(model.chips) { chip in
                    ActiveFilterChip(text: chip.text) { model.remove(chip.id) }
                }
                if dimsInPlace {
                    Text("Items that don't match are dimmed, not moved").auditText()
                        .font(.system(size: 11))
                        .foregroundStyle(Tokens.ink3)
                        .frame(minHeight: 20)
                }
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Filters")
        }
    }
}

/// One active filter: 11 pt medium `accentInk` on `accentSoft`, padding
/// 3 6 3 10, with an `xmark` that removes it.
struct ActiveFilterChip: View {
    let text: String
    let remove: () -> Void

    var body: some View {
        HStack(spacing: 4) {
            Text(text).auditText()
                .font(.system(size: 11, weight: .medium))
            Button(action: remove) {
                Image(systemName: "xmark")
                    .font(.system(size: 8, weight: .bold))
                    .frame(width: 12, height: 12)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Remove filter")
            .accessibilityLabel("Remove filter \(text)")
        }
        .foregroundStyle(Tokens.accentInk)
        .padding(EdgeInsets(top: 3, leading: 10, bottom: 3, trailing: 6))
        .background(Tokens.accentSoft, in: Capsule())
    }
}

/// Lays its children out in rows, wrapping at the proposed width (the
/// popover's chip groups, the chips under the toolbar).
struct ChipFlow: Layout {
    var spacing: CGFloat = 6

    /// The mockup's `.cz`: gap 6, padding 2 8 8.
    init(spacing: CGFloat = 6) {
        self.spacing = spacing
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = rows(for: proposal.width ?? .infinity, subviews: subviews)
        let width = rows.map(\.width).max() ?? 0
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(rows.count - 1, 0))
        return CGSize(width: proposal.width ?? width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in rows(for: bounds.width, subviews: subviews) {
            var x = bounds.minX
            for i in row.items {
                let size = subviews[i].sizeThatFits(.unspecified)
                subviews[i].place(at: CGPoint(x: x, y: y + (row.height - size.height) / 2), proposal: .unspecified)
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row {
        var items: [Int] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func rows(for maxWidth: CGFloat, subviews: Subviews) -> [Row] {
        var rows: [Row] = []
        var row = Row()
        for i in subviews.indices {
            let size = subviews[i].sizeThatFits(.unspecified)
            let needed = row.items.isEmpty ? size.width : row.width + spacing + size.width
            if needed > maxWidth, !row.items.isEmpty {
                rows.append(row)
                row = Row()
            }
            row.width = row.items.isEmpty ? size.width : row.width + spacing + size.width
            row.height = max(row.height, size.height)
            row.items.append(i)
        }
        if !row.items.isEmpty { rows.append(row) }
        return rows
    }
}
