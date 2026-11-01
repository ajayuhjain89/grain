import AppKit
import SwiftUI

/// The app's surface and text colours (the mockup's `:root`), one value per
/// theme. Views use `Tokens.color(_:)`, which re-resolves on every
/// appearance change; renderers that draw for a known theme use
/// `Tokens.rgba(_:theme:)`.
struct Tokens {
    enum Name: Sendable, Hashable, CaseIterable {
        /// The canvas.
        case sheet
        /// Popovers and menus.
        case pop
        case ink, ink2, ink3
        case line, line2
        case hover, active
        case glass
        case ok
        /// The user's accent colour: selection, focus, the primary button.
        case accent
        /// The accent at 11 % (light) or 18 % (dark).
        case accentSoft
    }

    /// `name` as a SwiftUI colour backed by a dynamic `NSColor`, so it
    /// follows the view's appearance.
    static func color(_ name: Name) -> Color {
        Color(nsColor: nsColor(name))
    }

    /// `name` as a dynamic `NSColor`.
    static func nsColor(_ name: Name) -> NSColor {
        dynamicColors[name] ?? .clear
    }

    /// `name` in `theme`.
    static func rgba(_ name: Name, theme: ThemeID) -> RGBA {
        switch name {
        case .accent: accent(theme)
        case .accentSoft: accent(theme).opacity(theme == .light ? 0.11 : 0.18)
        default: fixed(name, theme)
        }
    }

    static let sheet = color(.sheet)
    static let pop = color(.pop)
    static let ink = color(.ink)
    static let ink2 = color(.ink2)
    static let ink3 = color(.ink3)
    static let line = color(.line)
    static let line2 = color(.line2)
    static let hover = color(.hover)
    static let active = color(.active)
    static let glass = color(.glass)
    static let ok = color(.ok)
    static let accent = color(.accent)
    static let accentSoft = color(.accentSoft)

    // MARK: - values

    private static func fixed(_ name: Name, _ theme: ThemeID) -> RGBA {
        let light = theme == .light
        switch name {
        case .sheet: return light ? RGBA(hex: "#FFFFFF") : RGBA(hex: "#232220")
        case .pop: return light ? .rgba(252, 251, 249, 0.97) : .rgba(44, 43, 40, 0.97)
        case .ink: return light ? RGBA(hex: "#1D1D1B") : RGBA(hex: "#F2F0EC")
        case .ink2: return light ? RGBA(hex: "#5C5A55") : RGBA(hex: "#BCB9B1")
        // Darker than the design's pinned #7F7C75 / #8F8C85 (4.16:1 on the
        // light sheet, 4.23:1 on the dark popover): the nearest values on
        // the ink3 → ink2 line that give 4.5:1 on the sheet, a popover and
        // the sidebar (`PaletteTests.mutedTextMeets4_5OnEverySurface`).
        case .ink3: return light ? RGBA(hex: "#6A6862") : RGBA(hex: "#94918A")
        case .line: return light ? .rgba(28, 25, 20, 0.08) : .rgba(255, 255, 255, 0.07)
        case .line2: return light ? .rgba(28, 25, 20, 0.14) : .rgba(255, 255, 255, 0.13)
        case .hover: return light ? .rgba(28, 25, 20, 0.045) : .rgba(255, 255, 255, 0.05)
        case .active: return light ? .rgba(28, 25, 20, 0.08) : .rgba(255, 255, 255, 0.09)
        case .glass: return light ? .rgba(255, 255, 255, 0.78) : .rgba(44, 43, 40, 0.78)
        case .ok: return light ? RGBA(hex: "#34C759") : RGBA(hex: "#30D158")
        case .accent, .accentSoft: return accent(theme)
        }
    }

    /// `NSColor.controlAccentColor` as it resolves in `theme`.
    private static func accent(_ theme: ThemeID) -> RGBA {
        var out = RGBA(r: 0, g: 0.48, b: 1)
        theme.appearance.performAsCurrentDrawingAppearance {
            if let c = NSColor.controlAccentColor.usingColorSpace(.sRGB) {
                out = RGBA(r: c.redComponent, g: c.greenComponent, b: c.blueComponent, a: c.alphaComponent)
            }
        }
        return out
    }

    private static let dynamicColors: [Name: NSColor] = Dictionary(
        uniqueKeysWithValues: Name.allCases.map { name in (name, makeDynamic(name)) })

    private static func makeDynamic(_ name: Name) -> NSColor {
        switch name {
        // The system's own dynamic colour: it also follows a change of the
        // accent in System Settings.
        case .accent: return .controlAccentColor
        case .accentSoft:
            return NSColor(name: "grain.accentSoft") { appearance in
                NSColor.controlAccentColor.withAlphaComponent(ThemeID(appearance) == .light ? 0.11 : 0.18)
            }
        default:
            let light = fixed(name, .light).nsColor, dark = fixed(name, .dark).nsColor
            return NSColor(name: "grain.\(name)") { ThemeID($0) == .light ? light : dark }
        }
    }
}

extension ThemeID {
    /// The theme an appearance draws in (high-contrast variants included).
    init(_ appearance: NSAppearance) {
        self = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? .dark : .light
    }

    /// The system appearance of this theme.
    var appearance: NSAppearance {
        NSAppearance(named: self == .light ? .aqua : .darkAqua)!
    }
}

extension RGBA {
    /// This colour as an sRGB `NSColor`.
    var nsColor: NSColor {
        NSColor(srgbRed: r, green: g, blue: b, alpha: a)
    }

    /// This colour as an sRGB `CGColor`, for the map renderer.
    var cgColor: CGColor {
        CGColor(srgbRed: r, green: g, blue: b, alpha: a)
    }
}
