import AppKit
import Testing
@testable import Grain

private func label(_ w: CGFloat, _ h: CGFloat, name: String = "Videos", context: String? = nil,
                   size: String = "151 GB", percent: String? = "15% of disk", sub: [String] = [],
                   locked: Bool = false) -> BlockLabel {
    MapLabelLayout.layout(name: name, context: context, sizeText: size, percentText: percent, subLines: sub,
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
        // M: area > 4,800, h ≥ 54, w > 72 (the narrowest block, 90 × 56, is M)
        (73, 100, .m), (72, 100, .xs),
        (126, 54, .m), (126, 53, .s),
        (90, 56, .m), (85, 56, .xs),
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

/// One rule at every tier (UI polish): the name wraps between words on at
/// most two lines, the last ending in "…" when the rest doesn't fit; never
/// clipped, never more lines than the block has room for.
@Test func titlesWrapToTwoLinesThenEndInAnEllipsis() {
    let long = "a b c d e f g h i j k l m n o p q r s t u v w x y z a b c d e f g h i j k l m n o p"
    for (w, h, tier) in [(CGFloat(160), CGFloat(420), LabelTier.xl), (120, 220, .l), (90, 120, .m),
                         (130, 70, .m)] {
        let l = label(w, h, name: long)
        #expect(l.tier == tier, "\(w) × \(h)")
        #expect(l.lines(.name).count == 2, "\(w) × \(h)")
        #expect(l.lines(.name).last?.text.hasSuffix("…") == true, "\(w) × \(h)")
        #expect(l.truncated && !l.clipped && !l.splitWord, "\(w) × \(h)")
    }
    // A block with room for one name line above the size takes one.
    let short = label(130, 56, name: long)
    #expect(short.tier == .m && short.lines(.name).count == 1 && !short.clipped)
    // A name that fits needs one line, whole.
    for (w, h) in [(CGFloat(400), CGFloat(300)), (120, 220), (130, 66), (90, 56)] {
        let l = label(w, h, name: "Videos")
        #expect(l.lines(.name).map(\.text) == ["Videos"], "\(w) × \(h)")
        #expect(!l.clipped && !l.truncated, "\(w) × \(h)")
    }
    // Two lines when the name needs two.
    let two = label(170, 300, name: "Final Cut libraries and more")
    #expect(two.lines(.name).count == 2)
    #expect(!two.clipped && !two.truncated)
    // Every block of a tier draws its name in the tier's one size, or, with
    // the XS inset, 1 pt under it (the one fallback for a word too wide).
    for (w, h, points) in [(CGFloat(400), CGFloat(300), CGFloat(15)), (120, 220, 13), (90, 56, 12), (200, 60, 12)] {
        for name in ["Videos", "Unattributed", "Visual Studio Code", "MATLAB_R2026b"] {
            let l = label(w, h, name: name)
            let fallback = l.padding.left == MapLabelLayout.xsInset
            #expect(l.lines(.name).allSatisfy {
                CTFontGetSize($0.font) == points || (fallback && CTFontGetSize($0.font) == points - 1)
            }, "\(name) \(w) × \(h)")
        }
    }
}

