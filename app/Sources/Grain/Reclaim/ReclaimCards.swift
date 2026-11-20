import AppKit
import SwiftUI
import UniformTypeIdentifiers
@preconcurrency import GrainFFI

// The reclaim pages' shared anatomy (design 2026-11-20, "polished", mockup
// `docs/mockups/reclaim-polished.html`): a hero (a gradient ring of the
// page's groups beside a big number and a colour key), then per group a
// header outside a rounded well of one-line rows with real icons.

// MARK: - surfaces

/// The reclaim pages' surfaces: a page a touch greyer than the sheet in
/// light (so white wells read without borders), and wells a step lighter
/// than the page in dark.
enum ReclaimStyle {
    static let page = dynamic(light: RGBA(hex: "#F5F4F2"), dark: RGBA(hex: "#232220"))
    static let well = dynamic(light: RGBA(hex: "#FFFFFF"), dark: RGBA(hex: "#2D2C29"))
    static let wellRadius: CGFloat = 14

    private static func dynamic(light: RGBA, dark: RGBA) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? dark.nsColor : light.nsColor
        })
    }
}

// MARK: - hero

extension Ring.Style {
    /// The hero's ring: 112 pt, stroke 13 with round caps, so the gap
    /// between arcs is the stroke plus 4 pt of air.
    static let hero = Ring.Style(size: 112, radius: 46, lineWidth: 13, gap: 17)
}

/// A safety level's colour, flat or as a soft gradient (lighter at the top
/// left).
enum SafetyTint {
    static func color(_ safety: GrainSafety, _ scheme: ColorScheme) -> Color {
        Color(nsColor: base(safety, scheme))
    }

    static func gradient(_ safety: GrainSafety, _ scheme: ColorScheme) -> LinearGradient {
        let base = base(safety, scheme)
        let light = base.blended(withFraction: scheme == .dark ? 0.22 : 0.28, of: .white) ?? base
        let deep = base.blended(withFraction: 0.12, of: .black) ?? base
        return LinearGradient(colors: [Color(nsColor: light), Color(nsColor: deep)],
                              startPoint: .topLeading, endPoint: .bottomTrailing)
    }

    private static func base(_ safety: GrainSafety, _ scheme: ColorScheme) -> NSColor {
        Palette.chartSafety(safety, theme: scheme == .dark ? .dark : .light).nsColor
    }
}

/// One arc of the hero ring: a share in a safety colour, or a grey tone
/// (macOS's parts).
struct HeroShare {
    var bytes: UInt64
    var safety: GrainSafety?
    var grey = 0
    /// A colour of its own (Cleanup history's sources).
    var colour: Color? = nil
}

/// The hero's ring: arcs with round caps over a faint track, each in its
/// group's gradient, largest first from the top.
struct HeroRing: View {
    var shares: [HeroShare]
    /// What the ring is a share of; beyond the shares stays the track.
    var total: UInt64? = nil
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let style = Ring.Style.hero
        let sum = shares.reduce(UInt64(0)) { $0.saturatingAdd($1.bytes) }
        let arcs = Ring.arcs(shares.enumerated().map { Ring.Share(key: $0.offset, bytes: $0.element.bytes) },
                             total: max(total ?? sum, sum), style: style)
        ZStack {
            Circle()
                .stroke(Tokens.line, lineWidth: style.lineWidth)
            ForEach(arcs) { arc in
                Circle()
                    .trim(from: arc.start, to: arc.start + max(arc.length, 0.0005))
                    .stroke(fill(shares[arc.key]), style: StrokeStyle(lineWidth: style.lineWidth, lineCap: .round))
                    .rotationEffect(.degrees(-90))
            }
        }
        .frame(width: style.radius * 2, height: style.radius * 2)
        .frame(width: style.size, height: style.size)
        .shadow(color: .black.opacity(scheme == .dark ? 0.25 : 0.10), radius: 7, y: 5)
        .accessibilityHidden(true)
    }

    private func fill(_ share: HeroShare) -> AnyShapeStyle {
        if let colour = share.colour { return AnyShapeStyle(colour.gradient) }
        if let safety = share.safety { return AnyShapeStyle(SafetyTint.gradient(safety, scheme)) }
        let tones: [Double] = scheme == .dark ? [0.62, 0.48, 0.38, 0.30, 0.24] : [0.55, 0.68, 0.78, 0.85, 0.90]
        return AnyShapeStyle(Color(white: tones[min(share.grey, tones.count - 1)]))
    }
}

