import Foundation
@preconcurrency import GrainFFI
@testable import Grain

/// A stand-in for the Rust `Engine`, wrapped by a real `EngineClient`
/// (`EngineClient(engine: FakeEngine())`). It records every call with the
/// thread it ran on. Scripted results come from its handlers; a method with
/// no handler throws `FfiError.NotFound(path: "FakeEngine.<method>")`.
final class FakeEngine: EngineProtocol, @unchecked Sendable {
    struct Call: Equatable, Sendable {
        var method: String
        var onMain: Bool
    }

    private let lock = NSLock()
    private var _calls: [Call] = []

    /// Every call so far, in order.
    var calls: [Call] { lock.withLock { _calls } }

    // Scripted results. Set them before handing the fake to a client.
    var childrenHandler: ((ChildrenRequest) throws -> ChildPage)?
    var searchHandler: ((String) throws -> SearchResults)?
    /// Every search's (query, limit, within), in order.
    var searches: [(query: String, limit: UInt32, within: UInt64?)] { lock.withLock { _searches } }
    private var _searches: [(query: String, limit: UInt32, within: UInt64?)] = []
    /// Without them, `pathTo` returns no levels and `moreContains` false.
    var pathToHandler: ((NodeRef) throws -> [UInt64])?
    var moreContainsHandler: ((_ more: UInt64, _ view: UInt64) throws -> Bool)?
    var moreContainsNodeHandler: ((_ more: UInt64, _ node: NodeRef) throws -> Bool)?
    /// Without it, `indexInLevel` returns `nil`.
    var indexInLevelHandler: ((RowIndexRequest) throws -> UInt32?)?
    var refreshFolderHandler: ((String) throws -> Void)?
    var rootViewHandler: ((Lens) throws -> UInt64)?
    /// Without it, `layout` returns no blocks.
    var layoutHandler: ((LayoutRequest) throws -> [MapBlock])?
    var diskHandler: (() throws -> DiskInfo)?
    /// Without it, `liveLayout` returns no blocks.
    var liveLayoutHandler: ((_ categoryBytes: [UInt64], _ capacity: UInt64, _ w: Float, _ h: Float) throws
        -> [MapBlock])?
    /// Without them, `inspect` and `inspectNode` throw.
    var inspectHandler: ((UInt64) throws -> Detail)?
    var inspectNodeHandler: ((NodeRef) throws -> Detail)?
    var verifyTargetHandler: ((NodeRef) throws -> VerifiedTarget)?
    /// Without it, `planTrash` throws.
    var planTrashHandler: (([NodeRef]) throws -> TrashPlan)?
    var nodePathHandler: ((NodeRef) throws -> String)?
    var loadSnapshotHandler: (() throws -> LoadInfo?)?
    /// Without it, `startScan` throws; a scripted scan usually returns
    /// `ScanTask(noPointer: .init())` and drives the listener itself.
    var startScanHandler: ((ScanRequest, ScanListener) throws -> ScanTask)?
    /// Without it, `recordTrashed` returns one entry per item.
    var recordTrashedHandler: (([TrashedItem]) throws -> [HistoryEntry])?
    var recordPutBackHandler: (([String]) throws -> Void)?
    var historyHandler: (() throws -> [HistoryEntry])?
    /// Without them, command runs measure and record through `reclaim`.
    var measureCommandHandler: ((String) throws -> UInt64)?
    var recordCommandHandler: ((CommandRunRec) throws -> HistoryEntry)?
    /// Every recorded command run, in order.
    var recordedCommands: [CommandRunRec] { lock.withLock { _recordedCommands } }
    private var _recordedCommands: [CommandRunRec] = []
    /// Told each call's method name as it is recorded (to interleave with
    /// another fake's log).
    var onCall: (@Sendable (String) -> Void)?

    private func record(_ method: String = #function) {
        let call = Call(method: String(method.prefix { $0 != "(" }), onMain: Thread.isMainThread)
        lock.withLock { _calls.append(call) }
        onCall?(call.method)
    }

