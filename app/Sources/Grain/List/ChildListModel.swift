import Foundation
import Observation
@preconcurrency import GrainFFI

extension SortBy {
    /// The Arrange menu's and the column's name.
    var title: String {
        switch self {
        case .size: "Size"
        case .name: "Name"
        case .modified: "Modified"
        case .items: "Items"
        case .reclaimable: "Reclaimable"
        }
    }

    /// A new sort key starts descending (largest, newest, most first),
    /// except Name, which starts A to Z.
    var startsDescending: Bool { self != .name }

    static let all: [SortBy] = [.size, .name, .modified, .items, .reclaimable]
}

extension MapBlock {
    /// A list row as a block with no rect: what the map's crumbs and the
    /// inspector take.
    init(row: ChildRow, key: UInt64? = nil, opensFiles: Bool = false) {
        // As Rust keys a file's block: `FILE_KEY` (1 << 40) + its id.
        let fileKey = row.node.map { (1 << 40) + UInt64($0.id) } ?? 0
        self.init(key: key ?? (row.view != 0 ? row.view : fileKey), view: row.view, node: row.node, kind: .item, x: 0, y: 0, w: 0, h: 0,
                  bytes: row.bytes, name: row.name, context: row.context, category: row.category, tone: 1,
                  ageBucket: 0, safety: row.safety, matches: true, locked: row.locked, opensFiles: opensFiles,
                  hasChildren: row.hasChildren, fixedPath: nil)
    }
}

/// One row of the list as the table sees it: identified by its position, so
/// the table can count and identify every row without fetching it; its
/// content comes from `ChildListModel.row(_:)` when it is drawn. A new
/// sort or filter keeps the same identities (row 0 is still row 0), so the
/// table's diff finds nothing inserted or removed and only redraws the
/// rows on screen: with a new identity per list, re-sorting 200,000 rows
/// cost SwiftUI 2.7 s on the main thread.
struct ListRowRef: Identifiable, Hashable, Sendable {
    enum Kind: Hashable, Sendable {
        /// Row `index` of the level's list.
        case row(Int)
        /// Child `index` of expanded row `parent`.
        case child(parent: Int, index: Int)
        /// "Show all {n} in {name}" under expanded row `parent`.
        case showAll(parent: Int)
    }

    var kind: Kind

    var id: ListRowRef { self }

    /// The level-list row this one belongs to.
    var topIndex: Int {
        switch kind {
        case let .row(i): i
        case let .child(parent, _), let .showAll(parent): parent
        }
    }

    // Column sort keys. The table only reports which column was clicked
    // (`ChildListModel.sortOrder`); Rust sorts the list.
    var sortSize: Int { 0 }
    var sortName: String { "" }
    var sortModified: Int { 0 }
    var sortItems: Int { 0 }
    var sortReclaimable: Int { 0 }
}

/// The table's rows: the level's list with each expanded folder's first
/// children (and "Show all") inserted below it.
struct ListRows: RandomAccessCollection, Sendable {
    let total: Int
    /// Expanded rows (level-list index, ascending) and how many rows each
    /// adds.
    let extras: [(index: Int, count: Int)]
    /// Expanded rows whose last extra is "Show all".
    let showAll: Set<Int>

    var startIndex: Int { 0 }
    var endIndex: Int { total + extras.reduce(0) { $0 + $1.count } }

    subscript(i: Int) -> ListRowRef {
        var before = 0
        for (index, count) in extras {
            let at = index + before
            if i <= at { break }
            if i <= at + count {
                let k = i - at - 1
                return ListRowRef(kind: k == count - 1 && showAll.contains(index)
                    ? .showAll(parent: index) : .child(parent: index, index: k))
            }
            before += count
        }
        return ListRowRef(kind: .row(i - before))
    }
}

/// The list view's state (design §17, Task 32): the level, the sort, the
/// paged rows and the expanded folders.
@MainActor
@Observable
final class ChildListModel {
    /// A folder expanded in place: its first `limit` children.
    struct Expansion {
        var rows: [ChildRow]
        var total: Int
        var name: String
        var view: UInt64
    }

    /// Children shown under an expanded folder.
    static let expansionLimit = 200

