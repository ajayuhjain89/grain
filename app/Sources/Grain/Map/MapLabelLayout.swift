import AppKit
import CoreText

/// How much of a block's label shows, by the block's size (design §5, the
/// mockup's `label()`).
enum LabelTier: Sendable, Hashable {
    /// Name, context, a display-size number and "{pct}% of disk".
    case xl
    /// Name, context and a 24 pt number.
    case l
    /// Name and a 16 pt number.
    case m
    /// One line: "{name}  {size}".
    case s
    /// The size alone.
    case xs
    /// No label: the inspector and the accessibility element carry it.
    case none
}

/// One laid-out line of a block label, in the label's coordinates (the
/// block's top-left is the origin, y grows down). Sendable: its CoreText
/// objects are immutable.
struct LabelLine: @unchecked Sendable {
    /// What the line shows; each role has its own size and opacity.
    enum Role: Sendable, Hashable {
        case name, context, size, percent, sub
        /// The S tier's single "{name}  {size}" line.
        case nameAndSize
    }

    var text: String
    var font: CTFont
    /// The line box: its typographic width and the CSS line height.
    var frame: CGRect
    /// Each glyph run's image bounds (`CTRunGetImageBounds`), plus the lock
    /// glyph's rect when the line carries it.
    var glyphBounds: [CGRect]
    /// The size number, which never wraps.
    var isNumber: Bool
    var role: Role
    /// The design's ink opacity for this line: 1 for the name and size;
    /// below 1 (context 62 %, percentage and sub 60 %) marks a secondary
    /// line, which the renderer draws in the style's opaque
    /// `secondaryInk` (≥ 4.5:1 on its fill).
    var alpha: CGFloat
    /// The baseline origin to draw `line` at.
    var origin: CGPoint
    var line: CTLine
    /// The line's glyphs, shaped once: drawing them with
    /// `CTFontDrawGlyphs` costs a fraction of `CTLineDraw`.
    var runs: [GlyphRun]
    /// The name's last line, ending in "…" (the rest didn't fit).
    var truncatedLine = false
}

/// One run of a laid-out line: its font, glyphs and their positions from
/// the line's origin (CoreText's y-up text space).
struct GlyphRun: @unchecked Sendable {
    var font: CTFont
    var glyphs: [CGGlyph]
    var positions: [CGPoint]
}

/// A block's label, measured with CoreText: the renderer draws exactly these
/// lines, and the audit checks them (design §28).
struct BlockLabel: @unchecked Sendable {
    var tier: LabelTier
    var lines: [LabelLine]
    /// Where the hover arrow goes (L and XL only): 20 × 20 pt, 11 pt in from
    /// the bottom-right corner.
    var arrow: CGRect?
    var padding: NSEdgeInsets
    /// A line leaves the content rect (the block minus its padding).
    var clipped: Bool
    /// The arrow rect meets a glyph's bounds.
    var overlapsArrow: Bool
    /// The `lock.fill` glyph after the name, when the block is locked and
    /// the lock is on a shown line.
    var lock: CGRect?
    /// The lock symbol's point size (0.9 em of the name).
    var lockPoints: CGFloat = 0
    /// The name ends in "…": it needed more than its lines (on purpose; the
    /// tooltip, the inspector and VoiceOver carry it whole).
    var truncated = false
    /// A shown line ends inside a word (never, by construction: the audit
    /// checks it).
    var splitWord = false

    static let empty = BlockLabel(tier: .none, lines: [], arrow: nil, padding: NSEdgeInsetsZero,
                                  clipped: false, overlapsArrow: false, lock: nil)
}

/// The pure label layout: block size in, measured lines out.
///
/// One rule per tier (UI polish): every block of a tier draws its name in
/// the tier's one size (15, 13, 12 pt) with the tier's padding; the name
/// wraps only between words, on at most two lines (fewer when the block is
/// too short), and what doesn't fit ends in "…" on its last line, so no
/// word is ever split across lines and no text leaves its block. The size
/// never wraps. The optional lines (context, percentage, Free's notes) show
/// only whole, each on one line, when there is room left.
enum MapLabelLayout {
    /// The tier a `width × height` block gets (pinned values, Task 27): the
    /// largest it allows (`allows`). Straight-line, not a search over
    /// `tiers`: the renderer asks it for every block of every frame.
    static func tier(width w: CGFloat, height h: CGFloat) -> LabelTier {
        let area = w * h
        if area > 60_000 && h > 130 && w > 150 { return .xl }
        if area > 18_000 && h > 84 && w > 100 { return .l }
        if area > mMinArea && h >= mMinHeight && w > 72 { return .m }
        if w > 110 && h > 22 { return .s }
        if w > 46 && h > 30 { return .xs }
        return .none
    }

