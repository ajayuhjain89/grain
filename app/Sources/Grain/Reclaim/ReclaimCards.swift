import SwiftUI
@preconcurrency import GrainFFI

// The reclaim pages' shared anatomy (design 2026-11-19, "grouped cards"):
// a hero (a small ring of the page's groups beside its number), a rounded
// card per group, and one-line rows inside it.

extension Ring.Style {
    /// The hero's ring: 64 pt, no centre text.
    static let hero = Ring.Style(size: 64, radius: 27, lineWidth: 9, gap: 2)
}

/// A page's hero: the ring of its groups, then the label (12 pt `ink2`), the
/// number (30 pt semibold) and one quiet line (12 pt `ink3`); the page's
/// primary action at the right, or under the text when the row doesn't fit.
struct ReclaimHero<Trailing: View, Action: View>: View {
    var shares: [Ring.Share]
    var label: String
    var headline: String
    var line: String?
    var lineHelp: String?
    /// Beside the line (a link such as "Show Trash").
    @ViewBuilder var trailingLine: () -> Trailing
    @ViewBuilder var action: () -> Action
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .center, spacing: 18) {
                ring
                text
                Spacer(minLength: 12)
                action()
            }
            // Too narrow for the action beside the text: it goes under
            // the text, in the text's column, not under the ring.
            HStack(alignment: .center, spacing: 18) {
                ring
                VStack(alignment: .leading, spacing: 10) {
                    text
                    action()
                }
            }
        }
    }

    private var ring: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let total = shares.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        return RingView(arcs: Ring.arcs(shares, total: total, style: .hero), style: .hero, theme: theme) {
            EmptyView()
        }
    }

    private var text: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(label).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
            Text(headline).auditText()
                .font(.system(size: 30, weight: .semibold))
                .monospacedDigit()
                .tracking(-0.4)
                .foregroundStyle(Tokens.ink)
                .fixedSize()
            if let line {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { lineText(line); trailingLine() }
                    VStack(alignment: .leading, spacing: 2) { lineText(line); trailingLine() }
                }
            }
        }
    }

    private func lineText(_ line: String) -> some View {
        Text(line).auditText()
            .font(.system(size: 12))
            .monospacedDigit()
            .foregroundStyle(Tokens.ink3)
            .fixedSize(horizontal: false, vertical: true)
            .help(lineHelp ?? line)
    }
}

extension ReclaimHero where Trailing == EmptyView {
    init(shares: [Ring.Share], label: String, headline: String, line: String?, lineHelp: String? = nil,
         @ViewBuilder action: @escaping () -> Action) {
        self.init(shares: shares, label: label, headline: headline, line: line, lineHelp: lineHelp,
                  trailingLine: { EmptyView() }, action: action)
    }
}

/// The part of a card a view draws: cards in a scrolling list are drawn
/// as segments (header, rows, footer) so each row stays a direct child of
/// the list's lazy stack, where scroll anchors find it.
enum CardPart { case top, middle, bottom, whole }

extension View {
    /// Draws this view as `part` of a card: the card's fill, with its
    /// corners rounded at the card's ends.
    func cardPart(_ part: CardPart) -> some View {
        let r: CGFloat = GroupCardStyle.radius
        let top: CGFloat = part == .top || part == .whole ? r : 0
        let bottom: CGFloat = part == .bottom || part == .whole ? r : 0
        return background(GroupCardStyle.fill, in: UnevenRoundedRectangle(
            topLeadingRadius: top, bottomLeadingRadius: bottom, bottomTrailingRadius: bottom,
            topTrailingRadius: top, style: .continuous))
    }
}

enum GroupCardStyle {
    static let radius: CGFloat = 12
    /// A soft panel on the sheet: no border, just a faint fill.
    static let fill = Tokens.hover
}

/// A card's header: the group's symbol in its colour, its name (13 pt
/// semibold), a short note (12 pt `ink3`), its size and its one action,
/// over a hairline.
struct CardHeader<Trailing: View>: View {
    var symbol: String
    var tint: Color
    var title: String
    var note: String?
    var size: String
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: symbol)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(tint)
                    .frame(width: 18)
                    .accessibilityHidden(true)
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(title).auditText()
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Tokens.ink)
                        .fixedSize()
                        .accessibilityAddTraits(.isHeader)
                    if let note {
                        Text(note).auditText(allowsTruncation: true)
                            .font(.system(size: 12))
                            .foregroundStyle(Tokens.ink3)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                Text(size).auditText()
                    .font(.system(size: 13, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink)
                    .fixedSize()
                trailing()
            }
            .frame(minHeight: 24)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            Rectangle().fill(Tokens.line).frame(height: 0.5)
        }
    }
}

extension CardHeader where Trailing == EmptyView {
    init(symbol: String, tint: Color, title: String, note: String?, size: String) {
        self.init(symbol: symbol, tint: tint, title: title, note: note, size: size, trailing: { EmptyView() })
    }
}

/// A whole card in one view (lists that need no scroll anchors on rows).
struct GroupCard<Trailing: View, Content: View>: View {
    var symbol: String
    var tint: Color
    var title: String
    var note: String?
    var size: String
    @ViewBuilder var trailing: () -> Trailing
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            CardHeader(symbol: symbol, tint: tint, title: title, note: note, size: size, trailing: trailing)
            content()
        }
        .cardPart(.whole)
    }
}

/// The hairline between a card's rows, inset past their icon.
struct CardDivider: View {
    static let inset: CGFloat = 44

    var body: some View {
        Rectangle().fill(Tokens.line).frame(height: 0.5).padding(.leading, Self.inset).padding(.trailing, 14)
    }
}

/// A card's last line: "Show 26 more · 9.4 GB" or "Show fewer".
struct CardFooterButton: View {
    let title: String
    let expanded: Bool
    let toggle: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            CardDivider()
            Button(action: toggle) {
                HStack(spacing: 5) {
                    Text(title).auditText()
                    Image(systemName: expanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 9, weight: .semibold))
                }
                .font(.system(size: 12))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink3)
                .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                .padding(.leading, CardDivider.inset)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(expanded ? "expanded" : "collapsed")
        }
    }
}

/// A safety level's chart colour, for a card's symbol.
struct SafetyTint {
    static func color(_ safety: GrainSafety, _ scheme: ColorScheme) -> Color {
        Color(nsColor: Palette.chartSafety(safety, theme: scheme == .dark ? .dark : .light).nsColor)
    }
}