    let engine: any EngineAPI
    private(set) var list: PagedChildren?
    private(set) var view: UInt64?
    private(set) var filter = FilterSpec.unfiltered
    private(set) var sort: SortBy = .size
    private(set) var descending = true
    private(set) var expansions: [Int: Expansion] = [:]
    /// Bumped for every new list (the view drops its selection; the rows
    /// redraw).
    private(set) var generation = 0
    /// The table's identity. SwiftUI's diff inserts rows at about 10 µs
    /// each (debug): 2 s to go from 2,000 rows to 200,000, where building a
    /// new table takes about 0.3 s, and a small change costs 0.03 s in
    /// place against 0.2 s for a new table. So a list that grows by more
    /// than `rebuildGrowth` rows gets a new table; everything else (a
    /// re-sort, a smaller level, an expansion) updates in place.
    private(set) var tableEpoch = 0
    static let rebuildGrowth = 10_000

    /// The row a fly-to scrolled to (`ChildListModel.reveal`).
    struct Revealed: Equatable {
        var index: Int
        var node: NodeRef
    }

    private(set) var revealed: Revealed?

    /// The largest row's bytes: the size bars' full width.
    private(set) var largest: UInt64 = 0
    private(set) var error: String?
    /// The index the list was loaded for.
    @ObservationIgnored private var version = 0
    /// That index came from a Put back: a reload may find the selected row
    /// again by its name and place (the item comes back as a new node).
    @ObservationIgnored private(set) var restoring = false
    @ObservationIgnored private var loads = 0

    init(engine: any EngineAPI) {
        self.engine = engine
    }

    /// The table's rows.
    var rows: ListRows {
        let extras = expansions.keys.sorted().map { i in
            let e = expansions[i]!
            return (index: i, count: e.rows.count + (e.total > e.rows.count ? 1 : 0))
        }
        let showAll = Set(expansions.filter { $0.value.total > $0.value.rows.count }.keys)
        return ListRows(total: list?.total ?? 0, extras: extras, showAll: showAll)
    }

    /// Nothing at this level passes the filter.
    var isEmptyFiltered: Bool { list?.total == 0 && filter != .unfiltered }

    /// "Sort: Size".
    var sortTitle: String { "Sort: \(sort.title)" }

    /// The content of `ref`, or `nil` for "Show all".
    func row(_ ref: ListRowRef) -> ChildRow? {
        guard let list else { return nil }
        switch ref.kind {
        case let .row(i):
            return i < list.total ? list[i] : nil
        case let .child(parent, index):
            guard let e = expansions[parent], index < e.rows.count else { return nil }
            return e.rows[index]
        case .showAll:
            return nil
        }
    }

    /// The "Show all" row's text.
    func showAllText(_ ref: ListRowRef) -> String? {
        guard case let .showAll(parent) = ref.kind, let e = expansions[parent] else { return nil }
        return "Show all \(e.total.formatted()) in \(e.name)"
    }

    /// The level and folder "Show all" opens.
    func showAllTarget(_ ref: ListRowRef) -> ChildRow? {
        guard case let .showAll(parent) = ref.kind else { return nil }
        return row(ListRowRef(kind: .row(parent)))
    }

    /// The expanded row a folder `row` is shown under, `nil` for a row of
    /// the level itself: opening a nested row goes through its parent's
    /// level, so the breadcrumbs and ⌘[ pass through it.
    func parent(of row: ChildRow) -> ChildRow? {
        guard row.view != 0, let list else { return nil }
        for (index, e) in expansions where index < list.total && e.rows.contains(where: { $0.view == row.view }) {
            return list[index]
        }
        return nil
    }

    /// The row selected last, to find again after the level reloads: its
    /// level, its node, and its name and place (the context; `nil` in a
    /// folder's own level, where the name alone says which).
    struct RememberedRow: Equatable {
        var view: UInt64
        var node: NodeRef?
        var name: String
        var context: String?

        init(view: UInt64, row: ChildRow) {
            self.view = view
            node = row.node
            name = row.name
            context = row.context
        }
    }

    /// The row to select again after the list reloaded, among the first
    /// page of level `remembered.view` (the level shown): the same node
    /// (a re-sort, another change); after a Put back, the row of the same
    /// name and place, so its Undo lands on the item it put back. Never a
    /// row that only shares a name: after a trash the item is gone and
    /// nothing is selected, so ⌘⌫ can't hit another "Cache" from another
    /// folder (final review 2, I2). `nil` for another level or a row that
    /// is gone.
    func reselect(_ remembered: RememberedRow?) -> ListRowRef? {
        guard let remembered, remembered.view == view, let list else { return nil }
        let first = min(list.total, PagedChildren.pageSize)
        if let node = remembered.node, let at = (0..<first).first(where: { list[$0].node == node }) {
            return ListRowRef(kind: .row(at))
        }
        guard restoring else { return nil }
        return (0..<first).first {
            list[$0].name == remembered.name && list[$0].context == remembered.context
        }.map { ListRowRef(kind: .row($0)) }
    }