    /// The smallest M block: a name line (12 pt × 1.2) and the size (16 pt
    /// × 1.2) inside 10 pt padding, 53.6 pt, so the narrowest block the
    /// layout makes (90 × 56, design §26) shows its name.
    static let mMinHeight: CGFloat = 54
    static let mMinArea: CGFloat = 4_800

    /// The tiers from the largest down.
    static let tiers: [LabelTier] = [.xl, .l, .m, .s, .xs]

    /// Whether a `w × h` block is large enough for `tier` (the same values
    /// as `tier(width:height:)`, which a test checks).
    static func allows(_ tier: LabelTier, width w: CGFloat, height h: CGFloat) -> Bool {
        let area = w * h
        switch tier {
        case .xl: return area > 60_000 && h > 130 && w > 150
        case .l: return area > 18_000 && h > 84 && w > 100
        case .m: return area > mMinArea && h >= mMinHeight && w > 72
        case .s: return w > 110 && h > 22
        case .xs: return w > 46 && h > 30
        case .none: return true
        }
    }

    /// The label padding: 16 / 18 (14 / 14 below 150 pt wide) on large
    /// blocks, 10 / 12 on blocks taller than 40 pt, else 0 / 12.
    static func padding(width w: CGFloat, height h: CGFloat) -> NSEdgeInsets {
        if w * h > 18_000 && w > 100 {
            return w > 150 ? NSEdgeInsets(top: 16, left: 18, bottom: 16, right: 18)
                : NSEdgeInsets(top: 14, left: 14, bottom: 14, right: 14)
        }
        if h > 40 { return NSEdgeInsets(top: 10, left: 12, bottom: 10, right: 12) }
        return NSEdgeInsets(top: 0, left: 12, bottom: 0, right: 12)
    }

    /// The XL tier's size number: `min(48, 26 + √area / 26)` pt.
    static func xlSizePoints(area: CGFloat) -> CGFloat {
        min(48, 26 + area.squareRoot() / 26)
    }

    /// The side padding of a label that is the size alone, and of a name
    /// whose word doesn't fit the tier's padding (`fitWords`).
    static let xsInset: CGFloat = 6

    /// The name's one size at a tier that shows the name on its own lines.
    static func nameSize(_ tier: LabelTier) -> CGFloat {
        switch tier {
        case .xl: 15
        case .l: 13
        default: 12
        }
    }

    /// The one fallback for a name with a word wider than its block's
    /// content (text nits: "Unattributed", "Applications", "CoreSimulator"
    /// in a 90 pt M block): the side padding drops to `xsInset`, and if the
    /// word still doesn't fit, the name drops 1 pt too. Beyond that the
    /// word ends in "…" as before. Nil when no fallback is needed or it
    /// wouldn't make the word fit whole (then the tier's own rule stands).
    /// XL, L and M only: S is one line that cuts the name before the size.
    static func fitWords(_ name: String, tier: LabelTier, width w: CGFloat, padding pad: NSEdgeInsets,
                         locked: Bool) -> (NSEdgeInsets, CGFloat)? {
        guard tier == .xl || tier == .l || tier == .m else { return nil }
        let size = nameSize(tier)
        let words = name.split(whereSeparator: \.isWhitespace).map(String.init)
        guard !words.isEmpty else { return nil }
        /// The widest word at `points`, the lock joined to the last one.
        func widest(_ points: CGFloat) -> CGFloat {
            let font = Fonts.text(points, weight: .semibold)
            func width(_ text: String) -> CGFloat {
                CGFloat(CTLineGetTypographicBounds(
                    CTLineCreateWithAttributedString(Fonts.string(text, font: font)), nil, nil, nil))
            }
            let lock = locked ? width("\u{00A0}") + LockGlyph.size(fontSize: points).width : 0
            return words.enumerated().map { i, word in
                width(word) + (i == words.count - 1 ? lock : 0)
            }.max() ?? 0
        }
        let word = widest(size)
        if word <= w - pad.left - pad.right + 0.5 { return nil }
        var compact = pad
        compact.left = xsInset
        compact.right = xsInset
        let room = w - 2 * xsInset + 0.5
        if word <= room { return (compact, size) }
        if widest(size - 1) <= room { return (compact, size - 1) }
        return nil
    }

