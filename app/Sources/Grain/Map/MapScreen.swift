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
    /// The ways to free space, on the inspector's disk summary.
    var freeUp: [FreeUpRow] = []
    @State var map: MapViewModel?
    @State var inspector: InspectorModel?
    @State var inspectorHidden = false
    /// Map or list at levels of folders (⌘1, ⌘2).
    @State var style: ContentStyle = .map
    /// Grid or list at each level of files the user switched.
    @State var fileStyles: [UInt64: ContentStyle] = [:]
    @State var list: ChildListModel?
    @State var gallery: GalleryModel?
    @State var selection = SelectionModel()
    /// Quick Look over the level's files (Space, a double-click).
    @State var quickLook = QuickLookController()
    /// The file under the pointer in the gallery, or selected in the list:
    /// what Space previews first.
    @State var hoveredFile: NodeRef?
    /// The row selected in the list (with the keyboard or a click): what
    /// ⌘⌫ trashes there. The pointer never picks a ⌘⌫ target.
    @State var listRow: NodeRef?
    /// The bytes `listRow`'s row shows.
    @State var listRowBytes: UInt64?
    /// ⌘K search.
    @State var search: SearchModel?
    /// The map's keyboard focus: while it has it, the arrows and Return
    /// reach it (`MapKeyFocus`).
    @State var mapKeys = MapKeyFocus()
    /// This screen's hold on the menu bar's commands.
    @State var commandsOwner: UUID?
    var mapFocused: Bool { mapKeys.isFocused }
    @Environment(\.openSettings) var openSettings

    /// The disk as the map and the inspector show it: without the
    /// purgeable line when Settings › Scanning says so.
    var shownDisk: DiskInfo? {
        guard var disk = model.disk else { return nil }
        if !model.settings.includePurgeable { disk.purgeable = nil }
        return disk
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
                    Text(line).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
                }
                if model.showsPartialAccessBanner {
                    PartialAccessBanner()
                } else if let note = model.unreadableNote {
                    Text(note).auditText()
                        .font(.system(size: 12))
                        .foregroundStyle(Tokens.ink3)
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
        .onChange(of: showsPanel, initial: true) { _, shown in inspector?.panelShown = shown }
        .overlay {
            if let search, search.isOpen {
                SearchPalette(model: search, binary: map?.binary ?? false, fly: fly, reveal: revealHit)
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: search?.isOpen)
        .overlay {
            if let trash = model.trash, let ask = trash.confirmation {
                ConfirmSheet(confirmation: ask, progress: trash.progress) { trash.answer($0) }
                    .transition(.opacity)
            }
        }
        .animation(Motion.reduceMotion ? Motion.reduced : Motion.snap, value: model.trash?.confirmation)
        // Above the confirmation and the search palette.
        .toasts(model.toasts)
        .onAppear { commandsOwner = model.commands.attach(perform, trashContext: trashKeyContext) }
        .onChange(of: search?.isOpen == true || model.trash?.confirmation != nil, initial: true) { _, blocked in
            model.commands.trashBlocked = blocked
        }
        .onDisappear { model.commands.detach(commandsOwner) }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Tokens.sheet)
        .background(QuickLookHost(controller: quickLook, onKey: handleKey))
        .onChange(of: model.phase, initial: true) { syncInspector() }
        .onChange(of: model.disk, initial: true) { syncInspector() }
        .task(id: model.indexVersion) { await loadMap() }
        .task(id: model.flyRequest) { await flyRequested() }
        .onChange(of: model.contentVersion) {
            listRow = nil
            indexChangedInPlace()
        }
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
            listRow = nil
        }
        // A list shown again starts unselected (as after a change, above).
        .onChange(of: shownStyle) { listRow = nil }
        // The map takes the keyboard focus when it appears (launch) and
        // whenever it shows again; the list or gallery takes it otherwise.
        .onChange(of: MapFocusKey(hasMap: map != nil, onMap: shownStyle == .map), initial: true) { _, key in
            if key.hasMap && key.onMap { mapKeys.focus() } else { mapKeys.release() }
        }
        // Closing the ⌘K palette over the map gives the map its keys back.
        .onChange(of: search?.isOpen == true) { _, open in
            if !open, map != nil, shownStyle == .map { mapKeys.focus() }
        }
        .task(id: selection.selected) {
            if let engine = model.engine { await selection.refreshPlan(engine: engine) }
        }
        #if DEBUG
        // §29: the inspector never shows empty.
        .onChange(of: showsPanel && content.isEmpty, initial: true) { _, empty in
            UIAudit.shared.recordInspector(empty: empty, screen: UIAudit.shared.screen)
        }
        #endif
    }

    /// The map, or during the first scan the live scan and its counter.
    /// The list sits over the map, which stays laid out underneath (its
    /// canvas size and level follow the list's moves).
    private var canvas: some View {
        ZStack {
            if let map {
                MapView(map: map, capacity: model.disk?.capacity ?? 0, inspector: inspector,
                        focus: mapKeys, onMap: shownStyle == .map,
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
                    #if DEBUG
                    .onAppear { AuditHooks.shared.gallery = gallery }
                    .onDisappear { if AuditHooks.shared.gallery === gallery { AuditHooks.shared.gallery = nil } }
                    #endif
                }
                if shownStyle == .list, let list {
                    ChildListView(model: list, open: { row in Task { await map.open(row: row, under: list.parent(of: row)) } },
                                  select: { row in
                                      hoveredFile = row?.view == 0 ? row?.node : nil
                                      listRow = row?.node
                                      listRowBytes = row?.bytes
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
                              selection: map?.levelKind == .files ? selection : nil, freeUp: freeUp)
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
    var shownStyle: ContentStyle {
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
        await list?.load(view: view, filter: map.filter, version: model.contentVersion,
                         restoring: model.putBackVersion == model.contentVersion)
    }

    /// The inspector follows the app: a scan, the loaded disk.
    private func syncInspector() {
        if inspector == nil, let engine = model.engine {
            inspector = InspectorModel(engine: engine)
        }
        if search == nil, let engine = model.engine {
            search = SearchModel(engine: engine)
        }
        #if DEBUG
        AuditHooks.shared.inspector = inspector
        AuditHooks.shared.search = search
        #endif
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
            #if DEBUG
            AuditHooks.shared.map = made
            #endif
        }
    }

    /// Another screen asked to fly to an item (Suggestions' item names):
    /// once the map is laid out (within 5 s), fly there.
    private func flyRequested() async {
        guard model.flyRequest != nil else { return }
        let deadline = ContinuousClock.now + .seconds(5)
        while map?.hasLayout != true || map?.canvasSize == .zero {
            guard ContinuousClock.now < deadline, !Task.isCancelled else { return }
            try? await Task.sleep(for: .milliseconds(50))
        }
        guard let map, let node = model.takeFlyRequest() else { return }
        if style == .list { style = .map }
        await FlyTo.run(to: node, on: map)
    }

    /// A trash, a Put back or a shown live change changed the index: the
    /// map re-lays out the same level in place, and the inspector's details
    /// are fetched again (after a live change only the one on screen; the
    /// list and gallery reload through their keys).
    private func indexChangedInPlace() {
        guard let map, model.hasIndex else { return }
        map.disk = shownDisk
        inspector?.disk = shownDisk
        // A live change keeps the inspector's details (shown until the one
        // on screen is fetched again); a trash or Put back starts over.
        let live = model.lastChangeLive
        Task {
            if live { inspector?.liveChanged() } else { inspector?.reset() }
            await map.indexChanged()
        }
    }

    // MARK: - search

    /// ⌘K (everything) or ⌘F (below the current level).
    func openSearch(scoped: Bool) {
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
    func fly(_ hit: SearchHit) {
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
    func revealHit(_ hit: SearchHit) {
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
    func handleKey(_ event: NSEvent) -> Bool {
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
    func escape() -> Bool {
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

}
