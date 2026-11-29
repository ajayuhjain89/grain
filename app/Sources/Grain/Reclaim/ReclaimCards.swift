import AppKit
import SwiftUI
import QuickLookThumbnailing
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

    /// The tint as a fill: flat, the same colour edge to edge (a glossy
    /// two-tone tile reads as decoration, not information).
    static func gradient(_ safety: GrainSafety, _ scheme: ColorScheme) -> LinearGradient {
        let c = Color(nsColor: base(safety, scheme))
        return LinearGradient(colors: [c, c], startPoint: .top, endPoint: .bottom)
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
        .accessibilityHidden(true)
    }

    private func fill(_ share: HeroShare) -> AnyShapeStyle {
        if let colour = share.colour { return AnyShapeStyle(colour) }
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
    /// The ring colour it names; `nil` when the chip names no part of a ring.
    var dot: AnyShapeStyle?
    var title: String
    var value: String
    /// Jump to the group the pill names.
    var action: (() -> Void)? = nil
    @State private var hovered = false

    var body: some View {
        if let action {
            Button(action: action) { chip }
                .buttonStyle(.plain)
                .onHover { hovered = $0 }
                .help("Go to \(title)")
                .accessibilityLabel("\(title), \(value)")
                .accessibilityHint("Goes to the group")
        } else {
            chip
        }
    }

    private var chip: some View {
        HStack(spacing: 6) {
            if let dot {
                Circle().fill(dot).frame(width: 8, height: 8).accessibilityHidden(true)
            }
            Text(title).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
            if !value.isEmpty {
                Text(value).auditText()
                    .font(.system(size: 12, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink)
            }
        }
        .fixedSize()
        .padding(.leading, 8)
        .padding(.trailing, 10)
        .padding(.vertical, 4)
        .background(hovered ? Tokens.active : Tokens.hover, in: Capsule())
        .contentShape(Capsule())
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

/// The real icon of what a row stands for, as Finder shows it, when it is
/// specific: an app's icon, the app owning a support or cache folder, a
/// command's tool, a file of a known kind. Plain folders and unknown files
/// have none: the row shows its kind's symbol instead (`IconKind`), so a
/// list of caches doesn't read as a wall of identical folders. Cached.
@MainActor
enum ItemIcon {
    private static var cache: [String: NSImage?] = [:]

    /// The specific icon for a suggestion or rule id ("rule.id:/path" or
    /// "rule.id:tool"), else for `path`; `nil` when only a generic one
    /// exists.
    static func image(id: String? = nil, path: String? = nil) -> NSImage? {
        let key = (id ?? "") + "\u{0}" + (path ?? "")
        if let hit = cache[key] { return hit }
        let image = resolve(id: id, path: path)
        cache[key] = image
        return image
    }

    private static func resolve(id: String?, path: String?) -> NSImage? {
        let ws = NSWorkspace.shared
        let fm = FileManager.default
        var target = path
        if let id, let colon = id.firstIndex(of: ":") {
            let rest = String(id[id.index(after: colon)...])
            if rest.hasPrefix("/") {
                target = rest
            } else if !rest.isEmpty {
                // A command rule's tool: its app when installed.
                return app(named: rest).map { ws.icon(forFile: $0) }
            }
        }
        guard let target, target.hasPrefix("/") else { return nil }
        if target.hasSuffix(".app"), fm.fileExists(atPath: target) { return ws.icon(forFile: target) }
        if let owner = owningApp(target) { return ws.icon(forFile: owner) }
        // A file of a known kind (an image, a disk image, a PDF): its icon.
        let ext = URL(filePath: target).pathExtension
        if !ext.isEmpty, let type = UTType(filenameExtension: ext), type != .data, !type.conforms(to: .directory) {
            return fm.fileExists(atPath: target) ? ws.icon(forFile: target) : ws.icon(for: type)
        }
        return nil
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

/// What a row holds, read from its words (title, rule id, path), for its
/// symbol tile when it has no specific icon: one symbol and one colour per
/// kind, so kinds tell apart at a glance.
enum IconKind: CaseIterable {
    case packages, builds, ai, browser, downloads, logs, memory, containers, backups, settings, caches, folder

    static func of(_ words: String) -> IconKind {
        let w = words.lowercased()
        func has(_ keys: String...) -> Bool { keys.contains { w.contains($0) } }
        if has("npm", "pip", "cargo", "brew", "pnpm", "yarn", "gem", "package", "node version", "registry", "maven",
               "gradle", "cocoapods", "go mod") { return .packages }
        if has("xcode", "derived", "build", "simulator", "toolchain", "compiler", "sdk") { return .builds }
        if has("model", " ai", "ai ", "llm", "ollama", "huggingface") { return .ai }
        if has("browser", "playwright", "puppeteer", "chrome", "safari", "firefox") { return .browser }
        if has("update", "installer", "download", ".dmg", "leftover") { return .downloads }
        if has("log", "diagnostic", "crash", "report") { return .logs }
        if has("swap", "sleep image", "memory", "/vm") { return .memory }
        if has("docker", "container", "virtual machine", "vm image") { return .containers }
        if has("snapshot", "backup", "time machine", "ios backup") { return .backups }
        if has("app data", "settings", "preferences", "support") { return .settings }
        if has("cache") { return .caches }
        return .folder
    }

    var symbol: String {
        switch self {
        case .packages: "shippingbox.fill"
        case .builds: "hammer.fill"
        case .ai: "cpu.fill"
        case .browser: "globe"
        case .downloads: "arrow.down.circle.fill"
        case .logs: "doc.text.fill"
        case .memory: "memorychip.fill"
        case .containers: "cube.fill"
        case .backups: "clock.arrow.circlepath"
        case .settings: "gearshape.fill"
        case .caches: "archivebox.fill"
        case .folder: "folder.fill"
        }
    }

    /// The tile's colour, by hue so neighbours differ (system colours).
    var colour: Color {
        switch self {
        case .packages: Color(nsColor: .systemBrown)
        case .builds: Color(nsColor: .systemBlue)
        case .ai: Color(nsColor: .systemPurple)
        case .browser: Color(nsColor: .systemTeal)
        case .downloads: Color(nsColor: .systemGreen)
        case .logs: Color(nsColor: .systemGray)
        case .memory: Color(nsColor: .systemIndigo)
        case .containers: Color(nsColor: .systemCyan)
        case .backups: Color(nsColor: .systemOrange)
        case .settings: Color(nsColor: .systemGray)
        case .caches: Color(nsColor: .systemMint)
        case .folder: Color(nsColor: .systemBlue)
        }
    }
}

/// A row's icon at `size`: the item's specific icon, else its kind's
/// symbol on a tile in the kind's colour (System Settings' style).
struct ItemIconView: View {
    var id: String? = nil
    var path: String? = nil
    /// The row's title: with the id and the path, what picks its kind.
    var name: String = ""
    var size: CGFloat = 32
    var dimmed = false

    var body: some View {
        Group {
            if let image = ItemIcon.image(id: id, path: path) {
                Image(nsImage: image)
                    .resizable()
                    .interpolation(.high)
                    .aspectRatio(contentMode: .fit)
                    .shadow(color: .black.opacity(0.12), radius: 1, y: 0.5)
            } else {
                let kind = IconKind.of([name, id ?? "", path ?? ""].joined(separator: " "))
                RoundedRectangle(cornerRadius: size * 0.24, style: .continuous)
                    .fill(kind.colour.gradient)
                    .padding(size * 0.06)
                    .overlay {
                        Image(systemName: kind.symbol)
                            .font(.system(size: size * 0.42, weight: .semibold))
                            .foregroundStyle(.white)
                    }
                    .shadow(color: .black.opacity(0.15), radius: 1, y: 0.5)
            }
        }
        .frame(width: size, height: size)
        .opacity(dimmed ? 0.5 : 1)
        .accessibilityHidden(true)
    }
}

/// A page with nothing to do (design 2026-11-20): a tinted badge, a title
/// and one line in a well, the same on every page.
struct EmptyStateCard<Action: View>: View {
    var symbol: String = "checkmark"
    var title: String
    var text: String
    @ViewBuilder var action: () -> Action
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(spacing: 0) {
            SymbolTile(symbol: symbol, fill: AnyShapeStyle(SafetyTint.gradient(.safe, scheme)), size: 52)
                .padding(.bottom, 14)
            Text(title).auditText()
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Tokens.ink)
            if !text.isEmpty {
                Text(text).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: 340)
                    .padding(.top, 4)
            }
            action()
                .padding(.top, 14)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 36)
        .padding(.horizontal, 24)
        .well()
        .accessibilityElement(children: .contain)
    }
}

extension EmptyStateCard where Action == EmptyView {
    init(symbol: String = "checkmark", title: String, text: String) {
        self.init(symbol: symbol, title: title, text: text, action: { EmptyView() })
    }
}

/// A file's Quick Look thumbnail (a photo's own picture, a PDF's first
/// page), as Finder shows it; its icon until the thumbnail is ready, or
/// when there is none. Thumbnails are cached per path and size.
struct ThumbnailView: View {
    let path: String
    var name: String = ""
    var size: CGFloat = 28
    @State private var image: NSImage?
    @Environment(\.displayScale) private var displayScale

    var body: some View {
        Group {
            if let image {
                Image(nsImage: image)
                    .resizable()
                    .interpolation(.high)
                    .aspectRatio(contentMode: .fill)
                    .frame(width: size, height: size)
                    .clipShape(RoundedRectangle(cornerRadius: size * 0.18, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: size * 0.18, style: .continuous)
                        .strokeBorder(Tokens.line2, lineWidth: 0.5))
            } else {
                ItemIconView(path: path, name: name, size: size)
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
        .task(id: path) { image = await Thumbnails.image(path, size: size, scale: displayScale) }
    }
}

/// Quick Look thumbnails, cached.
@MainActor
enum Thumbnails {
    private static var cache: [String: NSImage] = [:]

    static func image(_ path: String, size: CGFloat, scale: CGFloat) async -> NSImage? {
        let key = "\(path)\u{0}\(Int(size))"
        if let hit = cache[key] { return hit }
        let url = URL(filePath: path)
        guard FileManager.default.fileExists(atPath: path) else { return nil }
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: size, height: size),
                                                   scale: max(scale, 1), representationTypes: .thumbnail)
        guard let rep = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request) else {
            return nil
        }
        let image = rep.nsImage
        cache[key] = image
        return image
    }
}

/// How wide a page's content grows: wide enough to reach the inspector in
/// the usual windows (a fixed 860 pt left an empty band beside it), narrow
/// enough that rows stay readable on a big display.
enum PageLayout {
    static let maxWidth: CGFloat = 1120
}

/// A figure beside a page's ring: the value, and under it what it is in
/// small `ink3` ("72 GB" over "free"). Plain text, no pill: the hero's
/// facts read as a line of figures, not a row of badges.
struct HeroFact: View {
    let value: String
    let label: String

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(value).auditText()
                .font(.system(size: 15, weight: .semibold))
                .monospacedDigit()
                .tracking(-0.2)
                .foregroundStyle(Tokens.ink)
                .lineLimit(1)
                .fixedSize()
            Text(label).auditText()
                .font(.system(size: 11.5))
                .foregroundStyle(Tokens.ink3)
                .lineLimit(1)
                .fixedSize()
        }
        .accessibilityElement(children: .combine)
    }
}