    /// The most lines a name takes, at every tier.
    static let maxNameLines = 2
    /// The S tier gives the name at least this much room ("Vi…"), else the
    /// size shows alone.
    static let sMinNameWidth: CGFloat = 24

    /// The hover arrow's side and its inset from the bottom-right corner.
    static let arrowSide: CGFloat = 20
    static let arrowInset: CGFloat = 11

    /// Lay out a label for `rect`. `scale` is the backing scale, for
    /// snapping baselines to device pixels. `subLines` are Free's (and the
    /// unread area's) notes under the size, each shown whole on its own
    /// line or not at all; on a wide block they join on one line with " · ".
    static func layout(name: String, context: String?, sizeText: String, percentText: String?,
                       subLines: [String] = [], rect: CGRect, locked: Bool, scale: CGFloat) -> BlockLabel {
        let w = rect.width, h = rect.height
        let tier = tier(width: w, height: h)
        var pad = padding(width: w, height: h)
        var nameSize = nameSize(tier)
        if let fitted = fitWords(name, tier: tier, width: w, padding: pad, locked: locked) {
            (pad, nameSize) = fitted
        }
        guard tier != .none else {
            return BlockLabel(tier: .none, lines: [], arrow: nil, padding: pad, clipped: false,
                              overlapsArrow: false, lock: nil)
        }
        let content = CGRect(x: rect.minX + pad.left, y: rect.minY + pad.top,
                             width: max(0, w - pad.left - pad.right), height: max(0, h - pad.top - pad.bottom))
        // The size alone (XS, or a tier that falls back to it) sits in 6 pt
        // side padding: the narrowest blocks have room for it.
        let sizeOnly = CGRect(x: rect.minX + xsInset, y: content.minY, width: max(0, w - 2 * xsInset),
                              height: content.height)
        var b = Stack(content: content, scale: max(scale, 1))
        var shown = tier
        switch tier {
        case .xl:
            let size = xlSizePoints(area: w * h)
            b.title(name, size: nameSize, locked: locked, reserve: size * 1.05 + 4)
            if let context { b.optional(context, size: 12, role: .context, reserve: size * 1.05 + 4) }
            b.number(sizeText, size: size, lineHeight: 1.05, gap: 4)
            if let percentText { b.optional(percentText, size: 12, role: .percent, gap: 6) }
            b.notes(subLines, size: 12, gap: 6)
        case .l:
            b.title(name, size: nameSize, locked: locked, reserve: 24 * 1.2 + 4)
            if let context { b.optional(context, size: 11, role: .context, reserve: 24 * 1.2 + 4) }
            b.number(sizeText, size: 24, lineHeight: 1.2, gap: 4)
            b.notes(subLines, size: 12, gap: 2)
        case .m:
            b.title(name, size: nameSize, locked: locked, reserve: 16 * 1.2)
            b.number(sizeText, size: 16, lineHeight: 1.2, gap: 0)
            b.notes(subLines, size: 11, gap: 0)
        case .s:
            if !b.nameAndSize(name, sizeText, size: 12, locked: locked) {
                b = Stack(content: sizeOnly, scale: max(scale, 1))
                b.centredNumber(sizeText, size: 11)
                shown = .xs
            }
        case .xs:
            b = Stack(content: sizeOnly, scale: max(scale, 1))
            b.centredNumber(sizeText, size: 11)
        case .none:
            break
        }
        // No room for even one name line (a block just over a tier's
        // threshold): the size alone, as XS.
        if (shown == .xl || shown == .l || shown == .m), !b.titled {
            b = Stack(content: sizeOnly, scale: max(scale, 1))
            b.centredNumber(sizeText, size: 11)
            shown = .xs
        }
        var arrow: CGRect?
        if shown == .xl || shown == .l {
            arrow = CGRect(x: rect.maxX - arrowInset - arrowSide, y: rect.maxY - arrowInset - arrowSide,
                           width: arrowSide, height: arrowSide)
        }
        let bounds = shown == .xs ? sizeOnly : content
        let outside = b.lines.contains { !bounds.insetBy(dx: -0.5, dy: -0.5).contains($0.frame) }
        // A size too wide for an XS block even shrunk: no label (the
        // tooltip and VoiceOver have it) rather than text past the block.
        if shown == .xs, outside {
            return BlockLabel(tier: .none, lines: [], arrow: nil, padding: pad, clipped: false,
                              overlapsArrow: false, lock: nil)
        }
        let overlaps = arrow.map { a in b.lines.contains { $0.glyphBounds.contains { $0.intersects(a) } } } ?? false
        return BlockLabel(tier: shown, lines: b.lines, arrow: arrow, padding: pad, clipped: outside,
                          overlapsArrow: overlaps, lock: b.lock, lockPoints: b.lockPoints, truncated: b.truncated,
                          splitWord: b.splitWord)
    }
}

