import AppKit
import SwiftUI

/// The map's keyboard focus, held by AppKit rather than SwiftUI (hand check
/// bug 1). The map's SwiftUI `FocusState` never took: in the real window it
/// read `false` after the tap set it (and at launch), because the map sits
/// in the split view's detail column, its own `NSHostingView`, and AppKit's
/// first responder went back to the window's root hosting view. So a click
/// never focused the map and the arrows and Return passed by it.
///
/// Now an AppKit view behind the map is the first responder while the map
/// has focus: `focus()` (a click on the map, launch, the map showing again)
/// makes it first responder, and it takes the arrows and Return in
/// `keyDown`. Anything else that becomes first responder (the sidebar's
/// list, the ⌘K field, the list view's table) takes the focus away, and
/// `isFocused` follows.
@MainActor @Observable
final class MapKeyFocus {
    /// The map view is the window's first responder.
    private(set) var isFocused = false
    /// The map should have focus once its view is in a window.
    @ObservationIgnored private var wanted = false
    @ObservationIgnored fileprivate weak var view: MapKeyResponder.KeyView?

    /// Give the map the keyboard focus (now, or once its view is in a
    /// window).
    func focus() {
        wanted = true
        claim()
    }

    /// Give the focus up, if the map has it (the list or gallery shows).
    func release() {
        wanted = false
        guard let view, let window = view.window, window.firstResponder === view else { return }
        window.makeFirstResponder(nil)
    }

    /// SwiftUI can make more than one key view for the map (one never
    /// reaches a window), so the focus keeps the one in a window.
    fileprivate func attach(_ candidate: MapKeyResponder.KeyView) {
        if view == nil || view?.window == nil || candidate.window != nil { view = candidate }
    }

    fileprivate func claim() {
        guard wanted, let view, let window = view.window else { return }
        if window.firstResponder !== view { window.makeFirstResponder(view) }
    }

    /// `view` became or stopped being first responder. Losing it to
    /// another responder ends the want; leaving the window doesn't (the map
    /// coming back into a window takes the focus again).
    fileprivate func changed(_ from: MapKeyResponder.KeyView, focused: Bool, leftWindow: Bool = false) {
        guard from === view else { return }
        if !focused, !leftWindow { wanted = false }
        if isFocused != focused { isFocused = focused }
    }
}

/// The AppKit side of `MapKeyFocus`: a view behind the map that can be
/// first responder and hands the map its key presses. It takes no clicks
/// (the map's SwiftUI gestures sit above it).
struct MapKeyResponder: NSViewRepresentable {
    let focus: MapKeyFocus
    /// A key press while the map has focus; false passes it on.
    var onKey: (KeyRoute.Key, _ modified: Bool) -> Bool

    func makeNSView(context: Context) -> KeyView {
        let view = KeyView()
        view.onKey = onKey
        view.focus = focus
        focus.attach(view)
        return view
    }

    func updateNSView(_ view: KeyView, context: Context) {
        view.onKey = onKey
        view.focus = focus
        focus.attach(view)
    }

    final class KeyView: NSView {
        var onKey: (KeyRoute.Key, Bool) -> Bool = { _, _ in false }
        weak var focus: MapKeyFocus?

        override var acceptsFirstResponder: Bool { true }

        override func hitTest(_ point: NSPoint) -> NSView? { nil }

        override func becomeFirstResponder() -> Bool {
            focus?.changed(self, focused: true)
            return true
        }

        override func resignFirstResponder() -> Bool {
            focus?.changed(self, focused: false)
            return true
        }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard window != nil else {
                focus?.changed(self, focused: false, leftWindow: true)
                return
            }
            focus?.attach(self)
            // SwiftUI settles the window's first responder after the view
            // arrives; claim the focus once it has.
            DispatchQueue.main.async { [weak self] in self?.focus?.claim() }
        }

        override func keyDown(with event: NSEvent) {
            let modified = !event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty
            if !onKey(KeyRoute.key(event), modified) { super.keyDown(with: event) }
        }
    }
}
