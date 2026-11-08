import AppKit
import CoreText
@preconcurrency import GrainFFI

/// The map canvas's margins around the layout (the mockup's `.tm`): 6 pt
/// top, 20 pt sides and bottom. Rust lays out the canvas inside them.
enum MapGeometry {
    static let inset = NSEdgeInsets(top: 6, left: 20, bottom: 20, right: 20)
    /// Where the layout's (0, 0) sits on the canvas.
    static var origin: CGPoint { CGPoint(x: inset.left, y: inset.top) }
    /// The layout size for a canvas of `size`.
    static func layoutSize(canvas size: CGSize) -> CGSize {
        CGSize(width: max(0, size.width - inset.left - inset.right),
               height: max(0, size.height - inset.top - inset.bottom))
    }
    /// The block corner radius (design §5).
    static let radius: CGFloat = 12
}

/// What a block is filled with; resolved to colours per theme when drawn,
/// so one set of blocks draws correctly in either theme.
enum BlockPaint: Hashable, Sendable {
    /// A category tone (`nil`: unclassified, grey).
    case category(GrainCategory?, tone: Int)
    /// An age bucket, 0…4.
    case age(Int)
    /// A safety level (`nil`: none, grey).
    case safety(GrainSafety?)
    /// Free space and the unread area: transparent, ringed and hatched.
    case hatched
}

/// A block's resolved look in one theme.
struct BlockStyle: Equatable {
    var fill: RGBA
    var ink: RGBA
    /// The secondary lines' ink (context, percentage, sub): `ink` mixed
    /// into what the label sits on at the line's design opacity (60 %),
    /// raised until it gives 4.5:1 there. Opaque, so what is measured is
    /// what shows.
    var secondaryInk: RGBA
    var hatched: Bool
    var dimmed: Bool
    var hovered: Bool
    var focused: Bool
}

/// One block as drawn: canvas coordinates, text and paint, and the animated
/// properties the animator sets.
struct RenderBlock {
    var key: UInt64
    /// In canvas coordinates (the margins included), as drawn this frame.
    var rect: CGRect
    var name: String
    var context: String?
    var sizeText: String
    /// "{pct}% of disk", shown on the XL tier.
    var percentText: String?
    /// Free's and the unread area's notes under the size ("available",
    /// "+3.7 GB purgeable"), each shown whole or not at all.
    var subLines: [String] = []
    var paint: BlockPaint
    var locked = false
    /// Its category is still being read: no hover arrow.
    var scanning = false
    /// While being read, how far (0…1): a 3 pt line along the bottom edge
    /// in the block's ink at 22 %, as wide as this (design §27).
    var scanLine: Double?
    /// Fails the filter: drawn at 18 % (design §9.5).
    var dimmed = false
    var hovered = false
    var focused = false
    /// Animated.
    var opacity: Double = 1
    /// Animated, about the rect's centre.
    var scale: CGFloat = 1
    /// The zoom lift, 0…1: shadow up.
    var lift: CGFloat = 0
    /// The size the label is laid out for (the block's resting size while
    /// it moves, so labels don't reflow every frame); `nil` is `rect.size`.
    var labelSize: CGSize?
    var showsLabel = true
    /// The fly-to's highlight: how far through its rings, in rings
    /// (0 ..< `Motion.Pulse.count`); `nil` when not pulsing.
    var pulse: Double?

    /// Not moving: drawn at full opacity, unscaled, unlifted, its label laid
    /// out for its rect. Blocks at rest don't overlap (a treemap).
    var isAtRest: Bool {
        opacity >= 0.999 && scale == 1 && lift == 0 && (labelSize == nil || labelSize == rect.size)
    }
}