// MARK: - the line stack

/// Lines laid out top to bottom inside a content rect.
private struct Stack {
    let content: CGRect
    let scale: CGFloat
    var y: CGFloat
    var lines: [LabelLine] = []
    /// The name ends in "…".
    var truncated = false
    /// The name had room for a line (it may be empty).
    var titled = false
    /// A shown line ended inside a word.
    var splitWord = false
    var lock: CGRect?
    var lockPoints: CGFloat = 0

    init(content: CGRect, scale: CGFloat) {
        self.content = content
        self.scale = scale
        y = content.minY
    }

    /// Room below `y`, less `reserve` kept for what must follow.
    private func room(reserve: CGFloat) -> CGFloat { content.maxY + 0.5 - y - reserve }

    /// The name: the tier's size, wrapping between words on up to
    /// `maxNameLines` lines (as many as fit above `reserve`), the last one
    /// ending in "…" when the rest doesn't fit, with the lock after it when
    /// `locked` (kept after the "…" too).
    mutating func title(_ name: String, size: CGFloat, locked: Bool, reserve: CGFloat) {
        let box = size * 1.2
        let maxLines = min(MapLabelLayout.maxNameLines, Int((room(reserve: reserve) / box).rounded(.down)))
        guard maxLines > 0 else { return }
        titled = true
        let font = Fonts.text(size, weight: .semibold)
        var placed = wrap(name, font: font, size: size, maxLines: maxLines, suffix: lockSuffix(locked, size, font))
        if locked, let (i, r) = LockGlyph.locate(in: placed) {
            lock = r
            lockPoints = LockGlyph.pointSize(fontSize: size)
            placed[i].glyphBounds.append(r)
        }
        lines += placed
    }

    /// A no-break space and the lock, joined to the name when `locked`.
    private func lockSuffix(_ locked: Bool, _ size: CGFloat, _ font: CTFont) -> NSAttributedString {
        let out = NSMutableAttributedString()
        if locked {
            out.append(Fonts.string("\u{00A0}", font: font))
            out.append(LockGlyph.attachment(fontSize: size, font: font))
        }
        return out
    }

    /// An optional line (the context, the percentage): shown only whole on
    /// one line, with `reserve` left below it, else left out (the
    /// inspector has it).
    mutating func optional(_ text: String, size: CGFloat, role: LabelLine.Role, gap: CGFloat = 0,
                           reserve: CGFloat = 0) {
        let font = Fonts.text(size, weight: .regular)
        let line = CTLineCreateWithAttributedString(Fonts.string(text, font: font))
        guard lineWidth(line) <= content.width + 0.5, room(reserve: reserve) >= gap + size * 1.2 else { return }
        y += gap
        lines.append(place(line, text: text, font: font, size: size, lineHeight: 1.2, role: role, alpha: 0.62,
                           number: false))
        if role != .context { lines[lines.count - 1].alpha = 0.6 }
    }

