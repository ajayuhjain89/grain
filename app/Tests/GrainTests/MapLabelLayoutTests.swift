import AppKit
import Testing
@testable import Grain

private func label(_ w: CGFloat, _ h: CGFloat, name: String = "Videos", context: String? = nil,
                   size: String = "151 GB", percent: String? = "15% of disk", sub: String? = nil,
                   locked: Bool = false) -> BlockLabel {
    MapLabelLayout.layout(name: name, context: context, sizeText: size, percentText: percent, subText: sub,
                          rect: CGRect(x: 0, y: 0, width: w, height: h), locked: locked, scale: 2)
}

private extension BlockLabel {
    func lines(_ role: LabelLine.Role) -> [LabelLine] { lines.filter { $0.role == role } }
}

@Test func tierThresholds() {
    let cases: [(CGFloat, CGFloat, LabelTier)] = [
        // XL: area > 60,000, h > 130, w > 150
        (151, 400, .xl), (150, 400, .l),
        (461, 131, .xl), (461, 130, .l),
        (301, 200, .xl), (299, 200, .l),
        // L: area > 18,000, h > 84, w > 100
        (101, 200, .l), (100, 200, .m),
        (212, 85, .l), (212, 84, .m),
        (181, 100, .l), (179, 100, .m),
        // M: area > 6,000, h > 48, w > 72
        (73, 100, .m), (72, 100, .xs),
        (126, 49, .m), (126, 48, .s),
        (101, 60, .m), (99, 60, .xs),
        // S: w > 110, h > 22
        (111, 23, .s), (110, 23, .none), (111, 22, .none),
        // XS: w > 46, h > 30
        (47, 31, .xs), (46, 31, .none), (47, 30, .none),
    ]
    for (w, h, tier) in cases {
        #expect(MapLabelLayout.tier(width: w, height: h) == tier, "\(w) × \(h)")
        // A short name: at 111 pt "Videos  151 GB" doesn't fit S's line,
        // so the name would give way (`longNameAtSTierKeepsTheSizeWhole`).
        #expect(label(w, h, name: "A").tier == tier, "\(w) × \(h)")
    }
}

/// The tier is the largest one the block allows (the tier drop walks
/// `allows` down from it).
@Test func tierIsTheLargestAllowed() {
    for w in stride(from: CGFloat(0), through: 480, by: 3) {
        for h in stride(from: CGFloat(0), through: 480, by: 3) {
            let largest = MapLabelLayout.tiers.first { MapLabelLayout.allows($0, width: w, height: h) } ?? .none
            #expect(MapLabelLayout.tier(width: w, height: h) == largest, "\(w) × \(h)")
        }
    }
}

@Test func titlesWrapToTwoLinesAndThreeWhenNarrow() {
    let long = "a b c d e f g h i j k l m n o p q r s t u v w x y z a b c d e f g h i j k l m n o p"
    // XL: at most 2 title lines.
    let xl = label(160, 420, name: long)
    #expect(xl.tier == .xl)
    #expect(xl.lines(.name).count == 2)
    #expect(xl.clipped)
    // L below 150 pt wide: 3.
    let l = label(120, 220, name: long)
    #expect(l.tier == .l)
    #expect(l.lines(.name).count == 3)
    #expect(l.clipped)
    // M: 3 when taller than 66 pt, else 2.
    let mTall = label(90, 120, name: long)
    #expect(mTall.tier == .m)
    #expect(mTall.lines(.name).count == 3)
    let mShort = label(130, 60, name: long)
    #expect(mShort.tier == .m)
    #expect(mShort.lines(.name).count == 2)
    // A name that fits needs one line and isn't clipped.
    for (w, h) in [(CGFloat(400), CGFloat(300)), (120, 220), (130, 66)] {
        let short = label(w, h, name: "Videos")
        #expect(short.lines(.name).count == 1)
        #expect(!short.clipped, "\(w) × \(h)")
    }
    // Two lines when the name needs two.
    let two = label(170, 300, name: "Final Cut libraries and more")
    #expect(two.lines(.name).count == 2)
    #expect(!two.clipped)
}

