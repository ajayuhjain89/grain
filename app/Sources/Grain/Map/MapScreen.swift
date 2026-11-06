import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// The map screen: the toolbar with the scan's progress line, the context
/// line (the snapshot's age, a rescan's "Showing the last scan…", the
/// partial-access banner), then the map with the inspector beside it (or
/// over it in a narrow window). During the very first scan the map is the
/// live scan animation and the inspector its ring.
struct MapArea: View {
    let model: AppModel
    /// The window's width, for the inspector's placement.
    var windowWidth: CGFloat = 1280
    @State private var map: MapViewModel?
    @State private var inspector: InspectorModel?
    @State private var inspectorHidden = false
    /// Map or list at levels of folders (⌘1, ⌘2).
    @State private var style: ContentStyle = .map
    /// Grid or list at each level of files the user switched.
    @State private var fileStyles: [UInt64: ContentStyle] = [:]
    @State private var list: ChildListModel?
    @State private var gallery: GalleryModel?
    @State private var selection = SelectionModel()
    /// Quick Look over the level's files (Space, a double-click).
    @State private var quickLook = QuickLookController()
    /// The file under the pointer in the gallery, or selected in the list:
    /// what Space previews first.
    @State private var hoveredFile: NodeRef?
    /// ⌘K search.
    @State private var search: SearchModel?
    /// The map has keyboard focus: the arrows and Return reach it.
    @FocusState private var mapFocused: Bool
    @Environment(\.openSettings) private var openSettings

    /// The disk as the map and the inspector show it: without the
    /// purgeable line when Settings › Scanning says so.
    private var shownDisk: DiskInfo? {
        guard var disk = model.disk else { return nil }
        if !model.settings.includePurgeable { disk.purgeable = nil }
        return disk
    }

    /// The settings the map follows as they change.
    private struct MapSettings: Equatable {
        var binary: Bool
        var showFree: Bool
        var includePurgeable: Bool
        var reduceMotion: Bool
    }

    private var mapSettings: MapSettings {
        let s = model.settings
        return MapSettings(binary: s.binary, showFree: s.showFree, includePurgeable: s.includePurgeable,
                           reduceMotion: s.reduceMotion)
    }

    private func applySettings() {
        guard let map else { return }
        map.binary = model.settings.binary
        map.reduceMotion = model.settings.reduceMotion || LaunchArgs.current.reduceMotion
        map.disk = shownDisk
        inspector?.disk = shownDisk
        let showFree = model.settings.showFree
        Task { await map.setShowFree(showFree) }
    }