/// A size set the way the hero and rows show it: the number, then the unit
/// smaller and quieter ("38" "GB").
struct SizeText: View {
    let text: String
    var size: CGFloat = 13
    var weight: Font.Weight = .semibold
    var colour: Color = Tokens.ink

    static func parts(_ text: String) -> (String, String?) {
        guard let space = text.lastIndex(of: " ") else { return (text, nil) }
        let number = String(text[..<space])
        // The formatter says "Zero KB"; as a figure it reads "0".
        return (number == "Zero" ? "0" : number, String(text[text.index(after: space)...]))
    }

    var body: some View {
        let (number, unit) = Self.parts(text)
        let big = size >= 30
        HStack(alignment: .firstTextBaseline, spacing: big ? 5 : 2) {
            Text(number).auditText()
                .font(.system(size: size, weight: weight))
                .tracking(big ? -size * 0.033 : 0)
                .foregroundStyle(colour)
            if let unit {
                Text(unit).auditText()
                    .font(.system(size: big ? size * 0.46 : size - 2, weight: .medium))
                    .foregroundStyle(Tokens.ink3)
            }
        }
        .monospacedDigit()
        .fixedSize()
        .auditText(string: text)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(text)
    }
}

/// A pill of the hero's colour key: a dot in the group's colour, its name
/// and its size.
struct KeyChip: View {
    var dot: AnyShapeStyle
    var title: String
    var value: String

    var body: some View {
        HStack(spacing: 6) {
            Circle().fill(dot).frame(width: 8, height: 8).accessibilityHidden(true)
            Text(title).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
            Text(value).auditText()
                .font(.system(size: 12, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
        }
        .fixedSize()
        .padding(.leading, 8)
        .padding(.trailing, 10)
        .padding(.vertical, 4)
        .background(Tokens.hover, in: Capsule())
        .accessibilityElement(children: .combine)
    }
}

/// A page's hero: the ring, then the label (13 pt `ink2`), the number
/// (48 pt, the unit 22 pt `ink3`) and the colour key; at the right, the
/// page's primary action or its quiet status. The side goes under the
/// text when the row doesn't fit.
struct ReclaimHero<Key: View, Side: View>: View {
    var shares: [HeroShare]
    var total: UInt64? = nil
    var label: String
    var headline: String
    @ViewBuilder var key: () -> Key
    @ViewBuilder var side: () -> Side

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .bottom, spacing: 26) {
                HeroRing(shares: shares, total: total)
                text
                Spacer(minLength: 12)
                side().padding(.bottom, 2)
            }
            HStack(alignment: .center, spacing: 26) {
                HeroRing(shares: shares, total: total)
                VStack(alignment: .leading, spacing: 12) {
                    text
                    side()
                }
            }
        }
    }

    private var text: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).auditText()
                .font(.system(size: 13))
                .foregroundStyle(Tokens.ink2)
            SizeText(text: headline, size: 48)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { key() }
                VStack(alignment: .leading, spacing: 6) { key() }
            }
            .padding(.top, 10)
        }
        .padding(.vertical, 6)
    }
}

extension ReclaimHero where Side == EmptyView {
    init(shares: [HeroShare], total: UInt64? = nil, label: String, headline: String,
         @ViewBuilder key: @escaping () -> Key) {
        self.init(shares: shares, total: total, label: label, headline: headline, key: key, side: { EmptyView() })
    }
}

// MARK: - sections