    /// Free's notes under the size: joined on one line with " · " when
    /// that fits, else one per line; each shown only whole, top down, while
    /// there is room.
    mutating func notes(_ notes: [String], size: CGFloat, gap: CGFloat) {
        guard !notes.isEmpty else { return }
        let joined = notes.joined(separator: " · ")
        let font = Fonts.text(size, weight: .regular)
        let one = CTLineCreateWithAttributedString(Fonts.string(joined, font: font))
        let parts = notes.count > 1 && lineWidth(one) <= content.width + 0.5 ? [joined] : notes
        for (i, part) in parts.enumerated() {
            let before = lines.count
            optional(part, size: size, role: .sub, gap: i == 0 ? gap : 0)
            if lines.count == before { return }
        }
    }

    /// How far the size may shrink to fit its line.
    static let numberFloor: CGFloat = 0.6

    /// The size: one line in tabular digits at −2 % tracking. It never
    /// wraps: when wider than the content it shrinks to fit, down to 60 %
    /// of its size, keeping its line box.
    mutating func number(_ text: String, size: CGFloat, lineHeight: CGFloat, gap: CGFloat) {
        y += gap
        var font = Fonts.number(size)
        var line = CTLineCreateWithAttributedString(Fonts.string(text, font: font, tracked: true))
        let width = lineWidth(line)
        if width > content.width, width > 0 {
            // From the linear estimate down a quarter point at a time:
            // widths don't scale exactly with the size.
            var fitted = max(size * Stack.numberFloor, (size * content.width / width * 4).rounded(.down) / 4)
            while true {
                font = Fonts.number(fitted)
                line = CTLineCreateWithAttributedString(Fonts.string(text, font: font, tracked: true))
                if lineWidth(line) <= content.width + 0.5 || fitted <= size * Stack.numberFloor { break }
                fitted = max(size * Stack.numberFloor, fitted - 0.25)
            }
        }
        lines.append(place(line, text: text, font: font, size: size, lineHeight: lineHeight, role: .size,
                           alpha: 1, number: true))
    }

    /// The S tier: "{name}  {size}" on one line, centred vertically, the
    /// name ending in "…" when the line is too wide. False, and nothing
    /// laid out, when the name would get less than `sMinNameWidth`.
    mutating func nameAndSize(_ name: String, _ sizeText: String, size: CGFloat, locked: Bool) -> Bool {
        let nameFont = Fonts.text(size, weight: .semibold), numberFont = Fonts.number(size)
        let tail = NSMutableAttributedString(attributedString: lockSuffix(locked, size, nameFont))
        tail.append(Fonts.string("\u{00A0}\u{00A0}", font: nameFont))
        tail.append(Fonts.string(sizeText, font: numberFont, tracked: true))
        let nameRoom = content.width - lineWidth(CTLineCreateWithAttributedString(tail))
        guard nameRoom >= MapLabelLayout.sMinNameWidth else { return false }
        let (shown, cut) = fit(name, font: nameFont, suffix: NSAttributedString(), width: nameRoom)
        if cut { truncated = true }
        let s = NSMutableAttributedString(attributedString: Fonts.string(shown, font: nameFont))
        s.append(tail)
        let line = CTLineCreateWithAttributedString(s)
        y = content.midY - size * 1.2 / 2
        var placed = place(line, text: s.string.replacingOccurrences(of: "\u{FFFC}", with: ""), font: nameFont,
                           size: size, lineHeight: 1.2, role: .nameAndSize, alpha: 1, number: true)
        placed.truncatedLine = cut
        if locked, let (_, r) = LockGlyph.locate(in: [placed]) {
            lock = r
            lockPoints = LockGlyph.pointSize(fontSize: size)
            placed.glyphBounds.append(r)
        }
        lines.append(placed)
        return true
    }

    /// The XS tier: the size alone, centred vertically.
    mutating func centredNumber(_ text: String, size: CGFloat) {
        y = content.midY - size * 1.2 / 2
        number(text, size: size, lineHeight: 1.2, gap: 0)
    }

    // MARK: helpers

