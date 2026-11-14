import Dispatch
// The UniFFI records are plain values but carry no `Sendable` conformance
// (the bindings compile in Swift 5 mode).
@preconcurrency import GrainFFI

/// The app's way to the Rust engine: every call runs off the main thread on
/// one of three serial queues, and resumes the caller from there.
/// - `interactive`: layout, children, inspect, trash and everything else.
/// - `search`: search only, so a slow query never holds up the map.
/// - `refresh`: reading a Put back's item again from disk, so a big one
///   never holds up the map (the engine takes its lock only to attach it).
/// - `reclaim`: Suggestions, Junk files, System Data and command listings,
///   which can wait up to 10 s on `docker` or `xcrun`, so they never hold
///   up the map. Keep / Not now and `totals` stay on `interactive`: they
///   are quick and a tick box answers at once.
final class EngineClient: EngineAPI {
    /// The engine (the UniFFI `Engine`, or a fake in tests). Its methods
    /// are thread-safe; it is only reached through the queues below and
    /// `pageSync`.
    nonisolated(unsafe) let engine: any EngineProtocol
    private let interactive = DispatchQueue(label: "dev.grain.engine.interactive", qos: .userInitiated)
    private let searchQueue = DispatchQueue(label: "dev.grain.engine.search", qos: .userInitiated)
    private let refreshQueue = DispatchQueue(label: "dev.grain.engine.refresh", qos: .utility)
    private let reclaimQueue = DispatchQueue(label: "dev.grain.engine.reclaim", qos: .userInitiated)

    init(engine: any EngineProtocol) {
        self.engine = engine
    }

    /// A client over a new engine.
    convenience init(config: EngineConfig) throws {
        self.init(engine: try Engine(config: config))
    }

    /// Run `body` with the engine on `queue` and hand back its result.
    private func run<T>(on queue: DispatchQueue, _ body: @escaping @Sendable (any EngineProtocol) throws -> T)
        async throws -> T {
        try await withCheckedThrowingContinuation { (c: CheckedContinuation<T, Error>) in
            queue.async { [engine] in
                do {
                    let value = try body(engine)
                    nonisolated(unsafe) let sent = value
                    c.resume(returning: sent)
                } catch {
                    c.resume(throwing: error)
                }
            }
        }
    }

    private func call<T>(_ body: @escaping @Sendable (any EngineProtocol) throws -> T) async throws -> T {
        try await run(on: interactive, body)
    }

    func pageSync(_ req: ChildrenRequest) throws -> ChildPage {
        assert(req.limit <= 500, "pageSync fetches at most 500 rows; use children(req:) off the main thread")
        return try engine.children(req: req)
    }

    func loadSnapshot() async throws -> LoadInfo? {
        try await call { try $0.loadSnapshot() }
    }

    func disk() async throws -> DiskInfo {
        try await call { try $0.disk() }
    }

    func startScan(req: ScanRequest, listener: ScanListener) async throws -> ScanTask {
        nonisolated(unsafe) let listener = listener
        return try await call { try $0.startScan(req: req, listener: listener) }
    }

    func liveLayout(categoryBytes: [UInt64], capacity: UInt64, w: Float, h: Float) async throws -> [MapBlock] {
        try await call { try $0.liveLayout(categoryBytes: categoryBytes, capacity: capacity, w: w, h: h) }
    }

    func rootView(lens: Lens) async throws -> UInt64 {
        try await call { try $0.rootView(lens: lens) }
    }

    func layout(req: LayoutRequest) async throws -> [MapBlock] {
        try await call { try $0.layout(req: req) }
    }

    func children(req: ChildrenRequest) async throws -> ChildPage {
        try await call { try $0.children(req: req) }
    }

    func indexInLevel(req: RowIndexRequest) async throws -> UInt32? {
        try await call { try $0.indexInLevel(req: req) }
    }

    func inspect(view: UInt64) async throws -> Detail {
        try await call { try $0.inspect(view: view) }
    }

    func inspectNode(node: NodeRef) async throws -> Detail {
        try await call { try $0.inspectNode(node: node) }
    }