/// The part of a well a view draws: wells in a scrolling list are drawn as
/// segments (rows, footer) so each row stays a direct child of the list's
/// lazy stack, where scroll anchors find it.
enum CardPart { case top, middle, bottom, whole }

extension View {
    /// Draws this view as `part` of a well: its fill, with the corners
    /// rounded at the well's ends.
    func cardPart(_ part: CardPart) -> some View {
        let r = ReclaimStyle.wellRadius
        let top: CGFloat = part == .top || part == .whole ? r : 0
        let bottom: CGFloat = part == .bottom || part == .whole ? r : 0
        return background(ReclaimStyle.well, in: UnevenRoundedRectangle(
            topLeadingRadius: top, bottomLeadingRadius: bottom, bottomTrailingRadius: bottom,
            topTrailingRadius: top, style: .continuous))
    }

    /// A whole well: its fill, a hairline edge and a soft shadow.
    func well() -> some View {
        let shape = RoundedRectangle(cornerRadius: ReclaimStyle.wellRadius, style: .continuous)
        return background(ReclaimStyle.well, in: shape)
            .overlay(shape.strokeBorder(Tokens.line, lineWidth: 0.5))
            .shadow(color: .black.opacity(0.035), radius: 6, y: 3)
    }
}

/// A group's header, above its well: an optional leading view (Junk's
/// tick box, System Data's tinted symbol), the name (15 pt semibold), a
/// short note (12 pt `ink3`), the size (15 pt) and the group's one action.
struct GroupHeader<Leading: View, Trailing: View>: View {
    var title: String
    var note: String?
    /// None where the hero already says it (a page's only group).
    var size: String?
    @ViewBuilder var leading: () -> Leading
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        HStack(spacing: 10) {
            leading()
            HStack(alignment: .firstTextBaseline, spacing: 9) {
                Text(title).auditText()
                    .font(.system(size: 15, weight: .semibold))
                    .tracking(-0.2)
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
            if let size { SizeText(text: size, size: 15) }
            trailing()
        }
        .frame(minHeight: 24)
        .padding(.horizontal, 16)
        .padding(.bottom, 9)
    }
}

extension GroupHeader where Leading == EmptyView {
    init(title: String, note: String?, size: String?, @ViewBuilder trailing: @escaping () -> Trailing) {
        self.init(title: title, note: note, size: size, leading: { EmptyView() }, trailing: trailing)
    }
}

extension GroupHeader where Leading == EmptyView, Trailing == EmptyView {
    init(title: String, note: String?, size: String?) {
        self.init(title: title, note: note, size: size, leading: { EmptyView() }, trailing: { EmptyView() })
    }
}

/// A group's symbol on a small tile in its colour (System Data's headers).
struct SymbolTile: View {
    var symbol: String
    var fill: AnyShapeStyle
    var size: CGFloat = 20

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.3, style: .continuous)
            .fill(fill)
            .frame(width: size, height: size)
            .overlay {
                Image(systemName: symbol)
                    .font(.system(size: size * 0.55, weight: .semibold))
                    .foregroundStyle(.white)
            }
            .accessibilityHidden(true)
    }
}

/// The hairline between a well's rows, inset past their icon.
struct CardDivider: View {
    /// Rows with a 32 pt icon: 12 + 32 + 12.
    static let inset: CGFloat = 56
    /// Rows without an icon: the hairline starts at the text.
    static let textInset: CGFloat = 16
    var leading: CGFloat = CardDivider.inset

    var body: some View {
        Rectangle().fill(Tokens.line).frame(height: 0.5).padding(.leading, leading)
    }
}