extension RenderBlock {
    /// A Rust block at its place on the canvas. `total` is the level's bytes
    /// (the percentage's base), `parent` the level's name ("of disk" at the
    /// root), `purgeable` the disk's (for Free's second line).
    init(_ b: MapBlock, paint: BlockPaint, total: UInt64, parent: String?, purgeable: UInt64?, binary: Bool,
         origin: CGPoint = MapGeometry.origin) {
        let rect = CGRect(x: origin.x + CGFloat(b.x), y: origin.y + CGFloat(b.y), width: CGFloat(b.w),
                          height: CGFloat(b.h))
        let size = ByteFormat.string(b.bytes, binary: binary)
        switch b.kind {
        case .free:
            let purge = purgeable.flatMap { $0 > 0 ? "+\(ByteFormat.string($0, binary: binary)) purgeable" : nil }
            self.init(key: b.key, rect: rect, name: "Free", sizeText: size,
                      subLines: ["available"] + (purge.map { [$0] } ?? []), paint: paint)
        case .unscanned:
            self.init(key: b.key, rect: rect, name: "Scanning…", sizeText: size, subLines: ["not yet read"],
                      paint: paint)
        case .item, .more:
            let pct = total == 0 ? 0 : Int((Double(b.bytes) / Double(total) * 100).rounded())
            self.init(key: b.key, rect: rect, name: b.name, context: b.context, sizeText: size,
                      percentText: "\(pct)% of \(parent ?? "disk")", paint: paint, locked: b.locked,
                      dimmed: !b.matches)
        }
    }
}

/// What one draw put on screen, for the UI audit (Task 40).
struct FrameRecord {
    var theme: ThemeID
    /// Every block's label (block-local: the rect's top-left is its origin),
    /// its rect and the colours it was drawn in.
    var labels: [Entry]

    typealias Entry = (label: BlockLabel, rect: CGRect, fill: RGBA, ink: RGBA, secondaryInk: RGBA, dimmed: Bool,
                       hovered: Bool)

    /// The colour `line` of `entry` was drawn in.
    static func ink(of line: LabelLine, in entry: Entry) -> RGBA {
        line.alpha < 1 ? entry.secondaryInk : entry.ink
    }

    /// What `entry`'s label sits on, as it shows on screen: its fill over
    /// the sheet; for a hatched block (Free, the unread area) the sheet
    /// itself and a hatch line over it. Every one must give the ink 4.5:1.
    func backgrounds(of entry: Entry) -> [RGBA] {
        Self.backgrounds(fill: entry.fill, theme: theme)
    }

    /// What a label on `fill` sits on in `theme` (see `backgrounds(of:)`).
    static func backgrounds(fill: RGBA, theme: ThemeID) -> [RGBA] {
        let sheet = Tokens.rgba(.sheet, theme: theme)
        guard fill.a == 0 else { return [fill.composited(over: sheet)] }
        return [sheet, Tokens.rgba(.line, theme: theme).composited(over: sheet)]
    }
}

/// Draws the map with CoreGraphics and CoreText into a top-left-origin
/// (y down) context: a SwiftUI `Canvas`, or a flipped bitmap in tests.
enum MapRenderer {
    /// The 4 % hover brightening (design §5).
    static let hoverBrightness = 1.04
    /// Dimmed blocks' opacity (design §9.5).
    static let dimmedOpacity = 0.18

