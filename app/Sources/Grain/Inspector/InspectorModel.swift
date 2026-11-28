import Foundation
import Observation
@preconcurrency import GrainFFI

/// What the inspector shows (design §8, §27, §29).
enum InspectorContent {
    /// A scan is running at the disk root: the ring.
    case scanning
    /// Nothing hovered at the disk root.
    case diskSummary(DiskInfo)
    /// A block, a row or the current level: its header at once, its detail
    /// once the engine has answered.
    case detail(DetailHeader, Detail?)
    /// Cleanup history's summary (built by `HistoryModel`, Task 38).
    case history(HistorySummary)
    /// One cleanup (Task 38).
    case historyItem(HistoryEntry)
    /// Nothing to show: the panel and its toolbar toggle hide.
    case empty

    var isEmpty: Bool {
        if case .empty = self { return true }
        return false
    }

    var isScanning: Bool {
        if case .scanning = self { return true }
        return false
    }

    /// The toolbar's toggle only exists while there is something to show
    /// (§29: the inspector never shows empty).
    var showsToggle: Bool { !isEmpty }

    /// The panel shows when it has content and the user hasn't hidden it.
    func showsPanel(userHidden: Bool) -> Bool { !isEmpty && !userHidden }
}

/// Cleanup history in the inspector (Task 38 builds it).
struct HistorySummary {
    var freedTotal: UInt64
    var count: Int
    var byMonth: [(String, UInt64)]
    var bySource: [(String, UInt64)]
}

/// Which engine call answers a detail, and the cache's key.
enum DetailKey: Hashable, Sendable {
    /// A level: `Engine.inspect(view:)`.
    case view(UInt64)
    /// An item that isn't a level (a file): `Engine.inspectNode(node:)`.
    case node(NodeRef)
}

/// What the inspector can say about a block or row at once, before the
/// engine's `Detail` arrives (design §8).
struct DetailHeader: Equatable {
    /// The block's key (or the row's view), to tell headers apart.
    var key: UInt64
    /// The level it opens; 0 for a file.
    var view: UInt64
    var node: NodeRef?
    var name: String
    var bytes: UInt64
    /// Of the disk, 0…100.
    var percent: Double
    /// Files below it, when known before the detail (a list row).
    var items: UInt64?
    var category: GrainCategory?
    var safety: GrainSafety?
    var locked: Bool
    /// The levels above it, " › " between them ("Category" at the top).
    var path: String
    /// An Age lens group: the clock icon.
    var ageGroup = false
    /// Zooming in is possible (a level with children).
    var opens: Bool

    init(block: MapBlock, capacity: UInt64, path: String, ageGroup: Bool = false) {
        key = block.key
        view = block.view
        node = block.node
        name = block.name
        bytes = block.bytes
        percent = Self.percent(block.bytes, of: capacity)
        items = nil
        category = GrainCategory(rawValue: block.category)
        safety = GrainSafety(rawValue: block.safety)
        locked = block.locked
        self.path = path
        self.ageGroup = ageGroup
        opens = block.zooms
        // An app, "N more", Unattributed: the engine says what the detail's
        // path will read, so the subtitle is right from the first frame.
        if let fixed = block.fixedPath { self.path = fixed }
        // Unattributed is no category and has no safety level (macOS
        // doesn't free it): say so before the engine's detail does.
        if category == .unattributed {
            safety = nil
            self.path = Self.unattributedPath
        }
    }

    /// Unattributed's path and line, as the engine's `Detail` has them.
    static let unattributedPath = "Not attributed"
    static let unattributedLine = "Space in use that the scan couldn't attribute to files "
        + "(local snapshots, folders macOS doesn't let apps read, changes since the last scan)."


    init(row: ChildRow, capacity: UInt64, path: String) {
        key = row.view
        view = row.view
        node = row.node
        name = row.name
        bytes = row.bytes
        percent = Self.percent(row.bytes, of: capacity)
        items = row.items
        category = GrainCategory(rawValue: row.category)
        safety = GrainSafety(rawValue: row.safety)
        locked = row.locked
        self.path = path
        opens = row.view != 0 && row.hasChildren
    }

    /// The engine call for its detail; `nil` for something that has none.
    var detailKey: DetailKey? {
        if view != 0 { return .view(view) }
        return node.map(DetailKey.node)
    }

    /// A file: no level of its own (the gallery's "Add to selection").
    var isFile: Bool { view == 0 && node != nil }

    private static func percent(_ bytes: UInt64, of capacity: UInt64) -> Double {
        capacity == 0 ? 0 : Double(bytes) / Double(capacity) * 100
    }
}

/// Where the inspector sits for a window width (design §3, §29): docked
/// 300 pt, 340 pt above 1500 pt; below 1100 pt an overlay over the canvas.
enum InspectorPlacement: Equatable {
    case docked(width: CGFloat)
    case overlay(width: CGFloat)

