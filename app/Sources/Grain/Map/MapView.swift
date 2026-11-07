import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// The interactive map: drawn every frame while the animator moves, idle
/// otherwise; hover, click and VoiceOver go to the model, and hover and
/// click to the inspector too.
struct MapView: View {
    let map: MapViewModel
    let capacity: UInt64
    var inspector: InspectorModel?
    /// The map's keyboard focus (the arrows and Return), and whether the
    /// map style shows.
    var focus: FocusState<Bool>.Binding?
    var onMap = true
    /// A double-click on a file block: Quick Look on it.
    var quickLook: (NodeRef) -> Void = { _ in }
    /// The right-click menu for the block under the pointer.
    var menu: (MapBlock) -> ContextMenuContent = { _ in ContextMenuContent(items: [], perform: { _ in }) }

    var body: some View {
        GeometryReader { geo in
            TimelineView(.animation(paused: !map.animator.isAnimating && !map.isPulsing)) { context in
                MapCanvas(blocks: map.renderBlocks(at: context.date.timeIntervalSinceReferenceDate), endsLaunch: true)
            }
            .contentShape(Rectangle())
            .onContinuousHover(coordinateSpace: .local) { phase in
                switch phase {
                case let .active(p):
                    Signposts.shared.measure(.hover) {
                        map.hover(at: p)
                        // Between blocks the inspector keeps the last one.
                        if let b = map.hoveredBlock { inspector?.hover(b) }
                    }
                case .ended:
                    map.endHover()
                    inspector?.leaveMap()
                }
            }
            .gesture(SpatialTapGesture().onEnded { tap in
                // A click gives the map the keyboard focus.
                focus?.wrappedValue = true
                let b = map.block(at: tap.location)
                // A double-click on a file previews it.
                if let b, b.view == 0, let node = b.node, (NSApp.currentEvent?.clickCount ?? 1) >= 2 {
                    quickLook(node)
                    return
                }
                // A block that doesn't zoom locks the inspector instead.
                if let b, inspector?.click(b) == true { return }
                Task { await map.click(at: tap.location) }
            })
            .contextMenu {
                // In a gutter, the nearest block's menu.
                if let b = map.menuBlock { menu(b) }
            }
            // `.edit`: a click focuses the map even with macOS Keyboard
            // navigation off (the default). Plain `.focusable()` is an
            // "activate" interaction there, which takes focus from clicks
            // only with Keyboard navigation on, so a click left the map
            // unfocused and the arrows and Return passed by it.
            .focusable(interactions: .edit)
            .modifier(MapFocus(focus: focus))
            .focusEffectDisabled()
            .onKeyPress(keys: [.leftArrow, .rightArrow, .upArrow, .downArrow, .return]) { press in
                let modified = !press.modifiers.intersection([.command, .option, .control, .shift]).isEmpty
                let route = KeyRoute.map(KeyRoute.key(press), modified: modified,
                                         mapFocused: focus?.wrappedValue ?? true, onMap: onMap,
                                         hasFocusedBlock: map.focusedBlock != nil)
                guard case let .map(key) = route else { return .ignored }
                Task { await map.handleKey(key) }
                return .handled
            }
            .mapAccessibility(map.accessibilityElements(capacity: capacity)) { key in
                Task { await map.activate(key: key) }
            }
            #if DEBUG
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: {
                AuditHooks.shared.canvasFrame = $0
            }
            #endif
            .task(id: geo.size) {
                // Live resize sends every size: lay out once it pauses.
                if map.canvasSize != .zero { try? await Task.sleep(for: .milliseconds(80)) }
                guard !Task.isCancelled else { return }
                await map.setCanvasSize(geo.size)
            }
        }
    }
}

/// Binds the map's focus when there is a binding to bind (tests render the
/// map without one).
private struct MapFocus: ViewModifier {
    let focus: FocusState<Bool>.Binding?

    func body(content: Content) -> some View {
        if let focus { content.focused(focus) } else { content }
    }
}