    /// `r`'s colours in `theme`.
    static func style(for r: RenderBlock, theme: ThemeID) -> BlockStyle {
        var fill: RGBA, ink: RGBA, hatched = false
        switch r.paint {
        case let .category(c, tone):
            fill = c.map { Palette.fill($0, tone: tone, theme: theme) } ?? Palette.fill(.gray, tone: tone, theme: theme)
            ink = c.map { Palette.ink($0, theme: theme) } ?? Palette.ink(.gray, theme: theme)
        case let .age(bucket):
            (fill, ink) = Palette.age(bucket, theme: theme)
        case let .safety(s):
            if let s {
                (fill, ink) = Palette.safety(s, theme: theme)
            } else {
                (fill, ink) = (Palette.fill(.gray, tone: 2, theme: theme), Palette.ink(.gray, theme: theme))
            }
        case .hatched:
            // `ink2`, not the mockup's `ink3`: the mockup's `ink3` was 4.16:1
            // on the light sheet and 3.5:1 (light) / 3.8:1 (dark) on a hatch
            // line; `ink2` keeps a margin on both.
            (fill, ink, hatched) = (RGBA(r: 0, g: 0, b: 0, a: 0), Tokens.rgba(.ink2, theme: theme), true)
        }
        if r.hovered && !hatched {
            // Brighten only while the label keeps 4.5:1 (the light age stop
            // for 1–2 years would drop to 4.3:1); the arrow still shows.
            let lit = fill.brightened(by: hoverBrightness)
            if Contrast.ratio(lit, ink) >= 4.5 { fill = lit }
        }
        let secondary = secondaryInk(ink, on: FrameRecord.backgrounds(fill: fill, theme: theme))
        return BlockStyle(fill: fill, ink: ink, secondaryInk: secondary, hatched: hatched, dimmed: r.dimmed,
                          hovered: r.hovered, focused: r.focused)
    }

    /// The secondary lines' design opacity (the mockup's 60–62 %).
    static let secondaryOpacity = 0.6

    /// `ink` mixed into `backgrounds[0]` at `secondaryOpacity`, or the
    /// least stronger mix that gives at least 4.5:1 on every background
    /// (spec: every block label line ≥ 4.5:1). Resolved once per style per
    /// frame, so the search costs nothing per block.
    static func secondaryInk(_ ink: RGBA, on backgrounds: [RGBA]) -> RGBA {
        guard let base = backgrounds.first else { return ink }
        func mix(_ a: Double) -> RGBA { ink.opacity(a).composited(over: base) }
        func passes(_ c: RGBA) -> Bool { backgrounds.allSatisfy { Contrast.ratio(c, $0) >= 4.5 } }
        if passes(mix(secondaryOpacity)) { return mix(secondaryOpacity) }
        guard passes(ink) else { return ink }
        var (low, high) = (secondaryOpacity, 1.0)
        for _ in 0..<16 {
            let mid = (low + high) / 2
            if passes(mix(mid)) { high = mid } else { low = mid }
        }
        return mix(high)
    }

    /// `r`'s label, block-local, from the cache.
    static func label(for r: RenderBlock, scale: CGFloat = 2) -> BlockLabel {
        let size = r.labelSize ?? r.rect.size
        // Most blocks of a crowded level have no label: skip the cache.
        if MapLabelLayout.tier(width: size.width, height: size.height) == .none { return .empty }
        let key = LabelCache.Key(name: r.name, context: r.context, sizeText: r.sizeText, percentText: r.percentText,
                                 subLines: r.subLines, w: Int32((size.width * 4).rounded()),
                                 h: Int32((size.height * 4).rounded()), locked: r.locked,
                                 scale: Int8(min(max(scale, 1), 4).rounded()))
        return labels.value(for: key) {
            MapLabelLayout.layout(name: r.name, context: r.context, sizeText: r.sizeText, percentText: r.percentText,
                                  subLines: r.subLines, rect: CGRect(origin: .zero, size: size), locked: r.locked,
                                  scale: scale)
        }
    }

    /// Draw `blocks` in order (later ones on top) on a canvas of `size`.
    ///
    /// One draw runs at a time in the process, inside `RenderLock` (the
    /// CoreGraphics cross-thread antialiasing bug). The app draws on the
    /// main thread only, so the lock is uncontended there.
    @discardableResult
    static func draw(_ blocks: [RenderBlock], in cg: CGContext, theme: ThemeID, size: CGSize,
                     scale: CGFloat = 2) -> FrameRecord {
        RenderLock.run { drawLocked(blocks, in: cg, theme: theme, size: size, scale: scale) }
    }

