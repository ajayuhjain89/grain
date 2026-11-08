import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// A row of a synthetic level: row `i` of the sorted list.
private func row(_ i: Int, view: UInt64 = 0) -> ChildRow {
    ChildRow(view: view, node: NodeRef(generation: 1, id: UInt32(i)), name: "File \(i)", context: nil,
             bytes: UInt64(1_000_000_000 - i), reclaimable: UInt64(1_000_000_000 - i), items: 1,
             modified: 1_700_000_000, category: 1, safety: 1, isDir: false, hasChildren: false, locked: false,
             lockReason: nil)
}

/// A fake engine whose level `view` lists `total` rows (folders below
/// `folders`), recording each request.
private func fakeLevel(total: Int, folders: Int = 0) -> (FakeEngine, Requests) {
    let fake = FakeEngine()
    let requests = Requests()
    fake.childrenHandler = { [requests] req in
        requests.add(req)
        let n = req.view == 7 ? total : 350
        let start = min(Int(req.offset), n), end = min(start + Int(req.limit), n)
        let rows = (start..<end).map { i in
            var r = row(i)
            if req.view == 7 && i < folders {
                r.view = UInt64(100 + i)
                r.isDir = true
                r.hasChildren = true
                r.name = "Folder \(i)"
            }
            return r
        }
        return ChildPage(total: UInt32(n), rows: rows, opensFiles: folders == 0)
    }
    return (fake, requests)
}

private final class Requests: @unchecked Sendable {
    private let lock = NSLock()
    private var all: [ChildrenRequest] = []
    func add(_ r: ChildrenRequest) { lock.withLock { all.append(r) } }
    var list: [ChildrenRequest] { lock.withLock { all } }
    var count: Int { lock.withLock { all.count } }
}

