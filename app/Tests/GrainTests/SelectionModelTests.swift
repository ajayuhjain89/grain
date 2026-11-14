import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private func node(_ i: Int) -> NodeRef { NodeRef(generation: 1, id: UInt32(i)) }

/// Six cards a…f (ids 1…6).
private func model(locked: [Int: String] = [:]) -> SelectionModel {
    let m = SelectionModel()
    m.setItems((1...6).map(node), locked: Dictionary(uniqueKeysWithValues: locked.map { (node($0), $1) }))
    return m
}

private func file(_ i: Int, safety: GrainSafety = .safe, reason: String? = nil) -> ChildRow {
    ChildRow(view: 0, node: node(i), name: "Clip \(i).mov", context: nil, bytes: UInt64(i) * 1_000_000_000,
             reclaimable: UInt64(i) * 1_000_000_000, items: 1, modified: 1_700_000_000, category: 1,
             safety: safety.rawValue, isDir: false, hasChildren: false, locked: false, lockReason: reason)
}

@Test func clickCmdShiftSelectionRules() {
    let m = model()
    // A click toggles a card, and so does ⌘-click.
    m.click(node(2))
    #expect(m.selected == [node(2)] && m.anchor == node(2))
    m.click(node(2))
    #expect(m.selected.isEmpty)
    m.click(node(2))
    m.click(node(4), modifier: .command)
    #expect(m.selected == [node(2), node(4)] && m.anchor == node(4))
    // ⇧-click adds the range from the anchor, either way round.
    m.click(node(6), modifier: .shift)
    #expect(m.selected == [node(2), node(4), node(5), node(6)])
    #expect(m.anchor == node(4), "⇧-click keeps the anchor")
    m.clear()
    m.click(node(5))
    m.click(node(2), modifier: .shift)
    #expect(m.selected == [node(2), node(3), node(4), node(5)])
    // ⇧-click with no anchor acts like a click.
    let fresh = model()
    fresh.click(node(3), modifier: .shift)
    #expect(fresh.selected == [node(3)])
    // A new set of cards keeps only the cards still there.
    m.setItems([node(2), node(3)], locked: [:])
    #expect(m.selected == [node(2), node(3)])
}

@Test func rubberBandSelectsIntersectingCards() {
    let m = model(locked: [5: "Protected by macOS. Grain never touches it."])
    // Two rows of three 168 × 160 cards, 22 apart.
    var frames: [NodeRef: CGRect] = [:]
    for i in 0..<6 {
        frames[node(i + 1)] = CGRect(x: CGFloat(i % 3) * 190, y: CGFloat(i / 3) * 182, width: 168, height: 160)
    }
    // From inside card 1 to inside card 5: cards 1, 2, 4 and 5 (5 is locked).
    m.rubberBand(CGRect(x: 100, y: 100, width: 200, height: 150), frames: frames)
    #expect(m.selected == [node(1), node(2), node(4)])
    // A rectangle in the gutter between cards selects nothing (and replaces).
    m.rubberBand(CGRect(x: 170, y: 10, width: 15, height: 15), frames: frames)
    #expect(m.selected.isEmpty)
    // A ⌘ drag adds to what was selected; during the drag the selection
    // follows the rectangle as it grows and shrinks.
    m.click(node(6))
    m.beginBand(extending: true)
    m.updateBand(CGRect(x: 0, y: 0, width: 10, height: 10), frames: frames)
    #expect(m.selected == [node(1), node(6)])
    m.updateBand(CGRect(x: 0, y: 0, width: 200, height: 10), frames: frames)
    #expect(m.selected == [node(1), node(2), node(6)])
    m.updateBand(CGRect(x: 400, y: 400, width: 1, height: 1), frames: frames)
    #expect(m.selected == [node(6)])
    m.endBand()
}

