import AppKit
import Testing
@testable import Grain

private let themes: [ThemeID] = [.light, .dark]

@Test func everyCategoryToneMeets4_5InBothThemes() {
    for c in GrainCategory.allCases {
        for t in 0..<3 {
            for th in themes {
                #expect(Contrast.ratio(Palette.fill(c, tone: t, theme: th), Palette.ink(c, theme: th)) >= 4.5,
                        "\(c) \(t) \(th)")
            }
        }
    }
}

@Test func ageAndSafetyLabelsMeet4_5() {
    for th in themes {
        for bucket in 0..<5 {
            let (fill, ink) = Palette.age(bucket, theme: th)
            #expect(Contrast.ratio(fill, ink) >= 4.5, "age \(bucket) \(th)")
        }
        for s in GrainSafety.allCases {
            let (fill, ink) = Palette.safety(s, theme: th)
            #expect(Contrast.ratio(fill, ink) >= 4.5, "\(s) \(th)")
        }
    }
}

@Test func darkTonesAreTheSoftenedValues() {
    #expect(Palette.fill(.videos, tone: 0, theme: .dark) == RGBA(hex: "#753721"))
    // The mockup's soften() of each ramp's dark stops, recomputed here.
    for c in GrainCategory.allCases where c != .unattributed {
        for t in 0..<3 {
            #expect(Palette.fill(c, tone: t, theme: .dark) == soften(RGBA(hex: mockupDarkStops[c.ramp]![t])), "\(c) \(t)")
        }
    }
}

@Test func all17CategoriesHaveARampAndSymbol() {
    #expect(GrainCategory.allCases.count == 17)
    #expect(GrainCategory.allCases.map(\.rawValue) == Array(1...17))
    #expect(GrainCategory(rawValue: 0) == nil)
    for c in GrainCategory.allCases {
        #expect(!c.label.isEmpty)
        #expect(!c.symbol.isEmpty)
        #expect(NSImageExists(c.symbol), "\(c.symbol) is not an SF Symbol")
    }
    #expect(GrainCategory.cachesTemp.label == "Caches and temp")
    #expect(GrainCategory.videos.symbol == "film")
    // Unattributed is grey tone 2 whatever tone a block asks for.
    for th in themes {
        for t in 0..<3 {
            #expect(Palette.fill(.unattributed, tone: t, theme: th) == Palette.fill(.other, tone: 2, theme: th))
        }
    }
}

@Test func hoverBrightenedFillStillMeets4_5() {
    // §5: a hovered block brightens 4 % (the mockup's `brightness(1.04)`).
    for c in GrainCategory.allCases {
        for t in 0..<3 {
            for th in themes {
                let hovered = Palette.fill(c, tone: t, theme: th).brightened(by: 1.04)
                #expect(Contrast.ratio(hovered, Palette.ink(c, theme: th)) >= 4.5, "\(c) \(t) \(th)")
            }
        }
    }
    for th in themes {
        for s in GrainSafety.allCases {
            let (fill, ink) = Palette.safety(s, theme: th)
            #expect(Contrast.ratio(fill.brightened(by: 1.04), ink) >= 4.5, "\(s) \(th)")
        }
    }
}

@Test func contrastIsWCAG() {
    #expect(abs(Contrast.ratio(RGBA(hex: "#000000"), RGBA(hex: "#FFFFFF")) - 21) < 0.001)
    #expect(Contrast.ratio(RGBA(hex: "#777777"), RGBA(hex: "#777777")) == 1)
}

/// Accent text and white text on an accent fill meet 4.5:1 in both themes
/// (the system blue gives 4.0:1 either way), and stay accent-coloured.
@Test func accentTextAndFillMeet4_5() {
    for theme in themes {
        let sheet = Tokens.rgba(.sheet, theme: theme)
        let ink = Tokens.rgba(.accentInk, theme: theme)
        for surface in [sheet, Tokens.rgba(.pop, theme: theme).composited(over: sheet),
                        Tokens.rgba(.accentSoft, theme: theme).composited(over: sheet)] {
            #expect(Contrast.ratio(ink, surface) >= 4.5, "\(theme) accentInk on \(surface)")
        }
        let fill = Tokens.rgba(.accentFill, theme: theme)
        #expect(Contrast.ratio(fill, RGBA(r: 1, g: 1, b: 1)) >= 4.5, "\(theme) white on accentFill")
        // Still the accent's hue: blue stays the strongest channel for the
        // default accent (the tests run with whatever the Mac's accent is,
        // so only check it moved little).
        let accent = Tokens.rgba(.accent, theme: theme)
        #expect(abs(fill.b - accent.b) < 0.35 && abs(ink.b - accent.b) < 0.5, "\(theme)")
    }
}

