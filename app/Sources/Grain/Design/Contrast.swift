import Foundation

/// The two themes every colour is defined for.
enum ThemeID: Sendable, Hashable, CaseIterable {
    case light, dark
}

/// An sRGB colour, components in 0…1.
struct RGBA: Equatable, Hashable, Sendable {
    var r, g, b, a: Double

    init(r: Double, g: Double, b: Double, a: Double = 1) {
        self.r = r
        self.g = g
        self.b = b
        self.a = a
    }

    /// `#RRGGBB`, opaque. Traps on anything else: hex values are constants.
    init(hex: String) {
        let digits = hex.hasPrefix("#") ? hex.dropFirst() : Substring(hex)
        guard digits.count == 6, let n = UInt32(digits, radix: 16) else {
            preconditionFailure("not a #RRGGBB colour: \(hex)")
        }
        self.init(r: Double(n >> 16 & 0xFF) / 255, g: Double(n >> 8 & 0xFF) / 255, b: Double(n & 0xFF) / 255)
    }

    /// `rgba(r,g,b,a)` with 0…255 components, as the mockup writes them.
    static func rgba(_ r: Double, _ g: Double, _ b: Double, _ a: Double) -> RGBA {
        RGBA(r: r / 255, g: g / 255, b: b / 255, a: a)
    }

    /// Each channel times `factor`, clamped to 1: CSS `brightness()`, the
    /// map's hover (§5).
    func brightened(by factor: Double) -> RGBA {
        RGBA(r: min(1, r * factor), g: min(1, g * factor), b: min(1, b * factor), a: a)
    }

    /// The same colour at `alpha` times its opacity.
    func opacity(_ alpha: Double) -> RGBA {
        RGBA(r: r, g: g, b: b, a: a * alpha)
    }

    /// This colour painted over the opaque `background` (source-over), as
    /// it shows on screen.
    func composited(over background: RGBA) -> RGBA {
        RGBA(r: r * a + background.r * (1 - a), g: g * a + background.g * (1 - a),
             b: b * a + background.b * (1 - a))
    }
}

/// WCAG 2 contrast.
enum Contrast {
    /// The relative luminance of an opaque colour (its alpha is ignored).
    static func luminance(_ c: RGBA) -> Double {
        func linear(_ v: Double) -> Double {
            v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }

    /// The contrast ratio of `a` and `b`, from 1 to 21.
    static func ratio(_ a: RGBA, _ b: RGBA) -> Double {
        let (la, lb) = (luminance(a), luminance(b))
        return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
    }
}
