import SwiftUI

/// What the main window's detail shows: onboarding, a screen, or, while the
/// snapshot loads, a calm placeholder of the screen (follow-ups,
/// 2026-11-14: it used to be the plain sheet for 1.3 to 2.5 s).
enum DetailContent: Equatable {
    case onboarding
    /// The snapshot is loading: the map's or history's placeholder.
    case loading(DetailScreen)
    case screen(DetailScreen)

    static func of(phase: AppPhase, screen: DetailScreen) -> DetailContent {
        switch phase {
        case .onboarding:
            return .onboarding
        case .launching:
            switch screen {
            case .map, .history:
                return .loading(screen)
            // Their own loading states: placeholder rows and the
            // inspector's "Finding suggestions…" (Task 0), "Measuring…".
            case .suggestions, .duplicates, .junk, .systemData, .macOS, .health, .growth, .liveActivity:
                return .screen(screen)
            }
        case .scanning, .ready:
            return .screen(screen)
        }
    }
}

/// A screen's place while the snapshot loads. Static: nothing moves and
/// nothing pulses, so Reduce Motion has nothing to stop; the loaded screen
/// fades in over it (`Motion.Launch`).
struct LaunchPlaceholder: View {
    var screen: DetailScreen
    var windowWidth: CGFloat = 1280

    var body: some View {
        switch screen {
        case .history: HistoryPlaceholder(windowWidth: windowWidth)
        default: MapPlaceholder(windowWidth: windowWidth)
        }
    }
}

/// The map screen before the snapshot loads: the toolbar's place with
/// "Loading your disk…", grey blocks where the treemap will be, and the
/// inspector's place with its ring.
struct MapPlaceholder: View {
    var windowWidth: CGFloat = 1280

    static let text = "Loading your disk…"

    /// The blocks, in unit space: a fixed layout shaped like a treemap of a
    /// disk (one big category, a few middling, some small).
    static let blocks: [CGRect] = [
        CGRect(x: 0, y: 0, width: 0.44, height: 1),
        CGRect(x: 0.44, y: 0, width: 0.33, height: 0.56),
        CGRect(x: 0.77, y: 0, width: 0.23, height: 0.56),
        CGRect(x: 0.44, y: 0.56, width: 0.28, height: 0.44),
        CGRect(x: 0.72, y: 0.56, width: 0.28, height: 0.24),
        CGRect(x: 0.72, y: 0.80, width: 0.15, height: 0.20),
        CGRect(x: 0.87, y: 0.80, width: 0.13, height: 0.20),
    ]

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                // Where the back button sits once there is a map.
                Color.clear.frame(width: 30, height: 28)
                Text(Self.text).auditText()
                    .font(.system(size: 13))
                    .foregroundStyle(Tokens.ink2)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.leading, 12)
            .padding(.trailing, 16)
            .frame(height: 56)
            HStack(spacing: 0) {
                blocks
                if case .docked = placement {
                    InspectorPanel(placement: placement) { InspectorPlaceholder() }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Tokens.sheet)
    }

    private var blocks: some View {
        GeometryReader { g in
            let inset = MapGeometry.inset
            let w = max(g.size.width - inset.left - inset.right, 0)
            let h = max(g.size.height - inset.top - inset.bottom, 0)
            ForEach(Self.blocks.indices, id: \.self) { i in
                let r = Self.blocks[i]
                RoundedRectangle(cornerRadius: 8)
                    .fill(Tokens.hover)
                    .frame(width: max(r.width * w - 4, 0), height: max(r.height * h - 4, 0))
                    .position(x: inset.left + r.midX * w, y: inset.top + r.midY * h)
            }
        }
        .accessibilityHidden(true)
    }
}

/// The inspector's place before the first index: the ring and the lines
/// under it, in grey.
struct InspectorPlaceholder: View {
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            RoundedRectangle(cornerRadius: 4).fill(Tokens.hover).frame(width: 120, height: 12)
            Circle()
                .stroke(Tokens.hover, lineWidth: 16)
                .frame(width: 150, height: 150)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 12)
            ForEach([0.8, 0.6, 0.7, 0.5], id: \.self) { f in
                GeometryReader { g in
                    RoundedRectangle(cornerRadius: 4).fill(Tokens.hover).frame(width: g.size.width * f, height: 10)
                }
                .frame(height: 10)
            }
            Spacer(minLength: 0)
        }
        .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
        .accessibilityHidden(true)
    }
}

/// Cleanup history before the snapshot loads: the freed total's place,
/// its line, grey rows, and the inspector's place.
struct HistoryPlaceholder: View {
    var windowWidth: CGFloat = 1280

    static let text = "Loading cleanup history…"

    var body: some View {
        let placement = InspectorPlacement(windowWidth: windowWidth)
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 0) {
                // The hero's place (design 2026-11-20): the ring, the label
                // and the number's place.
                HStack(spacing: 26) {
                    Circle().stroke(Tokens.hover, lineWidth: Ring.Style.hero.lineWidth)
                        .frame(width: Ring.Style.hero.radius * 2, height: Ring.Style.hero.radius * 2)
                        .frame(width: Ring.Style.hero.size, height: Ring.Style.hero.size)
                    VStack(alignment: .leading, spacing: 6) {
                        Text(HistoryPage.label).auditText()
                            .font(.system(size: 13))
                            .foregroundStyle(Tokens.ink2)
                        RoundedRectangle(cornerRadius: 8).fill(Tokens.hover).frame(width: 150, height: 44)
                    }
                }
                .accessibilityElement(children: .combine)
                PlaceholderRows(style: .system, label: Self.text)
                    .padding(.top, 32)
            }
            .frame(maxWidth: PageLayout.maxWidth, alignment: .leading)
            .padding(EdgeInsets(top: 16, leading: 44, bottom: 56, trailing: 44))
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            if case .docked = placement {
                InspectorPanel(placement: placement) { InspectorPlaceholder() }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ReclaimStyle.page)
    }
}