@Test func pagedRowsFetchOnlyVisiblePages() async throws {
    let (fake, requests) = fakeLevel(total: 200_000)
    let client = EngineClient(engine: fake)
    let list = try await PagedChildren.load(engine: client, view: 7, sort: .size, descending: true,
                                            filter: .unfiltered)
    #expect(list.count == 200_000)
    for i in 0...40 { #expect(list[i].name == "File \(i)") }
    #expect(list[150_000].name == "File 150000")
    #expect(requests.count == 2)
    #expect(requests.list.map(\.offset) == [0, 150_000 / 500 * 500])
    #expect(requests.list.allSatisfy { $0.limit == 500 })
    // The first page came off the main thread; the later one through
    // `pageSync` (at most 500 rows of the cached list).
    #expect(list.syncFetches == 1)
    #expect(list.residentPages == [0, 300])
}

@Test func pageCacheIsBounded() async throws {
    let (fake, requests) = fakeLevel(total: 200_000)
    let list = try await PagedChildren.load(engine: EngineClient(engine: fake), view: 7, sort: .size,
                                            descending: true, filter: .unfiltered)
    for page in 0..<20 { _ = list[page * 500 + 3] }
    #expect(list.residentPages.count <= PagedChildren.maxPages)
    // The most recent pages stay; the oldest went first.
    #expect(list.residentPages == Set(12..<20))
    #expect(requests.count == 20)
    // A page touched again is resident and costs nothing.
    _ = list[19 * 500]
    #expect(requests.count == 20)
    // Re-reading an evicted page fetches it again.
    _ = list[0]
    #expect(requests.count == 21)
}

@MainActor @Test func sortChangeInvalidates() async throws {
    let (fake, requests) = fakeLevel(total: 1_200, folders: 3)
    let model = ChildListModel(engine: EngineClient(engine: fake))
    await model.load(view: 7, filter: .unfiltered, version: 1)
    let first = model.generation
    let ref = model.rows[0]
    #expect(model.row(ref)?.name == "Folder 0")
    #expect(model.sort == .size && model.descending)
    #expect(model.largest == 1_000_000_000)
    // The same level, sort and filter: nothing is fetched again.
    let before = requests.count
    await model.load(view: 7, filter: .unfiltered, version: 1)
    #expect(requests.count == before)
    // A header click: Name starts ascending, in a new list.
    let oldList = model.list
    await model.sort(by: .name)
    #expect(model.sort == .name && !model.descending)
    #expect(model.generation == first + 1)
    #expect(model.list !== oldList, "a new list")
    #expect(model.row(ref) != nil, "rows keep their identity by position")
    #expect(requests.list.last { $0.offset == 0 && $0.limit == 500 }?.sort == .name)
    // Clicking it again reverses; another key starts descending.
    await model.sort(by: .name)
    #expect(model.sort == .name && model.descending)
    await model.sort(by: .modified)
    #expect(model.sort == .modified && model.descending)
    // A filter and a new index are new lists too.
    let g = model.generation
    var filter = FilterSpec.unfiltered
    filter.minBytes = 5
    await model.load(view: 7, filter: filter, version: 1)
    #expect(model.generation == g + 1 && requests.list.last?.filter.minBytes == 5)
    await model.load(view: 7, filter: filter, version: 2)
    #expect(model.generation == g + 2)
    // The paged list itself drops its pages on `invalidate`.
    let list = try #require(model.list)
    _ = list[700]
    #expect(list.residentPages.count == 2)
    list.invalidate()
    #expect(list.residentPages.isEmpty)
    #expect(!list.answers(view: 7, sort: .size, descending: true, filter: filter))
    #expect(list.answers(view: 7, sort: .modified, descending: true, filter: filter))
}

/// Expanding a folder shows its first 200 children and "Show all"; the
/// rows below shift, and collapsing restores them.
@MainActor @Test func expandShowsFirst200AndShowAll() async throws {
    let (fake, requests) = fakeLevel(total: 1_200, folders: 3)
    let model = ChildListModel(engine: EngineClient(engine: fake))
    await model.load(view: 7, filter: .unfiltered, version: 1)
    #expect(model.rows.count == 1_200)
    await model.expand(1)
    let expanded = try #require(requests.list.last)
    #expect(expanded.view == 101 && expanded.limit == 200)
    // 350 children: 200 shown, then "Show all 350 in Folder 1".
    #expect(model.rows.count == 1_200 + 201)
    #expect(model.rows[1].kind == .row(1))
    #expect(model.rows[2].kind == .child(parent: 1, index: 0))
    #expect(model.rows[201].kind == .child(parent: 1, index: 199))
    #expect(model.rows[202].kind == .showAll(parent: 1))
    #expect(model.showAllText(model.rows[202]) == "Show all 350 in Folder 1")
    #expect(model.showAllTarget(model.rows[202])?.view == 101)
    #expect(model.rows[203].kind == .row(2))
    #expect(model.row(model.rows[203])?.name == "Folder 2")
    // A file doesn't expand.
    await model.expand(5)
    #expect(model.expansions.count == 1)
    model.collapse(1)
    #expect(model.rows.count == 1_200)
    #expect(model.rows[2].kind == .row(2))
}

/// The fixture's 2,000-file folder through the real engine: Size,
/// largest first (all the same size, so A to Z), reaches the last row.
@MainActor @Test func realEngineListOf2000FilesReachesTheLastRow() async throws {
    let data = TestDirs.temp()
    defer { TestDirs.remove(data) }
    let (client, _) = try await MapFixtures.scanFixture(data: data)
    var folder: SearchHit?
    for _ in 0..<200 {
        let found = try await client.search(query: "2025", limit: 40, within: nil)
        folder = found.hits.first { $0.group == .folder && $0.name == "2025" }
        if found.ready { break }
        try await Task.sleep(for: .milliseconds(25))
    }
    let view = try #require(folder?.view)
    let list = try await PagedChildren.load(engine: client, view: view, sort: .size, descending: true,
                                            filter: .unfiltered)
    #expect(list.count == FixtureBuilder.manyFilesCount)
    #expect(list.opensFiles)
    #expect(list[0].name == "Screenshot 0001.png")
    #expect(list[1999].name == "Screenshot 2000.png")
    #expect(list.residentPages == [0, 3])
    // Reverse: the last becomes the first.
    let reversed = try await PagedChildren.load(engine: client, view: view, sort: .name, descending: true,
                                                filter: .unfiltered)
    #expect(reversed[0].name == "Screenshot 2000.png")
}

/// Nothing passing the filter shows "Nothing matches these filters."; an
/// unfiltered empty level doesn't.
@MainActor @Test func emptyFilteredState() async throws {
    let (fake, _) = fakeLevel(total: 0)
    let model = ChildListModel(engine: EngineClient(engine: fake))
    await model.load(view: 7, filter: .unfiltered, version: 1)
    #expect(model.rows.isEmpty && !model.isEmptyFiltered)
    var filter = FilterSpec.unfiltered
    filter.hideProtected = true
    await model.load(view: 7, filter: filter, version: 1)
    #expect(model.isEmptyFiltered)
}

/// Hand check bug 4: a folder row shown under an expanded folder knows
/// that folder (its parent level); a row of the level itself has none.
@MainActor @Test func nestedRowsKnowTheirExpandedParent() async throws {
    let fake = FakeEngine()
    func folder(_ view: UInt64) -> ChildRow {
        var r = row(Int(view))
        r.view = view
        r.isDir = true
        r.hasChildren = true
        return r
    }
    fake.childrenHandler = { req in
        let rows = req.view == 7 ? [folder(100), folder(101)] : req.view == 100 ? [folder(600), row(9)] : []
        return ChildPage(total: UInt32(rows.count), rows: rows, opensFiles: false)
    }
    let model = ChildListModel(engine: EngineClient(engine: fake))
    await model.load(view: 7, filter: .unfiltered, version: 1)
    await model.expand(0)
    let nested = try #require(model.row(ListRowRef(kind: .child(parent: 0, index: 0))))
    #expect(nested.view == 600)
    #expect(model.parent(of: nested)?.view == 100)
    #expect(model.parent(of: folder(101)) == nil)
    #expect(model.parent(of: folder(999)) == nil)
}

/// Hand check bug 12 and final review 2, I2: after a reload of the same
/// level the list selects the row it had selected: the same node (a
/// re-sort), or after a Put back the row of the same name and place (the
/// item comes back as a new node). After a trash the item is gone and
/// nothing is selected, even when another row has its name (a "Cache" of
/// another folder in a virtual level).
@MainActor @Test func reloadFindsTheSelectedRowAgainByIdentityNeverByNameAlone() async {
    let fake = FakeEngine()
    let rows = Locked<[ChildRow]>([])
    fake.childrenHandler = { _ in
        let all = rows.value
        return ChildPage(total: UInt32(all.count), rows: all, opensFiles: false)
    }
    func cache(_ id: UInt32, in folder: String) -> ChildRow {
        var r = row(Int(id))
        r.name = "Cache"
        r.context = folder
        return r
    }
    let a = cache(1, in: "~/Library/Caches/A"), b = cache(2, in: "~/Library/Caches/B")
    rows.mutate { $0 = [a, b, row(3)] }
    let model = ChildListModel(engine: EngineClient(engine: fake))
    await model.load(view: 7, filter: .unfiltered, version: 1)
    let picked = ChildListModel.RememberedRow(view: 7, row: a)
    #expect(model.reselect(picked) == ListRowRef(kind: .row(0)))
    // Another level: nothing carries over.
    #expect(model.reselect(ChildListModel.RememberedRow(view: 8, row: a)) == nil)
    #expect(model.reselect(nil) == nil)

    // A re-sort: the same node, wherever it is now.
    rows.mutate { $0 = [row(3), b, a] }
    await model.load(view: 7, filter: .unfiltered, version: 2)
    #expect(model.reselect(picked) == ListRowRef(kind: .row(2)))

    // A is trashed: B's "Cache" is never selected in its place.
    rows.mutate { $0 = [b, row(3)] }
    await model.load(view: 7, filter: .unfiltered, version: 3)
    #expect(!model.restoring)
    #expect(model.reselect(picked) == nil)

    // Put back: A's "Cache" is a new node, found by its name and place.
    let back = cache(9, in: "~/Library/Caches/A")
    rows.mutate { $0 = [back, b, row(3)] }
    await model.load(view: 7, filter: .unfiltered, version: 4, restoring: true)
    #expect(model.restoring)
    #expect(model.reselect(picked) == ListRowRef(kind: .row(0)))
    // Not B's, though it has the name.
    rows.mutate { $0 = [b, row(3)] }
    await model.load(view: 7, filter: .unfiltered, version: 5, restoring: true)
    #expect(model.reselect(picked) == nil)
}

extension WindowRenderTests {
    /// The real table drawn offscreen fetches only what it shows.
    @MainActor @Test func listRendersOffscreenWithoutFetchingAllPages() async throws {
        let (fake, requests) = fakeLevel(total: 200_000)
        let model = ChildListModel(engine: EngineClient(engine: fake))
        await model.load(view: 7, filter: .unfiltered, version: 1)
        #expect(requests.count == 1)
        for theme in ThemeID.allCases {
            _ = try await Offscreen.renderInWindow(ChildListView(model: model, open: { _ in })
                .frame(width: 1000, height: 700), size: CGSize(width: 1000, height: 700),
                appearance: theme == .light ? .aqua : .darkAqua, savingAs: "list-\(theme)")
        }
        #expect(requests.count <= 2, "\(requests.list.map(\.offset))")
        // It did draw rows: page 0 is resident and was read.
        #expect(model.list?.residentPages == [0])
        #expect(model.list?.residentPages.count ?? 0 <= 2)
    }

    /// Visual check: the fixture's root as a list with one category expanded,
    /// and the toolbar in list mode (view switch, "Sort: Size"), light and dark.
    @MainActor @Test func rendersTheFixtureList() async throws {
        let data = TestDirs.temp()
        defer { TestDirs.remove(data) }
        let (client, disk) = try await MapFixtures.scanFixture(data: data)
        let map = MapViewModel(engine: client, reduceMotion: true)
        map.disk = disk
        await map.setCanvasSize(CGSize(width: 1000, height: 600))
        let model = ChildListModel(engine: client)
        await model.load(view: try #require(map.currentView), filter: .unfiltered, version: 1)
        #expect(model.rows.count >= 5)
        let firstFolder = try #require((0..<model.rows.count).first { i in
            model.row(model.rows[i]).map(ChildListModel.expands) == true
        })
        await model.expand(firstFolder)
        #expect(model.expansions[firstFolder] != nil)
        for theme in ThemeID.allCases {
            let appearance: NSAppearance.Name = theme == .light ? .aqua : .darkAqua
            _ = try await Offscreen.renderInWindow(VStack(spacing: 0) {
                ToolbarView(map: map, styles: [.map, .list], style: .list, chooseStyle: { _ in }, list: model)
                ChildListView(model: model, open: { _ in }).padding(.horizontal, 6)
            }.frame(width: 1000, height: 520).background(Tokens.sheet), size: CGSize(width: 1000, height: 520),
                appearance: appearance, savingAs: "list-fixture-\(theme)")
            _ = try Offscreen.render(SortMenuContent(sort: .modified, descending: true) { _, _ in }
                .background(Tokens.pop), size: CGSize(width: 230, height: 250), appearance: appearance,
                savingAs: "sort-menu-\(theme)")
        }
    }

    /// Hand check bug 3: at 1280 pt with the inspector docked the list is
    /// 1280 − 228 (sidebar) − 300 (inspector) − 12 (padding) = 740 pt wide;
    /// every column, Safety last, fits in it whole, header and all.
    @MainActor @Test func everyListColumnFitsAt1280WithTheInspector() async throws {
        let (fake, _) = fakeLevel(total: 40)
        let model = ChildListModel(engine: EngineClient(engine: fake))
        await model.load(view: 7, filter: .unfiltered, version: 1)
        let width: CGFloat = 1280 - 228 - 300 - 12
        let host = NSHostingView(rootView: ChildListView(model: model, open: { _ in })
            .defaultAppStorage(UserDefaults(suiteName: "grain-test-columns-\(UUID())") ?? .standard)
            .frame(width: width, height: 400))
        host.frame = CGRect(x: 0, y: 0, width: width, height: 400)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.setFrameOrigin(CGPoint(x: -10_000, y: -10_000))
        window.orderBack(nil)
        defer { window.orderOut(nil) }
        host.layoutSubtreeIfNeeded()
        try await Task.sleep(for: .milliseconds(250))
        host.layoutSubtreeIfNeeded()
        func tables(_ v: NSView) -> [NSTableView] { (v as? NSTableView).map { [$0] } ?? v.subviews.flatMap(tables) }
        let table = try #require(tables(host).first)
        let visible = try #require(table.enclosingScrollView).contentView.bounds.width
        #expect(table.tableColumns.count == 7)
        for (i, column) in table.tableColumns.enumerated() where !column.isHidden {
            let rect = table.rect(ofColumn: i)
            #expect(rect.maxX <= visible + 0.5, "column \(i) ends at \(rect.maxX) of \(visible)")
            let title = column.headerCell.attributedStringValue
            #expect(title.size().width <= column.width, "header \(title.string) cut: \(column.width)")
        }
    }

    /// Visual check: the empty filtered state.
    @MainActor @Test func rendersTheEmptyFilteredList() async throws {
        let (fake, _) = fakeLevel(total: 0)
        let model = ChildListModel(engine: EngineClient(engine: fake))
        var filter = FilterSpec.unfiltered
        filter.hideProtected = true
        await model.load(view: 7, filter: filter, version: 1)
        _ = try await Offscreen.renderInWindow(ChildListView(model: model, open: { _ in })
            .frame(width: 600, height: 300), size: CGSize(width: 600, height: 300), appearance: .aqua,
            savingAs: "list-empty-light")
    }
}