/// The first scan's map (design §9.1, §27): the disk's empty outline until
/// the first bytes, then the category blocks growing out of it and the
/// Unscanned strip on the right. A click says the block can open once the
/// scan finishes.
struct ScanMapView: View {
    let scan: ScanAnimationModel

    var body: some View {
        GeometryReader { geo in
            TimelineView(.animation(paused: scan.finished && !scan.animator.isAnimating)) { context in
                MapCanvas(blocks: scan.renderBlocks(at: context.date.timeIntervalSinceReferenceDate))
            }
            .overlay {
                // One empty rounded block, the whole canvas, 1 pt `line2`.
                RoundedRectangle(cornerRadius: MapGeometry.radius)
                    .strokeBorder(Tokens.line2, lineWidth: 1)
                    .padding(MapGeometry.edgeInsets)
                    .opacity(scan.hasBytes ? 0 : 1)
                    .animation(Motion.reduceMotion ? nil : .easeOut(duration: Motion.Reveal.duration),
                               value: scan.hasBytes)
                    .allowsHitTesting(false)
            }
            .contentShape(Rectangle())
            .onContinuousHover(coordinateSpace: .local) { phase in
                switch phase {
                case let .active(p): scan.hover(at: p)
                case .ended: scan.endHover()
                }
            }
            .gesture(SpatialTapGesture().onEnded { tap in scan.click(at: tap.location) })
            .mapAccessibility(scan.accessibilityElements()) { _ in
                scan.onInfo?(ScanAnimationModel.notYetOpenable)
            }
            .task(id: geo.size) { await scan.setCanvasSize(geo.size) }
        }
    }
}

/// The first scan's counter in the middle of the canvas: files read in
/// 30 pt semibold over "{GB} read" in 12 pt `ink3`. Once blocks cover the
/// canvas it sits on a `pop` plate so it stays readable; it fades out over
/// 0.32 s when the scan finishes.
struct ScanCounter: View {
    let scan: ScanAnimationModel

    var body: some View {
        TimelineView(.animation(minimumInterval: 1 / 30, paused: scan.finished)) { context in
            VStack(spacing: 4) {
                Text("\(Int(clamping: scan.files).formatted()) files").auditText()
                    .font(.system(size: 30, weight: .semibold))
                    .monospacedDigit()
                    .tracking(-0.6)
                    .foregroundStyle(Tokens.ink)
                Text("\(ByteFormat.string(scan.bytesRead(at: context.date.timeIntervalSinceReferenceDate))) read").auditText()
                    .font(.system(size: 12))
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink3)
            }
            .padding(.horizontal, 22)
            .padding(.vertical, 14)
            .background {
                RoundedRectangle(cornerRadius: 14)
                    .fill(Tokens.pop)
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(Tokens.line2, lineWidth: 0.5))
                    .shadow(color: .black.opacity(0.12), radius: 14, y: 6)
                    .opacity(scan.hasBytes ? 1 : 0)
            }
        }
        .padding(MapGeometry.edgeInsets)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .opacity(scan.finished ? 0 : 1)
        .animation(.easeOut(duration: Motion.Scan.counterFade), value: scan.finished)
        .allowsHitTesting(false)
        .accessibilityElement(children: .combine)
    }
}

/// "Last scanned 2 days ago · Rescan", in the context bar (12 pt `ink3`).
struct SnapshotAgeLine: View {
    let text: String
    let rescan: () -> Void

    var body: some View {
        HStack(spacing: 6) {
            Text(text).auditText()
                .foregroundStyle(Tokens.ink3)
            Button("Rescan", action: rescan)
                .buttonStyle(.link)
        }
        .font(.system(size: 12))
    }
}

extension MapGeometry {
    /// The canvas margins as SwiftUI insets.
    static var edgeInsets: EdgeInsets {
        EdgeInsets(top: inset.top, leading: inset.left, bottom: inset.bottom, trailing: inset.right)
    }
}
