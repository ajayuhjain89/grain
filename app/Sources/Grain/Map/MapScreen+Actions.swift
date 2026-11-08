import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// The map screen's glue to the rest of the app: the settings it follows,
/// the menu bar's commands, Move to Trash (with its confirmation and
/// toasts, which `AppModel` and `TrashService` own), the right-click menu
/// and Quick Look.
extension MapArea {
    // MARK: - settings

    /// The settings the map follows as they change.
    struct MapSettings: Equatable {
        var binary: Bool
        var showFree: Bool
        var includePurgeable: Bool
        var reduceMotion: Bool
    }

    var mapSettings: MapSettings {
        let s = model.settings
        return MapSettings(binary: s.binary, showFree: s.showFree, includePurgeable: s.includePurgeable,
                           reduceMotion: s.reduceMotion)
    }

    func applySettings() {
        guard let map else { return }
        map.binary = model.settings.binary
        map.reduceMotion = model.settings.reduceMotion || LaunchArgs.current.reduceMotion
        map.disk = shownDisk
        inspector?.disk = shownDisk
        let showFree = model.settings.showFree
        Task { await map.setShowFree(showFree) }
    }

    // MARK: - commands and the right-click menu

    /// The styles the view switch offers at the current level.
    func styles(_ map: MapViewModel) -> [ContentStyle] {
        map.levelKind == .files ? [.grid, .list] : [.map, .list]
    }

    /// Show the current level as `new` (remembered per level of files).
    func chooseStyle(_ new: ContentStyle) {
        guard let map else { return }
        withAnimation(Motion.reduceMotion ? Motion.reduced : Motion.snap) {
            if map.levelKind == .files, let view = map.currentView {
                fileStyles[view] = new
            } else {
                style = new
            }
        }
    }

    /// A menu bar command (`AppCommands`).
    func perform(_ action: AppAction) {
        guard let map else { return }
        switch action {
        case .search: openSearch(scoped: false)
        case .searchLevel: openSearch(scoped: true)
        case .mapOrGrid: chooseStyle(styles(map)[0])
        case .list: chooseStyle(.list)
        case .inspector:
            if inspector?.content.showsToggle == true { inspectorHidden.toggle() }
        case .clearFilters: map.filters.clear()
        case .rescan: Task { await model.scanTapped() }
        case .quickLook: quickLookFiles(on: nil)
        case .back: Task { await map.back() }
        case .escape: escape()
        case .trash: trashFromKeyboard()
        case .settings: openSettings()
        }
    }

    /// Where a trash from the current view is recorded as coming from.
    var trashSource: String {
        switch shownStyle {
        case .map: "Disk map"
        case .list: "List"
        case .grid: "Gallery"
        }
    }

    /// ⌘⌫: the selected files, else the keyboard-focused item (the map's
    /// focused block, the list's selected row; `TrashKey.targets`), never
    /// the one under the pointer. With nothing selected or focused a toast
    /// says so.
    func trashFromKeyboard() {
        guard let map, model.commands.trashAllowed() else { return }
        // Each target with the bytes its block or row shows (none for the
        // selected files: they are shown whole).
        let block = map.focusedBlock.flatMap { b in b.node.map { Shown(node: $0, bytes: b.bytes) } }
        let targets = TrashKey.targets(levelIsFiles: map.levelKind == .files,
                                       selection: selection.order.filter(selection.selected.contains)
                                           .map { Shown(node: $0, bytes: nil) },
                                       style: shownStyle, mapFocused: mapFocused,
                                       focusedBlock: block,
                                       listRow: listRow.map { Shown(node: $0, bytes: listRowBytes) })
        guard !targets.isEmpty else {
            model.showInfo(Self.selectFirstText)
            return
        }
        trash(targets.map(\.node), shown: targets.count == 1 ? targets[0].bytes : nil)
    }

    /// A trash target and the bytes shown for it.
    struct Shown {
        var node: NodeRef
        var bytes: UInt64?
    }

    static let selectFirstText = "Select an item first"

