/// A category as Rust stores it (`Category` discriminants, 0 is "none").
enum GrainCategory: UInt8, Sendable, CaseIterable {
    case videos = 1, developer, photos, systemInternals, projects, apps, backups, cachesTemp,
         archives, macOS, documents, audio, messages, cloud, other, otherAccounts, unattributed

    /// The name shown everywhere, as Rust's `Category::label`.
    var label: String {
        switch self {
        case .videos: "Videos"
        case .developer: "Developer"
        case .photos: "Photos"
        case .systemInternals: "System internals"
        case .projects: "Projects"
        case .apps: "Apps"
        case .backups: "Backups"
        case .cachesTemp: "Caches and temp"
        case .archives: "Archives"
        case .macOS: "macOS"
        case .documents: "Documents"
        case .audio: "Audio"
        case .messages: "Messages"
        case .cloud: "Cloud"
        case .other: "Other"
        case .otherAccounts: "Other accounts"
        case .unattributed: "Unattributed"
        }
    }

    /// Its SF Symbol.
    var symbol: String {
        switch self {
        case .videos: "film"
        case .developer: "terminal"
        case .photos: "photo"
        case .systemInternals: "cpu"
        case .projects: "folder.badge.gearshape"
        case .apps: "macwindow"
        case .backups: "iphone"
        case .cachesTemp: "bolt"
        case .archives: "doc.zipper"
        case .macOS: "apple.logo"
        case .documents: "doc.text"
        case .audio: "music.note"
        case .messages: "message"
        case .cloud: "cloud"
        case .other: "ellipsis"
        case .otherAccounts: "person.2"
        case .unattributed: "questionmark"
        }
    }

    /// Its colour ramp.
    var ramp: Ramp {
        switch self {
        case .videos: .coral
        case .developer: .pink
        case .photos: .teal
        case .systemInternals: .stone
        case .projects: .amber
        case .apps: .blue
        case .backups: .sky
        case .cachesTemp: .sand
        case .archives: .purple
        case .macOS, .other, .otherAccounts, .unattributed: .gray
        case .documents: .green
        case .audio: .rose
        case .messages: .slate
        case .cloud: .olive
        }
    }
}

/// A safety level as Rust stores it (`Safety` discriminants, 0 is "none").
enum GrainSafety: UInt8, Sendable, CaseIterable {
    case safe = 1, review, managed, protected
}

/// One hue's three fill tones and its label ink, per theme.
enum Ramp: Sendable, Hashable, CaseIterable {
    case coral, pink, teal, gray, stone, blue, amber, sky, sand, purple, rose, green, olive, slate

    /// Light fills, light ink, dark fills, dark ink. The dark fills are the
    /// mockup's `soften()` of the scale's dark stops (§28), precomputed.
    fileprivate var values: (light: [String], lightInk: String, dark: [String], darkInk: String) {
        switch self {
        case .coral: (["#F5C4B3", "#F0997B", "#FAECE7"], "#4A1B0C", ["#753721", "#99492F", "#512517"], "#FAECE7")
        case .pink: (["#F4C0D1", "#ED93B1", "#FBEAF0"], "#4B1528", ["#763249", "#94435D", "#522032"], "#FBEAF0")
        case .teal: (["#9FE1CB", "#5DCAA5", "#E1F5EE"], "#04342C", ["#135749", "#1D725C", "#0C3E35"], "#E1F5EE")
        case .gray: (["#D3D1C7", "#B4B2A9", "#F1EFE8"], "#2C2C2A", ["#4D4D4A", "#686763", "#353533"], "#F1EFE8")
        case .stone: (["#C9C3BA", "#B3ABA0", "#E7E3DD"], "#2B2723", ["#524E49", "#6A645D", "#383430"], "#EFEBE6")
        case .blue: (["#B5D4F4", "#85B7EB", "#E6F1FB"], "#042C53", ["#1C4D7E", "#2B68A4", "#0F355A"], "#E6F1FB")
        case .amber: (["#FAC775", "#EF9F27", "#FAEEDA"], "#412402", ["#684113", "#86571B", "#4A2D0B"], "#FAEEDA")
        case .sky: (["#BEE3F5", "#93CFEC", "#E3F3FB"], "#062435", ["#1B4D65", "#2A6988", "#113445"], "#E3F3FB")
        case .sand: (["#E9D9C2", "#DCC4A1", "#F6EFE4"], "#33261A", ["#604F3B", "#79644B", "#423527"], "#F6EFE4")
        case .purple: (["#CECBF6", "#AFA9EC", "#EEEDFE"], "#26215C", ["#4A438C", "#4D478F", "#322D62"], "#EEEDFE")
        case .rose: (["#F7C7C9", "#F09FA3", "#FCE9EA"], "#45141A", ["#723033", "#914045", "#4C1E24"], "#FCE9EA")
        case .green: (["#C0DD97", "#97C459", "#EAF3DE"], "#173404", ["#305715", "#44711F", "#203E0C"], "#EAF3DE")
        case .olive: (["#DCDDA8", "#C6C87F", "#F1F1DC"], "#2A2B0D", ["#515227", "#6B6D35", "#373819"], "#F3F3E1")
        case .slate: (["#CBD5E1", "#AFBCCD", "#E8EDF3"], "#1E293B", ["#3E4A5C", "#525E70", "#283243"], "#E8EDF3")
        }
    }
}

