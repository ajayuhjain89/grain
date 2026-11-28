import AppKit
import SwiftUI

/// The menu bar icon (spec §5.7, mockup "Menu bar icon"): a tiny fill
/// gauge, drawn in code, with an amber dot when free space is low or
/// Storage Health finds something unusual. No numbers or badges.
///
/// Without the dot it is a template image, so macOS tints it for the menu
/// bar. With it the image keeps its colours: the gauge then draws in the
/// label colour of the menu bar's appearance and the dot in amber.
struct MenuBarIcon: View {
    /// The share of the disk in use, 0…1.
    let fill: Double
    let amber: Bool

    var body: some View {
        Image(nsImage: Self.image(fill: fill, amber: amber))
            .renderingMode(amber ? .original : .template)
            .accessibilityLabel(amber ? "Grain, needs a look" : "Grain")
    }

    /// The mockup's 18 pt `g-gauge`: a 6.6 pt ring at 32 % over the arc of
    /// `fill` from the top, clockwise.
    static let size = NSSize(width: 18, height: 18)
    static let radius: CGFloat = 6.6
    static let lineWidth: CGFloat = 1.7
    /// The dot's centre in the mockup's top-left coordinates, its radius
    /// and the gap cut around it.
    static let dotCentre = CGPoint(x: 15, y: 3.2)
    static let dotRadius: CGFloat = 2.7
    static let dotGap: CGFloat = 1.2

    /// The amber of the dot (the mockup's light and dark ambers).
    static func dotColor(dark: Bool) -> NSColor {
        (dark ? RGBA(hex: "#F2A33A") : RGBA(hex: "#E8890C")).nsColor
    }

    static func image(fill: Double, amber: Bool) -> NSImage {
        let fill = max(0, min(1, fill.isFinite ? fill : 0))
        let image = NSImage(size: size, flipped: false) { rect in
            // Drawn when shown: the colours resolve in the menu bar's
            // appearance.
            let dark = NSAppearance.currentDrawing().bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            let ink: NSColor = amber ? .labelColor : .black
            let centre = CGPoint(x: rect.midX, y: rect.midY)
            let track = NSBezierPath()
            track.appendArc(withCenter: centre, radius: radius, startAngle: 0, endAngle: 360)
            track.lineWidth = lineWidth
            ink.withAlphaComponent(0.32).setStroke()
            track.stroke()
            if fill > 0 {
                let arc = NSBezierPath()
                arc.appendArc(withCenter: centre, radius: radius, startAngle: 90, endAngle: 90 - 360 * fill,
                              clockwise: true)
                arc.lineWidth = lineWidth
                arc.lineCapStyle = .round
                ink.setStroke()
                arc.stroke()
            }
            if amber {
                let dot = CGPoint(x: dotCentre.x, y: rect.height - dotCentre.y)
                // A gap around the dot, so it reads apart from the ring.
                if let context = NSGraphicsContext.current {
                    context.saveGraphicsState()
                    context.compositingOperation = .clear
                    let r = dotRadius + dotGap
                    NSBezierPath(ovalIn: NSRect(x: dot.x - r, y: dot.y - r, width: 2 * r, height: 2 * r)).fill()
                    context.restoreGraphicsState()
                }
                dotColor(dark: dark).setFill()
                NSBezierPath(ovalIn: NSRect(x: dot.x - dotRadius, y: dot.y - dotRadius, width: 2 * dotRadius,
                                            height: 2 * dotRadius)).fill()
            }
            return true
        }
        image.isTemplate = !amber
        image.accessibilityDescription = "Grain"
        return image
    }
}