    /// Where ⌘⌫ was pressed, for `TrashKey.allowed`.
    func trashKeyContext() -> TrashKey.Context {
        let key = NSApp.keyWindow
        let main = quickLook.hostWindow
        return TrashKey.Context(mainWindowIsKey: main != nil && key === main && main?.attachedSheet == nil,
                                editingText: key?.firstResponder is NSText,
                                searchOpen: search?.isOpen == true,
                                confirming: model.trash?.confirmation != nil)
    }

    /// Move `nodes` to the Trash. `shown` is the size the one block or row
    /// asked from shows; when the item holds well more (a folder seen in a
    /// scope: an app's Apps bytes of a folder full of photos), the
    /// confirmation shows what will really move, whatever its size.
    func trash(_ nodes: [NodeRef], shown: UInt64? = nil) {
        guard !nodes.isEmpty else { return }
        nonisolated(unsafe) let asked = nodes
        let source = trashSource
        Task { await model.moveToTrash(asked, source: source, shown: shown) }
    }

    /// A right-click menu entry on `block` (or the list or gallery `row` it
    /// stands for).
    func perform(_ action: ContextAction, on block: MapBlock, row: ChildRow?) {
        guard let map else { return }
        switch action {
        case .open, .showAsList:
            // A file, or a folder with nothing inside: open it in its app
            // (Finder) rather than an empty level.
            if !block.zooms {
                if let node = block.node { Task { await model.openFile(node, name: block.name) } }
                return
            }
            Task {
                if let row, !map.blocks.contains(where: { $0.key == block.key }) {
                    await map.open(row: row, under: list?.parent(of: row))
                } else {
                    await map.zoom(into: block)
                }
                if action == .showAsList { chooseStyle(.list) }
            }
        case .lockInspector:
            inspectorHidden = false
            inspector?.lock(block)
        case .reveal:
            if let node = block.node { Task { await model.reveal(node, name: block.name) } }
        case .copyPath:
            if let node = block.node { Task { await model.copyPath(node, name: block.name) } }
        case .exclude:
            if let node = block.node { Task { await model.exclude(node, name: block.name) } }
        case .trash:
            if let node = block.node { trash([node], shown: block.bytes) }
        }
    }

    /// Quick Look over the current level's files: at a level of files the
    /// gallery's cards in display order, elsewhere the map's file blocks in
    /// reading order. It opens on `file` when given, else the hovered file,
    /// else the first selected, else the first; on at most 500 files
    /// around it. A second call closes it.
    func quickLookFiles(on file: NodeRef?) {
        guard let map, let engine = model.engine else { return }
        if quickLook.isOpen {
            quickLook.close()
            return
        }
        let order: [NodeRef]
        let hovered: NodeRef?
        if map.levelKind == .files {
            order = (gallery?.sections ?? []).flatMap(\.rows).compactMap(\.node)
            hovered = file ?? hoveredFile
        } else {
            order = map.fileBlocksInReadingOrder.compactMap(\.node)
            hovered = file ?? map.hoveredBlock.flatMap { $0.view == 0 ? $0.node : nil }
        }
        guard let at = QuickLookController.target(hovered: hovered, selected: selection.selected, order: order)
        else { return }
        let window = QuickLookController.window(count: order.count, around: at)
        nonisolated(unsafe) let nodes = Array(order[window])
        let controller = quickLook
        Task {
            var urls: [URL] = []
            var current = 0
            for (i, node) in nodes.enumerated() {
                guard let path = try? await engine.nodePath(node: node) else { continue }
                if window.lowerBound + i == at { current = urls.count }
                urls.append(URL(filePath: path))
            }
            controller.toggle(items: urls, current: current)
        }
    }

    /// The detail's Open: zoom into the block.
    func open(_ header: DetailHeader) {
        guard let map, let block = map.blocks.first(where: { $0.key == header.key }) else { return }
        Task { await map.zoom(into: block) }
    }

    /// The detail's Reveal in Finder (`AppModel.reveal`).
    func reveal(_ header: DetailHeader) {
        guard let node = header.node else { return }
        Task { await model.reveal(node, name: header.name) }
    }
}