    private static func drawLocked(_ blocks: [RenderBlock], in cg: CGContext, theme: ThemeID, size: CGSize,
                                   scale: CGFloat) -> FrameRecord {
        var record = FrameRecord(theme: theme, labels: [])
        record.labels.reserveCapacity(blocks.count)
        let visible = CGRect(origin: .zero, size: size).insetBy(dx: -16, dy: -16)
        let colours = Colours(theme: theme)
        cg.saveGState()
        defer { cg.restoreGState() }
        // Styles are few (a palette): resolve each once per frame.
        var styleIndex: [UInt64: Int] = [:]
        var styles: [Resolved] = []
        var drawn: [Drawn] = []
        drawn.reserveCapacity(blocks.count)
        var atRest = true
        blocks.withUnsafeBufferPointer { blocks in
            for i in blocks.indices {
                let key = styleKey(blocks[i])
                let s: Int
                if let hit = styleIndex[key] {
                    s = hit
                } else {
                    let style = style(for: blocks[i], theme: theme)
                    s = styles.count
                    styles.append(Resolved(style: style, fill: style.fill.cgColor))
                    styleIndex[key] = s
                }
                let style = styles[s].style
                let rect = blocks[i].rect
                let label = blocks[i].showsLabel ? label(for: blocks[i], scale: scale) : .empty
                record.labels.append((label, rect, style.fill, style.ink, style.secondaryInk, style.dimmed,
                                      blocks[i].hovered))
                guard blocks[i].opacity > 0.001, rect.width > 0, rect.height > 0, rect.intersects(visible) else {
                    continue
                }
                atRest = atRest && blocks[i].isAtRest
                drawn.append(Drawn(index: i, rect: rect, style: s, labelled: label.tier != .none))
            }
        }
        if atRest {
            drawAtRest(blocks, drawn, labels: record.labels, styles: styles, colours: colours, in: cg, scale: scale)
        } else {
            for d in drawn {
                drawBlock(blocks[d.index], style: styles[d.style].style, label: record.labels[d.index].label,
                          colours: colours, in: cg, scale: scale)
            }
        }
        cg.setAlpha(1)
        for d in drawn {
            if let pulse = blocks[d.index].pulse { pulseRing(d.rect, phase: pulse, colours: colours, in: cg) }
        }
        return record
    }

    /// The fly-to's ring (design §9.4): each of `Motion.Pulse.count` rings
    /// grows from the block's edge out to 10 pt over 1.1 s (ease-out),
    /// fading as it goes.
    static func pulseRing(_ rect: CGRect, phase: Double, colours: Colours, in cg: CGContext) {
        guard phase >= 0, phase < Double(Motion.Pulse.count) else { return }
        let t = phase - phase.rounded(.down)
        let eased = 1 - (1 - t) * (1 - t)
        let grow = Motion.Pulse.radius.lowerBound
            + (Motion.Pulse.radius.upperBound - Motion.Pulse.radius.lowerBound) * CGFloat(eased)
        let radius = min(MapGeometry.radius, min(rect.width, rect.height) / 2) + grow
        cg.saveGState()
        cg.setAlpha(CGFloat(1 - eased))
        cg.setLineWidth(2)
        cg.setStrokeColor(colours.accent)
        cg.addPath(CGPath(roundedRect: rect.insetBy(dx: -grow, dy: -grow), cornerWidth: radius,
                          cornerHeight: radius, transform: nil))
        cg.strokePath()
        cg.restoreGState()
    }

    /// A block's paint and state flags as one integer: hashed 2,000 times
    /// a frame, it must be cheap.
    private static func styleKey(_ r: RenderBlock) -> UInt64 {
        let paint: UInt64 = switch r.paint {
        case let .category(c, tone): 1 << 32 | UInt64(c?.rawValue ?? 0) << 8 | UInt64(UInt8(truncatingIfNeeded: tone))
        case let .age(bucket): 2 << 32 | UInt64(UInt8(truncatingIfNeeded: bucket))
        case let .safety(s): 3 << 32 | UInt64(s?.rawValue ?? 0)
        case .hatched: 4 << 32
        }
        let flags: UInt64 = (r.hovered ? 1 : 0) | (r.dimmed ? 2 : 0) | (r.focused ? 4 : 0)
        return paint | flags << 40
    }

