import AppKit
import Quartz
import SwiftUI
@preconcurrency import GrainFFI

/// Quick Look (design §30, Task 34): the system `QLPreviewPanel` over the
/// files of the current level. Space opens it on the hovered file, else the
/// first selected one, else the level's first file; a double-click on a
/// file does the same. ← and → browse the level's files (wrapping around);
/// Space or Esc closes it.
///
/// The controller sits in the window's responder chain (`QuickLookHost`),
/// where the panel looks for whoever takes control of it.
@MainActor
final class QuickLookController: NSResponder, @preconcurrency QLPreviewPanelDataSource,
    @preconcurrency QLPreviewPanelDelegate {
    /// Files the panel holds at most: the current page window.
    static let windowSize = 500

    /// The files shown, in display order.
    private(set) var items: [URL] = []
    /// The file shown now, an index into `items`.
    var currentIndex = 0
    /// The panel while this controller drives it.
    private var panel: QLPreviewPanel?
    /// The window the host view is in: the main (map) window.
    weak var hostWindow: NSWindow?

    override init() {
        super.init()
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
    }

    // MARK: - choosing the files

    /// The file Space opens, as an index into `order` (the level's files in
    /// display order): the hovered one, else the first selected one, else
    /// the first; `nil` without files.
    static func target(hovered: NodeRef?, selected: Set<NodeRef>, order: [NodeRef]) -> Int? {
        guard !order.isEmpty else { return nil }
        if let hovered, let i = order.firstIndex(of: hovered) { return i }
        if let i = order.firstIndex(where: selected.contains) { return i }
        return 0
    }

    /// The files of a level of `count` the panel holds, around `current`:
    /// all of them up to `windowSize`, otherwise the `windowSize` centred on
    /// it (moved in at either end).
    static func window(count: Int, around current: Int, size: Int = windowSize) -> Range<Int> {
        guard count > size else { return 0..<max(count, 0) }
        let start = min(max(current - size / 2, 0), count - size)
        return start..<(start + size)
    }

    // MARK: - the panel

    /// Whether the system panel is showing.
    var isOpen: Bool {
        QLPreviewPanel.sharedPreviewPanelExists() && QLPreviewPanel.shared().isVisible
    }

    /// Open the panel on `items[current]`, or close it when it shows.
    func toggle(items: [URL], current: Int) {
        if isOpen {
            close()
            return
        }
        guard !items.isEmpty else { return }
        load(items: items, current: current)
        guard let panel = QLPreviewPanel.shared() else { return }
        if self.panel === panel {
            panel.reloadData()
            panel.currentPreviewItemIndex = currentIndex
        }
        panel.makeKeyAndOrderFront(nil)
    }

    /// Hold `items`, showing `items[current]` (clamped).
    func load(items: [URL], current: Int) {
        self.items = items
        currentIndex = items.isEmpty ? 0 : min(max(current, 0), items.count - 1)
    }

    func close() {
        guard isOpen else { return }
        QLPreviewPanel.shared().orderOut(nil)
    }

    /// Show the file `step` files on, wrapping around at either end.
    func browse(by step: Int) {
        guard !items.isEmpty else { return }
        let n = items.count
        currentIndex = ((currentIndex + step) % n + n) % n
        panel?.currentPreviewItemIndex = currentIndex
    }

    // MARK: - QLPreviewPanelController (the responder chain)

    // The panel calls these on the main thread; they are declared on
    // NSObject, outside any actor.
    override nonisolated func acceptsPreviewPanelControl(_ panel: QLPreviewPanel!) -> Bool { true }

    override nonisolated func beginPreviewPanelControl(_ panel: QLPreviewPanel!) {
        MainActor.assumeIsolated {
            guard let panel else { return }
            self.panel = panel
            panel.dataSource = self
            panel.delegate = self
            panel.reloadData()
            panel.currentPreviewItemIndex = currentIndex
        }
    }

    override nonisolated func endPreviewPanelControl(_ panel: QLPreviewPanel!) {
        MainActor.assumeIsolated {
            guard let panel else { return }
            if self.panel === panel { self.panel = nil }
            panel.dataSource = nil
            panel.delegate = nil
        }
    }

    // MARK: - QLPreviewPanelDataSource

    func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int { items.count }

    func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> (any QLPreviewItem)! {
        guard items.indices.contains(index) else { return nil }
        return items[index] as NSURL
    }

    // MARK: - QLPreviewPanelDelegate

    /// ← and → browse the level's files; Space closes the panel (Esc closes
    /// it on its own).
    func previewPanel(_ panel: QLPreviewPanel!, handle event: NSEvent!) -> Bool {
        guard let event, event.type == .keyDown else { return false }
        switch event.keyCode {
        case KeyCode.left:
            browse(by: -1)
            return true
        case KeyCode.right:
            browse(by: 1)
            return true
        case KeyCode.space:
            close()
            return true
        default:
            return false
        }
    }

    /// Virtual key codes the panel and the window's key routing read.
    enum KeyCode {
        static let space: UInt16 = 49
        static let escape: UInt16 = 53
        static let returnKey: UInt16 = 36
        static let keypadEnter: UInt16 = 76
        static let left: UInt16 = 123
        static let right: UInt16 = 124
        static let down: UInt16 = 125
        static let up: UInt16 = 126
        static let delete: UInt16 = 51
    }
}

/// Puts a `QuickLookController` in its window's responder chain, right
/// after the window, while the view is in one, and hands the key window's
/// key presses to `onKey` (no sheet attached), which decides with
/// `KeyRoute.window` (Space and Esc, never while a text field is being
/// edited). `onKey` returns whether it used the key.
struct QuickLookHost: NSViewRepresentable {
    let controller: QuickLookController
    var onKey: (NSEvent) -> Bool = { _ in false }

    func makeNSView(context: Context) -> HostView {
        let view = HostView()
        view.controller = controller
        view.onKey = onKey
        return view
    }

    func updateNSView(_ view: HostView, context: Context) {
        view.controller = controller
        view.onKey = onKey
    }

    static func dismantleNSView(_ view: HostView, coordinator: ()) {
        view.detach()
    }

    final class HostView: NSView {
        var controller: QuickLookController?
        var onKey: (NSEvent) -> Bool = { _ in false }
        private var monitor: Any?
        private weak var attachedWindow: NSWindow?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            detach()
            guard let window, let controller else { return }
            controller.nextResponder = window.nextResponder
            window.nextResponder = controller
            controller.hostWindow = window
            attachedWindow = window
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                guard let self else { return event }
                nonisolated(unsafe) let event = event
                let used = MainActor.assumeIsolated { self.route(event) }
                return used ? nil : event
            }
        }

        /// Whether the key went to `onKey` and was used there.
        private func route(_ event: NSEvent) -> Bool {
            guard let window = attachedWindow, event.window === window, window.isKeyWindow,
                  window.attachedSheet == nil else { return false }
            return onKey(event)
        }

        func detach() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            if let window = attachedWindow, let controller, window.nextResponder === controller {
                window.nextResponder = controller.nextResponder
                controller.nextResponder = nil
            }
            attachedWindow = nil
        }
    }
}
