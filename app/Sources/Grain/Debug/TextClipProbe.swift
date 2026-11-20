import SwiftUI

extension View {
    /// The UI audit's clip probe on a `Text` (Task 40): DEBUG builds measure
    /// it while the audit runs and report it cut off when it wraps past its
    /// frame, or is truncated on one line. A text that truncates on purpose
    /// (a search row, a list's Name cell, a head-truncated path) passes
    /// `allowsTruncation` and carries its full text in `.help()`. Nothing in
    /// Release, and nothing while the audit is off.
    func auditText(allowsTruncation: Bool = false, fileID: StaticString = #fileID, line: UInt = #line)
        -> some View {
        #if DEBUG
        modifier(TextClipProbe(id: "\(fileID):\(line)", allowsTruncation: allowsTruncation, string: nil))
        #else
        self
        #endif
    }
}

extension View {
    /// The clip probe on a view that shows `string` across several texts
    /// (a size set as number and unit): the audit and the tests read it
    /// whole.
    func auditText(string: String, fileID: StaticString = #fileID, line: UInt = #line) -> some View {
        #if DEBUG
        modifier(TextClipProbe(id: "\(fileID):\(line)", allowsTruncation: false, string: string))
        #else
        self
        #endif
    }
}

extension Text {
    /// The clip probe on this text (see `View.auditText`), which also
    /// knows its words: a text that wraps with a word wider than its frame
    /// broke that word across lines ("MATLAB_R2" / "026b"), an issue too.
    /// Call it on the `Text` itself, before `.font`: the words are measured
    /// in the environment's font, which a later `.font` sets.
    func auditText(allowsTruncation: Bool = false, fileID: StaticString = #fileID, line: UInt = #line)
        -> some View {
        #if DEBUG
        modifier(TextClipProbe(id: "\(fileID):\(line)", allowsTruncation: allowsTruncation,
                               string: TextClipProbe.string(of: self)))
        #else
        self
        #endif
    }
}

#if DEBUG
/// Measures the text it wraps in a hidden background: at its own width
/// with its ideal height (`fixedSize(horizontal: false, vertical: true)`),
/// at its ideal width on one line, and, when its string is known, each of
/// its unbreakable runs (`words`) on one line. Clipped: the
/// visible frame is shorter than the wrapped text, or, showing one line,
/// narrower than that line. A broken word: it shows more than one line and
/// a run is wider than its frame, so a line ended inside that run.
struct TextClipProbe: ViewModifier {
    let id: String
    let allowsTruncation: Bool
    /// The text's string, when it could be read (`string(of:)`).
    let string: String?
    @State private var sizes = Sizes()

    /// The sizes; a plain class, so measuring never invalidates the view
    /// it measures.
    @MainActor final class Sizes {
        var visible: CGSize?
        var wrapped: CGSize?
        var line: CGSize?
        /// Each run's one-line width, by its index.
        var words: [Int: CGFloat] = [:]
    }

    func body(content: Content) -> some View {
        if UIAudit.shared.isEnabled {
            let words = string.map(Self.words) ?? []
            content
                .background {
                    ZStack {
                        content.fixedSize(horizontal: false, vertical: true)
                            .onGeometryChange(for: CGSize.self) { $0.size } action: { sizes.wrapped = $0; report() }
                        content.fixedSize()
                            .onGeometryChange(for: CGSize.self) { $0.size } action: { sizes.line = $0; report() }
                        ForEach(Array(words.enumerated()), id: \.offset) { i, word in
                            Text(verbatim: word).fixedSize()
                                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: {
                                    sizes.words[i] = $0
                                    report()
                                }
                        }
                    }
                    .hidden()
                    .accessibilityHidden(true)
                }
                .onGeometryChange(for: CGSize.self) { $0.size } action: { sizes.visible = $0; report() }
        } else {
            content
        }
    }

    private func report() {
        guard let visible = sizes.visible, let wrapped = sizes.wrapped, let line = sizes.line else { return }
        let verdict: TextVerdict
        if !allowsTruncation && Self.isClipped(visible: visible, wrapped: wrapped, line: line) {
            verdict = .clipped
        } else if Self.breaksWord(visible: visible, line: line, widestWord: sizes.words.values.max() ?? 0) {
            verdict = .brokenWord
        } else {
            verdict = .fine
        }
        UIAudit.shared.recordText(id: id, verdict: verdict, screen: UIAudit.shared.screen,
                                  instance: ObjectIdentifier(sizes), string: string)
    }

    /// Whether a text shown in `visible` is cut off, given its height when
    /// wrapped at that width and its one-line size. Half a point of slack
    /// for rounding.
    static func isClipped(visible: CGSize, wrapped: CGSize, line: CGSize) -> Bool {
        guard visible.width > 0, visible.height > 0 else { return false }
        if wrapped.height > visible.height + 0.5 { return true }
        let oneLine = visible.height < line.height * 1.5
        return oneLine && line.width > visible.width + 0.5
    }

    /// Whether a text shown in `visible` on more than one line split a
    /// word: its widest unbreakable run is wider than the frame.
    static func breaksWord(visible: CGSize, line: CGSize, widestWord: CGFloat) -> Bool {
        guard visible.width > 0, line.height > 0 else { return false }
        return visible.height >= line.height * 1.5 && widestWord > visible.width + 0.5
    }

    /// The runs a line may not break inside, as AppKit's typesetter
    /// breaks: at spaces, and after "/" or a hyphen; not at "_" or "."
    /// ("MATLAB_R2026b", "com.microsoft.VSCode.ShipIt" are one word each,
    /// which it splits anywhere when they don't fit).
    static func words(_ s: String) -> [String] {
        var out: Set<String> = []
        for token in s.split(whereSeparator: \.isWhitespace) {
            var run = ""
            for c in token {
                run.append(c)
                if c == "/" || c == "-" || c == "\u{2010}" || c == "\u{2013}" {
                    out.insert(run)
                    run = ""
                }
            }
            if !run.isEmpty { out.insert(run) }
        }
        return out.sorted()
    }

    /// A `Text`'s string, read by reflection (DEBUG only): verbatim
    /// storage, or a localized key as resolved (its description). `nil`
    /// for a concatenation or anything else.
    static func string(of text: Text) -> String? {
        guard let storage = Mirror(reflecting: text).children.first(where: { $0.label == "storage" })?.value else {
            return nil
        }
        for child in Mirror(reflecting: storage).children {
            if let s = child.value as? String { return s }
            let d = String(describing: child.value)
            if let r = d.range(of: ">: \""), d.hasSuffix("\""), r.upperBound < d.endIndex {
                return String(d[r.upperBound..<d.index(before: d.endIndex)])
            }
        }
        return nil
    }
}

/// What the probe found about one text.
enum TextVerdict: Sendable {
    case fine, clipped, brokenWord
}
#endif