    /// Whether `row` can expand in place.
    static func expands(_ row: ChildRow) -> Bool { row.isDir && row.hasChildren && row.view != 0 }

    func isExpanded(_ ref: ListRowRef) -> Bool {
        if case let .row(i) = ref.kind { return expansions[i] != nil }
        return false
    }

    // MARK: - loading

    /// Show level `view` with `filter` for index version `version`: a new
    /// list unless the current one already answers it.
    func load(view: UInt64, filter: FilterSpec, version: Int, restoring: Bool = false) async {
        if let list, self.view == view, self.version == version,
           list.answers(view: view, sort: sort, descending: descending, filter: filter) { return }
        if self.view != view { expansions.removeAll() }
        if self.version != version { self.restoring = restoring }
        self.view = view
        self.filter = filter
        self.version = version
        await reload()
    }

    /// A header click: a new key sorts by it in its starting direction; the
    /// same key again reverses.
    func sort(by key: SortBy) async {
        if key == sort {
            descending.toggle()
        } else {
            sort = key
            descending = key.startsDescending
        }
        await reload()
    }

    /// The Arrange menu: an explicit key and direction.
    func setSort(_ key: SortBy, descending: Bool) async {
        guard key != sort || descending != self.descending else { return }
        sort = key
        self.descending = descending
        await reload()
    }

    /// Fetch the list again (the first page off the main thread).
    func reload() async {
        guard let view else { return }
        loads += 1
        let token = loads
        let (sort, descending, filter) = (sort, descending, filter)
        do {
            let fresh = try await PagedChildren.load(engine: engine, view: view, sort: sort, descending: descending,
                                                     filter: filter)
            var largest: UInt64 = 0
            if sort == .size && descending {
                largest = fresh.total > 0 ? fresh[0].bytes : 0
            } else if fresh.total > 0 {
                let top = try await engine.children(req: ChildrenRequest(view: view, sort: .size, descending: true,
                                                                         filter: filter, offset: 0, limit: 1))
                largest = top.rows.first?.bytes ?? 0
            }
            guard token == loads else { return }
            // Expanded folders keep their place only in the same list order.
            let reopen = expansions.values.map(\.view)
            expansions.removeAll()
            if fresh.total > (list?.total ?? 0) + Self.rebuildGrowth { tableEpoch += 1 }
            list = fresh
            self.largest = largest
            generation += 1
            error = nil
            for folder in reopen {
                if let i = (0..<min(fresh.total, PagedChildren.pageSize)).first(where: { fresh[$0].view == folder }) {
                    await expand(i)
                }
            }
        } catch {
            guard token == loads else { return }
            self.error = "Grain couldn't list this level."
        }
    }

    /// A fly-to onto `node`: find its row in the list as sorted and
    /// filtered now (Rust's `index_in_level`), fetch that row's page and
    /// return the row's index; `nil` when the list doesn't hold it (another
    /// level's item, filtered out) or changed meanwhile.
    @discardableResult
    func reveal(_ node: NodeRef) async -> Int? {
        guard let list, let view else { return nil }
        let generation = generation
        let req = RowIndexRequest(view: view, sort: sort, descending: descending, filter: filter, node: node)
        guard let found = try? await engine.indexInLevel(req: req),
              generation == self.generation, self.list === list, Int(found) < list.total else { return nil }
        let index = Int(found)
        // Its page, so the row has content when the table scrolls to it.
        _ = list[index]
        revealed = Revealed(index: index, node: node)
        return index
    }

    /// Expand level-list row `index` in place with its first children.
    func expand(_ index: Int) async {
        guard let list, index < list.total, expansions[index] == nil else { return }
        let row = list[index]
        guard Self.expands(row) else { return }
        let generation = generation
        do {
            let page = try await engine.children(req: ChildrenRequest(view: row.view, sort: sort,
                                                                      descending: descending, filter: filter,
                                                                      offset: 0,
                                                                      limit: UInt32(Self.expansionLimit)))
            guard generation == self.generation else { return }
            expansions[index] = Expansion(rows: page.rows, total: Int(page.total), name: row.name, view: row.view)
        } catch {
            self.error = "Grain couldn't open \(row.name)."
        }
    }

    func collapse(_ index: Int) {
        expansions[index] = nil
    }
}