@Test func capsuleHiddenWithoutSelection() {
    let m = model()
    #expect(m.capsuleText() == nil)
    m.click(node(1))
    #expect(m.capsuleText() == "1 selected", "no plan yet: the count alone")
    m.click(node(1))
    #expect(m.capsuleText() == nil)
    m.click(node(1))
    m.clear()
    #expect(m.capsuleText() == nil && m.isEmpty)
}

@Test @MainActor func capsuleTextUsesReclaimableFromPlan() async throws {
    let (fake, asked) = planningFake()
    let engine = EngineClient(engine: fake)
    let m = model()
    m.click(node(4))
    m.click(node(2), modifier: .command)
    await m.refreshPlan(engine: engine)
    #expect(asked.nodes == [node(2), node(4)], "in card order")
    #expect(m.capsuleText() == "2 selected · frees 3.2 GB")
    #expect(m.capsuleText(binary: true) == "2 selected · frees 3.0 GiB")
    // The selection changed: the old plan no longer speaks for it.
    m.click(node(3), modifier: .command)
    #expect(m.capsuleText() == "3 selected")
    await m.refreshPlan(engine: engine)
    #expect(m.capsuleText() == "3 selected · frees 3.2 GB")
    // A failed plan shows the count alone.
    failPlans(fake)
    m.click(node(5), modifier: .command)
    await m.refreshPlan(engine: engine)
    #expect(m.capsuleText() == "4 selected")
}

/// Handlers made outside the main actor: a closure formed in a @MainActor
/// test is main-actor isolated, and the engine's queue calling it traps.
private func planningFake() -> (FakeEngine, Asked) {
    let fake = FakeEngine()
    let asked = Asked()
    fake.planTrashHandler = { nodes in
        asked.set(nodes)
        // Frees less than the size: a clone shares blocks.
        return TrashPlan(items: [], bytes: 9_000_000_000, reclaimable: 3_200_000_000,
                         onDisk: 9_000_000_000, shared: 5_800_000_000, refused: [])
    }
    return (fake, asked)
}

private func failPlans(_ fake: FakeEngine) {
    fake.planTrashHandler = { _ in throw FfiError.NotFound(path: "x") }
}

private func galleryFake() -> FakeEngine {
    let fake = FakeEngine()
    fake.childrenHandler = { req in
        let total = 1_234
        let start = min(Int(req.offset), total), end = min(start + Int(req.limit), total)
        return ChildPage(total: UInt32(total), rows: (start..<end).map { i in
            var r = file(i + 1)
            r.name = i % 2 == 0 ? "Shot \(i).png" : "Clip \(i).mov"
            r.modified = i < 600 ? 1_700_000_000 : 1_600_000_000
            return r
        }, opensFiles: true)
    }
    return fake
}

private final class Asked: @unchecked Sendable {
    private let lock = NSLock()
    private var value: [NodeRef] = []
    func set(_ v: [NodeRef]) { lock.withLock { value = v } }
    var nodes: [NodeRef] { lock.withLock { value } }
}

@Test func protectedCardsCannotBeSelectedAndShowReason() {
    let photos = "This is a Photos library. Manage it in Photos; Grain never removes items inside it."
    let rows = [file(1), file(2, safety: .protected, reason: photos), file(3, safety: .protected),
                file(4, safety: .managed), file(5, safety: .review)]
    let locked = SelectionModel.lockedReasons(rows)
    #expect(locked[node(2)] == photos)
    #expect(locked[node(3)] == "Protected by macOS. Grain never touches it.")
    #expect(locked[node(4)] != nil && locked[node(1)] == nil && locked[node(5)] == nil)
    let m = SelectionModel()
    m.setItems(rows.map(\.cardID), locked: locked)
    // A click on a protected card selects nothing and says why.
    m.click(node(2))
    #expect(m.selected.isEmpty && m.reason == photos)
    // A click on another card clears the reason.
    m.click(node(1))
    #expect(m.selected == [node(1)] && m.reason == nil)
    // Ranges, toggles and "Add to selection" skip them too.
    m.click(node(5), modifier: .shift)
    #expect(m.selected == [node(1), node(5)])
    m.toggle(node(3))
    #expect(!m.isSelected(node(3)) && !m.canSelect(node(3)) && m.canSelect(node(1)))
    // A card that becomes protected (a rescan) leaves the selection.
    m.setItems(rows.map(\.cardID), locked: locked.merging([node(5): "Protected by macOS."]) { $1 })
    #expect(m.selected == [node(1)])
}