    init(windowWidth: CGFloat) {
        if windowWidth < 1100 {
            self = .overlay(width: 300)
        } else {
            self = .docked(width: windowWidth > 1500 ? 340 : 300)
        }
    }

    var width: CGFloat {
        switch self {
        case let .docked(w), let .overlay(w): w
        }
    }
}

/// The inspector's state: what is hovered, locked and the current level,
/// and a per-generation cache of the engine's details, filled ahead for
/// the level's largest blocks (design §4, §8).
///
/// Hovering a block shows it; leaving the map shows the current level, or
/// the disk summary at the root. A click on a block that doesn't zoom (a
/// file) locks the inspector to it until Esc or the next click. Details are
/// fetched one at a time, the hovered one first, so a zoom's layout never
/// waits behind more than one `inspect` on the engine's queue.
@MainActor
@Observable
final class InspectorModel {
    @ObservationIgnored let engine: any EngineAPI

    /// A scan is running (the root shows the ring).
    var scanning = false
    /// The loaded index's disk: the summary, and the percentages' base.
    var disk: DiskInfo?
    /// The current level (nil at the root).
    private(set) var level: DetailHeader?
    /// The block under the pointer, or last under it while the pointer is
    /// still on the map.
    private(set) var hovered: DetailHeader?
    /// The block a click locked the inspector to.
    private(set) var locked: DetailHeader?
    /// Details by key, for the current generation.
    private(set) var details: [DetailKey: Detail] = [:]

    @ObservationIgnored private var pathNames: [String] = []
    @ObservationIgnored private var ageRoot = false
    @ObservationIgnored private var wanted: DetailKey?
    @ObservationIgnored private var queue: [DetailKey] = []
    @ObservationIgnored private var failed: Set<DetailKey> = []
    /// Details a live change made old: still shown, fetched again only when
    /// they are on screen (the window-open follow-up to finding F5).
    @ObservationIgnored private(set) var stale: Set<DetailKey> = []
    /// The panel is on screen (not hidden by the user or empty). While it
    /// isn't, nothing is fetched; showing it fetches what it shows.
    @ObservationIgnored var panelShown = true {
        didSet {
            guard panelShown, !oldValue else { return }
            refetchShown()
        }
    }
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var pumpTask: Task<Void, Never>?

    /// How many of a level's blocks are fetched ahead.
    static let prefetchCount = 12
    /// The cache starts again past this many details.
    static let cachedDetails = 512

    init(engine: any EngineAPI) {
        self.engine = engine
    }

    /// What to show now.
    var content: InspectorContent {
        if scanning && level == nil { return .scanning }
        if let shown = locked ?? hovered ?? level {
            return .detail(shown, shown.detailKey.flatMap { details[$0] })
        }
        if let disk { return .diskSummary(disk) }
        return .empty
    }

    /// The panel and its toggle hide.
    var isEmpty: Bool { content.isEmpty }

    var isLocked: Bool { locked != nil }

    // MARK: - inputs

    /// The pointer is over `block`. Free and the unread strip show what the
    /// inspector shows at rest.
    func hover(_ block: MapBlock) {
        guard block.kind.opens else {
            hovered = nil
            return
        }
        guard hovered?.key != block.key else { return }
        let header = header(block)
        hovered = header
        request(header.detailKey, urgent: locked == nil)
    }

    /// The pointer left the map: the current level, or the summary.
    func leaveMap() {
        hovered = nil
    }

    /// A click on `block`. Returns true when the inspector took it: a block
    /// that doesn't zoom locks (or, clicked again, unlocks); a block that
    /// zooms releases any lock and is the map's to open.
    @discardableResult
    func click(_ block: MapBlock) -> Bool {
        let header = header(block)
        guard block.kind.opens, !header.opens else {
            locked = nil
            return false
        }
        if locked?.key == block.key {
            locked = nil
        } else {
            locked = header
            request(header.detailKey, urgent: true)
        }
        return true
    }

    /// The right-click menu's "Lock Inspector": pin `block`'s detail, also
    /// for a block that zooms (a click zooms those instead of locking).
    func lock(_ block: MapBlock) {
        guard block.kind.opens else { return }
        let header = header(block)
        locked = header
        request(header.detailKey, urgent: true)
    }

    /// Esc: release the lock. Returns true when there was one (so Esc goes
    /// no further).
    func escape() -> Bool {
        guard locked != nil else { return false }
        locked = nil
        return true
    }

