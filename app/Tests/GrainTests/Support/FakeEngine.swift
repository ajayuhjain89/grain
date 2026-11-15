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
        let stamp = stamp
        beforeSuggestions?()
        var page = reclaim.page()
        page.stamp = stamp
        return page
    }
    func suggestionDetail(id: String) throws -> SuggestionDetail { try reclaimCall(); return try reclaim.detail(id) }
    func junkFindings() throws -> [JunkGroup] { try reclaimCall(); return reclaim.junk() }
    func rules() throws -> RulesPage {
        try reclaimCall()
        var page = reclaim.rulesPage()
        page.notSensitive = lock.withLock { _marked }.map {
            NotSensitiveItem(key: $0, name: URL(filePath: $0.path).lastPathComponent, current: true)
        }
        return page
    }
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

    // MARK: - relevance (stage 3b)
    //
    // Without a handler: `relevanceScope` answers home `/Users/me` with no
    // folders, `needsContent` nothing, `textHits` no hits, the protected
    // list is empty and learning is a plain switch. Every batch, content
    // and "Not sensitive" mark is recorded.

    var relevanceScopeHandler: ((_ screenshotDir: String, _ downloadDirs: [String]) throws -> RelevanceScope)?
    var putUsageHandler: (([FileUsageRec]) throws -> Void)?
    var endUsagePassHandler: (() throws -> Void)?
    var needsContentHandler: ((UInt32) throws -> [ContentRequest])?
    var textHitsHandler: ((String) throws -> TextHitsRec)?
    var putContentHandler: ((FileKeyRec, ContentRec) throws -> Void)?
    var protectedFilesHandler: (() throws -> [ProtectedCategory])?
    var protectedPageHandler: ((_ category: String, _ offset: UInt32, _ limit: UInt32) throws -> [ProtectedItem])?
    /// Runs after the mark is recorded (a test bumps the stamp from it, or
    /// later, as the engine's background rebuild would).
    var markNotSensitiveHandler: ((ItemKeyRec) throws -> Void)?

    /// Every `relevanceScope` call's (screenshot folder, download folders).
    var scopes: [(screenshotDir: String, downloadDirs: [String])] { lock.withLock { _scopes } }
    private var _scopes: [(screenshotDir: String, downloadDirs: [String])] = []
    /// Every `putUsage` batch, in order.
    var usageBatches: [[FileUsageRec]] { lock.withLock { _usageBatches } }
    private var _usageBatches: [[FileUsageRec]] = []
    /// How many times `endUsagePass` ran.
    var usagePassesEnded: Int { lock.withLock { _usagePassesEnded } }
    private var _usagePassesEnded = 0
    /// Every `putContent`, in order.
    var contents: [(key: FileKeyRec, content: ContentRec)] { lock.withLock { _contents } }
    private var _contents: [(key: FileKeyRec, content: ContentRec)] = []
    /// Every text `textHits` was asked about (tests only: the app keeps none).
    var texts: [String] { lock.withLock { _texts } }
    private var _texts: [String] = []
    /// Every `markNotSensitive` key, in order.
    var notSensitive: [ItemKeyRec] { lock.withLock { _notSensitive } }
    private var _notSensitive: [ItemKeyRec] = []
    /// "Learn from my choices": `setLearning` changes it.
    var learning: Bool {
        get { lock.withLock { _learning } }
        set { lock.withLock { _learning = newValue } }
    }
    private var _learning = true
    /// How many times `resetLearning` ran.
    var learningResets: Int { lock.withLock { _learningResets } }
    private var _learningResets = 0
    /// What `suggestionsStamp` answers; `bumpStamp` moves it as a
    /// background rebuild would.
    var stamp: UInt64 {
        get { lock.withLock { _stamp } }
        set { lock.withLock { _stamp = newValue } }
    }
    private var _stamp: UInt64 = 0
    func bumpStamp() { lock.withLock { _stamp += 1 } }
    /// Every call's queue label and QoS, in order (the queue split, F37).
    var queues: [(method: String, label: String, qos: qos_class_t)] { lock.withLock { _queues } }
    private var _queues: [(method: String, label: String, qos: qos_class_t)] = []

    private func recordQueue(_ method: String = #function) {
        let name = String(method.prefix { $0 != "(" })
        let label = String(cString: __dispatch_queue_get_label(nil))
        let qos = qos_class_self()
        lock.withLock { _queues.append((name, label, qos)) }
        record(method)
    }

    func relevanceScope(screenshotDir: String, downloadDirs: [String]) throws -> RelevanceScope {
        recordQueue()
        lock.withLock { _scopes.append((screenshotDir, downloadDirs)) }
        if let relevanceScopeHandler { return try relevanceScopeHandler(screenshotDir, downloadDirs) }
        return RelevanceScope(home: "/Users/me", paths: [], excluded: [])
    }
    func putUsage(batch: [FileUsageRec]) throws {
        recordQueue()
        lock.withLock { _usageBatches.append(batch) }
        try putUsageHandler?(batch)
    }
    func endUsagePass() throws {
        recordQueue()
        lock.withLock { _usagePassesEnded += 1 }
        try endUsagePassHandler?()
    }
    func needsContent(limit: UInt32) throws -> [ContentRequest] {
        recordQueue()
        return try needsContentHandler?(limit) ?? []
    }
    func textHits(text: String) throws -> TextHitsRec {
        recordQueue()
        lock.withLock { _texts.append(text) }
        if let textHitsHandler { return try textHitsHandler(text) }
        return TextHitsRec(validated: [], formatOnly: [], strongTerms: [], weakTerms: [])
    }
    func putContent(key: FileKeyRec, content: ContentRec) throws {
        recordQueue()
        lock.withLock { _contents.append((key, content)) }
        try putContentHandler?(key, content)
    }
    func protectedFiles() throws -> [ProtectedCategory] {
        recordQueue()
        if let reclaimError { throw reclaimError }
        return try protectedFilesHandler?() ?? []
    }
    func protectedPage(category: String, offset: UInt32, limit: UInt32) throws -> [ProtectedItem] {
        recordQueue()
        if let reclaimError { throw reclaimError }
        return try protectedPageHandler?(category, offset, limit) ?? []
    }
    func markNotSensitive(key: ItemKeyRec) throws {
        recordQueue()
        lock.withLock {
            _notSensitive.append(key)
            if !_marked.contains(key) { _marked.append(key) }
        }
        try markNotSensitiveHandler?(key)
    }
    /// The files marked "Not sensitive" now (Settings › Cleanup lists them).
    private var _marked: [ItemKeyRec] = []
    /// Runs after the unmark is recorded (a test throws or bumps the stamp).
    var unmarkNotSensitiveHandler: ((ItemKeyRec) throws -> Void)?
    /// Every `unmarkNotSensitive` key, in order.
    var unmarked: [ItemKeyRec] { lock.withLock { _unmarked } }
    private var _unmarked: [ItemKeyRec] = []
    func unmarkNotSensitive(key: ItemKeyRec) throws {
        recordQueue()
        try unmarkNotSensitiveHandler?(key)
        lock.withLock {
            _unmarked.append(key)
            _marked.removeAll { $0 == key }
        }
    }
    func setLearning(on: Bool) throws {
        recordQueue()
        learning = on
    }
    func learningEnabled() throws -> Bool {
        recordQueue()
        return learning
    }
    func resetLearning() throws {
        recordQueue()
        lock.withLock { _learningResets += 1 }
    }
    func suggestionsStamp() throws -> UInt64 {
        recordQueue()
        return stamp
    }
}