    var body: some View {
        let content = inspector?.content ?? .empty
        let placement = InspectorPlacement(windowWidth: windowWidth)
        let showsPanel = content.showsPanel(userHidden: inspectorHidden)
        VStack(alignment: .leading, spacing: 0) {
            toolbar(showsToggle: content.showsToggle)
            VStack(alignment: .leading, spacing: 10) {
                TimelineView(.periodic(from: .now, by: 60)) { context in
                    if let line = model.snapshotAgeLine(now: context.date) {
                        SnapshotAgeLine(text: line) { Task { await model.scanTapped() } }
                    }
                }
                if let line = model.scanContextLine {
                    Text(line)
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                }
                if model.showsPartialAccessBanner {
                    PartialAccessBanner()
                }
            }
            .padding(.horizontal, 30)
            if let map {
                FilterChips(model: map.filters, dimsInPlace: shownStyle == .map)
                    .padding(EdgeInsets(top: 0, leading: 16, bottom: 6, trailing: 16))
            }
            HStack(spacing: 0) {
                canvas
                    .overlay(alignment: .trailing) {
                        if showsPanel, case .overlay = placement {
                            panel(placement)
                                .transition(.move(edge: .trailing).combined(with: .opacity))
                        }
                    }
                if showsPanel, case .docked = placement {
                    panel(placement)
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
            .animation(Motion.reduceMotion ? Motion.reduced : .spring(duration: 0.3), value: showsPanel)
        }
        .overlay {
            if let search, search.isOpen {
                SearchPalette(model: search, binary: map?.binary ?? false, fly: fly, reveal: revealHit)
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: search?.isOpen)
        .overlay {
            if let trash = model.trash, let ask = trash.confirmation {
                ConfirmSheet(confirmation: ask) { trash.answer($0) }
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: model.trash?.confirmation)
        // Above the confirmation and the search palette.
        .toasts(model.toasts)
        .onAppear { model.commands.attach(perform) }
        .onDisappear { model.commands.detach() }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Tokens.sheet)
        .background(QuickLookHost(controller: quickLook, onKey: handleKey))
        .onChange(of: model.phase, initial: true) { syncInspector() }
        .onChange(of: model.disk, initial: true) { syncInspector() }
        .task(id: model.indexVersion) { await loadMap() }
        .onChange(of: model.contentVersion) { indexChangedInPlace() }
        .onChange(of: mapSettings) { applySettings() }
        .onChange(of: map?.filters.spec) { _, spec in
            guard spec != nil else { return }
            Task { await map?.applyFilters() }
        }
        .task(id: listKey) { await loadList() }
        .task(id: galleryKey) { await loadGallery() }
        .onChange(of: gallery?.generation) { syncSelection() }
        .onChange(of: map?.currentView) {
            selection.clear()
            hoveredFile = nil
        }
        // The map takes the keyboard focus when it appears (launch) and
        // whenever it shows again; the list or gallery takes it otherwise.
        .onChange(of: MapFocusKey(hasMap: map != nil, onMap: shownStyle == .map), initial: true) { _, key in
            mapFocused = key.hasMap && key.onMap
        }
        .task(id: selection.selected) {
            if let engine = model.engine { await selection.refreshPlan(engine: engine) }
        }
    }

    /// The map, or during the first scan the live scan and its counter.
    /// The list sits over the map, which stays laid out underneath (its
    /// canvas size and level follow the list's moves).
    private var canvas: some View {
        ZStack {
            if let map {
                MapView(map: map, capacity: model.disk?.capacity ?? 0, inspector: inspector,
                        focus: $mapFocused, onMap: shownStyle == .map,
                        quickLook: { node in quickLookFiles(on: node) },
                        menu: { block in
                            ContextMenuContent(items: ContextMenu.items(for: block, binary: map.binary)) { action in
                                perform(action, on: block, row: nil)
                            }
                        })
                    .opacity(shownStyle == .map ? 1 : 0)
                    .allowsHitTesting(shownStyle == .map)
                    .accessibilityHidden(shownStyle != .map)
                if shownStyle == .grid, let gallery {
                    GalleryView(model: gallery, selection: selection, name: map.path.last?.name ?? "",
                                levelBytes: map.path.last?.block?.bytes ?? 0,
                                category: map.path.last?.block.flatMap { GrainCategory(rawValue: $0.category) },
                                binary: map.binary,
                                path: { node in try? await map.engine.nodePath(node: node) },
                                onReveal: { row in
                                    if let node = row.node { Task { await model.reveal(node, name: row.name) } }
                                },
                                onQuickLook: { row in quickLookFiles(on: row.node) },
                                onMenu: { action, row in perform(action, on: map.block(for: row), row: row) },
                                pulse: map.pulse,
                                onHover: { row in
                                    hoveredFile = row?.node
                                    if let row { inspector?.hover(map.block(for: row)) } else { inspector?.leaveMap() }
                                })
                    .transition(.opacity)
                }
                if shownStyle == .list, let list {
                    ChildListView(model: list, open: { row in Task { await map.open(row: row) } },
                                  select: { row in
                                      hoveredFile = row?.view == 0 ? row?.node : nil
                                      if let row { inspector?.hover(map.block(for: row)) } else { inspector?.leaveMap() }
                                  }, quickLook: { row in quickLookFiles(on: row.node) },
                                  menu: { action, row in perform(action, on: map.block(for: row), row: row) },
                                  binary: map.binary, pulse: map.pulse)
                    .padding(.horizontal, 6)
                    .transition(.opacity)
                }
            } else if let scan = model.scanAnimation, scan.showsLiveMap {
                ScanMapView(scan: scan)
            } else {
                Color.clear
            }
            if let scan = model.scanAnimation, scan.showsLiveMap {
                ScanCounter(scan: scan)
            }
        }
        .overlay(alignment: .bottom) {
            if let map, map.levelKind == .files {
                SelectionCapsule(text: selection.capsuleText(binary: map.binary)) {
                    trash(selection.order.filter(selection.selected.contains))
                }
            }
        }
    }

    private func panel(_ placement: InspectorPlacement) -> some View {
        InspectorPanel(placement: placement) {
            if let inspector {
                InspectorView(inspector: inspector, scan: model.scanAnimation, binary: map?.binary ?? false,
                              onOpen: open, onReveal: reveal,
                              selection: map?.levelKind == .files ? selection : nil)
            }
        }
    }

    /// The toolbar, or during the first scan just the disk's crumb; the
    /// progress line runs along its bottom edge either way, so it can fade
    /// out after the scan whichever toolbar is showing.
    private func toolbar(showsToggle: Bool) -> some View {
        let shown = Binding(get: { !inspectorHidden }, set: { inspectorHidden = !$0 })
        return ZStack {
            if let map {
                ToolbarView(map: map, diskName: model.disk?.name ?? "Macintosh HD",
                            inspectorShown: showsToggle ? shown : nil,
                            styles: styles(map), style: shownStyle, chooseStyle: chooseStyle,
                            list: shownStyle == .grid ? gallery : shownStyle == .list ? list : nil)
            } else if case .scanning = model.phase {
                HStack(spacing: 6) {
                    // Where the back button sits once there is a map.
                    Color.clear.frame(width: 30, height: 28)
                    Breadcrumbs(titles: [model.scanEstimate?.name ?? "Macintosh HD"]) { _ in }
                    Spacer(minLength: 0)
                    if showsToggle {
                        InspectorToggle(isOn: shown)
                    }
                }
                .padding(.leading, 12)
                .padding(.trailing, 16)
            }
        }
        .frame(height: 56)
        .overlay(alignment: .bottom) {
            ScanProgressLine(progress: model.scanFraction)
        }
    }

    /// What the list shows: reloaded when the level, its filter, the index
    /// or the style changes.
    private struct ListKey: Hashable {
        var style: ContentStyle
        var view: UInt64?
        var filter: FilterSpec?
        var version: Int
    }

    private var listKey: ListKey {
        ListKey(style: shownStyle, view: map?.hasLayout == true ? map?.currentView : nil, filter: map?.filter,
                version: model.contentVersion)
    }

    /// How the current level shows: at a level of files, the grid or the
    /// list (the user's choice there, else the grid for Videos, Photos and
    /// Messages); elsewhere the map or the list.
    private var shownStyle: ContentStyle {
        guard let map, map.levelKind == .files, let view = map.currentView else { return style }
        return fileStyles[view] ?? ContentStyle.forFiles(of: map.path.last?.block)
    }

    /// The gallery loads at every level of files, whichever style shows:
    /// its cards are what the selection (and "Add to selection") work on.
    private var galleryKey: ListKey {
        let files = map?.levelKind == .files
        return ListKey(style: .grid, view: files ? map?.currentView : nil, filter: map?.filter,
                       version: model.contentVersion)
    }

    private func loadGallery() async {
        guard let map, map.levelKind == .files, let view = map.currentView, let engine = model.engine else { return }
        if gallery == nil { gallery = GalleryModel(engine: engine) }
        await gallery?.load(view: view, filter: map.filter, version: model.contentVersion)
    }

    /// The selection follows the gallery's cards; protected and managed
    /// files can't be selected and say why.
    private func syncSelection() {
        guard let gallery else { return }
        selection.setItems(gallery.rows.map(\.cardID), locked: SelectionModel.lockedReasons(gallery.rows))
    }

    private func loadList() async {
        guard shownStyle == .list, let map, let view = map.currentView, let engine = model.engine else { return }
        if list == nil { list = ChildListModel(engine: engine) }
        await list?.load(view: view, filter: map.filter, version: model.contentVersion)
    }

    /// The inspector follows the app: a scan, the loaded disk.
    private func syncInspector() {
        if inspector == nil, let engine = model.engine {
            inspector = InspectorModel(engine: engine)
        }
        if search == nil, let engine = model.engine {
            search = SearchModel(engine: engine)
        }
        guard let inspector else { return }
        if case .scanning = model.phase {
            inspector.scanning = true
        } else {
            inspector.scanning = false
        }
        inspector.disk = shownDisk
    }

    /// Make the map once an index is loaded, and start it over on every
    /// new one. After the first scan the map starts from the live map's
    /// last frame and morphs into the real root.
    private func loadMap() async {
        syncInspector()
        guard model.hasIndex, let engine = model.engine else { return }
        inspector?.reset()
        if let map {
            map.disk = shownDisk
            await map.reload()
        } else {
            let made = MapViewModel(engine: engine, reduceMotion: Motion.reduceMotion,
                                    filters: FilterModel(store: .standard))
            made.disk = shownDisk
            made.binary = model.settings.binary
            await made.setShowFree(model.settings.showFree)
            let inspector = inspector
            made.onShow = { [weak made, weak inspector] blocks in
                guard let made, let inspector else { return }
                inspector.setLevel(path: made.path, lens: made.lens)
                inspector.prefetch(blocks)
            }
            // The inspector follows the keyboard focus.
            made.onFocus = { [weak inspector] block in inspector?.hover(block) }
            if let scan = model.scanAnimation, scan.showsLiveMap, scan.finished, scan.canvasSize != .zero {
                made.seed(fromScan: scan.blocks)
                await made.setCanvasSize(scan.canvasSize)
            }
            map = made
        }
    }

    /// A trash or a Put back changed the index: the map re-lays out the
    /// same level in place, and the inspector's details are fetched again
    /// (the list and gallery reload through their keys).
    private func indexChangedInPlace() {
        guard let map, model.hasIndex else { return }
        map.disk = shownDisk
        inspector?.disk = shownDisk
        Task {
            inspector?.reset()
            await map.indexChanged()
        }
    }

    // MARK: - search

    /// ⌘K (everything) or ⌘F (below the current level).
    private func openSearch(scoped: Bool) {
        guard let search, let map, model.hasIndex else { return }
        if scoped, !map.isAtRoot, let view = map.currentView {
            search.open(within: view, name: map.path.last?.name)
        } else {
            search.open()
        }
    }

    /// Return on a hit: close the palette and fly to it, on the map (the
    /// list at a level of folders gives way to the map; a level of files
    /// keeps its grid or list, which scrolls to the file).
    private func fly(_ hit: SearchHit) {
        guard let map else { return }
        search?.close()
        if style == .list { style = .map }
        Task {
            if hit.group == .category {
                await FlyTo.run(toCategoryView: hit.view, on: map)
            } else if let node = hit.node {
                await FlyTo.run(to: node, on: map)
            }
        }
    }

    /// ⌘Return on a hit: Reveal in Finder.
    private func revealHit(_ hit: SearchHit) {
        guard let node = hit.node else { return }
        search?.close()
        Task { await model.reveal(node, name: hit.name) }
    }

    // MARK: - keys and Quick Look

    private struct MapFocusKey: Equatable {
        var hasMap: Bool
        var onMap: Bool
    }

    /// The window's keys (`KeyRoute.window`): Space toggles Quick Look and
    /// Esc closes, unlocks or goes back, outside text fields. The map's
    /// arrows and Return go through its own focus (`MapView`). Returns
    /// whether the key was used.
    private func handleKey(_ event: NSEvent) -> Bool {
        guard map != nil else { return false }
        let modified = !event.modifierFlags.intersection([.command, .option, .control, .shift]).isEmpty
        let editing = event.window?.firstResponder is NSText
        switch KeyRoute.window(KeyRoute.key(event), modified: modified, editingText: editing) {
        case .quickLook:
            quickLookFiles(on: nil)
            return true
        case .escape:
            return escape()
        case .map, .pass:
            return false
        }
    }

    /// Esc: close the top layer (search, Quick Look), else release the
    /// inspector's lock, else go up a level. False when there was nothing
    /// to do.
    @discardableResult
    private func escape() -> Bool {
        if let trash = model.trash, trash.confirmation != nil {
            trash.answer(false)
            return true
        }
        if let search, search.isOpen {
            search.close()
            return true
        }
        if quickLook.isOpen {
            quickLook.close()
            return true
        }
        if inspector?.escape() == true { return true }
        guard let map, map.canGoBack else { return false }
        Task { await map.back() }
        return true
    }

    // MARK: - commands and the right-click menu

    /// The styles the view switch offers at the current level.
    private func styles(_ map: MapViewModel) -> [ContentStyle] {
        map.levelKind == .files ? [.grid, .list] : [.map, .list]
    }

    /// Show the current level as `new` (remembered per level of files).
    private func chooseStyle(_ new: ContentStyle) {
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
    private func perform(_ action: AppAction) {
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
    private var trashSource: String {
        switch shownStyle {
        case .map: "Disk map"
        case .list: "List"
        case .grid: "Gallery"
        }
    }

    /// ⌘⌫: the selected files, else the map's focused block, else the file
    /// under the pointer or selected in the list.
    private func trashFromKeyboard() {
        guard let map else { return }
        var nodes: [NodeRef] = []
        if map.levelKind == .files, !selection.isEmpty {
            nodes = selection.order.filter(selection.selected.contains)
        } else if shownStyle == .map, let node = (map.focusedBlock ?? map.hoveredBlock)?.node {
            nodes = [node]
        } else if let hoveredFile {
            nodes = [hoveredFile]
        }
        trash(nodes)
    }

    private func trash(_ nodes: [NodeRef]) {
        guard !nodes.isEmpty else { return }
        nonisolated(unsafe) let asked = nodes
        let source = trashSource
        Task { await model.moveToTrash(asked, source: source) }
    }

    /// A right-click menu entry on `block` (or the list or gallery `row` it
    /// stands for).
    private func perform(_ action: ContextAction, on block: MapBlock, row: ChildRow?) {
        guard let map else { return }
        switch action {
        case .open, .showAsList:
            if block.view == 0 {
                if let node = block.node { Task { await model.openFile(node, name: block.name) } }
                return
            }
            Task {
                if let row, !map.blocks.contains(where: { $0.key == block.key }) {
                    await map.open(row: row)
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
            if let node = block.node { trash([node]) }
        }
    }

    /// Quick Look over the current level's files: at a level of files the
    /// gallery's cards in display order, elsewhere the map's file blocks in
    /// reading order. It opens on `file` when given, else the hovered file,
    /// else the first selected, else the first; on at most 500 files
    /// around it. A second call closes it.
    private func quickLookFiles(on file: NodeRef?) {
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
    private func open(_ header: DetailHeader) {
        guard let map, let block = map.blocks.first(where: { $0.key == header.key }) else { return }
        Task { await map.zoom(into: block) }
    }

    /// The detail's Reveal in Finder (`AppModel.reveal`).
    private func reveal(_ header: DetailHeader) {
        guard let node = header.node else { return }
        Task { await model.reveal(node, name: header.name) }
    }
}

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
                MapCanvas(blocks: map.renderBlocks(at: context.date.timeIntervalSinceReferenceDate))
            }
            .contentShape(Rectangle())
            .onContinuousHover(coordinateSpace: .local) { phase in
                switch phase {
                case let .active(p):
                    map.hover(at: p)
                    // Between blocks the inspector keeps the last one.
                    if let b = map.hoveredBlock { inspector?.hover(b) }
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
            .focusable()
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
                Text("\(Int(clamping: scan.files).formatted()) files")
                    .font(.system(size: 30, weight: .semibold))
                    .monospacedDigit()
                    .tracking(-0.6)
                    .foregroundStyle(Tokens.ink)
                Text("\(ByteFormat.string(scan.bytesRead(at: context.date.timeIntervalSinceReferenceDate))) read")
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
            Text(text)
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