@Test func numbersNeverWrap() {
    for (w, h) in [(CGFloat(400), CGFloat(300)), (180, 120), (100, 70), (115, 30), (60, 40)] {
        let l = label(w, h, size: "1,234,567 GB")
        let numbers = l.lines.filter(\.isNumber)
        #expect(numbers.count == 1, "\(l.tier) \(w) × \(h)")
    }
    #expect(label(30, 20).lines.isEmpty)
}

@Test func paddingRules() {
    func pad(_ w: CGFloat, _ h: CGFloat) -> [CGFloat] {
        let p = MapLabelLayout.padding(width: w, height: h)
        return [p.top, p.left, p.bottom, p.right]
    }
    #expect(pad(200, 100) == [16, 18, 16, 18])
    #expect(pad(120, 200) == [14, 14, 14, 14])
    #expect(pad(100, 200) == [10, 12, 10, 12])
    #expect(pad(300, 41) == [10, 12, 10, 12])
    #expect(pad(300, 40) == [0, 12, 0, 12])
    let p = label(200, 100).padding
    #expect(p.top == 16 && p.left == 18)
}

@Test func xlSizeFont() {
    #expect(abs(MapLabelLayout.xlSizePoints(area: 90_000) - min(48, 26 + 300 / 26)) < 0.01)
    #expect(MapLabelLayout.xlSizePoints(area: 1_000_000) == 48)
    let l = label(300, 300)
    let size = l.lines(.size)[0]
    #expect(abs(CTFontGetSize(size.font) - MapLabelLayout.xlSizePoints(area: 90_000)) < 0.01)
}

@Test func linesStackInsideTheContentRect() {
    let l = label(400, 300, context: "~/Movies")
    #expect(l.tier == .xl)
    #expect(l.lines.map(\.role) == [.name, .context, .size, .percent])
    for (a, b) in zip(l.lines, l.lines.dropFirst()) {
        #expect(a.frame.maxY <= b.frame.minY + 0.01)
    }
    // 4 pt above the size, 6 above the percentage.
    #expect(abs(l.lines[2].frame.minY - l.lines[1].frame.maxY - 4) < 0.01)
    #expect(abs(l.lines[3].frame.minY - l.lines[2].frame.maxY - 6) < 0.01)
    #expect(l.lines[0].frame.minX == 18 && l.lines[0].frame.minY == 16)
    // The glyphs sit inside their lines' frames, more or less.
    for line in l.lines {
        #expect(!line.glyphBounds.isEmpty)
        for g in line.glyphBounds {
            #expect(g.width > 0)
            #expect(g.minX >= line.frame.minX - 2 && g.maxX <= line.frame.maxX + 2)
        }
    }
    // L and M: no percentage.
    #expect(label(180, 120).lines(.percent).isEmpty)
    #expect(label(100, 70).lines(.percent).isEmpty)
}

@Test func lockFollowsTheName() {
    let locked = label(400, 300, name: "Photos Library", locked: true)
    let lock = try! #require(locked.lock)
    let name = locked.lines(.name)[0]
    // The name's own glyphs, then the lock's rect, last.
    #expect(name.glyphBounds.last == lock)
    #expect(lock.minX > name.glyphBounds.dropLast().map(\.maxX).max()! - 1)
    #expect(lock.midY > name.frame.minY && lock.midY < name.frame.maxY)
    #expect(label(400, 300, name: "Photos Library").lock == nil)
}