    /// Break `name` (then `suffix`, the lock) into lines of the content
    /// width with the typesetter, only between words: up to `maxLines`
    /// lines; the last line, or a line that would end inside a word (a word
    /// wider than the content), takes the rest of the name and ends in "…"
    /// when it doesn't fit.
    private mutating func wrap(_ name: String, font: CTFont, size: CGFloat, maxLines: Int,
                               suffix: NSAttributedString) -> [LabelLine] {
        let s = NSMutableAttributedString(attributedString: Fonts.string(name, font: font))
        s.append(suffix)
        let setter = CTFramesetterCreateWithAttributedString(s)
        let typesetter = CTFramesetterGetTypesetter(setter)
        let width = Double(max(content.width, 1))
        let text = name as NSString
        var out: [(CTLine, String, Bool)] = []
        var start = 0
        while start < s.length {
            let count = max(1, CTTypesetterSuggestLineBreak(typesetter, start, width))
            let end = start + count
            let last = out.count == maxLines - 1
            if end < text.length && !last && !WordBreaks.splits(name, at: end) {
                let line = CTTypesetterCreateLine(typesetter, CFRange(location: start, length: count))
                out.append((line, text.substring(with: NSRange(location: start, length: count)), false))
                start = end
                continue
            }
            // The last line: the rest of the name and the suffix, the name
            // cut with "…" when too wide.
            let rest = start < text.length ? text.substring(from: start) : ""
            let (shown, cut) = fit(rest, font: font, suffix: suffix, width: content.width)
            if cut { truncated = true }
            let line = NSMutableAttributedString(attributedString: Fonts.string(shown, font: font))
            line.append(suffix)
            out.append((CTLineCreateWithAttributedString(line), shown, cut))
            break
        }
        // The audit's check: a break between shown lines inside a word.
        var at = 0
        for (i, (_, part, _)) in out.enumerated() where i < out.count - 1 {
            at += (part as NSString).length
            if WordBreaks.splits(name, at: at) { splitWord = true }
        }
        return out.map { line, part, cut in
            var placed = place(line, text: part.trimmingCharacters(in: .whitespaces), font: font, size: size,
                               lineHeight: 1.2, role: .name, alpha: 1, number: false)
            placed.truncatedLine = cut
            return placed
        }
    }

    /// `text` as it fits `width` followed by `suffix`: whole, or its
    /// longest prefix (cut between characters, trailing spaces dropped)
    /// with "…" after it; and whether it was cut.
    private func fit(_ text: String, font: CTFont, suffix: NSAttributedString, width: CGFloat) -> (String, Bool) {
        func measure(_ t: String) -> CGFloat {
            let s = NSMutableAttributedString(attributedString: Fonts.string(t, font: font))
            s.append(suffix)
            return lineWidth(CTLineCreateWithAttributedString(s))
        }
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        if measure(trimmed) <= width + 0.5 { return (trimmed, false) }
        let chars = Array(trimmed)
        var lo = 0, hi = chars.count
        // The longest prefix whose "…" form fits.
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            let candidate = String(chars[..<mid]).trimmingCharacters(in: .whitespaces) + "…"
            if measure(candidate) <= width + 0.5 { lo = mid } else { hi = mid - 1 }
        }
        return (String(chars[..<lo]).trimmingCharacters(in: .whitespaces) + "…", true)
    }

    /// Put `line` in a CSS line box at `y` (glyphs centred in the box, as a
    /// browser does) and move `y` below it.
    private mutating func place(_ line: CTLine, text: String, font: CTFont, size: CGFloat, lineHeight: CGFloat,
                                role: LabelLine.Role, alpha: CGFloat, number: Bool) -> LabelLine {
        let box = size * lineHeight
        let ascent = CTFontGetAscent(font), descent = CTFontGetDescent(font)
        var baseline = y + (box - (ascent + descent)) / 2 + ascent
        baseline = (baseline * scale).rounded() / scale
        let origin = CGPoint(x: content.minX, y: baseline)
        let frame = CGRect(x: content.minX, y: y, width: lineWidth(line), height: box)
        var glyphs: [CGRect] = []
        var runs: [GlyphRun] = []
        let delegateKey = kCTRunDelegateAttributeName as String
        let fontKey = kCTFontAttributeName as String
        for case let run as CTRun in CTLineGetGlyphRuns(line) as NSArray {
            let b = CTRunGetImageBounds(run, nil, CFRange(location: 0, length: 0))
            if !b.isNull, !b.isEmpty {
                glyphs.append(CGRect(x: origin.x + b.minX, y: origin.y - b.maxY, width: b.width, height: b.height))
            }
            let attrs = CTRunGetAttributes(run) as NSDictionary
            let count = CTRunGetGlyphCount(run)
            // The lock's placeholder draws nothing; the renderer draws the
            // symbol there.
            guard count > 0, attrs[delegateKey] == nil else { continue }
            var ids = [CGGlyph](repeating: 0, count: count)
            var at = [CGPoint](repeating: .zero, count: count)
            CTRunGetGlyphs(run, CFRange(location: 0, length: 0), &ids)
            CTRunGetPositions(run, CFRange(location: 0, length: 0), &at)
            let runFont = attrs[fontKey].map { $0 as! CTFont } ?? font
            runs.append(GlyphRun(font: runFont, glyphs: ids, positions: at))
        }
        y += box
        return LabelLine(text: text, font: font, frame: frame, glyphBounds: glyphs, isNumber: number,
                         role: role, alpha: alpha, origin: origin, line: line, runs: runs)
    }

    /// The line's width without trailing white space.
    private func lineWidth(_ line: CTLine) -> CGFloat {
        CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil) - CTLineGetTrailingWhitespaceWidth(line))
    }
}

