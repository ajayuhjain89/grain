import Dispatch
import Foundation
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
/// - `relevance` (utility): Smart suggestions' ingest, pass 1's usage
///   batches and pass 2's content (ruling F37). The protected list runs on
///   `reclaim` beside Suggestions, and "Not sensitive", the learning
///   switches and `suggestionsStamp` on `interactive`, so a UI call never
///   waits behind a 2,000-file batch.
/// - Duplicates and category rules (stage 3c) run on `reclaim` beside
///   Suggestions, except the trash's `planDuplicates` and
///   `verifyDuplicate` (`interactive`). `previewRule` lets only the latest
///   call answer.
/// - `live` (utility): the FSEvents batches, the live state, saves, history
///   samples and flushes, the frontmost app (milestone 4), so a sample's
///   `diskutil` read never holds up the map.
/// - `overTime`: Growth, Live activity, Storage Health and notifications'
///   reads, so a 1.5 s activity refresh never waits behind a live apply or
///   Suggestions.
final class EngineClient: EngineAPI {
    /// The engine (the UniFFI `Engine`, or a fake in tests). Its methods
    /// are thread-safe; it is only reached through the queues below and
    /// `pageSync`.
    nonisolated(unsafe) let engine: any EngineProtocol
    private let interactive = DispatchQueue(label: "dev.grain.engine.interactive", qos: .userInitiated)
    private let searchQueue = DispatchQueue(label: "dev.grain.engine.search", qos: .userInitiated)
    private let refreshQueue = DispatchQueue(label: "dev.grain.engine.refresh", qos: .utility)
    private let reclaimQueue = DispatchQueue(label: "dev.grain.engine.reclaim", qos: .userInitiated)
    private let relevanceQueue = DispatchQueue(label: "dev.grain.engine.relevance", qos: .utility)
    private let liveQueue = DispatchQueue(label: "dev.grain.engine.live", qos: .utility)
    private let overTimeQueue = DispatchQueue(label: "dev.grain.engine.overtime", qos: .userInitiated)

    /// How many `previewRule` calls were made; a call answers only while it
    /// is still the latest.
    private let previewLock = NSLock()
    nonisolated(unsafe) private var _previewsAsked = 0
    var previewsAsked: Int { previewLock.withLock { _previewsAsked } }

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

