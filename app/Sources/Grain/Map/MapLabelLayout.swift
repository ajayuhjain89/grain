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
    /// A line leaves the content rect (the block minus its padding), or the
    /// title needed more lines than its tier allows.
    var clipped: Bool
    /// The arrow rect meets a glyph's bounds.
    var overlapsArrow: Bool
    /// The `lock.fill` glyph after the name, when the block is locked and
    /// the lock is on a shown line.
    var lock: CGRect?
    /// The lock symbol's point size (0.9 em of the name).
    var lockPoints: CGFloat = 0

    static let empty = BlockLabel(tier: .none, lines: [], arrow: nil, padding: NSEdgeInsetsZero,
                                  clipped: false, overlapsArrow: false, lock: nil)
}

/// The pure label layout: block size in, measured lines out.
enum MapLabelLayout {
    /// The tier a `width × height` block gets (pinned values, Task 27): the
    /// largest it allows (`allows`). Straight-line, not a search over
    /// `tiers`: the renderer asks it for every block of every frame.
    static func tier(width w: CGFloat, height h: CGFloat) -> LabelTier {
        let area = w * h
        if area > 60_000 && h > 130 && w > 150 { return .xl }
        if area > 18_000 && h > 84 && w > 100 { return .l }
        if area > 6_000 && h > 48 && w > 72 { return .m }
        if w > 110 && h > 22 { return .s }
        if w > 46 && h > 30 { return .xs }
        return .none
    }

    /// The tiers from the largest down.
    static let tiers: [LabelTier] = [.xl, .l, .m, .s, .xs]