/// The inspector's "Add to selection" (Task 30's hidden button) shows for a
/// file the gallery can select, and adds or removes it.
@Test func addToSelectionFromTheInspector() {
    let clip = MapBlock(key: (1 << 40) + 2, view: 0, node: node(2), kind: .item, x: 0, y: 0, w: 1, h: 1,
                        bytes: 2_000_000_000, name: "Clip 2.mov", context: nil, category: 1, tone: 0, ageBucket: 0,
                        safety: GrainSafety.safe.rawValue, matches: true, locked: false, opensFiles: false, hasChildren: false, fixedPath: nil)
    let header = DetailHeader(block: clip, capacity: 994_000_000_000, path: "Videos")
    let m = model()
    // Without a selection model (not a level of files) it stays hidden.
    #expect(!DetailLayout(header: header, detail: nil).showsAddToSelection)
    let layout = DetailLayout(header: header, detail: nil, selectable: m.canSelect(node(2)),
                              selected: m.isSelected(node(2)))
    #expect(layout.showsAddToSelection)
    #expect(layout.sections.contains(.actions))
    // Its action (InspectorView's) toggles the card.
    m.toggle(node(2))
    #expect(m.selected == [node(2)])
    #expect(DetailLayout(header: header, detail: nil, selectable: true, selected: m.isSelected(node(2))).selected)
    m.toggle(node(2))
    #expect(m.selected.isEmpty)
    // Not for a protected file, a folder, or a file of another level.
    var locked = clip
    locked.safety = GrainSafety.protected.rawValue
    #expect(!DetailLayout(header: DetailHeader(block: locked, capacity: 1, path: ""), detail: nil,
                          selectable: true).showsAddToSelection)
    var folder = clip
    folder.view = 55
    #expect(!DetailLayout(header: DetailHeader(block: folder, capacity: 1, path: ""), detail: nil,
                          selectable: true).showsAddToSelection)
    #expect(!m.canSelect(node(99)))
}

/// A level of files first shows the grid for Videos, Photos and Messages,
/// the list otherwise.
@Test func galleryIsTheDefaultForMediaLevels() {
    func block(_ c: GrainCategory) -> MapBlock {
        MapBlock(key: 1, view: 1, node: nil, kind: .item, x: 0, y: 0, w: 1, h: 1, bytes: 1, name: "x", context: nil,
                 category: c.rawValue, tone: 0, ageBucket: 0, safety: 0, matches: true, locked: false,
                 opensFiles: true, hasChildren: true, fixedPath: nil)
    }
    #expect(ContentStyle.forFiles(of: block(.videos)) == .grid)
    #expect(ContentStyle.forFiles(of: block(.photos)) == .grid)
    #expect(ContentStyle.forFiles(of: block(.messages)) == .grid)
    #expect(ContentStyle.forFiles(of: block(.documents)) == .list)
    #expect(ContentStyle.forFiles(of: nil) == .list)
}

/// The gallery's count line, capping and grouping.
@MainActor @Test func galleryCapsGroupsAndCounts() async throws {
    let fake = galleryFake()
    let g = GalleryModel(engine: EngineClient(engine: fake))
    await g.load(view: 9, filter: .unfiltered, version: 1)
    #expect(g.rows.count == GalleryModel.cap && g.total == 1_234 && g.isCapped)
    // Numbers group as the user's locale does.
    #expect(g.countLine(name: "Screenshots")
        == "\(1_234.formatted()) items in Screenshots · showing the \(1_000.formatted()) largest")
    #expect(fake.calls.filter { $0.method == "children" }.count == 2, "two pages of 500")
    g.group = .type
    #expect(g.sections.map(\.title) == ["PNG", "MOV"])
    #expect(g.sections.map(\.rows.count) == [500, 500])
    g.group = .year
    let years = g.sections.compactMap(\.title)
    #expect(years.count == 2 && g.sections.map(\.rows.count) == [600, 400])
    await g.setSort(.name, descending: false)
    #expect(g.countLine(name: "S").hasSuffix("showing the first \(1_000.formatted())"))
}