/// Muted `ink3` text meets 4.5:1 (spec §UI tests) on every surface it is
/// used on, in both themes: the sheet (map screen, toolbar, docked
/// inspector), a popover or the overlaid inspector (`pop` over the sheet),
/// and the sidebar. The sidebar is the system's translucent material; the
/// mockup's `--win` drawn opaque stands in for it.
@Test func mutedTextMeets4_5OnEverySurface() {
    for theme in themes {
        let sheet = Tokens.rgba(.sheet, theme: theme)
        let sidebar = Palette.sidebarSurface(theme: theme)
        let surfaces = [("sheet", sheet), ("pop", Tokens.rgba(.pop, theme: theme).composited(over: sheet)),
                        ("sidebar", sidebar)]
        let ink3 = Tokens.rgba(.ink3, theme: theme)
        for (name, surface) in surfaces {
            let ratio = Contrast.ratio(ink3, surface)
            #expect(ratio >= 4.5, "\(theme) \(name): \(ratio)")
            // Still muted: weaker than the secondary ink2.
            #expect(ratio < Contrast.ratio(Tokens.rgba(.ink2, theme: theme), surface), "\(theme) \(name)")
        }
    }
}

@Test func tokensResolvePerTheme() {
    #expect(Tokens.rgba(.sheet, theme: .light) == RGBA(hex: "#FFFFFF"))
    #expect(Tokens.rgba(.sheet, theme: .dark) == RGBA(hex: "#232220"))
    #expect(Tokens.rgba(.line, theme: .light) == RGBA(r: 28 / 255, g: 25 / 255, b: 20 / 255, a: 0.08))
    #expect(Tokens.rgba(.accentSoft, theme: .light).a == Tokens.rgba(.accent, theme: .light).a * 0.11)
    #expect(Tokens.rgba(.accentSoft, theme: .dark).a == Tokens.rgba(.accent, theme: .dark).a * 0.18)
    // The dynamic colour resolves to each theme's value.
    for name in Tokens.Name.allCases {
        for th in themes {
            var resolved = RGBA(r: -1, g: -1, b: -1)
            th.appearance.performAsCurrentDrawingAppearance {
                let c = Tokens.nsColor(name).usingColorSpace(.sRGB)!
                resolved = RGBA(r: c.redComponent, g: c.greenComponent, b: c.blueComponent, a: c.alphaComponent)
            }
            let want = Tokens.rgba(name, theme: th)
            #expect(abs(resolved.r - want.r) < 0.002 && abs(resolved.g - want.g) < 0.002
                    && abs(resolved.b - want.b) < 0.002 && abs(resolved.a - want.a) < 0.002, "\(name) \(th)")
        }
    }
}

@Test func ageInkFollowsLuminance() {
    #expect(Palette.age(0, theme: .light).ink == RGBA(hex: "#412402"))
    #expect(Palette.age(4, theme: .light).ink == RGBA(hex: "#FAEEDA"))
    #expect(Palette.age(4, theme: .dark).ink == RGBA(hex: "#412402"))
    #expect(Palette.age(0, theme: .dark).ink == RGBA(hex: "#FAEEDA"))
    #expect(Palette.chartSafety(.review, theme: .dark) == RGBA(hex: "#BA7517"))
}

// MARK: - helpers