/// Where a line may end. CoreText breaks at word boundaries, but when one
/// word is wider than the line it falls back to breaking between any two
/// characters ("Develop" / "er").
enum WordBreaks {
    /// Whether a line break before UTF-16 offset `i` of `text` splits a
    /// word: a letter or digit on both sides, inside one word (as
    /// `NSString` segments words, so Thai's dictionary breaks count as
    /// boundaries), and not between two CJK characters, which may break
    /// anywhere. A break at a space or next to punctuation ("com.apple." /
    /// "Safari", "node_" / "modules") doesn't split one.
    static func splits(_ text: String, at i: Int) -> Bool {
        let s = text as NSString
        guard i > 0, i < s.length else { return false }
        let before = s.rangeOfComposedCharacterSequence(at: i - 1)
        let after = s.rangeOfComposedCharacterSequence(at: i)
        guard before.location + before.length == i, after.location == i,
              let b = s.substring(with: before).unicodeScalars.first,
              let a = s.substring(with: after).unicodeScalars.first,
              wordy(b), wordy(a), !(breaksAnywhere(b) && breaksAnywhere(a))
        else { return false }
        var inside = false
        s.enumerateSubstrings(in: NSRange(location: 0, length: s.length), options: [.byWords, .substringNotRequired]) {
            _, word, _, stop in
            if word.location < i && i < word.location + word.length {
                inside = true
                stop.pointee = true
            } else if word.location >= i {
                stop.pointee = true
            }
        }
        return inside
    }

    private static func wordy(_ c: Unicode.Scalar) -> Bool {
        c.properties.isAlphabetic || c.properties.numericType != nil
    }

    /// Ideographs and kana: lines may break between any two of them.
    private static func breaksAnywhere(_ c: Unicode.Scalar) -> Bool {
        c.properties.isIdeographic || (0x3040...0x30FF).contains(c.value)
    }
}

// MARK: - fonts

/// The label fonts, made once per size.
private enum Fonts {
    private struct Key: Hashable {
        var size: Int
        var weight: CGFloat
        var digits: Bool
    }

    private static let lock = NSLock()
    nonisolated(unsafe) private static var cache: [Key: CTFont] = [:]

    /// SF Pro at `size`.
    static func text(_ size: CGFloat, weight: NSFont.Weight) -> CTFont {
        font(Key(size: Int((size * 100).rounded()), weight: weight.rawValue, digits: false)) {
            NSFont.systemFont(ofSize: size, weight: weight)
        }
    }

    /// SF Pro semibold with tabular digits.
    static func number(_ size: CGFloat) -> CTFont {
        font(Key(size: Int((size * 100).rounded()), weight: NSFont.Weight.semibold.rawValue, digits: true)) {
            NSFont.monospacedDigitSystemFont(ofSize: size, weight: .semibold)
        }
    }