/// The colours of map blocks, tags and charts. Every label ink here meets
/// 4.5:1 on its fill in both themes (`PaletteTests`).
enum Palette {
    /// Tone `tone` (0…2; others wrap) of `ramp`.
    static func fill(_ ramp: Ramp, tone: Int, theme: ThemeID) -> RGBA {
        rampFills[theme]![ramp]![((tone % 3) + 3) % 3]
    }

    /// The label ink of `ramp`.
    static func ink(_ ramp: Ramp, theme: ThemeID) -> RGBA {
        rampInks[theme]![ramp]!
    }

    /// A block of category `c` at tone `tone` (Rust's `MapBlock.tone`).
    /// Unattributed is always grey tone 2.
    static func fill(_ c: GrainCategory, tone: Int, theme: ThemeID) -> RGBA {
        fill(c.ramp, tone: c == .unattributed ? 2 : tone, theme: theme)
    }

    /// The label ink of category `c`.
    static func ink(_ c: GrainCategory, theme: ThemeID) -> RGBA {
        ink(c.ramp, theme: theme)
    }

    /// The sidebar's material as it composites on the default desktop:
    /// the surface muted text and the capacity bar are checked against.
    static func sidebarSurface(theme: ThemeID) -> RGBA {
        theme == .light ? RGBA.rgba(234, 231, 225, 1)
            : RGBA.rgba(30, 29, 27, 0.72).composited(over: RGBA(hex: "#000000"))
    }

    /// A capacity bar segment of category `c` (the sidebar's disk card):
    /// the mid tone, moved toward the label ink just enough to stand at
    /// least 2:1 against the sidebar and the sheet (the pale greys of
    /// Other, macOS and System Data vanish on the sidebar otherwise).
    static func barFill(_ c: GrainCategory, theme: ThemeID) -> RGBA {
        let from = fill(c, tone: 1, theme: theme), toward = ink(c, theme: theme)
        let surfaces = [sidebarSurface(theme: theme), Tokens.rgba(.sheet, theme: theme)]
        func ok(_ x: RGBA) -> Bool { surfaces.allSatisfy { Contrast.ratio(x, $0) >= 2 } }
        func mix(_ t: Double) -> RGBA {
            RGBA(r: from.r + (toward.r - from.r) * t, g: from.g + (toward.g - from.g) * t,
                 b: from.b + (toward.b - from.b) * t)
        }
        if ok(from) { return from }
        var (low, high) = (0.0, 1.0)
        for _ in 0..<16 {
            let mid = (low + high) / 2
            if ok(mix(mid)) { high = mid } else { low = mid }
        }
        return mix(high)
    }

    /// Age bucket `bucket` (0 under a month … 4 over two years; clamped):
    /// the five-stop amber scale (§28), ink chosen by luminance.
    static func age(_ bucket: Int, theme: ThemeID) -> (fill: RGBA, ink: RGBA) {
        let stops = theme == .light ? ageLight : ageDark
        let fill = stops[min(max(bucket, 0), stops.count - 1)]
        return (fill, Contrast.luminance(fill) > 0.25 ? ageDarkInk : ageLightInk)
    }

    /// The map fill and label ink of a safety level.
    static func safety(_ s: GrainSafety, theme: ThemeID) -> (fill: RGBA, ink: RGBA) {
        switch s {
        case .safe: (fill(.teal, tone: 0, theme: theme), ink(.teal, theme: theme))
        case .review: (RGBA(hex: theme == .light ? "#F6DDB0" : "#7A5A1F"), ink(.amber, theme: theme))
        case .managed: (fill(.sky, tone: 0, theme: theme), ink(.sky, theme: theme))
        case .protected: (fill(.gray, tone: 1, theme: theme), ink(.gray, theme: theme))
        }
    }

    /// A safety level in charts (§32): stronger than the map fills.
    static func chartSafety(_ s: GrainSafety, theme: ThemeID) -> RGBA {
        let light = theme == .light
        return switch s {
        case .safe: RGBA(hex: light ? "#5DCAA5" : "#1D9E75")
        case .review: RGBA(hex: light ? "#EF9F27" : "#BA7517")
        case .managed: RGBA(hex: light ? "#85B7EB" : "#378ADD")
        case .protected: RGBA(hex: light ? "#B4B2A9" : "#5F5E5A")
        }
    }

    // MARK: - tables, parsed once

    private static let rampFills: [ThemeID: [Ramp: [RGBA]]] = [
        .light: Dictionary(uniqueKeysWithValues: Ramp.allCases.map { ($0, $0.values.light.map(RGBA.init(hex:))) }),
        .dark: Dictionary(uniqueKeysWithValues: Ramp.allCases.map { ($0, $0.values.dark.map(RGBA.init(hex:))) }),
    ]
    private static let rampInks: [ThemeID: [Ramp: RGBA]] = [
        .light: Dictionary(uniqueKeysWithValues: Ramp.allCases.map { ($0, RGBA(hex: $0.values.lightInk)) }),
        .dark: Dictionary(uniqueKeysWithValues: Ramp.allCases.map { ($0, RGBA(hex: $0.values.darkInk)) }),
    ]
    private static let ageLight = ["#FAEEDA", "#FAC775", "#EF9F27", "#9A5E0D", "#633806"].map(RGBA.init(hex:))
    private static let ageDark = ["#3A3631", "#633806", "#854F0B", "#C98522", "#EF9F27"].map(RGBA.init(hex:))
    private static let ageDarkInk = RGBA(hex: "#412402")
    private static let ageLightInk = RGBA(hex: "#FAEEDA")
}
