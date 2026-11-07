import Foundation
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// Full Disk Access, granted.
private struct Granted: AccessProbe {
    func hasFullDiskAccess() -> Bool { true }
}

@MainActor
private func waitUntil(_ timeout: Duration, _ condition: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        if ContinuousClock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(20))
    }
    return true
}

/// The bytes of the Type root's Free block, as the map lays it out.
private func freeBlockBytes(_ engine: EngineClient) async throws -> UInt64 {
    let root = try await engine.rootView(lens: .type)
    let filter = FilterSpec(minBytes: 0, notModifiedMonths: 0, safetyMask: 0xFF, categoryMask: .max,
                            hideProtected: false)
    let blocks = try await engine.layout(req: LayoutRequest(view: root, w: 1024, h: 700, showFree: true,
                                                            filter: filter))
    return try #require(blocks.first { $0.kind == .free }).bytes
}

/// The `kind` of every line of an action log, in order.
private func logKinds(_ url: URL) throws -> [String] {
    let text = try String(contentsOf: url, encoding: .utf8)
    return text.split(separator: "\n").compactMap { line in
        let json = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any]
        return json?["kind"] as? String
    }
}

// In the serialized suite, out of the parallel run: building its own
// fixture and scanning it beside the timing tests starved them.
extension WindowRenderTests {
    /// The real engine and the real `FileManager` on a temporary fixture of
    /// its own (never the shared one, never a real user file): scan, explore
    /// down to a .mov, move it to the Trash, Undo, trash it again, then Put
    /// back from Cleanup history. It ends with the file back in the fixture
    /// and nothing of it left in the Trash; the fixture is removed after.
    @Test @MainActor func scanExploreTrashUndoThenPutBackFromHistory() async throws {
        let root = TestDirs.fixture()
        let data = TestDirs.temp()
        let fm = FileManager.default
        // Wherever the file is in the Trash while the test runs, to move it
        // home if the test stops early.
        var inTrash: URL?
        var original: URL?
        defer {
            if let inTrash, let original, fm.fileExists(atPath: inTrash.path(percentEncoded: false)),
               !fm.fileExists(atPath: original.path(percentEncoded: false)) {
                try? fm.moveItem(at: inTrash, to: original)
            }
            TestDirs.remove(root)
            TestDirs.remove(data)
        }
        try await Task.detached { try FixtureBuilder.build(at: root) }.value
        let engine = try EngineClient(config: EngineConfig(dataDir: data.path, fixtureRoot: root.path))
        let settings = SettingsStore(defaults: UserDefaults(suiteName: "grain-test-\(UUID().uuidString)")!)
        let model = AppModel(launchArgs: LaunchArgs([:], release: false), engine: engine, probe: Granted(),
                             settings: settings)
        await model.launch()
        await model.scanTapped()
        #expect(await waitUntil(.seconds(30)) { model.phase == .ready })
        let service = try #require(model.trash)

        // Explore: Videos, then down through folders until a level lists a .mov.
        let map = MapViewModel(engine: engine, reduceMotion: true)
        await map.setCanvasSize(CGSize(width: 1024, height: 700))
        let videos = try #require(map.blocks.first { $0.name == "Videos" }, "\(map.blocks.map(\.name))")
        #expect(await map.zoom(into: videos))
        let list = ChildListModel(engine: engine)
        var row: ChildRow?
        for _ in 0..<5 {
            let view = try #require(map.currentView)
            await list.load(view: view, filter: .unfiltered, version: model.contentVersion)
            let rows = (0..<list.rows.count).compactMap { list.row(ListRowRef(kind: .row($0))) }
            if let mov = rows.first(where: { $0.view == 0 && $0.name.hasSuffix(".mov") && $0.node != nil }) {
                row = mov
                break
            }
            let folder = try #require(map.blocks.first { $0.view != 0 && $0.kind.opens }, "no folder to open")
            #expect(await map.zoom(into: folder))
        }
        let file = try #require(row, "no .mov found")
        let node = try #require(file.node)
        let path = try await engine.nodePath(node: node)
        let home = URL(filePath: path)
        original = home
        #expect(home.path.hasPrefix(root.path), "only the test's own fixture")
        #expect(fm.fileExists(atPath: path))

        // Move to Trash.
        let diskBefore = try #require(model.disk)
        let freeBefore = try await freeBlockBytes(engine)
        #expect(freeBefore == diskBefore.free)
        let first = await service.trash([node], source: "Disk map")
        let trashed = try #require(first.moved.first)
        inTrash = URL(filePath: trashed.trashPath)
        #expect(!fm.fileExists(atPath: path))
        #expect(fm.fileExists(atPath: trashed.trashPath))
        #expect(first.entries.count == 1)
        let level = try #require(map.currentView)
        func listed() async throws -> Bool {
            let page = try await engine.children(req: ChildrenRequest(view: level, sort: .name, descending: false,
                                                                      filter: .unfiltered, offset: 0, limit: 500))
            return page.rows.contains { $0.name == file.name }
        }
        #expect(try await !listed())
        #expect(model.toasts.current?.text.hasPrefix("Moved \(file.name) to Trash · ") == true)
        #expect(model.contentVersion >= 2)
        // The map's Free block grew by what was trashed, and the sidebar's
        // and inspector's disk says the same (one source: the engine).
        #expect(trashed.reclaimable > 0)
        #expect(try await freeBlockBytes(engine) == freeBefore + trashed.reclaimable)
        #expect(model.disk?.free == diskBefore.free + trashed.reclaimable)
        #expect(model.disk?.used == diskBefore.used - trashed.reclaimable)
        #expect(model.disk?.unattributed == diskBefore.unattributed)

        // Undo.
        model.toasts.undo()
        #expect(await waitUntil(.seconds(10)) { model.toasts.current?.text == "Put back where it was" })
        #expect(fm.fileExists(atPath: path))
        #expect(!fm.fileExists(atPath: trashed.trashPath))
        #expect(try await listed())
        #expect(try await freeBlockBytes(engine) == freeBefore)
        #expect(model.disk?.free == diskBefore.free)

        // Trash it again: the refreshed folder's node is a new one.
        let again = try await engine.children(req: ChildrenRequest(view: level, sort: .name, descending: false,
                                                                   filter: .unfiltered, offset: 0, limit: 500))
        let fresh = try #require(again.rows.first { $0.name == file.name }?.node)
        let second = await service.trash([fresh], source: "Disk map")
        let secondItem = try #require(second.moved.first)
        inTrash = URL(filePath: secondItem.trashPath)
        #expect(!fm.fileExists(atPath: path))

        // Cleanup history shows it; Put back from there.
        let history = HistoryModel()
        await history.load(engine: engine, mover: SystemFileMover())
        #expect(history.entries.count == 2)
        let today = try #require(history.days.first)
        #expect(today.title == "Today")
        let entry = try #require(today.entries.first)
        #expect(entry.originalPath == path)
        #expect(HistoryRowState(history, entry) == .inTrash)
        #expect(HistoryRowState(history, today.entries[1]) == .putBack)
        let back = await service.putBack([entry])
        #expect(back.putBack.count == 1)
        await history.load(engine: engine, mover: SystemFileMover())
        #expect(history.entries.allSatisfy { HistoryRowState(history, $0) == .putBack })
        #expect(history.freedTotal == 0)
        #expect(fm.fileExists(atPath: path))
        #expect(!fm.fileExists(atPath: secondItem.trashPath))
        #expect(try await listed())
        #expect(try logKinds(data.appending(path: "history.jsonl")) == ["trash", "put_back", "trash", "put_back"])
    }
}