    private static func font(_ key: Key, make: () -> NSFont) -> CTFont {
        lock.lock()
        defer { lock.unlock() }
        if let hit = cache[key] { return hit }
        if cache.count > 512 { cache.removeAll() }
        let f = make() as CTFont
        cache[key] = f
        return f
    }

    /// `text` in `font`, inked from the context's fill colour (so one line
    /// draws in any theme); numbers tracked −2 %.
    static func string(_ text: String, font: CTFont, tracked: Bool = false) -> NSAttributedString {
        var attrs: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorFromContextAttributeName as String): true,
        ]
        if tracked {
            attrs[NSAttributedString.Key(kCTKernAttributeName as String)] = -0.02 * CTFontGetSize(font)
        }
        return NSAttributedString(string: text, attributes: attrs)
    }

    /// `line` cut to `width` with a trailing "…".
    static func truncated(_ line: CTLine, width: CGFloat, font: CTFont) -> CTLine {
        let ellipsis = CTLineCreateWithAttributedString(string("…", font: font))
        return CTLineCreateTruncatedLine(line, Double(max(width, 1)), .end, ellipsis) ?? line
    }
}

// MARK: - the lock glyph

/// `lock.fill` at 0.9 em after a locked block's name: a CoreText run
/// delegate reserves its width, and the renderer draws the symbol there.
enum LockGlyph {
    private final class Metrics {
        let width, ascent, descent: CGFloat
        init(width: CGFloat, ascent: CGFloat, descent: CGFloat) {
            self.width = width
            self.ascent = ascent
            self.descent = descent
        }
    }

    /// The lock's point size for a font size.
    static func pointSize(fontSize: CGFloat) -> CGFloat { 0.9 * fontSize }

    /// The symbol's size at `fontSize`.
    static func size(fontSize: CGFloat) -> CGSize {
        SymbolMask.size("lock.fill", pointSize: pointSize(fontSize: fontSize), weight: .semibold)
            ?? CGSize(width: 0.7 * fontSize, height: 0.9 * fontSize)
    }

    fileprivate static func attachment(fontSize: CGFloat, font: CTFont) -> NSAttributedString {
        let s = size(fontSize: fontSize)
        let metrics = Metrics(width: s.width, ascent: s.height * 0.88, descent: s.height * 0.12)
        var callbacks = CTRunDelegateCallbacks(
            version: kCTRunDelegateVersion1,
            dealloc: { Unmanaged<Metrics>.fromOpaque($0).release() },
            getAscent: { Unmanaged<Metrics>.fromOpaque($0).takeUnretainedValue().ascent },
            getDescent: { Unmanaged<Metrics>.fromOpaque($0).takeUnretainedValue().descent },
            getWidth: { Unmanaged<Metrics>.fromOpaque($0).takeUnretainedValue().width })
        let delegate = CTRunDelegateCreate(&callbacks, Unmanaged.passRetained(metrics).toOpaque())
        var attrs: [NSAttributedString.Key: Any] = [NSAttributedString.Key(kCTFontAttributeName as String): font]
        if let delegate { attrs[NSAttributedString.Key(kCTRunDelegateAttributeName as String)] = delegate }
        return NSAttributedString(string: "\u{FFFC}", attributes: attrs)
    }

    /// The line and rect where the lock's placeholder (the one run
    /// delegate a label line holds) landed, if it is on a shown line.
    fileprivate static func locate(in lines: [LabelLine]) -> (Int, CGRect)? {
        let delegateKey = kCTRunDelegateAttributeName as String
        for (i, line) in lines.enumerated() {
            for case let run as CTRun in CTLineGetGlyphRuns(line.line) as NSArray {
                let attrs = CTRunGetAttributes(run) as NSDictionary
                guard attrs[delegateKey] != nil, CTRunGetGlyphCount(run) > 0 else { continue }
                var position = CGPoint.zero
                CTRunGetPositions(run, CFRange(location: 0, length: 1), &position)
                var ascent: CGFloat = 0, descent: CGFloat = 0
                let width = CTRunGetTypographicBounds(run, CFRange(location: 0, length: 0), &ascent, &descent, nil)
                return (i, CGRect(x: line.origin.x + position.x, y: line.origin.y - ascent, width: CGFloat(width),
                                  height: ascent + descent))
            }
        }
        return nil
    }
}
