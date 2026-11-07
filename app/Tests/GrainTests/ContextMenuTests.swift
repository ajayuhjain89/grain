import AppKit
import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private func row(_ name: String, view: UInt64, node: NodeRef?, safety: GrainSafety? = .safe,
                 bytes: UInt64 = 2_400_000_000) -> ChildRow {
    ChildRow(view: view, node: node, name: name, context: nil, bytes: bytes, reclaimable: bytes, items: 1,
             modified: 0, category: 2, safety: safety?.rawValue ?? 0, isDir: view != 0, hasChildren: view != 0,
             locked: false, lockReason: nil)
}

private func titles(_ items: [ContextItem]) -> [String] {
    items.map { item in
        switch item {
        case let .header(text): "# \(text)"
        case .divider: "—"
        case let .action(_, title, enabled): enabled ? title : "(\(title))"
        }
    }
}

private let node = NodeRef(generation: 1, id: 7)

/// Full Disk Access, granted.
private struct GrantedProbe: AccessProbe {
    func hasFullDiskAccess() -> Bool { true }
}

/// Scan requests seen by the engine's thread.
private final class Requests: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [ScanRequest] = []
    var all: [ScanRequest] { lock.withLock { items } }
    func append(_ r: ScanRequest) { lock.withLock { items.append(r) } }
}

@Test func contextItemsForSafeProtectedManagedAndVirtual() {
    // A safe folder: everything, Move to Trash enabled.
    #expect(titles(ContextMenu.items(for: row("node_modules", view: 40, node: node))) == [
        "# node_modules · 2.4 GB", "Open", "Show as list", "Lock Inspector", "—",
        "Reveal in Finder", "Copy path", "Exclude from scans", "—", "Move to Trash",
    ])
    // A file: no Show as list or Lock Inspector (a click locks it), no
    // Exclude (folders only).
    #expect(titles(ContextMenu.items(for: row("big.dmg", view: 0, node: node, safety: .review))) == [
        "# big.dmg · 2.4 GB", "Open", "—", "Reveal in Finder", "Copy path", "—", "Move to Trash",
    ])
    // Protected and managed: the last entry says why, greyed.
    #expect(titles(ContextMenu.items(for: row("Photos Library", view: 41, node: node, safety: .protected))).last
        == "(Protected)")
    #expect(titles(ContextMenu.items(for: row("Caches", view: 42, node: node, safety: .managed))).last
        == "(Managed by macOS)")
    // A virtual level (a category, group or owner): nothing on disk.
    var category = mapBlock(1002, view: 101, 0, 0, 100, 100, name: "Developer", bytes: 217_400_000_000)
    category.node = nil
    #expect(titles(ContextMenu.items(for: category)) == [
        "# Developer · \(ByteFormat.string(217_400_000_000))", "Open", "Show as list", "Lock Inspector",
    ])
    // Free and Unscanned have no menu.
    #expect(ContextMenu.items(for: mapBlock(1, view: 1, 0, 0, 10, 10, kind: .free)).isEmpty)
    // GiB when the setting says so.
    #expect(titles(ContextMenu.items(for: row("x", view: 0, node: node, bytes: 1 << 30), binary: true)).first
        == "# x · 1.0 GiB")
}

@Test @MainActor func lockInspectorLocksAFolder() async {
    let fake = FakeEngine()
    fake.inspectHandler = { _ in throw FfiError.NotFound(path: "") }
    let inspector = InspectorModel(engine: EngineClient(engine: fake))
    var folder = mapBlock(500, view: 500, 0, 0, 100, 100, name: "Screen recordings")
    folder.node = node
    // A click on a block that zooms is the map's (Task 30): no lock.
    #expect(!inspector.click(folder))
    #expect(!inspector.isLocked)
    // The menu offers Lock Inspector for it, and that locks it.
    #expect(ContextMenu.items(for: folder).contains(.action(.lockInspector, title: "Lock Inspector", enabled: true)))
    inspector.lock(folder)
    #expect(inspector.isLocked)
    #expect(inspector.locked?.key == 500)
    // Hovering elsewhere keeps the lock; Esc releases it.
    inspector.hover(mapBlock(501, view: 501, 0, 0, 10, 10))
    #expect(inspector.locked?.key == 500)
    #expect(inspector.escape())
    #expect(!inspector.isLocked)
    // Free can't be locked.
    inspector.lock(mapBlock(1, view: 1, 0, 0, 10, 10, kind: .free))
    #expect(!inspector.isLocked)
}

@MainActor
private func appModel(path: String) -> (AppModel, SettingsStore, FakeEngine) {
    let fake = FakeEngine()
    fake.nodePathHandler = { _ in path }
    let settings = SettingsStore(defaults: ScratchDefaults())
    let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                         probe: GrantedProbe(), settings: settings)
    return (model, settings, fake)
}