extension WindowRenderTests {
    /// Visual check, light and dark: the fixture's 2,000 screenshots as a
    /// gallery with three cards selected and the selection bar (its text
    /// from the real `plan_trash`), the toolbar in grid mode, and the
    /// Photos library's protected file with its reason.
    @MainActor @Test func rendersTheGallery() async throws {
        let data = TestDirs.temp()
        defer { TestDirs.remove(data) }
        let (client, disk) = try await MapFixtures.scanFixture(data: data)
        func folder(_ name: String) async throws -> SearchHit? {
            for _ in 0..<200 {
                let found = try await client.search(query: name, limit: 40, within: nil)
                if let hit = found.hits.first(where: { $0.group == .folder && $0.name == name }) { return hit }
                if found.ready { return nil }
                try await Task.sleep(for: .milliseconds(25))
            }
            return nil
        }
        let shots = try #require(try await folder("2025"))
        let map = MapViewModel(engine: client, reduceMotion: true)
        map.disk = disk
        await map.setCanvasSize(CGSize(width: 1000, height: 600))
        let gallery = GalleryModel(engine: client)
        await gallery.load(view: shots.view, filter: .unfiltered, version: 1)
        #expect(gallery.total == FixtureBuilder.manyFilesCount && gallery.isCapped)
        let selection = SelectionModel()
        selection.setItems(gallery.rows.map(\.cardID), locked: SelectionModel.lockedReasons(gallery.rows))
        for row in gallery.rows.prefix(3) { selection.click(row.cardID, modifier: .command) }
        await selection.refreshPlan(engine: client)
        let text = try #require(selection.capsuleText())
        #expect(text.hasPrefix("3 selected · frees "))

        let originals = try #require(try await folder("originals"))
        let library = GalleryModel(engine: client)
        await library.load(view: originals.view, filter: .unfiltered, version: 1)
        let lockedRows = SelectionModel.lockedReasons(library.rows)
        #expect(!lockedRows.isEmpty, "the library's files are protected")
        let librarySelection = SelectionModel()
        librarySelection.setItems(library.rows.map(\.cardID), locked: lockedRows)
        librarySelection.click(try #require(library.rows.first).cardID)
        #expect(librarySelection.isEmpty)
        #expect(librarySelection.reason?.hasPrefix("This is a Photos library.") == true)

        for theme in ThemeID.allCases {
            let appearance: NSAppearance.Name = theme == .light ? .aqua : .darkAqua
            _ = try await Offscreen.renderInWindow(VStack(spacing: 0) {
                ToolbarView(map: map, styles: [.grid, .list], style: .grid, chooseStyle: { _ in }, list: gallery)
                GalleryView(model: gallery, selection: selection, name: "2025", levelBytes: shots.bytes,
                            category: .photos)
                    .overlay(alignment: .bottom) { SelectionCapsule(text: text, onTrash: {}) }
            }.frame(width: 1000, height: 700).background(Tokens.sheet), size: CGSize(width: 1000, height: 700),
                appearance: appearance, settle: .milliseconds(400), savingAs: "gallery-\(theme)")
            _ = try await Offscreen.renderInWindow(GalleryView(model: library, selection: librarySelection,
                                                               name: "originals", levelBytes: originals.bytes,
                                                               category: .photos)
                .frame(width: 700, height: 360).background(Tokens.sheet), size: CGSize(width: 700, height: 360),
                appearance: appearance, savingAs: "gallery-protected-\(theme)")
        }
    }
}