    private func unscripted(_ method: String = #function) -> FfiError {
        .NotFound(path: "FakeEngine.\(method.prefix { $0 != "(" })")
    }

    func children(req: ChildrenRequest) throws -> ChildPage {
        record()
        guard let childrenHandler else { throw unscripted() }
        return try childrenHandler(req)
    }

    func disk() throws -> DiskInfo {
        record()
        guard let diskHandler else { throw unscripted() }
        return try diskHandler()
    }
    func freedSince() throws -> UInt64 { record(); return 0 }
    func history() throws -> [HistoryEntry] {
        record()
        return try historyHandler?() ?? []
    }
    func indexInLevel(req: RowIndexRequest) throws -> UInt32? {
        record()
        return try indexInLevelHandler?(req)
    }

    func inspect(view: UInt64) throws -> Detail {
        record()
        guard let inspectHandler else { throw unscripted() }
        return try inspectHandler(view)
    }

    func inspectNode(node: NodeRef) throws -> Detail {
        record()
        guard let inspectNodeHandler else { throw unscripted() }
        return try inspectNodeHandler(node)
    }

    func layout(req: LayoutRequest) throws -> [MapBlock] {
        record()
        return try layoutHandler?(req) ?? []
    }

    func liveLayout(categoryBytes: [UInt64], capacity: UInt64, w: Float, h: Float) throws -> [MapBlock] {
        record()
        return try liveLayoutHandler?(categoryBytes, capacity, w, h) ?? []
    }

    func loadSnapshot() throws -> LoadInfo? {
        record()
        return try loadSnapshotHandler?()
    }
    func memoryReport() throws -> MemoryReport { record(); throw unscripted() }
    func moreContains(more: UInt64, view: UInt64) throws -> Bool {
        record()
        return try moreContainsHandler?(more, view) ?? false
    }

    func moreContainsNode(more: UInt64, node: NodeRef) throws -> Bool {
        record()
        return try moreContainsNodeHandler?(more, node) ?? false
    }

    func pathTo(node: NodeRef) throws -> [UInt64] {
        record()
        return try pathToHandler?(node) ?? []
    }
    func planTrash(nodes: [NodeRef]) throws -> TrashPlan {
        record()
        guard let planTrashHandler else { throw unscripted() }
        return try planTrashHandler(nodes)
    }
    func recordPutBack(ids: [String]) throws {
        record()
        try recordPutBackHandler?(ids)
    }

    func recordTrashed(items: [TrashedItem]) throws -> [HistoryEntry] {
        record()
        if let recordTrashedHandler { return try recordTrashedHandler(items) }
        return items.enumerated().map { i, item in
            HistoryEntry(kind: .trash, id: "e\(i)", time: 0, source: item.source, originalPath: item.originalPath,
                         trashPath: item.trashPath, bytes: item.bytes, reclaimable: item.reclaimable,
                         dev: item.dev, inode: item.inode, putBackAt: nil, command: [], exit: nil, stopped: false)
        }
    }

    func refreshFolder(path: String) throws {
        record()
        try refreshFolderHandler?(path)
    }

    func rootView(lens: Lens) throws -> UInt64 {
        record()
        guard let rootViewHandler else { throw unscripted() }
        return try rootViewHandler(lens)
    }

    func search(query: String, limit: UInt32, within: UInt64?) throws -> SearchResults {
        record()
        lock.withLock { _searches.append((query, limit, within)) }
        guard let searchHandler else { throw unscripted() }
        return try searchHandler(query)
    }

    func startScan(req: ScanRequest, listener: ScanListener) throws -> ScanTask {
        record()
        guard let startScanHandler else { throw unscripted() }
        return try startScanHandler(req, listener)
    }
    func verifyTarget(node: NodeRef) throws -> VerifiedTarget {
        record()
        guard let verifyTargetHandler else { throw unscripted() }
        return try verifyTargetHandler(node)
    }

    func nodePath(node: NodeRef) throws -> String {
        record()
        guard let nodePathHandler else { throw unscripted() }
        return try nodePathHandler(node)
    }

    // Suggestions, Junk files, overrides, command runs and System Data:
    // `reclaim`'s fixture (the m3a mockups' numbers).
    /// Each call can be scripted to fail instead (`reclaimError`).
    let reclaim = FakeReclaim()
    /// Thrown by every reclaim method while set.
    var reclaimError: FfiError?
    private func reclaimCall(_ method: String = #function) throws {
        record(method)
        if let reclaimError { throw reclaimError }
    }

    /// Runs in `suggestions()` before it answers, off the main thread: a
    /// test holds the answer back with it (always with a deadline).
    var beforeSuggestions: (@Sendable () -> Void)?
    func suggestions() throws -> SuggestionsPage {
        try reclaimCall()
        beforeSuggestions?()
        return reclaim.page()
    }
    func suggestionDetail(id: String) throws -> SuggestionDetail { try reclaimCall(); return try reclaim.detail(id) }
    func junkFindings() throws -> [JunkGroup] { try reclaimCall(); return reclaim.junk() }
    func rules() throws -> RulesPage { try reclaimCall(); return reclaim.rulesPage() }
    func setRuleEnabled(id: String, on: Bool) throws {
        try reclaimCall()
        lock.withLock { _ruleSwitches.append((id, on)) }
        try reclaim.setEnabled(id, on: on)
    }
    /// Every `setRuleEnabled` call, in order.
    var ruleSwitches: [(id: String, on: Bool)] { lock.withLock { _ruleSwitches } }
    private var _ruleSwitches: [(id: String, on: Bool)] = []
    func keep(key: ItemKeyRec) throws { try reclaimCall(); try reclaim.hide(key, as: "keep") }
    func notNow(key: ItemKeyRec) throws { try reclaimCall(); try reclaim.hide(key, as: "notNow") }
    func setRunningApps(paths: [String]) throws {
        record()
        lock.withLock { _runningApps.append(paths) }
    }
    /// Every `setRunningApps` call's paths, in order.
    var runningApps: [[String]] { lock.withLock { _runningApps } }
    private var _runningApps: [[String]] = []
    func clearOverride(key: ItemKeyRec) throws { try reclaimCall(); reclaim.clear(key) }
    func totals(nodes: [NodeRef]) throws -> TotalsRec { try reclaimCall(); return reclaim.totals(nodes) }
    func overridesNotice() throws -> String? { record(); return overridesNoticeText }
    /// What `overridesNotice()` says.
    var overridesNoticeText: String?

    func planCommand(ruleId: String, items: [String]) throws -> CommandPlan {
        try reclaimCall()
        return try reclaim.planCommand(ruleId, items: items)
    }
    func measureCommand(ruleId: String) throws -> UInt64 {
        try reclaimCall()
        if let measureCommandHandler { return try measureCommandHandler(ruleId) }
        return try reclaim.measure(ruleId)
    }
    func recordCommand(rec: CommandRunRec) throws -> HistoryEntry {
        try reclaimCall()
        lock.withLock { _recordedCommands.append(rec) }
        if let recordCommandHandler { return try recordCommandHandler(rec) }
        return reclaim.record(rec)
    }
    func systemData() throws -> SystemDataPage { try reclaimCall(); return reclaim.systemData() }
    func macosItems() throws -> [SystemDataItem] { try reclaimCall(); return reclaim.macosItems() }

    // MARK: - relevance (stage 3b): neutral stubs; Task 8 gives them behaviour.

    func relevanceScope(screenshotDir: String, downloadDirs: [String]) throws -> RelevanceScope {
        record()
        return RelevanceScope(home: "/Users/me", paths: [], excluded: [])
    }
    func putUsage(batch: [FileUsageRec]) throws { record() }
    func endUsagePass() throws { record() }
    func needsContent(limit: UInt32) throws -> [ContentRequest] { record(); return [] }
    func textHits(text: String) throws -> TextHitsRec {
        record()
        return TextHitsRec(validated: [], formatOnly: [], strongTerms: [], weakTerms: [])
    }
    func putContent(key: FileKeyRec, content: ContentRec) throws { record() }
    func protectedFiles() throws -> [ProtectedCategory] { try reclaimCall(); return [] }
    func protectedPage(category: String, offset: UInt32, limit: UInt32) throws -> [ProtectedItem] {
        try reclaimCall()
        return []
    }
    func markNotSensitive(key: ItemKeyRec) throws { record() }
    func setLearning(on: Bool) throws { record() }
    func learningEnabled() throws -> Bool { record(); return true }
    func resetLearning() throws { record() }
}