    func moreContains(more: UInt64, view: UInt64) async throws -> Bool {
        try await call { try $0.moreContains(more: more, view: view) }
    }

    func moreContainsNode(more: UInt64, node: NodeRef) async throws -> Bool {
        try await call { try $0.moreContainsNode(more: more, node: node) }
    }

    func pathTo(node: NodeRef) async throws -> [UInt64] {
        try await call { try $0.pathTo(node: node) }
    }

    func nodePath(node: NodeRef) async throws -> String {
        try await call { try $0.nodePath(node: node) }
    }

    func memoryReport() async throws -> MemoryReport {
        try await call { try $0.memoryReport() }
    }

    func search(query: String, limit: UInt32, within: UInt64?) async throws -> SearchResults {
        try await run(on: searchQueue) { try $0.search(query: query, limit: limit, within: within) }
    }

    func planTrash(nodes: [NodeRef]) async throws -> TrashPlan {
        try await call { try $0.planTrash(nodes: nodes) }
    }

    func verifyTarget(node: NodeRef) async throws -> VerifiedTarget {
        try await call { try $0.verifyTarget(node: node) }
    }

    func recordTrashed(items: [TrashedItem]) async throws -> [HistoryEntry] {
        try await call { try $0.recordTrashed(items: items) }
    }

    func history() async throws -> [HistoryEntry] {
        try await call { try $0.history() }
    }

    func recordPutBack(ids: [String]) async throws {
        try await call { try $0.recordPutBack(ids: ids) }
    }

    func refreshFolder(path: String) async throws -> RefreshOutcome {
        try await run(on: refreshQueue) { engine in
            do {
                try engine.refreshFolder(path: path)
                return .refreshed
            } catch FfiError.RescanNeeded {
                return .rescanNeeded
            }
        }
    }

    func freedSince() async throws -> UInt64 {
        try await call { try $0.freedSince() }
    }

    // MARK: - reclaim

    private func reclaim<T>(_ body: @escaping @Sendable (any EngineProtocol) throws -> T) async throws -> T {
        try await run(on: reclaimQueue, body)
    }

    func suggestions() async throws -> SuggestionsPage {
        try await reclaim { try $0.suggestions() }
    }

    func suggestionDetail(id: String) async throws -> SuggestionDetail {
        try await reclaim { try $0.suggestionDetail(id: id) }
    }

    func junkFindings() async throws -> [JunkGroup] {
        try await reclaim { try $0.junkFindings() }
    }

    func rules() async throws -> RulesPage {
        try await reclaim { try $0.rules() }
    }

    func setRuleEnabled(id: String, on: Bool) async throws {
        try await call { try $0.setRuleEnabled(id: id, on: on) }
    }

    func keep(key: ItemKeyRec) async throws {
        try await call { try $0.keep(key: key) }
    }

    func notNow(key: ItemKeyRec) async throws {
        try await call { try $0.notNow(key: key) }
    }

    func clearOverride(key: ItemKeyRec) async throws {
        try await call { try $0.clearOverride(key: key) }
    }

    func setRunningApps(paths: [String]) async throws {
        try await call { try $0.setRunningApps(paths: paths) }
    }

    func totals(nodes: [NodeRef]) async throws -> TotalsRec {
        try await call { try $0.totals(nodes: nodes) }
    }

    func overridesNotice() async throws -> String? {
        try await call { try $0.overridesNotice() }
    }

    func planCommand(ruleId: String, items: [String]) async throws -> CommandPlan {
        try await reclaim { try $0.planCommand(ruleId: ruleId, items: items) }
    }

    func measureCommand(ruleId: String) async throws -> UInt64 {
        try await reclaim { try $0.measureCommand(ruleId: ruleId) }
    }

    func recordCommand(rec: CommandRunRec) async throws -> HistoryEntry {
        try await call { try $0.recordCommand(rec: rec) }
    }

    func systemData() async throws -> SystemDataPage {
        try await reclaim { try $0.systemData() }
    }

    func macosItems() async throws -> [SystemDataItem] {
        try await reclaim { try $0.macosItems() }
    }
}