    /// The map shows `path` in `lens` (after a zoom, back, lens change or
    /// re-layout). A new level releases the hover and the lock.
    func setLevel(path: [Crumb], lens: Lens) {
        pathNames = path.map(\.name)
        ageRoot = lens == .age && path.isEmpty
        let new = path.last.map { crumb -> DetailHeader in
            if let block = crumb.block {
                return DetailHeader(block: block, capacity: disk?.capacity ?? 0,
                                    path: Self.path(path.dropLast().map(\.name)),
                                    ageGroup: lens == .age && path.count == 1)
            }
            // A level reached without its block: name and view only.
            let b = MapBlock(key: crumb.key, view: crumb.view, node: nil, kind: .item, x: 0, y: 0, w: 0, h: 0,
                             bytes: 0, name: crumb.name, context: crumb.context, category: 0, tone: 0,
                             ageBucket: 0, safety: 0, matches: true, locked: false, opensFiles: false,
                             hasChildren: true, fixedPath: nil)
            return DetailHeader(block: b, capacity: 0, path: Self.path(path.dropLast().map(\.name)))
        }
        guard new?.key != level?.key || new?.view != level?.view else {
            // The same level laid out again (a live change): its header's
            // size, and its detail if that is old and on screen.
            if new != level { level = new }
            if locked == nil && hovered == nil { request(new?.detailKey, urgent: true) }
            return
        }
        level = new
        hovered = nil
        locked = nil
        request(new?.detailKey, urgent: true)
    }

    /// Fetch ahead the details of a level's largest blocks.
    func prefetch(_ blocks: [MapBlock]) {
        let keys = blocks.filter(\.kind.opens).sorted { $0.bytes > $1.bytes }.prefix(Self.prefetchCount)
            .compactMap { header($0).detailKey }
        for key in keys where details[key] == nil && !queue.contains(key) && !failed.contains(key) {
            queue.append(key)
        }
        pump()
    }

    /// A live change in place (the same generation): every detail is kept
    /// and shown until it is fetched again, which happens only for the one
    /// on screen, when the panel is. Nothing else is fetched ahead again.
    func liveChanged() {
        stale.formUnion(details.keys)
        queue.removeAll()
        failed.removeAll()
        refetchShown()
    }

    /// Fetch the detail on screen if it is missing or old.
    private func refetchShown() {
        guard let shown = locked ?? hovered ?? level else { return }
        request(shown.detailKey, urgent: true)
    }

    /// A new index: every cached detail, hover, lock and level is stale.
    func reset() {
        generation += 1
        details.removeAll()
        stale.removeAll()
        failed.removeAll()
        queue.removeAll()
        wanted = nil
        hovered = nil
        locked = nil
        level = nil
        pathNames = []
        ageRoot = false
    }

    /// Wait until every requested detail has been fetched (tests).
    func idle() async {
        while let task = pumpTask {
            await task.value
        }
    }

    // MARK: - private

    /// A block's header at the current level.
    private func header(_ block: MapBlock) -> DetailHeader {
        DetailHeader(block: block, capacity: disk?.capacity ?? 0, path: Self.path(pathNames), ageGroup: ageRoot)
    }

    /// " › " between the levels; "Category" at the top (Rust's
    /// `Detail.path`).
    private static func path(_ names: [String]) -> String {
        names.isEmpty ? "Category" : names.joined(separator: " › ")
    }

    private func request(_ key: DetailKey?, urgent: Bool) {
        guard let key, needs(key), !failed.contains(key) else { return }
        if urgent {
            wanted = key
        } else if !queue.contains(key) {
            queue.insert(key, at: 0)
        }
        pump()
    }

    /// Fetch one detail at a time: the wanted one first, then the queue.
    private func pump() {
        guard pumpTask == nil else { return }
        pumpTask = Task { [weak self] in
            while let self, let key = self.next() {
                let gen = self.generation
                do {
                    let detail: Detail = switch key {
                    case let .view(view): try await self.engine.inspect(view: view)
                    case let .node(node): try await self.engine.inspectNode(node: node)
                    }
                    guard gen == self.generation else { continue }
                    if self.details.count >= Self.cachedDetails {
                        self.details.removeAll(keepingCapacity: true)
                        self.stale.removeAll()
                    }
                    self.details[key] = detail
                    self.stale.remove(key)
                } catch {
                    guard gen == self.generation else { continue }
                    self.failed.insert(key)
                    FileHandle.standardError.write(Data("Grain: couldn't inspect \(key): \(error)\n".utf8))
                }
            }
            self?.pumpTask = nil
        }
    }

    private func next() -> DetailKey? {
        // Hidden: nothing is fetched (showing the panel asks again).
        guard panelShown else { return nil }
        if let w = wanted {
            wanted = nil
            if needs(w) { return w }
        }
        while !queue.isEmpty {
            let k = queue.removeFirst()
            if details[k] == nil && !failed.contains(k) { return k }
        }
        return nil
    }

    /// Missing, or made old by a live change.
    private func needs(_ key: DetailKey) -> Bool {
        details[key] == nil || stale.contains(key)
    }
}