@Test func arrowSitsBottomRightOnLargeTiersOnly() {
    let xl = label(400, 300)
    #expect(xl.arrow == CGRect(x: 400 - 31, y: 300 - 31, width: 20, height: 20))
    #expect(!xl.overlapsArrow)
    #expect(label(180, 120).arrow != nil)
    #expect(label(100, 70).arrow == nil)
    // Text that runs down to the bottom edge meets the arrow, and the flag
    // is the measured intersection with the glyphs.
    let overlapping = MapLabelLayout.layout(
        name: "Free", context: nil, sizeText: "104 GB", percentText: nil,
        subText: String(repeating: "Wi ", count: 60),
        rect: CGRect(x: 0, y: 0, width: 220, height: 85), locked: false, scale: 2)
    #expect(overlapping.overlapsArrow)
    #expect(overlapping.overlapsArrow == overlapping.lines.contains { line in
        line.glyphBounds.contains { $0.intersects(overlapping.arrow!) }
    })
}

@Test(arguments: [CGSize(width: 960, height: 620), .init(width: 1280, height: 800),
                  .init(width: 1440, height: 920), .init(width: 1600, height: 1000)])
func mockupLayoutsHaveNoClipsOrArrowOverlaps(window: CGSize) throws {
    let canvas = MapFixtures.canvasSize(window: window)
    let blocks = try MapFixtures.mockupRoot(canvas: canvas)
    #expect(blocks.count >= 10)
    for r in MapFixtures.render(blocks, hovered: true) {
        let l = MapRenderer.label(for: r)
        #expect(l.tier != .none, "\(r.name) \(r.rect)")
        #expect(!l.clipped, "\(r.name) \(r.rect) \(l.tier)")
        #expect(!l.overlapsArrow, "\(r.name) \(r.rect)")
    }
}

/// Wrapped lines break only between words (design §28: no truncation in
/// blocks). A word wider than the block's content isn't split ("Develop" /
/// "er"): the label drops to the next tier the block allows, down to the
/// size alone.
@Test func labelsBreakOnlyBetweenWords() {
    let names = ["Developer", "CoreSimulator", "com.apple.Safari", "Application Support", "DerivedData",
                 "Photos Library", "node_modules"]
    let wrapped: Set<LabelLine.Role> = [.name, .context, .percent, .sub]
    var dropped = 0
    for name in names {
        let words = Set(name.split(whereSeparator: \.isWhitespace).map(String.init))
        for locked in [false, true] {
            for h in [CGFloat(60), 90, 140, 300] {
                for w in stride(from: CGFloat(47), through: 220, by: 1) {
                    let l = label(w, h, name: name, context: "in Library", percent: "22% of Developer",
                                  locked: locked)
                    if l.tier != MapLabelLayout.tier(width: w, height: h) { dropped += 1 }
                    for line in l.lines where wrapped.contains(line.role) {
                        let tokens = line.text.split(whereSeparator: \.isWhitespace).map(String.init)
                            .filter { $0 != "\u{FFFC}" }
                        let source = line.role == .name ? words
                            : line.role == .context ? ["in", "Library"] : ["22%", "of", "Developer"]
                        for t in tokens {
                            #expect(source.contains { isWholePiece(t, of: $0) },
                                    "\(name) \(w) × \(h) \(l.tier): \(line.text)")
                        }
                    }
                }
            }
        }
    }
    // Narrow blocks did drop a tier rather than split.
    #expect(dropped > 0)
    // The case that was seen: "Developer" at L in a 101 pt block.
    let developer = label(101, 200, name: "Developer")
    #expect(developer.lines(.name).map(\.text) == ["Developer"] || developer.tier != .l)
    #expect(!developer.clipped)
    // An empty name or context lays out (no lines to break).
    #expect(label(400, 300, name: "", context: "").tier == .xl)
    #expect(!WordBreaks.splits("Developer", at: 0) && !WordBreaks.splits("Developer", at: 9))
    #expect(WordBreaks.splits("Developer", at: 7))
    #expect(!WordBreaks.splits("Application Support", at: 12))
    #expect(!WordBreaks.splits("com.apple.Safari", at: 10))
    #expect(!WordBreaks.splits("写真ライブラリ", at: 1))
}