/// A fly-to onto a file of a level shown as a list: the row's index comes
/// from Rust's `index_in_level` for the list's own sort and filter, and its
/// page is fetched, so the table can scroll to a row that has content.
@Test @MainActor func listFlyToLandsOnTheRowAndItsPage() async {
    let (fake, _) = fakeLevel(total: 5_000)
    var indexRequests: [RowIndexRequest] = []
    fake.indexInLevelHandler = { req in
        indexRequests.append(req)
        // Row i of the synthetic level is node i.
        return req.view == 7 && req.node.id < 5_000 ? req.node.id : nil
    }
    let model = ChildListModel(engine: EngineClient(engine: fake))
    await model.load(view: 7, filter: .unfiltered, version: 1)
    await model.setSort(.name, descending: false)
    let node = NodeRef(generation: 1, id: 3_456)
    let index = await model.reveal(node)
    #expect(index == 3_456)
    #expect(model.revealed == ChildListModel.Revealed(index: 3_456, node: node))
    // The row's page (3456 / 500 = page 6) is resident and the row is it.
    #expect(model.list?.residentPages.contains(6) == true)
    #expect(model.row(ListRowRef(kind: .row(3_456)))?.node == node)
    // Asked with the list's own level, sort, direction and filter.
    #expect(indexRequests.last == RowIndexRequest(view: 7, sort: .name, descending: false, filter: .unfiltered,
                                                  node: node))
    // A node the level doesn't list: nothing to scroll to.
    #expect(await model.reveal(NodeRef(generation: 1, id: 90_000)) == nil)
    #expect(model.revealed?.index == 3_456)
}