    private struct Resolved {
        var style: BlockStyle
        var fill: CGColor
    }

    /// A block that is drawn this frame.
    private struct Drawn {
        var index: Int
        var rect: CGRect
        var style: Int
        var labelled: Bool
    }

    // MARK: - blocks

    struct Colours {
        let line, line2, accent, accentSoft: CGColor
        init(theme: ThemeID) {
            line = Tokens.rgba(.line, theme: theme).cgColor
            line2 = Tokens.rgba(.line2, theme: theme).cgColor
            accent = Tokens.rgba(.accent, theme: theme).cgColor
            accentSoft = Tokens.rgba(.accentSoft, theme: theme).cgColor
        }
    }

    private static func path(_ rect: CGRect) -> (CGPath, CGFloat) {
        let radius = min(MapGeometry.radius, min(rect.width, rect.height) / 2)
        return (CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil), radius)
    }

    /// Below this short side a settled block is drawn as a plain rect:
    /// CoreGraphics fills a curved path in about 3 µs and a rect in under
    /// 1 µs, and a crowded level has thousands of these (Rust's own
    /// layouts never go below 90 × 56 pt, so the map never shows one).
    static let tinySide: CGFloat = 24

    /// A settled map, where no blocks overlap: the fills, then the labels,
    /// then the focus rings on top.
    private static func drawAtRest(_ blocks: [RenderBlock], _ drawn: [Drawn], labels: [FrameRecord.Entry],
                                   styles: [Resolved], colours: Colours, in cg: CGContext, scale: CGFloat) {
        var alpha: CGFloat = -1, fill = -1
        func set(alpha a: CGFloat) {
            if a != alpha {
                cg.setAlpha(a)
                alpha = a
            }
        }
        // Tiny blocks wait to be filled together, a colour at a time.
        var tiny = [[CGRect]](repeating: [], count: styles.count)
        for d in drawn {
            let rect = d.rect, style = styles[d.style].style
            if !style.hatched && min(rect.width, rect.height) < tinySide {
                tiny[d.style].append(rect)
                continue
            }
            set(alpha: style.dimmed ? dimmedOpacity : 1)
            if style.hatched {
                let (p, radius) = path(rect)
                hatch(rect, path: p, radius: radius, colours: colours, in: cg)
                fill = -1
                continue
            }
            if d.style != fill {
                cg.setFillColor(styles[d.style].fill)
                fill = d.style
            }
            cg.addPath(path(rect).0)
            cg.fillPath()
        }
        // One call per rect (CoreGraphics fills a many-rect path far slower
        // than the rects one by one), without antialiasing: a few points
        // wide, they look the same and fill three times faster.
        cg.setShouldAntialias(false)
        for (s, rects) in tiny.enumerated() where !rects.isEmpty {
            set(alpha: styles[s].style.dimmed ? dimmedOpacity : 1)
            cg.setFillColor(styles[s].fill)
            for rect in rects { cg.fill(rect) }
        }
        cg.setShouldAntialias(true)
        for d in drawn where blocks[d.index].scanLine != nil {
            let style = styles[d.style].style
            set(alpha: style.dimmed ? dimmedOpacity : 1)
            scanLine(blocks[d.index], path: path(d.rect).0, ink: style.ink, in: cg)
        }
        for d in drawn where d.labelled {
            let style = styles[d.style].style
            set(alpha: style.dimmed ? dimmedOpacity : 1)
            drawText(blocks[d.index], style: style, label: labels[d.index].label, in: cg, scale: scale)
        }
        for d in drawn where styles[d.style].style.focused {
            let rect = d.rect
            set(alpha: styles[d.style].style.dimmed ? dimmedOpacity : 1)
            focusRing(rect, radius: path(rect).1, colours: colours, in: cg)
        }
        cg.setAlpha(1)
    }

    /// One block on its own, as it moves: scaled, lifted, faded.
    private static func drawBlock(_ r: RenderBlock, style: BlockStyle, label: BlockLabel, colours: Colours,
                                  in cg: CGContext, scale: CGFloat) {
        let rect = r.rect
        cg.saveGState()
        defer { cg.restoreGState() }
        if r.scale != 1 {
            cg.translateBy(x: rect.midX, y: rect.midY)
            cg.scaleBy(x: r.scale, y: r.scale)
            cg.translateBy(x: -rect.midX, y: -rect.midY)
        }
        cg.setAlpha(CGFloat(r.opacity * (style.dimmed ? dimmedOpacity : 1)))
        let (path, radius) = path(rect)
        if style.hatched {
            hatch(rect, path: path, radius: radius, colours: colours, in: cg)
        } else {
            if r.lift > 0 {
                cg.setShadow(offset: CGSize(width: 0, height: 6 * r.lift), blur: 18 * r.lift,
                             color: CGColor(gray: 0, alpha: 0.22 * r.lift))
            }
            cg.setFillColor(style.fill.cgColor)
            cg.addPath(path)
            cg.fillPath()
            if r.lift > 0 { cg.setShadow(offset: .zero, blur: 0, color: nil) }
            scanLine(r, path: path, ink: style.ink, in: cg)
        }
        if style.focused { focusRing(rect, radius: radius, colours: colours, in: cg) }
        guard label.tier != .none else { return }
        let moving = (r.labelSize ?? rect.size) != rect.size
        if moving {
            // A label laid out for the resting size, cut to the moving rect.
            cg.addPath(path)
            cg.clip()
        }
        drawText(r, style: style, label: label, in: cg, scale: scale)
    }

    /// A block still being read: the line along its bottom edge, as wide as
    /// its fraction, with a rounded leading end (mockup `.sb`), inside the
    /// block's corners.
    private static func scanLine(_ r: RenderBlock, path: CGPath, ink: RGBA, in cg: CGContext) {
        guard let fraction = r.scanLine, fraction > 0 else { return }
        let rect = r.rect, h = Motion.Scan.lineHeight
        let line = CGRect(x: rect.minX, y: rect.maxY - h, width: rect.width * min(fraction, 1), height: h)
        cg.saveGState()
        cg.addPath(path)
        cg.clip()
        cg.setFillColor(ink.opacity(Motion.Scan.lineOpacity).cgColor)
        let radius = min(2, line.width / 2)
        cg.addPath(CGPath(roundedRect: line.insetBy(dx: -radius, dy: 0).offsetBy(dx: -radius, dy: 0),
                          cornerWidth: radius, cornerHeight: radius, transform: nil))
        cg.fillPath()
        cg.restoreGState()
    }

    /// The focus ring: 2 pt accent over a 5 pt `accentSoft` ring, outside
    /// the block.
    private static func focusRing(_ rect: CGRect, radius: CGFloat, colours: Colours, in cg: CGContext) {
        cg.setLineWidth(5)
        cg.setStrokeColor(colours.accentSoft)
        cg.addPath(CGPath(roundedRect: rect.insetBy(dx: -2.5, dy: -2.5), cornerWidth: radius + 2.5,
                          cornerHeight: radius + 2.5, transform: nil))
        cg.strokePath()
        cg.setLineWidth(2)
        cg.setStrokeColor(colours.accent)
        cg.addPath(CGPath(roundedRect: rect.insetBy(dx: -1, dy: -1), cornerWidth: radius + 1,
                          cornerHeight: radius + 1, transform: nil))
        cg.strokePath()
    }

    /// The label's lines, the lock, and on hover the arrow.
    private static func drawText(_ r: RenderBlock, style: BlockStyle, label: BlockLabel, in cg: CGContext,
                                 scale: CGFloat) {
        let rect = r.rect
        for line in label.lines {
            cg.setFillColor((line.alpha < 1 ? style.secondaryInk : style.ink).cgColor)
            // The text matrix flips CoreText's y-up runs into the canvas and
            // carries the line's origin.
            cg.textMatrix = CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: rect.minX + line.origin.x,
                                              ty: rect.minY + line.origin.y)
            for run in line.runs {
                CTFontDrawGlyphs(run.font, run.glyphs, run.positions, run.glyphs.count, cg)
            }
        }
        if let lock = label.lock {
            SymbolMask.draw("lock.fill", in: lock.offsetBy(dx: rect.minX, dy: rect.minY),
                            pointSize: label.lockPoints, colour: style.ink.opacity(0.7), scale: scale, in: cg)
        }
        if r.hovered, !r.scanning, !style.hatched, let arrow = label.arrow, !label.overlapsArrow {
            SymbolMask.draw("arrow.up.right", in: arrow.offsetBy(dx: rect.minX, dy: rect.minY), pointSize: 15,
                            colour: style.ink.opacity(0.65), scale: scale, in: cg)
        }
    }

    /// Free space and the unread area: an inset 1 pt `line2` ring and 135°
    /// hatching, 1 pt `line` strokes every 8 pt, anchored to the canvas so
    /// it doesn't crawl as the block moves.
    private static func hatch(_ rect: CGRect, path: CGPath, radius: CGFloat, colours: Colours, in cg: CGContext) {
        cg.saveGState()
        cg.addPath(path)
        cg.clip()
        cg.setStrokeColor(colours.line)
        cg.setLineWidth(1)
        let step = 8 * CGFloat(2).squareRoot()
        var c = ((rect.minX + rect.minY) / step).rounded(.down) * step
        while c < rect.maxX + rect.maxY {
            // x + y = c runs bottom-left to top-right.
            cg.move(to: CGPoint(x: c - rect.minY, y: rect.minY))
            cg.addLine(to: CGPoint(x: c - rect.maxY, y: rect.maxY))
            c += step
        }
        cg.strokePath()
        cg.restoreGState()
        let ring = rect.insetBy(dx: 0.5, dy: 0.5)
        let r = max(0, radius - 0.5)
        cg.setStrokeColor(colours.line2)
        cg.setLineWidth(1)
        cg.addPath(CGPath(roundedRect: ring, cornerWidth: r, cornerHeight: r, transform: nil))
        cg.strokePath()
    }

    private static let labels = LabelCache()
}