    func prepareSearch() async throws {
        try await run(on: searchQueue) { $0.prepareSearch() }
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

    // MARK: - relevance

    private func relevance<T>(_ body: @escaping @Sendable (any EngineProtocol) throws -> T) async throws -> T {
        try await run(on: relevanceQueue, body)
    }

    func relevanceScope(screenshotDir: String, downloadDirs: [String]) async throws -> RelevanceScope {
        try await relevance { try $0.relevanceScope(screenshotDir: screenshotDir, downloadDirs: downloadDirs) }
    }

    func putUsage(batch: [FileUsageRec]) async throws {
        try await relevance { try $0.putUsage(batch: batch) }
    }

    func endUsagePass() async throws {
        try await relevance { try $0.endUsagePass() }
    }

    func needsContent(limit: UInt32) async throws -> [ContentRequest] {
        try await relevance { try $0.needsContent(limit: limit) }
    }

    func textHits(text: String) async throws -> TextHitsRec {
        try await relevance { try $0.textHits(text: text) }
    }

    func putContent(key: FileKeyRec, content: ContentRec) async throws {
        try await relevance { try $0.putContent(key: key, content: content) }
    }

    func protectedFiles() async throws -> [ProtectedCategory] {
        try await reclaim { try $0.protectedFiles() }
    }

    func protectedPage(category: String, offset: UInt32, limit: UInt32) async throws -> [ProtectedItem] {
        try await reclaim { try $0.protectedPage(category: category, offset: offset, limit: limit) }
    }

    func markNotSensitive(key: ItemKeyRec) async throws {
        try await call { try $0.markNotSensitive(key: key) }
    }

    func unmarkNotSensitive(key: ItemKeyRec) async throws {
        try await call { try $0.unmarkNotSensitive(key: key) }
    }

    func setLearning(on: Bool) async throws {
        try await call { try $0.setLearning(on: on) }
    }

    func learningEnabled() async throws -> Bool {
        try await call { try $0.learningEnabled() }
    }

    func resetLearning() async throws {
        try await call { try $0.resetLearning() }
    }

    func suggestionsStamp() async throws -> UInt64 {
        try await call { try $0.suggestionsStamp() }
    }

    // MARK: - duplicates

    func dupesStatus() async throws -> DupesStatus {
        try await reclaim { try $0.dupesStatus() }
    }

    func duplicates() async throws -> DupesPage {
        try await reclaim { try $0.duplicates() }
    }

    func setDupeStrategy(strategy: DupeStrategyRec) async throws {
        try await reclaim { try $0.setDupeStrategy(strategy: strategy) }
    }

    func setKeeper(group: String, node: NodeRef) async throws {
        try await reclaim { try $0.setKeeper(group: group, node: node) }
    }

    func keepGroup(group: String) async throws {
        try await reclaim { try $0.keepGroup(group: group) }
    }

    func notNowGroup(group: String) async throws {
        try await reclaim { try $0.notNowGroup(group: group) }
    }

    func setDupesMinSize(bytes: UInt64) async throws {
        try await reclaim { try $0.setDupesMinSize(bytes: bytes) }
    }

    /// On `interactive` beside `planTrash`: the user's "Move N copies to
    /// Trash" never waits behind Suggestions or a tool listing.
    func planDuplicates(targets: [NodeRef]) async throws -> DupePlan {
        try await call { try $0.planDuplicates(targets: targets) }
    }

    func verifyDuplicate(node: NodeRef) async throws -> VerifiedTarget {
        try await call { try $0.verifyDuplicate(node: node) }
    }

    // MARK: - category rules

    func categoryRules() async throws -> CategoryRulesPage {
        try await reclaim { try $0.categoryRules() }
    }

    func setCategoryRules(rules: [CategoryRuleRec]) async throws -> CategoryRulesPage {
        try await reclaim { try $0.setCategoryRules(rules: rules) }
    }

    func previewRule(rule: CategoryRuleRec) async throws -> RulePreviewRec {
        let ticket = previewLock.withLock { () -> Int in
            _previewsAsked += 1
            return _previewsAsked
        }
        let isLatest: @Sendable () -> Bool = { [self] in previewsAsked == ticket }
        let answer = try await reclaim { engine -> RulePreviewRec? in
            // Superseded while it waited its turn: never reaches the engine.
            guard isLatest() else { return nil }
            return try engine.previewRule(rule: rule)
        }
        // Superseded while the engine worked, or the caller gave up.
        guard let answer, isLatest(), !Task.isCancelled else { throw CancellationError() }
        return answer
    }

    func otherReport() async throws -> OtherReportRec {
        try await reclaim { try $0.otherReport() }
    }
    // MARK: - live

    private func live<T>(_ body: @escaping @Sendable (any EngineProtocol) throws -> T) async throws -> T {
        try await run(on: liveQueue, body)
    }

    func applyChanges(events: [FsChangeRecord], lastEventId: UInt64) async throws -> ChangeSummary {
        try await live { try $0.applyChanges(events: events, lastEventId: lastEventId) }
    }

    func liveStartId() async throws -> UInt64 {
        try await live { $0.liveStartId() }
    }

    func setLiveState(state: LiveState) async throws {
        try await live { $0.setLiveState(state: state) }
    }

    func liveState() async throws -> LiveState {
        try await live { $0.liveState() }
    }

    func setViewing(_ viewing: Bool) async throws {
        try await live { $0.setViewing(viewing: viewing) }
    }

    func compactIfIdle() async throws -> Bool {
        try await live { try $0.compactIfIdle() }
    }

    func saveNow() async throws {
        try await live { try $0.saveNow() }
    }

    func recordSample(reason: SampleReason) async throws {
        try await live { try $0.recordSample(reason: reason) }
    }

    func flushHistory() async throws {
        try await live { $0.flushHistory() }
    }

    func historyNotice() async throws -> String? {
        try await live { $0.historyNotice() }
    }

    func setFrontmost(frontmost: String?, withWindows: [String]) async throws {
        try await live { $0.setFrontmost(frontmost: frontmost, withWindows: withWindows) }
    }

    func setOverTimeSettings(s: OverTimeSettings) async throws {
        try await live { $0.setOverTimeSettings(s: s) }
    }

    // MARK: - over time

    private func overTime<T>(_ body: @escaping @Sendable (any EngineProtocol) throws -> T) async throws -> T {
        try await run(on: overTimeQueue, body)
    }

    func growth(range: GrowthRange, by: GrowthBy) async throws -> Growth {
        try await overTime { try $0.growth(range: range, by: by) }
    }

    func sinceLastOpen(lastOpen: Int64) async throws -> SinceLastOpen? {
        try await overTime { $0.sinceLastOpen(lastOpen: lastOpen) }
    }

    func liveActivity(by: ActivityBy, range: ActivityRange) async throws -> Activity {
        try await overTime { try $0.liveActivity(by: by, range: range) }
    }

    func recentAlerts() async throws -> [AlertInfo] {
        try await overTime { $0.recentAlerts() }
    }

    func health() async throws -> HealthInfo {
        try await overTime { try $0.health() }
    }

    func dismissFinding(id: String) async throws {
        try await overTime { $0.dismissFinding(id: id) }
    }

    func restoreFinding(id: String) async throws {
        try await overTime { $0.restoreFinding(id: id) }
    }

    func pendingNotifications(now: Int64, scanning: Bool) async throws -> [NotificationRequest] {
        try await overTime { $0.pendingNotifications(now: now, scanning: scanning) }
    }
}
