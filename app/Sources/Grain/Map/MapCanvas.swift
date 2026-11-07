import SwiftUI

/// The map, drawn by `MapRenderer` into a SwiftUI `Canvas`. The view is
/// keyed on the colour scheme, so a theme change always redraws every
/// block in the new theme's colours.
struct MapCanvas: View {
    let blocks: [RenderBlock]
    /// The index's map (not the scan's): its first frame ends the launch
    /// (`Signposts`).
    var endsLaunch = false

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.displayScale) private var displayScale

    /// What the last draw put on screen, for the UI audit (Task 40).
    @MainActor static var lastFrame: FrameRecord?

    var body: some View {
        let theme: ThemeID = colorScheme == .dark ? .dark : .light
        let scale = displayScale
        let blocks = blocks
        let endsLaunch = endsLaunch
        Canvas { context, size in
            context.withCGContext { cg in
                let frame = MapRenderer.draw(blocks, in: cg, theme: theme, size: size, scale: scale)
                MapCanvas.lastFrame = frame
                if endsLaunch, !blocks.isEmpty, Signposts.shared.mapFrameDrawn() { Signposts.shared.onLaunch?() }
                #if DEBUG
                UIAudit.shared.record(frame: frame, screen: UIAudit.shared.screen)
                UIAudit.shared.frameDrawn(theme)
                #endif
            }
        }
        .id(theme)
    }
}