/// Laid-out labels by text and size, shared by every draw: a frame redraws
/// mostly the same labels.
private final class LabelCache: @unchecked Sendable {
    struct Key: Hashable {
        var name: String
        var context: String?
        var sizeText: String
        var percentText: String?
        var subLines: [String]
        var w, h: Int32
        var locked: Bool
        var scale: Int8
    }

    private let lock = NSLock()
    private var entries: [Key: BlockLabel] = [:]
    private let limit = 8_192

    func value(for key: Key, make: () -> BlockLabel) -> BlockLabel {
        lock.lock()
        if let hit = entries[key] {
            lock.unlock()
            return hit
        }
        lock.unlock()
        let made = make()
        lock.lock()
        if entries.count >= limit { entries.removeAll(keepingCapacity: true) }
        entries[key] = made
        lock.unlock()
        return made
    }
}

// MARK: - SF Symbols as masks

/// SF Symbols drawn into the map: rendered once per size into a greyscale
/// mask, then filled through it in the block's ink.
enum SymbolMask {
    private struct Key: Hashable {
        var name: String
        var points: Int
        var weight: CGFloat
        var scale: Int
    }

    private static let lock = NSLock()
    nonisolated(unsafe) private static var masks: [Key: CGImage] = [:]
    nonisolated(unsafe) private static var sizes: [Key: CGSize] = [:]