/// Whether `token` is `word`, or a part of it cut only where a letter or
/// digit doesn't meet another ("com.apple." of "com.apple.Safari"; not
/// "Develop" of "Developer").
private func isWholePiece(_ token: String, of word: String) -> Bool {
    let chars = Array(word)
    let piece = Array(token)
    guard !piece.isEmpty, piece.count <= chars.count else { return false }
    func cuttable(_ i: Int) -> Bool {
        i == 0 || i == chars.count || !(chars[i - 1].isLetter || chars[i - 1].isNumber)
            || !(chars[i].isLetter || chars[i].isNumber)
    }
    for start in 0...(chars.count - piece.count) where Array(chars[start..<start + piece.count]) == piece {
        if cuttable(start) && cuttable(start + piece.count) { return true }
    }
    return false
}

/// A name too long for the S tier's one line gives way: the size shows
/// whole, never cut ("Application Su…" with no size), and nothing is
/// clipped or ellipsized. This holds where the block allows XS (the size
/// alone) and where it is too short for XS (h ≤ 30) but still S.
@Test func longNameAtSTierKeepsTheSizeWhole() {
    let name = "Application Support for a Very Long Name"
    for (w, h) in [(CGFloat(200), CGFloat(40)), (180, 26), (111, 23), (150, 48)] {
        #expect(MapLabelLayout.tier(width: w, height: h) == .s, "\(w) × \(h)")
        let l = label(w, h, name: name, size: "31.4 GB", percent: nil)
        #expect(!l.clipped, "\(w) × \(h)")
        #expect(l.lines.count == 1, "\(w) × \(h)")
        #expect(l.lines.first?.text == "31.4 GB", "\(w) × \(h): \(l.lines.map(\.text))")
        #expect(!l.lines.contains { $0.text.contains("…") })
        let bounds = CGRect(x: 0, y: 0, width: w, height: h)
        #expect(l.lines.allSatisfy { bounds.contains($0.frame) }, "\(w) × \(h)")
    }
    // A name that fits keeps the S line.
    let fits = label(200, 40, name: "Archives", size: "31 GB", percent: nil)
    #expect(fits.tier == .s && fits.lines.first?.role == .nameAndSize)
}

/// GUI pass 3: a one-word name wider than a narrow M block ("Unattributed"
/// at the Type root, 90 pt wide) shows whole, its name shrunk (to 10 pt at
/// the least), rather than leaving the size alone; a name that fits keeps
/// 12 pt. Nothing is split or clipped.
@Test func longOneWordNamesShowInTheNarrowestMBlock() {
    // 101–120 pt: L allows no 13 pt "Unattributed", so the label drops to M.
    for name in ["Unattributed", "Applications"] {
        for w in stride(from: CGFloat(90), through: 120, by: 1) {
            let l = label(w, 300, name: name, size: "12 GB", percent: nil)
            #expect(l.tier == .m || l.tier == .l, "\(name) \(w)")
            #expect(l.lines(.name).map(\.text) == [name], "\(name) \(w)")
            #expect(!l.clipped, "\(name) \(w)")
            let points = l.lines(.name).first.map { CTFontGetSize($0.font) } ?? 0
            #expect(points >= MapLabelLayout.mTitleMinPoints && points <= 13, "\(name) \(w): \(points)")
            #expect(l.lines(.size).count == 1)
        }
    }
    // It shrinks only as far as needed: at 90 pt it must, at 100 it fits.
    #expect(CTFontGetSize(label(90, 300, name: "Unattributed", size: "12 GB", percent: nil).lines(.name)[0].font) < 12)
    let videos = label(90, 300, name: "Videos", size: "12 GB", percent: nil)
    #expect(CTFontGetSize(videos.lines(.name)[0].font) == 12)
}
