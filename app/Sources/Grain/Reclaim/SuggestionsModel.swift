import AppKit
import Foundation
import Observation
import SwiftUI
@preconcurrency import GrainFFI

/// A command rule's action, asked from the detail view ("Run docker
/// command…") or a Junk files row ("Run…"): the command sheet plans it (`planCommand(ruleId:
/// items:)`), shows the exact command and runs it.
struct CommandRequest: Identifiable, Equatable {
    let id = UUID()
    var ruleId: String
    /// The suggestion's title, for the sheet.
    var title: String
    /// The tool's name ("docker").
    var tool: String
    /// The ticked items' command ids, in the detail's order (an
    /// all-or-nothing rule's are all of them; `planCommand` ignores them).
    var items: [String]
    var allOrNothing: Bool
    /// The rule's "Stays" line.
    var stays: String?

    static func == (a: CommandRequest, b: CommandRequest) -> Bool { a.id == b.id }
}

/// The Suggestions screen's state beyond the engine's: where the list was
/// scrolled, the trashes it starts, the command it asks for, and its keys
/// (⌘[ and Esc close the detail).
@MainActor
@Observable
final class SuggestionsModel {
    let reclaim: ReclaimModel
    /// The row at the top of the list: the list comes back there after the
    /// detail view.
    var listAnchor: String?
    /// How far the list is scrolled, in points (what it last reported).
    @ObservationIgnored var listOffset: CGFloat = 0
    /// The command the detail view asks to run; the command sheet shows
    /// it (`commandSheet`), and closing the sheet sets it back to nil.
    var commandRequest: CommandRequest? {
        didSet {
            guard commandRequest?.id != oldValue?.id else { return }
            commandSheet = commandRequest.map { CommandSheetModel(request: $0, app: app, launcher: launcher) }
        }
    }
    /// The command sheet showing, made from `commandRequest`.
    private(set) var commandSheet: CommandSheetModel?
    /// What runs a command's tool (tests put a fake here).
    @ObservationIgnored var launcher: any ProcessLauncher = SystemProcessLauncher()
    /// "Clean N safe items" or the detail's Move to Trash is running.
    private(set) var trashing = false

    init(reclaim: ReclaimModel) {
        self.reclaim = reclaim
    }

    private var app: AppModel { reclaim.app }

    static let source = "Suggestions"

    // MARK: - the list

    /// Open `row`'s detail. `act` ("Move to Trash" on a safe row): then ask
    /// to move what it ticks at once, unless an open app holds it.
    func open(_ row: SuggestionRow, act: Bool = false) async {
        await reclaim.open(row.id)
        guard act, let d = reclaim.detail, d.detail.row.id == row.id, d.canAct, case .trash = d.detail.action else {
            return
        }
        await trashTicked()
    }

    /// Back to the list, where it was.
    func back() {
        reclaim.close()
    }

    /// "Clean N safe items": what can be moved now, asked with "Frees",
    /// "Size on disk", the rules' "Stays" lines and what was left out.
    func cleanSafe() async {
        guard !trashing else { return }
        let clean = await reclaim.safeClean()
        guard !clean.nodes.isEmpty else {
            app.toasts.info(clean.leftOutLine.map { "Nothing to clean right now. \($0)." }
                ?? "Nothing to clean right now.")
            return
        }
        await trash(clean.nodes, shown: clean.frees.onDisk,
                    ask: TrashAsk(stays: clean.stays, leftOut: clean.leftOutLine))
    }

    // MARK: - the detail

    /// The footer's action: Move to Trash, or the command sheet.
    func act() async {
        guard let d = reclaim.detail, d.canAct else { return }
        switch d.detail.action {
        case .trash:
            await trashTicked()
        case let .command(tool, _):
            commandRequest = CommandRequest(ruleId: d.detail.ruleId, title: d.detail.row.title, tool: tool,
                                            items: d.tickedItems.compactMap(\.commandItem),
                                            allOrNothing: d.detail.allOrNothing, stays: d.detail.stays)
        }
    }

    /// Move the detail's ticked items to the Trash: never nothing, never
    /// while an app that owns one is open.
    func trashTicked() async {
        guard let d = reclaim.detail, d.canAct else { return }
        let nodes = d.tickedItems.compactMap(\.node)
        guard !nodes.isEmpty else { return }
        await trash(nodes, shown: d.frees.onDisk, ask: TrashAsk(stays: d.detail.stays.map { [$0] } ?? []))
    }

    /// Close the command sheet (Cancel, Done, Esc); not while its tool
    /// runs. False when it can't close or none shows.
    @discardableResult
    func closeCommand() -> Bool {
        guard let sheet = commandSheet, sheet.canClose else { return false }
        commandRequest = nil
        return true
    }

    private func trash(_ nodes: [NodeRef], shown: UInt64, ask: TrashAsk) async {
        guard let service = app.trash, !trashing else { return }
        trashing = true
        defer { trashing = false }
        await service.trash(nodes, source: Self.source, shown: shown, ask: ask)
    }

    // MARK: - keys

    /// The actions the screen answers while it shows.
    static let actions: Set<AppAction> = [.back, .escape]

    /// ⌘[ and Esc: Esc first closes the confirmation (or stops its
    /// trash); either closes the detail. False when there was nothing to
    /// do.
    @discardableResult
    func perform(_ action: AppAction) -> Bool {
        switch action {
        case .escape:
            if commandSheet != nil {
                // Esc closes the command sheet first; while its tool runs
                // it does nothing else.
                closeCommand()
                return true
            }
            if let trash = app.trash, trash.confirmation != nil {
                trash.answer(false)
                return true
            }
            guard reclaim.detail != nil else { return false }
            back()
            return true
        case .back:
            guard reclaim.detail != nil, commandSheet == nil else { return false }
            back()
            return true
        default:
            return false
        }
    }

    /// A key the window's monitor saw (`KeyRoute.window`): Esc, outside
    /// text fields. Returns whether it was used.
    func handleKey(_ event: NSEvent) -> Bool {
        let modified = !event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty
        let editing = event.window?.firstResponder is NSText
        guard KeyRoute.window(KeyRoute.key(event), modified: modified, editingText: editing) == .escape else {
            return false
        }
        return perform(.escape)
    }
}

/// The window's key monitor for a screen without the map: hands every key
/// down in its window to `onKey` (which returns whether it used it).
struct WindowKeyMonitor: NSViewRepresentable {
    var onKey: (NSEvent) -> Bool

    func makeNSView(context: Context) -> MonitorView {
        let view = MonitorView()
        view.onKey = onKey
        return view
    }

    func updateNSView(_ view: MonitorView, context: Context) {
        view.onKey = onKey
    }

    static func dismantleNSView(_ view: MonitorView, coordinator: ()) {
        view.detach()
    }

    final class MonitorView: NSView {
        var onKey: (NSEvent) -> Bool = { _ in false }
        private var monitor: Any?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            detach()
            guard window != nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                guard let self else { return event }
                nonisolated(unsafe) let event = event
                let used = MainActor.assumeIsolated { () -> Bool in
                    guard let window = self.window, event.window === window, window.attachedSheet == nil else {
                        return false
                    }
                    return self.onKey(event)
                }
                return used ? nil : event
            }
        }

        func detach() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
        }
    }
}
