import Foundation
@preconcurrency import GrainFFI

/// A level as a sorted, filtered list that fetches its rows a page at a time
/// (design §17, review focus 4: a 200,000-entry folder costs only the pages
/// on screen). The first page comes from `load`, off the main thread: it
/// makes Rust sort and cache the list. Later pages come through
/// `EngineClient.pageSync` on first access (the one engine call allowed on
/// the main thread: at most 500 rows of an already sorted, cached list),
/// and at most `maxPages` stay resident, least recently used first out.
final class PagedChildren: RandomAccessCollection {
    typealias Element = ChildRow
    typealias Index = Int

    static let pageSize = 500
    static let maxPages = 8

    let engine: any EngineAPI
    /// The list's request (its offset and limit are set per page).
    let request: ChildrenRequest
    /// Rows in the whole (filtered) list.
    let total: Int
    /// The level holds only files.
    let opensFiles: Bool

    /// Resident pages by number, and their use order (most recent last).
    private var pages: [Int: [ChildRow]] = [:]
    private var order: [Int] = []
    /// Page fetches through `pageSync` so far.
    private(set) var syncFetches = 0
    /// Why the last page fetch failed.
    private(set) var error: String?

    /// The list with its first page already fetched.
    init(engine: any EngineAPI, request: ChildrenRequest, first: ChildPage) {
        self.engine = engine
        var r = request
        r.offset = 0
        r.limit = UInt32(Self.pageSize)
        self.request = r
        total = Int(first.total)
        opensFiles = first.opensFiles
        store(0, first.rows)
    }

    /// Fetch the first page off the main thread (Rust sorts and caches the
    /// list), then page the rest on demand.
    static func load(engine: any EngineAPI, view: UInt64, sort: SortBy, descending: Bool,
                     filter: FilterSpec) async throws -> PagedChildren {
        let req = ChildrenRequest(view: view, sort: sort, descending: descending, filter: filter, offset: 0,
                                  limit: UInt32(pageSize))
        let first = try await engine.children(req: req)
        return PagedChildren(engine: engine, request: req, first: first)
    }

    var startIndex: Int { 0 }
    var endIndex: Int { total }

    subscript(i: Int) -> ChildRow {
        precondition(i >= 0 && i < total, "row \(i) of \(total)")
        let rows = page(i / Self.pageSize)
        let at = i % Self.pageSize
        return at < rows.count ? rows[at] : Self.placeholder
    }

    /// The page numbers resident now.
    var residentPages: Set<Int> { Set(pages.keys) }

    /// Drop every resident page (the next access fetches again).
    func invalidate() {
        pages.removeAll()
        order.removeAll()
    }

    /// Whether this list answers `request` (same level, sort, direction and
    /// filter): otherwise it must be loaded again.
    func answers(view: UInt64, sort: SortBy, descending: Bool, filter: FilterSpec) -> Bool {
        request.view == view && request.sort == sort && request.descending == descending && request.filter == filter
    }

    // MARK: - pages

    private func page(_ n: Int) -> [ChildRow] {
        if let hit = pages[n] {
            touch(n)
            return hit
        }
        var req = request
        req.offset = UInt32(n * Self.pageSize)
        syncFetches += 1
        do {
            let fetched = try engine.pageSync(req)
            store(n, fetched.rows)
            error = nil
            return fetched.rows
        } catch {
            self.error = "Grain couldn't read this list."
            return []
        }
    }

    private func store(_ n: Int, _ rows: [ChildRow]) {
        pages[n] = rows
        touch(n)
        while order.count > Self.maxPages {
            pages[order.removeFirst()] = nil
        }
    }

    private func touch(_ n: Int) {
        if let at = order.firstIndex(of: n) { order.remove(at: at) }
        order.append(n)
    }

    /// What a row reads as when its page couldn't be fetched.
    static let placeholder = ChildRow(view: 0, node: nil, name: "", context: nil, bytes: 0, reclaimable: 0, items: 0,
                                      modified: 0, category: 0, safety: 0, isDir: false, hasChildren: false,
                                      locked: false, lockReason: nil)
}