/// The mockup's `RAMP[r][3…5]`, before `soften()`.
private let mockupDarkStops: [Ramp: [String]] = [
    .purple: ["#3C3489", "#534AB7", "#26215C"], .teal: ["#085041", "#0F6E56", "#04342C"],
    .coral: ["#712B13", "#993C1D", "#4A1B0C"], .pink: ["#72243E", "#993556", "#4B1528"],
    .gray: ["#444441", "#5F5E5A", "#2C2C2A"], .blue: ["#0C447C", "#185FA5", "#042C53"],
    .green: ["#27500A", "#3B6D11", "#173404"], .amber: ["#633806", "#854F0B", "#412402"],
    .sky: ["#0E4560", "#1A6386", "#082B3C"], .rose: ["#6E2226", "#8F3036", "#45141A"],
    .sand: ["#5A4630", "#745B3E", "#3A2C1D"], .olive: ["#4A4B1C", "#666828", "#2E2F10"],
    .slate: ["#334155", "#475569", "#1E293B"], .stone: ["#4A453F", "#625B53", "#2F2B27"],
]

private func NSImageExists(_ symbol: String) -> Bool {
    NSImage(systemSymbolName: symbol, accessibilityDescription: nil) != nil
}

/// The mockup's `soften()`: saturation × 0.78, lightness + 0.035 capped at
/// 0.42, back to sRGB rounded to 8 bits.
private func soften(_ c: RGBA) -> RGBA {
    let (r, g, b) = (c.r, c.g, c.b)
    let mx = max(r, g, b), mn = min(r, g, b)
    var h = 0.0, s0 = 0.0
    let l0 = (mx + mn) / 2
    if mx != mn {
        let d = mx - mn
        s0 = l0 > 0.5 ? d / (2 - mx - mn) : d / (mx + mn)
        h = mx == r ? (g - b) / d + (g < b ? 6 : 0) : mx == g ? (b - r) / d + 2 : (r - g) / d + 4
        h /= 6
    }
    let s1 = s0 * 0.78, l1 = min(0.42, l0 + 0.035)
    let q = l1 < 0.5 ? l1 * (1 + s1) : l1 + s1 - l1 * s1
    let p = 2 * l1 - q
    func f(_ t0: Double) -> Double {
        let t = (t0 + 1).truncatingRemainder(dividingBy: 1)
        return t < 1 / 6 ? p + (q - p) * 6 * t : t < 0.5 ? q : t < 2 / 3 ? p + (q - p) * (2 / 3 - t) * 6 : p
    }
    func byte(_ v: Double) -> Double { (v * 255).rounded() / 255 }
    return RGBA(r: byte(f(h + 1 / 3)), g: byte(f(h)), b: byte(f(h - 1 / 3)), a: 1)
}


@Test @MainActor func appearanceStoreAppliesThePreference() {
    let saved = NSApplication.shared.appearance
    defer { NSApplication.shared.appearance = saved }
    let store = AppearanceStore(theme: .dark)
    #expect(NSApplication.shared.appearance?.name == .darkAqua)
    #expect(store.effective == .dark)
    store.theme = .light
    #expect(NSApplication.shared.appearance?.name == .aqua)
    #expect(store.effective == .light)
    store.theme = .system
    #expect(NSApplication.shared.appearance == nil)
}

/// Hand check bug 10: the sidebar's capacity bar stays visible on the
/// unselected row (the sidebar material) and the selected card (the
/// sheet): every category's segment, the greys (Other, macOS, System Data)
/// included, is at least 2:1 against both, in both themes, and keeps its
/// hue's ramp (a darker or lighter shade of the mid tone, never another
/// colour).
@Test func capacityBarSegmentsStandOutOnTheSidebar() {
    for theme in themes {
        let surfaces = [("sidebar", Palette.sidebarSurface(theme: theme)), ("sheet", Tokens.rgba(.sheet, theme: theme))]
        for c in GrainCategory.allCases {
            let bar = Palette.barFill(c, theme: theme)
            for (name, surface) in surfaces {
                let ratio = Contrast.ratio(bar, surface)
                #expect(ratio >= 2, "\(theme) \(c) on \(name): \(ratio)")
            }
        }
        // A segment that already stands out keeps its mid tone.
        let mid = Palette.fill(.projects, tone: 1, theme: theme)
        let passes = surfaces.allSatisfy { Contrast.ratio(mid, $0.1) >= 2 }
        #expect(!passes || Palette.barFill(.projects, theme: theme) == mid)
    }
}