    /// Whether a `w × h` block is large enough for `tier` (the same values
    /// as `tier(width:height:)`, which a test checks).
    static func allows(_ tier: LabelTier, width w: CGFloat, height h: CGFloat) -> Bool {
        let area = w * h
        switch tier {
        case .xl: return area > 60_000 && h > 130 && w > 150
        case .l: return area > 18_000 && h > 84 && w > 100
        case .m: return area > 6_000 && h > 48 && w > 72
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

    /// How far the M tier's name may shrink for a word wider than the
    /// block (12 pt down to 10, macOS's smallest legible text): enough for
    /// "Unattributed" or "Applications" in the narrowest block (90 pt).
    static let mTitleMinPoints: CGFloat = 10

    /// The hover arrow's side and its inset from the bottom-right corner.
    static let arrowSide: CGFloat = 20
    static let arrowInset: CGFloat = 11

    /// Lay out a label for `rect`. `scale` is the backing scale, for
    /// snapping baselines to device pixels.
    ///
    /// Lines break only between words (§28, no truncation inside blocks).
    /// When a word is wider than the content at the block's tier, the label
    /// drops to the next tier the block allows instead of splitting it.
    /// The S tier's single line is taken only if it fits whole: otherwise
    /// the name gives way and the size shows alone (the XS layout), even in
    /// a block too short for the XS tier itself, so the size is never cut.
    static func layout(name: String, context: String?, sizeText: String, percentText: String?,
                       subText: String?, rect: CGRect, locked: Bool, scale: CGFloat) -> BlockLabel {
        let w = rect.width, h = rect.height
        var tier = tier(width: w, height: h)
        while true {
            var (label, splitWord) = layout(tier: tier, name: name, context: context, sizeText: sizeText,
                                            percentText: percentText, subText: subText, rect: rect, locked: locked,
                                            scale: scale)
            // The context is optional: when the label doesn't fit with it,
            // it goes before the tier does (§28: nothing cut in a block).
            if context != nil, label.clipped || splitWord {
                let bare = layout(tier: tier, name: name, context: nil, sizeText: sizeText, percentText: percentText,
                                  subText: subText, rect: rect, locked: locked, scale: scale)
                if !bare.0.clipped { (label, splitWord) = bare }
            }
            if tier == .s, label.clipped || splitWord { tier = .xs; continue }
            guard splitWord, let index = tiers.firstIndex(of: tier),
                  let next = tiers[(index + 1)...].first(where: { allows($0, width: w, height: h) })
            else { return label }
            tier = next
        }
    }

    /// The label at `tier`, and whether a line broke inside a word.
    private static func layout(tier: LabelTier, name: String, context: String?, sizeText: String,
                               percentText: String?, subText: String?, rect: CGRect, locked: Bool,
                               scale: CGFloat) -> (BlockLabel, splitWord: Bool) {
        let w = rect.width, h = rect.height
        let pad = padding(width: w, height: h)
        guard tier != .none else {
            return (BlockLabel(tier: .none, lines: [], arrow: nil, padding: pad, clipped: false,
                               overlapsArrow: false, lock: nil), false)
        }
        let content = CGRect(x: rect.minX + pad.left, y: rect.minY + pad.top,
                             width: max(0, w - pad.left - pad.right), height: max(0, h - pad.top - pad.bottom))
        var b = Stack(content: content, scale: max(scale, 1))
        switch tier {
        case .xl:
            b.title(name, size: 15, maxLines: 2, locked: locked)
            if let context { b.text(context, size: 12, alpha: 0.62, role: .context, maxLines: 2) }
            b.number(sizeText, size: xlSizePoints(area: w * h), lineHeight: 1.05, gap: 4)
            if let percentText { b.text(percentText, size: 12, alpha: 0.6, role: .percent, maxLines: 2, gap: 6) }
            if let subText { b.text(subText, size: 12, alpha: 0.6, role: .sub, maxLines: 3, gap: 6) }
        case .l:
            b.title(name, size: 13, maxLines: 3, locked: locked)
            if let context { b.text(context, size: 11, alpha: 0.62, role: .context, maxLines: 2) }
            b.number(sizeText, size: 24, lineHeight: 1.2, gap: 4)
            if let subText { b.text(subText, size: 12, alpha: 0.6, role: .sub, maxLines: 3, gap: 2) }
        case .m:
            // The smallest tier with a name: a word too wide for it
            // ("Unattributed", "Applications" in a 90 pt block) shrinks
            // rather than leaving the size alone.
            b.title(name, size: 12, maxLines: h > 66 ? 3 : 2, locked: locked, shrinkTo: mTitleMinPoints)
            b.number(sizeText, size: 16, lineHeight: 1.2, gap: 0)
        case .s:
            b.nameAndSize(name, sizeText, size: 12, locked: locked)
        case .xs:
            b.centredNumber(sizeText, size: 11)
        case .none:
            break
        }
        var arrow: CGRect?
        if tier == .xl || tier == .l {
            arrow = CGRect(x: rect.maxX - arrowInset - arrowSide, y: rect.maxY - arrowInset - arrowSide,
                           width: arrowSide, height: arrowSide)
        }
        let outside = b.lines.contains { !content.insetBy(dx: -0.5, dy: -0.5).contains($0.frame) }
        let overlaps = arrow.map { a in b.lines.contains { $0.glyphBounds.contains { $0.intersects(a) } } } ?? false
        return (BlockLabel(tier: tier, lines: b.lines, arrow: arrow, padding: pad,
                           clipped: b.overflowed || outside, overlapsArrow: overlaps, lock: b.lock,
                           lockPoints: b.lockPoints), b.splitWord)
    }
}

// MARK: - the line stack

/// Lines laid out top to bottom inside a content rect.
private struct Stack {
    let content: CGRect
    let scale: CGFloat
    var y: CGFloat
    var lines: [LabelLine] = []
    /// A text needed more lines than allowed.
    var overflowed = false
    /// A shown line ended inside a word: a word is wider than the content.
    var splitWord = false
    var lock: CGRect?
    var lockPoints: CGFloat = 0

    init(content: CGRect, scale: CGFloat) {
        self.content = content
        self.scale = scale
        y = content.minY
    }

    /// The name, wrapping, with the lock after it when `locked`. With
    /// `shrinkTo`, when the name breaks inside a word (a word wider than the
    /// content), it shrinks a quarter point at a time until its widest
    /// word fits, down to that size, keeping the line box of `size` as the
    /// size number does.
    mutating func title(_ name: String, size: CGFloat, maxLines: Int, locked: Bool, shrinkTo: CGFloat? = nil) {
        let before = self
        title(name, fontSize: size, lineSize: size, maxLines: maxLines, locked: locked)
        guard let shrinkTo, splitWord, !before.splitWord else { return }
        // Step down a quarter point at a time: SF's optical sizes make
        // small text relatively wider, so widths don't scale with the size.
        // Half a point to spare: the typesetter breaks a line that only
        // just fits.
        let room = content.width - 0.5
        let fits = { (points: CGFloat) in
            Self.widestWord(name, font: Fonts.text(points, weight: .semibold), locked: locked,
                            lockSize: points) <= room
        }
        var fitted = size - 0.25
        while fitted > shrinkTo && !fits(fitted) { fitted -= 0.25 }
        guard fits(fitted) else { return }
        self = before
        title(name, fontSize: fitted, lineSize: size, maxLines: maxLines, locked: locked)
    }

    private mutating func title(_ name: String, fontSize: CGFloat, lineSize: CGFloat, maxLines: Int,
                                locked: Bool) {
        let font = Fonts.text(fontSize, weight: .semibold)
        let s = NSMutableAttributedString(attributedString: Fonts.string(name, font: font))
        var lockIndex: Int?
        if locked {
            s.append(Fonts.string("\u{00A0}", font: font))
            lockIndex = s.length
            s.append(LockGlyph.attachment(fontSize: fontSize, font: font))
        }
        var lines = wrap(s, font: font, size: lineSize, lineHeight: 1.2, maxLines: maxLines, role: .name,
                         alpha: 1, number: false)
        if let lockIndex, let (i, r) = LockGlyph.locate(in: lines, at: lockIndex) {
            lock = r
            lockPoints = LockGlyph.pointSize(fontSize: fontSize)
            lines[i].glyphBounds.append(r)
        }
        self.lines += lines
    }

    /// A secondary text that wraps up to `maxLines`. The context (where
    /// the item lives) is optional: when it would need more lines, or
    /// break inside a word, it is left out rather than cut (§28: no
    /// truncation inside blocks); the full path is in the inspector.
    mutating func text(_ text: String, size: CGFloat, alpha: CGFloat, role: LabelLine.Role, maxLines: Int,
                       gap: CGFloat = 0) {
        let before = self
        y += gap
        let font = Fonts.text(size, weight: .regular)
        let added = wrap(Fonts.string(text, font: font), font: font, size: size, lineHeight: 1.2,
                         maxLines: maxLines, role: role, alpha: alpha, number: false)
        let fits = added.allSatisfy { $0.frame.maxX <= content.maxX + 0.5 }
        if role == .context, overflowed && !before.overflowed || splitWord && !before.splitWord || !fits {
            self = before
            return
        }
        lines += added
    }

    /// The size: one line in tabular digits at −2 % tracking. It never
    /// wraps: when wider than the content it shrinks to fit, down to 75 %
    /// of its size, keeping its line box.
    mutating func number(_ text: String, size: CGFloat, lineHeight: CGFloat, gap: CGFloat) {
        y += gap
        var font = Fonts.number(size)
        var line = CTLineCreateWithAttributedString(Fonts.string(text, font: font, tracked: true))
        let width = lineWidth(line)
        if width > content.width, width > 0 {
            let fitted = max(size * 0.75, (size * content.width / width * 4).rounded(.down) / 4)
            font = Fonts.number(fitted)
            line = CTLineCreateWithAttributedString(Fonts.string(text, font: font, tracked: true))
        }
        lines.append(place(line, text: text, font: font, size: size, lineHeight: lineHeight, role: .size,
                           alpha: 1, number: true))
    }

    /// The S tier: "{name}  {size}" on one line, centred vertically.
    mutating func nameAndSize(_ name: String, _ sizeText: String, size: CGFloat, locked: Bool) {
        let nameFont = Fonts.text(size, weight: .semibold), numberFont = Fonts.number(size)
        let s = NSMutableAttributedString(attributedString: Fonts.string(name, font: nameFont))
        var lockIndex: Int?
        if locked {
            s.append(Fonts.string("\u{00A0}", font: nameFont))
            lockIndex = s.length
            s.append(LockGlyph.attachment(fontSize: size, font: nameFont))
        }
        s.append(Fonts.string("\u{00A0}\u{00A0}", font: nameFont))
        s.append(Fonts.string(sizeText, font: numberFont, tracked: true))
        // Too wide: marked overflowed, and `layout` shows the size alone.
        let line = CTLineCreateWithAttributedString(s)
        if lineWidth(line) > content.width + 0.5 { overflowed = true }
        y = content.midY - size * 1.2 / 2
        var placed = place(line, text: s.string, font: nameFont, size: size, lineHeight: 1.2,
                           role: .nameAndSize, alpha: 1, number: true)
        if let lockIndex, let (_, r) = LockGlyph.locate(in: [placed], at: lockIndex) {
            lock = r
            lockPoints = LockGlyph.pointSize(fontSize: size)
            placed.glyphBounds.append(r)
        }
        lines.append(placed)
    }

    /// The width of `name`'s widest word in `font` (the last one with the
    /// lock after it when `locked`: a no-break space joins them).
    static func widestWord(_ name: String, font: CTFont, locked: Bool, lockSize: CGFloat) -> CGFloat {
        let words = name.split(whereSeparator: \.isWhitespace)
        var widest: CGFloat = 0
        for (i, word) in words.enumerated() {
            let line = CTLineCreateWithAttributedString(Fonts.string(String(word), font: font))
            var w = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
            if locked && i == words.count - 1 {
                let space = CTLineCreateWithAttributedString(Fonts.string("\u{00A0}", font: font))
                w += CGFloat(CTLineGetTypographicBounds(space, nil, nil, nil))
                    + LockGlyph.size(fontSize: lockSize).width
            }
            widest = max(widest, w)
        }
        return widest
    }

    /// The XS tier: the size alone, centred vertically.
    mutating func centredNumber(_ text: String, size: CGFloat) {
        y = content.midY - size * 1.2 / 2
        number(text, size: size, lineHeight: 1.2, gap: 0)
    }

    // MARK: helpers

    /// Break `s` into lines of the content width with the framesetter's
    /// typesetter; past `maxLines`, the last line is truncated with "…" and
    /// the stack is marked overflowed.
    private mutating func wrap(_ s: NSAttributedString, font: CTFont, size: CGFloat, lineHeight: CGFloat,
                               maxLines: Int, role: LabelLine.Role, alpha: CGFloat, number: Bool) -> [LabelLine] {
        let setter = CTFramesetterCreateWithAttributedString(s)
        let typesetter = CTFramesetterGetTypesetter(setter)
        let width = Double(max(content.width, 1))
        var ranges: [CFRange] = []
        var start = 0
        // One past the limit is enough to know it overflowed.
        while start < s.length && ranges.count <= maxLines {
            let count = max(1, CTTypesetterSuggestLineBreak(typesetter, start, width))
            ranges.append(CFRange(location: start, length: count))
            start += count
        }
        // The breaks between shown lines; past the limit, the last shown
        // line runs to the end, truncated.
        let shown = min(ranges.count, maxLines)
        if ranges.prefix(max(shown - 1, 0)).contains(where: { WordBreaks.splits(s.string, at: $0.location + $0.length) }) {
            splitWord = true
        }
        var out: [CTLine]
        if ranges.count <= maxLines {
            out = ranges.map { CTTypesetterCreateLine(typesetter, $0) }
        } else {
            overflowed = true
            out = ranges.prefix(maxLines - 1).map { CTTypesetterCreateLine(typesetter, $0) }
            let from = ranges[maxLines - 1].location
            let rest = CTTypesetterCreateLine(typesetter, CFRange(location: from, length: s.length - from))
            out.append(Fonts.truncated(rest, width: content.width, font: font))
        }
        let text = s.string as NSString
        return out.map { line in
            let r = CTLineGetStringRange(line)
            let part = r.location + r.length <= text.length
                ? text.substring(with: NSRange(location: r.location, length: r.length)) : s.string
            return place(line, text: part.trimmingCharacters(in: .whitespaces), font: font, size: size,
                         lineHeight: lineHeight, role: role, alpha: alpha, number: number)
        }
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

private extension CFRange {
    func contains(_ i: Int) -> Bool { i >= location && i < location + length }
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

    /// The line and rect where the delegate at string index `index`
    /// landed, if it is on a shown line.
    fileprivate static func locate(in lines: [LabelLine], at index: Int) -> (Int, CGRect)? {
        for (i, line) in lines.enumerated() {
            for case let run as CTRun in CTLineGetGlyphRuns(line.line) as NSArray {
                let r = CTRunGetStringRange(run)
                guard r.contains(index), CTRunGetGlyphCount(run) > 0 else { continue }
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