    private static func symbol(_ name: String, pointSize: CGFloat, weight: NSFont.Weight) -> NSImage? {
        NSImage(systemSymbolName: name, accessibilityDescription: nil)?
            .withSymbolConfiguration(.init(pointSize: pointSize, weight: weight))
    }

    /// The symbol's size at `pointSize`.
    static func size(_ name: String, pointSize: CGFloat, weight: NSFont.Weight) -> CGSize? {
        let key = Key(name: name, points: Int((pointSize * 10).rounded()), weight: weight.rawValue, scale: 0)
        lock.lock()
        defer { lock.unlock() }
        if let hit = sizes[key] { return hit }
        guard let image = symbol(name, pointSize: pointSize, weight: weight) else { return nil }
        sizes[key] = image.size
        return image.size
    }

    /// Fill `colour` through the symbol, fitted and centred in `rect`.
    static func draw(_ name: String, in rect: CGRect, pointSize: CGFloat, colour: RGBA, scale: CGFloat,
                     weight: NSFont.Weight = .semibold, in cg: CGContext) {
        guard let mask = mask(name, pointSize: pointSize, weight: weight, scale: scale) else { return }
        let w = CGFloat(mask.width) / max(scale, 1), h = CGFloat(mask.height) / max(scale, 1)
        let f = min(1, rect.width / max(w, 1), rect.height / max(h, 1))
        let box = CGRect(x: rect.midX - w * f / 2, y: rect.midY - h * f / 2, width: w * f, height: h * f)
        cg.saveGState()
        // Images draw bottom-up: flip about the box.
        cg.translateBy(x: box.minX, y: box.maxY)
        cg.scaleBy(x: 1, y: -1)
        let local = CGRect(origin: .zero, size: box.size)
        cg.clip(to: local, mask: mask)
        cg.setFillColor(colour.cgColor)
        cg.fill(local)
        cg.restoreGState()
    }

