import SwiftUI
@preconcurrency import GrainFFI

/// Storage Health's colours and symbols (mockup `--amber`).
enum HealthStyle {
    /// The amber of the status dot and the sidebar's count (mockup
    /// `--amber`).
    static func amber(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(nsColor: RGBA(hex: "#F2A33A").nsColor) : Color(nsColor: RGBA(hex: "#E8890C").nsColor)
    }

    /// Amber as text on its own soft fill: darker in light so it reads at
    /// 4.5:1.
    static func amberInk(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(nsColor: RGBA(hex: "#F2A33A").nsColor) : Color(nsColor: RGBA(hex: "#8F4B00").nsColor)
    }

    /// A finding kind's symbol on its tile.
    static func symbol(_ kind: FindingKindRec) -> String {
        switch kind {
        case .jump: "arrow.up.right"
        case .cacheComesBack: "arrow.triangle.2.circlepath"
        case .buildArtifacts: "hammer"
        case .freeSpaceFalling: "arrow.down.right"
        case .lowSpace: "exclamationmark.triangle"
        case .backgroundWriter: "waveform.path.ecg"
        }
    }
}
