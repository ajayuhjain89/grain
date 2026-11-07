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
        modifier(TextClipProbe(id: "\(fileID):\(line)", allowsTruncation: allowsTruncation))
        #else
        self
        #endif
    }
}

#if DEBUG
/// Measures the text it wraps twice in a hidden background: at its own
/// width with its ideal height (`fixedSize(horizontal: false, vertical:
/// true)`), and at its ideal width on one line. Clipped: the visible frame
/// is shorter than the wrapped text, or, showing one line, narrower than
/// that line.
struct TextClipProbe: ViewModifier {
    let id: String
    let allowsTruncation: Bool
    @State private var sizes = Sizes()

    /// The three sizes; a plain class, so measuring never invalidates the
    /// view it measures.
    @MainActor final class Sizes {
        var visible: CGSize?
        var wrapped: CGSize?
        var line: CGSize?
    }

    func body(content: Content) -> some View {
        if UIAudit.shared.isEnabled {
            content
                .background {
                    ZStack {
                        content.fixedSize(horizontal: false, vertical: true)
                            .onGeometryChange(for: CGSize.self) { $0.size } action: { sizes.wrapped = $0; report() }
                        content.fixedSize()
                            .onGeometryChange(for: CGSize.self) { $0.size } action: { sizes.line = $0; report() }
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
        let clipped = !allowsTruncation && Self.isClipped(visible: visible, wrapped: wrapped, line: line)
        UIAudit.shared.recordText(id: id, clipped: clipped, screen: UIAudit.shared.screen,
                                  instance: ObjectIdentifier(sizes))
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
}
#endif