/// Duplicates (stage 3c Task 9): nothing found yet; Task 11 fills these in.
extension FakeEngine {
    func dupesStatus() throws -> DupesStatus {
        DupesStatus(checking: false, percent: 100, unreadable: 0, stamp: 0)
    }
    func duplicates() throws -> DupesPage {
        DupesPage(groups: [], similar: [], totals: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                  status: try dupesStatus(), strategy: .recommended)
    }
    func setDupeStrategy(strategy: DupeStrategyRec) throws {}
    func setKeeper(group: String, node: NodeRef) throws {}
    func keepGroup(group: String) throws {}
    func notNowGroup(group: String) throws {}
    func setDupesMinSize(bytes: UInt64) throws {}
    func planDuplicates(targets: [NodeRef]) throws -> DupePlan {
        DupePlan(trash: TrashPlan(items: [], bytes: 0, reclaimable: 0, onDisk: 0, shared: 0, refused: []),
                 skipped: [])
    }
}

/// Category rules (stage 3c Task 10): none; Task 13 fills these in.
extension FakeEngine {
    func categoryRules() throws -> CategoryRulesPage {
        CategoryRulesPage(rules: [], notice: nil, targets: Data())
    }
    func setCategoryRules(rules: [CategoryRuleRec]) throws -> CategoryRulesPage {
        CategoryRulesPage(rules: rules, notice: nil, targets: Data())
    }
    func previewRule(rule: CategoryRuleRec) throws -> RulePreviewRec {
        RulePreviewRec(bytes: 0, files: 0, from: [])
    }
    func otherReport() throws -> OtherReportRec {
        OtherReportRec(otherBytes: 0, usedBytes: 0, folders: [], extensions: [])
    }
}