    private static func mask(_ name: String, pointSize: CGFloat, weight: NSFont.Weight, scale: CGFloat) -> CGImage? {
        let s = Int(min(max(scale, 1), 4).rounded())
        let key = Key(name: name, points: Int((pointSize * 10).rounded()), weight: weight.rawValue, scale: s)
        lock.lock()
        defer { lock.unlock() }
        if let hit = masks[key] { return hit }
        guard let image = symbol(name, pointSize: pointSize, weight: weight) else { return nil }
        let pw = max(1, Int((image.size.width * CGFloat(s)).rounded(.up)))
        let ph = max(1, Int((image.size.height * CGFloat(s)).rounded(.up)))
        // Draw the template symbol (black with alpha) into RGBA, then keep
        // its alpha as a greyscale mask: white paints.
        guard let rgba = CGContext(data: nil, width: pw, height: ph, bitsPerComponent: 8, bytesPerRow: pw * 4,
                                   space: CGColorSpaceCreateDeviceRGB(),
                                   bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
              let grey = CGContext(data: nil, width: pw, height: ph, bitsPerComponent: 8, bytesPerRow: pw,
                                   space: CGColorSpaceCreateDeviceGray(),
                                   bitmapInfo: CGImageAlphaInfo.none.rawValue)
        else { return nil }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: rgba, flipped: false)
        image.draw(in: CGRect(x: 0, y: 0, width: pw, height: ph))
        NSGraphicsContext.restoreGraphicsState()
        guard let src = rgba.data?.assumingMemoryBound(to: UInt8.self),
              let dst = grey.data?.assumingMemoryBound(to: UInt8.self) else { return nil }
        for i in 0..<(pw * ph) { dst[i] = src[i * 4 + 3] }
        let made = grey.makeImage()
        masks[key] = made
        return made
    }
}