/// A well's last line: "Show 26 more" in the accent, its size in the
/// rows' size column.
struct CardFooterButton: View {
    let title: String
    var size: String? = nil
    let expanded: Bool
    var leading: CGFloat = CardDivider.inset
    let toggle: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            CardDivider(leading: leading)
            Button(action: toggle) {
                HStack(spacing: 5) {
                    Text(title).auditText()
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(Tokens.accentInk)
                    Image(systemName: expanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(Tokens.accentInk)
                    Spacer(minLength: 8)
                    if let size, !expanded {
                        Text(size).auditText()
                            .font(.system(size: 12, weight: .medium))
                            .monospacedDigit()
                            .foregroundStyle(Tokens.ink3)
                            .padding(.trailing, 22)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
                .padding(.leading, leading)
                .padding(.trailing, 16)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(expanded ? "expanded" : "collapsed")
        }
    }
}

// MARK: - icons

/// The real icon of what a row stands for, as Finder shows it: an app's
/// icon, a folder's, or, for a folder inside an app's support or cache
/// folder, that app's. Cached per id and path.
@MainActor
enum ItemIcon {
    private static var cache: [String: NSImage] = [:]

    /// The icon for a suggestion or rule id ("rule.id:/path" or
    /// "rule.id:tool"), else for `path`.
    static func image(id: String? = nil, path: String? = nil) -> NSImage {
        let key = (id ?? "") + "\u{0}" + (path ?? "")
        if let hit = cache[key] { return hit }
        let image = resolve(id: id, path: path)
        cache[key] = image
        return image
    }

    private static func resolve(id: String?, path: String?) -> NSImage {
        let ws = NSWorkspace.shared
        let fm = FileManager.default
        var target = path
        if let id, let colon = id.firstIndex(of: ":") {
            let rest = String(id[id.index(after: colon)...])
            if rest.hasPrefix("/") {
                target = rest
            } else if !rest.isEmpty {
                // A command rule's tool: its app when installed, else a
                // command-line tool.
                return app(named: rest).map { ws.icon(forFile: $0) } ?? ws.icon(for: .unixExecutable)
            }
        }
        guard let target, target.hasPrefix("/") else { return ws.icon(for: .folder) }
        if target.hasSuffix(".app"), fm.fileExists(atPath: target) { return ws.icon(forFile: target) }
        if let owner = owningApp(target) { return ws.icon(forFile: owner) }
        if fm.fileExists(atPath: target) { return ws.icon(forFile: target) }
        // Gone (emptied from the Trash): its kind's icon.
        let ext = URL(filePath: target).pathExtension
        if !ext.isEmpty { return ws.icon(for: UTType(filenameExtension: ext) ?? .data) }
        return ws.icon(for: .folder)
    }

    /// "/Applications/Docker.app" for "docker", when installed.
    private static func app(named name: String) -> String? {
        let fm = FileManager.default
        let want = name.lowercased() + ".app"
        for dir in ["/Applications", "/System/Applications", "/System/Applications/Utilities"] {
            if let hit = (try? fm.contentsOfDirectory(atPath: dir))?.first(where: { $0.lowercased() == want }) {
                return "\(dir)/\(hit)"
            }
        }
        return nil
    }

    /// The app a support or cache folder belongs to: ".../Application
    /// Support/Claude/..." → Claude.app, when installed.
    private static func owningApp(_ path: String) -> String? {
        for marker in ["/Library/Application Support/", "/Library/Caches/", "/Library/Containers/"] {
            guard let r = path.range(of: marker) else { continue }
            let name = String(path[r.upperBound...].prefix { $0 != "/" })
            guard !name.isEmpty else { continue }
            let last = name.split(separator: ".").last.map(String.init) ?? name
            if let app = app(named: name) ?? app(named: last) { return app }
        }
        return nil
    }
}

/// An item's real icon at `size`.
struct ItemIconView: View {
    var id: String? = nil
    var path: String? = nil
    var size: CGFloat = 32
    var dimmed = false

    var body: some View {
        Image(nsImage: ItemIcon.image(id: id, path: path))
            .resizable()
            .interpolation(.high)
            .aspectRatio(contentMode: .fit)
            .frame(width: size, height: size)
            .opacity(dimmed ? 0.5 : 1)
            .shadow(color: .black.opacity(0.12), radius: 1, y: 0.5)
            .accessibilityHidden(true)
    }
}
