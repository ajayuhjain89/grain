import SwiftUI

/// What a reclaim list shows before its first page arrives: grey shapes in
/// the shape of its real rows (`Tokens.hover` bars on the sheet, the rows'
/// hairlines), so the screen opens filled and the rows replace them in
/// place (`Motion.Rows`). Static, no shimmer: nothing moves under Reduce
/// Motion, and nothing pulses while the engine works. VoiceOver reads one
/// element, `label` ("Finding suggestions…").
struct PlaceholderRows: View {
    enum Style { case suggestion, junk, system }

    var style: Style
    var label: String
    var count = 6

    /// Widths of the title bars, row by row, so the rows don't look stamped.
    private static let titles: [CGFloat] = [0.42, 0.30, 0.50, 0.36, 0.46, 0.28, 0.40, 0.34]
    private static let reasons: [CGFloat] = [0.70, 0.58, 0.64, 0.76, 0.52, 0.66, 0.60, 0.72]

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(0..<count, id: \.self) { i in
                row(i)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }

    @ViewBuilder private func row(_ i: Int) -> some View {
        let title = Self.titles[i % Self.titles.count]
        let reason = Self.reasons[i % Self.reasons.count]
        HStack(spacing: 12) {
            switch style {
            case .suggestion:
                RoundedRectangle(cornerRadius: 4).fill(Tokens.hover).frame(width: 18, height: 18)
            case .junk:
                Color.clear.frame(width: 14, height: 14)
                RoundedRectangle(cornerRadius: 3).fill(Tokens.hover).frame(width: 14, height: 14)
            case .system:
                EmptyView()
            }
            GeometryReader { g in
                VStack(alignment: .leading, spacing: 6) {
                    Self.bar(width: g.size.width * title, height: 11)
                    Self.bar(width: g.size.width * reason, height: 9)
                }
                .frame(maxHeight: .infinity, alignment: .center)
            }
            .frame(height: 32)
            if style == .suggestion {
                Color.clear.frame(width: SuggestionRowView.actionWidth, height: 1)
            }
            Self.bar(width: 52, height: 14).frame(minWidth: 64, alignment: .trailing)
            if style == .suggestion {
                Color.clear.frame(width: 10, height: 1)
            }
        }
        .padding(.vertical, style == .suggestion ? 8 : 6)
        .padding(.horizontal, style == .suggestion ? 8 : 0)
        .overlay(alignment: .bottom) {
            // Suggestion rows have no lines between them.
            if style != .suggestion {
                Rectangle().fill(Tokens.line).frame(height: 0.5)
            }
        }
    }

    private static func bar(width: CGFloat, height: CGFloat) -> some View {
        RoundedRectangle(cornerRadius: height / 2).fill(Tokens.hover).frame(width: max(width, 0), height: height)
    }
}

/// The header's place before the first page: the hero number's bar and
/// the line under it.
struct PlaceholderHeader: View {
    /// The compact header's shape (Suggestions): label and number only.
    var compact = false

    /// The hero's shape (design 2026-11-20): the ring's track, the
    /// label, the number and the colour key's pills, so nothing jumps
    /// when the numbers arrive.
    var body: some View {
        HStack(spacing: 26) {
            Circle().stroke(Tokens.hover, lineWidth: Ring.Style.hero.lineWidth)
                .frame(width: Ring.Style.hero.radius * 2, height: Ring.Style.hero.radius * 2)
                .frame(width: Ring.Style.hero.size, height: Ring.Style.hero.size)
            VStack(alignment: .leading, spacing: 10) {
                RoundedRectangle(cornerRadius: 4).fill(Tokens.hover).frame(width: 96, height: 10)
                RoundedRectangle(cornerRadius: 8).fill(Tokens.hover).frame(width: 150, height: 40)
                if !compact {
                    HStack(spacing: 8) {
                        Capsule().fill(Tokens.hover).frame(width: 110, height: 22)
                        Capsule().fill(Tokens.hover).frame(width: 130, height: 22)
                    }
                }
            }
        }
        .padding(.bottom, 28)
        .accessibilityHidden(true)
    }
}
