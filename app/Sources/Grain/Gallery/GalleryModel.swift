import Foundation
import Observation
@preconcurrency import GrainFFI

/// How the gallery groups its cards (design §15: "Group by").
enum GalleryGroup: String, Sendable, CaseIterable {
    case none, type, year

    var title: String {
        switch self {
        case .none: "None"
        case .type: "Type"
        case .year: "Year"
        }
    }
}

/// A level sorted by a key the Arrange control and the gallery header set.
@MainActor
protocol SortableLevel: AnyObject {
    var sort: SortBy { get }
    var descending: Bool { get }
    var sortTitle: String { get }
    func setSort(_ key: SortBy, descending: Bool) async
}

extension ChildListModel: SortableLevel {}

/// The file gallery's state (design §7, Task 33): a level of files as cards,
/// sorted, filtered and grouped. It shows the first `cap` files of the
/// sorted, filtered list; past that the header says so.
@MainActor
@Observable
final class GalleryModel: SortableLevel {
    /// One section of cards: all of them, or one type or year.
    struct Section: Identifiable {
        var id: String
        var title: String?
        var rows: [ChildRow]
    }

    /// Cards shown at most (two pages).
    static let cap = 1_000

    let engine: any EngineAPI
    private(set) var view: UInt64?
    private(set) var rows: [ChildRow] = []
    /// Files in the whole (filtered) level.
    private(set) var total = 0
    private(set) var filter = FilterSpec.unfiltered
    private(set) var sort: SortBy = .size
    private(set) var descending = true
    var group: GalleryGroup = .none
    private(set) var error: String?
    /// Bumped for every load: the cards' move animation follows it.
    private(set) var generation = 0
    @ObservationIgnored private var version = 0
    @ObservationIgnored private var loads = 0

    init(engine: any EngineAPI) {
        self.engine = engine
    }

    var sortTitle: String { "Sort: \(sort.title)" }
    var groupTitle: String { "Group: \(group.title)" }
    var isCapped: Bool { total > rows.count }
    var isEmptyFiltered: Bool { total == 0 && filter != .unfiltered && view != nil }

    /// "2,000 items in Screenshots", then "· showing the 1,000 largest"
    /// (or "first" for another sort) when capped.
    func countLine(name: String) -> String {
        var line = "\(total.formatted()) item\(total == 1 ? "" : "s") in \(name)"
        if isCapped {
            line += sort == .size && descending ? " · showing the \(rows.count.formatted()) largest"
                : " · showing the first \(rows.count.formatted())"
        }
        return line
    }

    /// The cards in sections for the current grouping, in sort order
    /// within each.
    var sections: [Section] {
        switch group {
        case .none:
            return [Section(id: "all", title: nil, rows: rows)]
        case .type:
            return grouped { row in
                let ext = (row.name as NSString).pathExtension.uppercased()
                return ext.isEmpty ? "Other" : ext
            }
        case .year:
            return grouped { row in
                row.modified > 0 ? String(Calendar.current.component(
                    .year, from: Date(timeIntervalSince1970: TimeInterval(row.modified)))) : "Unknown"
            }
        }
    }

    private func grouped(_ key: (ChildRow) -> String) -> [Section] {
        var order: [String] = []
        var byKey: [String: [ChildRow]] = [:]
        for row in rows {
            let k = key(row)
            if byKey[k] == nil { order.append(k) }
            byKey[k, default: []].append(row)
        }
        return order.map { Section(id: $0, title: $0, rows: byKey[$0]!) }
    }

    // MARK: - loading

    /// Show level `view` with `filter` for index version `version`.
    func load(view: UInt64, filter: FilterSpec, version: Int) async {
        if self.view == view, self.filter == filter, self.version == version, generation > 0 { return }
        self.view = view
        self.filter = filter
        self.version = version
        await reload()
    }

    func setSort(_ key: SortBy, descending: Bool) async {
        guard key != sort || descending != self.descending else { return }
        sort = key
        self.descending = descending
        await reload()
    }

    /// Fetch the first `cap` cards, a page of 500 at a time, off the main
    /// thread.
    func reload() async {
        guard let view else { return }
        loads += 1
        let token = loads
        let (sort, descending, filter) = (sort, descending, filter)
        do {
            var fetched: [ChildRow] = []
            var total = 0
            repeat {
                let page = try await engine.children(req: ChildrenRequest(
                    view: view, sort: sort, descending: descending, filter: filter, offset: UInt32(fetched.count),
                    limit: UInt32(min(PagedChildren.pageSize, Self.cap - fetched.count))))
                total = Int(page.total)
                fetched += page.rows
                if page.rows.isEmpty { break }
            } while fetched.count < min(total, Self.cap)
            guard token == loads else { return }
            rows = fetched
            self.total = total
            error = nil
            generation += 1
        } catch {
            guard token == loads else { return }
            self.error = "Grain couldn't list these files."
        }
    }
}