@Test func numbersNeverWrap() {
    for (w, h) in [(CGFloat(400), CGFloat(300)), (180, 120), (100, 70), (115, 30), (60, 40)] {
        let l = label(w, h, size: "1,234,567 GB")
        let numbers = l.lines.filter(\.isNumber)
        // One line, or (a block too narrow even for the shrunk size) no
        // label at all: never text past the block.
        #expect(numbers.count == 1 || l.tier == .none, "\(l.tier) \(w) × \(h)")
        #expect(!l.clipped, "\(w) × \(h)")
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
        name: "A name long enough for two lines", context: nil, sizeText: "1,234,567,890 GB", percentText: nil,
        rect: CGRect(x: 0, y: 0, width: 220, height: 100), locked: false, scale: 2)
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

/// Wrapped lines break only between words. A word wider than the block's
/// content isn't split ("Develop" / "er"): the line holding it ends in
/// "…" instead, at the tier's own size.
@Test func labelsBreakOnlyBetweenWords() {
    let names = ["Developer", "CoreSimulator", "com.apple.Safari", "Application Support", "DerivedData",
                 "Photos Library", "node_modules", "MATLAB_R2026b", "Visual Studio Code"]
    let wrapped: Set<LabelLine.Role> = [.name, .context, .percent, .sub]
    var cut = 0
    for name in names {
        let words = Set(name.split(whereSeparator: \.isWhitespace).map(String.init))
        for locked in [false, true] {
            for h in [CGFloat(60), 90, 140, 300] {
                for w in stride(from: CGFloat(47), through: 220, by: 1) {
                    let l = label(w, h, name: name, context: "in Library", percent: "22% of Developer",
                                  locked: locked)
                    #expect(!l.splitWord && !l.clipped, "\(name) \(w) × \(h) \(l.tier)")
                    if l.truncated { cut += 1 }
                    for line in l.lines where wrapped.contains(line.role) {
                        var tokens = line.text.split(whereSeparator: \.isWhitespace).map(String.init)
                            .filter { $0 != "\u{FFFC}" }
                        // The last token of a cut line is a word's start.
                        var prefix: String?
                        if line.truncatedLine, let last = tokens.popLast() { prefix = String(last.dropLast()) }
                        let source = line.role == .name ? words
                            : line.role == .context ? ["in", "Library"] : ["22%", "of", "Developer"]
                        for t in tokens {
                            #expect(source.contains { isWholePiece(t, of: $0) },
                                    "\(name) \(w) × \(h) \(l.tier): \(line.text)")
                        }
                        if let prefix, !prefix.isEmpty {
                            #expect(source.contains { $0.contains(prefix) }, "\(name) \(w): \(line.text)")
                        }
                    }
                }
            }
        }
    }
    // Narrow blocks did cut a name rather than split it.
    #expect(cut > 0)
    // The case that was seen: "Developer" at L in a 101 pt block.
    let developer = label(101, 200, name: "Developer")
    #expect(developer.lines(.name).count == 1)
    #expect(!developer.clipped && !developer.splitWord)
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

/// The S tier's one line: "{name}  {size}", the name ending in "…" when the
/// line is too wide; the size always whole. With less than 24 pt left for
/// the name, the size shows alone.
@Test func longNameAtSTierKeepsTheSizeWhole() {
    let name = "Application Support for a Very Long Name"
    for (w, h) in [(CGFloat(200), CGFloat(40)), (180, 26), (150, 48)] {
        #expect(MapLabelLayout.tier(width: w, height: h) == .s, "\(w) × \(h)")
        let l = label(w, h, name: name, size: "31.4 GB", percent: nil)
        #expect(!l.clipped, "\(w) × \(h)")
        #expect(l.lines.count == 1, "\(w) × \(h)")
        let text = l.lines.first?.text ?? ""
        #expect(text.hasPrefix("Applic") && text.contains("…") && text.hasSuffix("31.4 GB"), "\(w) × \(h): \(text)")
        let bounds = CGRect(x: 0, y: 0, width: w, height: h)
        #expect(l.lines.allSatisfy { bounds.contains($0.frame) }, "\(w) × \(h)")
    }
    // Too narrow for any of the name: the size alone.
    let tight = label(111, 23, name: name, size: "31.4 GB", percent: nil)
    #expect(tight.lines.map(\.text) == ["31.4 GB"] || tight.lines.first?.text.contains("…") == true)
    // A name that fits keeps the S line whole.
    let fits = label(200, 40, name: "Archives", size: "31 GB", percent: nil)
    #expect(fits.tier == .s && fits.lines.first?.role == .nameAndSize && !fits.truncated)
}

/// Text nits: a one-word name wider than a narrow M block ("Unattributed"
/// at the root, 90–100 pt wide) shows whole: the side padding drops to the
/// XS inset (6 pt), then, if it must, the name drops 1 pt (12 → 11), never
/// further. A word too wide even then ("MATLAB_R2026b") keeps the tier's
/// 12 pt and padding and ends in "…". Nothing is split or clipped.
@Test func longOneWordNamesShowWholeInTheNarrowestMBlock() {
    for name in ["Unattributed", "Applications", "CoreSimulator", "MATLAB_R2026b"] {
        for locked in [false, true] {
            for w in stride(from: CGFloat(90), through: 100, by: 0.5) {
                let l = label(w, 300, name: name, size: "12 GB", percent: nil, locked: locked)
                let what = "\(name) \(w) locked \(locked)"
                #expect(l.tier == .m, "\(what)")
                #expect(l.lines(.name).count == 1, "\(what)")
                let line = l.lines(.name)[0]
                let points = CTFontGetSize(line.font)
                #expect(!l.clipped && !l.splitWord, "\(what)")
                #expect(l.lines(.size).count == 1)
                if name == "MATLAB_R2026b" {
                    #expect(line.text.hasSuffix("…") && points == 12 && l.padding.left == 12, "\(what): \(line.text)")
                } else if !locked {
                    #expect(line.text == name && !l.truncated, "\(what): \(line.text)")
                    #expect(points == 12 || points == 11, "\(what)")
                    // The tier's 12 pt padding while the word fits it, else the
                    // XS inset.
                    let fitsPadded = l.padding.left == 12 && points == 12
                    #expect(fitsPadded || (l.padding.left == MapLabelLayout.xsInset
                        && l.padding.right == MapLabelLayout.xsInset), "\(what)")
                    // The size lines up with the name.
                    #expect(l.lines(.size)[0].frame.minX == line.frame.minX)
                }
            }
        }
    }
    // "Unattributed" and "Applications" keep 12 pt at 90 pt; only
    // "CoreSimulator" needs 11.
    #expect(CTFontGetSize(label(90, 300, name: "Unattributed").lines(.name)[0].font) == 12)
    #expect(CTFontGetSize(label(90, 300, name: "Applications").lines(.name)[0].font) == 12)
    #expect(CTFontGetSize(label(90, 300, name: "CoreSimulator").lines(.name)[0].font) == 11)
    // A name whose words fit keeps the tier's padding and size.
    let videos = label(90, 56, name: "Videos", size: "12 GB", percent: nil)
    #expect(videos.lines(.name).map(\.text) == ["Videos"])
    #expect(videos.padding.left == 12 && CTFontGetSize(videos.lines(.name)[0].font) == 12)
    // The same rule at L: a 13 pt word that misses 14 pt padding.
    let l = label(101, 200, name: "CoreSimulator")
    #expect(l.tier == .l && l.lines(.name).map(\.text) == ["CoreSimulator"] && !l.clipped)
}

/// Free's notes: joined on one line when they fit, else one per line, each
/// whole; a note that doesn't fit on its line is left out, never wrapped.
@Test func freeNotesShowWholeOrNotAtAll() {
    let notes = ["available", "+3.7 GB purgeable"]
    let wide = label(400, 300, name: "Free", percent: nil, sub: notes)
    #expect(wide.lines(.sub).map(\.text) == ["available · +3.7 GB purgeable"])
    // Too narrow to join them: one note a line.
    let narrow = label(140, 600, name: "Free", size: "19 GB", percent: nil, sub: notes)
    #expect(narrow.lines(.sub).map(\.text) == notes, "\(narrow.lines.map(\.text))")
    #expect(!narrow.clipped)
    // The narrowest Free strip (112 pt, a 104 pt block): a note too wide
    // for its line is dropped (the inspector's disk summary has it).
    let tight = label(104, 600, name: "Free", size: "19 GB", percent: nil, sub: notes)
    #expect(tight.lines(.sub).map(\.text) == ["available"], "\(tight.lines.map(\.text))")
    // Short: only what fits under the size.
    let short = label(104, 60, name: "Free", size: "19 GB", percent: nil, sub: notes)
    #expect(short.lines(.sub).isEmpty && !short.clipped)
}