@Test @MainActor func excludeAddsToSettingsAndUndoRemoves() async {
    let (model, settings, _) = appModel(path: "/Users/me/Projects/old")
    await model.exclude(node, name: "old")
    #expect(settings.excludedFolders == ["/Users/me/Projects/old"])
    #expect(model.toasts.current?.text == "old won't be scanned again")
    #expect(model.toasts.current?.undo != nil)
    #expect(model.toasts.current?.duration == 5)
    // Kept across launches.
    #expect(SettingsStore(defaults: settings.defaults).excludedFolders == ["/Users/me/Projects/old"])
    // Undo takes it out again and dismisses the toast.
    model.toasts.undo()
    #expect(settings.excludedFolders.isEmpty)
    #expect(model.toasts.current == nil)
    // Excluding twice adds it once; the second toast has nothing to undo.
    await model.exclude(node, name: "old")
    await model.exclude(node, name: "old")
    #expect(settings.excludedFolders == ["/Users/me/Projects/old"])
    #expect(model.toasts.current?.undo == nil)
}

@Test @MainActor func copyPathAndExcludeUseThePathFinderShows() async {
    #expect(AppModel.shownPath("/System/Volumes/Data/Users/me/a.mov") == "/Users/me/a.mov")
    #expect(AppModel.shownPath("/System/Volumes/Data") == "/")
    #expect(AppModel.shownPath("/System/Volumes/DataX/a") == "/System/Volumes/DataX/a")
    #expect(AppModel.shownPath("/Users/me/a.mov") == "/Users/me/a.mov")
    let (model, settings, _) = appModel(path: "/System/Volumes/Data/Users/me/VMs")
    await model.exclude(node, name: "VMs")
    #expect(settings.excludedFolders == ["/Users/me/VMs"])
}

@Test @MainActor func excludedFoldersGoIntoTheNextScan() async {
    let (model, settings, fake) = appModel(path: "/x")
    let requests = Requests()
    fake.startScanHandler = { req, _ in
        requests.append(req)
        return ScanTask(noPointer: .init())
    }
    settings.exclude("/Users/me/VMs")
    await model.launch()
    await model.scanTapped()
    #expect(requests.all.last?.excluded == ["/Users/me/VMs"])
}

@Test @MainActor func copyPathPutsThePathOnThePasteboard() async throws {
    let dir = TestDirs.temp()
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    defer { TestDirs.remove(dir) }
    let (model, _, _) = appModel(path: dir.path)
    let board = NSPasteboard(name: NSPasteboard.Name("grain-test-\(UUID().uuidString)"))
    await model.copyPath(node, name: "dir", pasteboard: board)
    #expect(board.string(forType: .string) == dir.path)
    #expect(model.toasts.current?.text == "Path copied")
    // A path that is gone: a toast, nothing copied.
    let (gone, _, _) = appModel(path: "/nonexistent/grain-\(UUID().uuidString)")
    board.clearContents()
    await gone.copyPath(node, name: "old.mov", pasteboard: board)
    #expect(board.string(forType: .string) == nil)
    #expect(gone.toasts.current?.text == "Couldn't find old.mov. It may have changed since the scan.")
}

/// A right-click in a gutter between blocks opens the nearest block's menu
/// (never nothing); Free never gets one; off the canvas there is none.
@Test @MainActor func gutterRightClickUsesTheNearestBlock() async {
    let fake = FakeEngine()
    fake.rootViewHandler = { _ in 10 }
    // Two blocks with an 8 pt gutter between them, then a gutter and Free.
    let blocks = [
        mapBlock(1001, 0, 0, 500, 700, name: "Videos"),
        mapBlock(1002, 508, 0, 300, 700, name: "Developer"),
        mapBlock(1, view: 1, 816, 0, 184, 700, name: "Free", kind: .free, category: 0),
    ]
    fake.layoutHandler = { req in req.view == 10 ? blocks : [] }
    let vm = MapViewModel(engine: EngineClient(engine: fake), reduceMotion: false)
    await vm.setCanvasSize(CGSize(width: 1000 + MapGeometry.inset.left + MapGeometry.inset.right,
                                  height: 700 + MapGeometry.inset.top + MapGeometry.inset.bottom))
    let o = MapGeometry.origin
    func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: o.x + x, y: o.y + y) }
    // On a block: that block.
    vm.hover(at: at(100, 100))
    #expect(vm.menuBlock?.key == 1001)
    // In the gutter, 2 pt from Videos and 6 pt from Developer.
    vm.hover(at: at(502, 300))
    #expect(vm.hoveredBlock == nil)
    #expect(vm.menuBlock?.key == 1001)
    vm.hover(at: at(507, 300))
    #expect(vm.menuBlock?.key == 1002)
    // Between Developer and Free, nearer Free: Developer (Free has no menu).
    vm.hover(at: at(814, 300))
    #expect(vm.menuBlock?.key == 1002)
    #expect(!ContextMenu.items(for: vm.menuBlock!, binary: false).isEmpty)
    // Off the canvas: no menu.
    vm.endHover()
    #expect(vm.menuBlock == nil)
}
