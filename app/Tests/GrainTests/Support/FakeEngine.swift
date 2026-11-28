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

    /// What the live calls saw, in order.
    struct LiveLog: Sendable {
        var batches: [(events: [FsChangeRecord], lastEventId: UInt64)] = []
        var states: [LiveState] = []
        var samples: [SampleReason] = []
        var frontmost: [(frontmost: String?, withWindows: [String])] = []
        var saves = 0
        var flushes = 0
        var overTimeSettings: [OverTimeSettings] = []
        var viewing: [Bool] = []
        /// `prepareSearch` calls (not in `calls`: the palette's opening
        /// isn't part of what the search tests script).
        var prepareSearches = 0
    }
    private var _live = LiveLog()
    var live: LiveLog { lock.withLock { _live } }
    /// `liveStartId`'s answer (the snapshot's id).
    var startId: UInt64 {
        get { lock.withLock { _startId } }
        set { lock.withLock { _startId = newValue } }
    }
    private var _startId: UInt64 = 0
    private var _liveState: LiveState = .watching
    private var _historyNotice: String?
    private var _compacts = false
    private var _contentVersion: UInt64 = 0
    /// Without it, a batch bumps the content version, moves the applied id
    /// to `lastEventId`, turns CatchingUp into Watching on a HistoryDone
    /// record (0x10) and reports NeedsRescan on a RootChanged one (0x20).
    var applyChangesHandler: (([FsChangeRecord], UInt64) throws -> ChangeSummary)?

    /// Growth: what `growth(range:by:)` and `sinceLastOpen(lastOpen:)` answer.
    var growthHandler: ((GrowthRange, GrowthBy) throws -> Growth)?
    /// Live activity: what `liveActivity(by:range:)` and `recentAlerts()` answer.
    var activityHandler: ((ActivityBy, ActivityRange) throws -> Activity)?
    var alertsHandler: (() -> [AlertInfo])?
    var sinceHandler: ((Int64) -> SinceLastOpen?)?
    /// Notifications: what `pendingNotifications` answers, and each ask.
    var pendingHandler: ((Int64, Bool) -> [NotificationRequest])?
    var pendingAsked: [(now: Int64, scanning: Bool)] { lock.withLock { _pendingAsked } }
    private var _pendingAsked: [(now: Int64, scanning: Bool)] = []

    /// Storage Health: what `health()` answers, and what was dismissed and
    /// restored (handlers run after the call is logged).
    var healthHandler: (() throws -> HealthInfo)?
    var dismissHandler: ((String) -> Void)?
    var restoreHandler: ((String) -> Void)?
    var dismissed: [String] { lock.withLock { _dismissed } }
    var restored: [String] { lock.withLock { _restored } }
    private var _dismissed: [String] = []
    private var _restored: [String] = []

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

    func prepareSearch() { lock.withLock { _live.prepareSearches += 1 } }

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
        let dupes = dupesPage.totals
        page.duplicates = dupes
        page.combined = TotalsRec(onDisk: page.combined.onDisk + dupes.onDisk,
                                  reclaimable: page.combined.reclaimable + dupes.reclaimable,
                                  shared: page.combined.shared + dupes.shared)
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
    func totals(nodes: [NodeRef]) throws -> TotalsRec {
        try reclaimCall()
        if let totalsHandler { return try totalsHandler(nodes) }
        return reclaim.totals(nodes)
    }
    /// Without it, `totals` sums the reclaim fixture's items.
    var totalsHandler: (([NodeRef]) throws -> TotalsRec)?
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

    // Duplicates and category rules (stage 3c): see the extension below.
    private var _dupes = FakeDupesState()
    fileprivate func dupes<T>(_ body: (inout FakeDupesState) throws -> T) rethrows -> T {
        try lock.withLock { try body(&_dupes) }
    }
    var dupesStatusHandler: (() throws -> DupesStatus)?
    var duplicatesHandler: (() throws -> DupesPage)?
    /// Runs after the keeper is recorded and applied.
    var setKeeperHandler: ((_ group: String, _ node: NodeRef) throws -> Void)?
    var planDuplicatesHandler: (([NodeRef]) throws -> DupePlan)?
    /// Without it, `verifyDuplicate` answers as `verifyTarget` does.
    var verifyDuplicateHandler: ((NodeRef) throws -> VerifiedTarget)?
    /// Runs before the rules are saved; a throw refuses them (nothing saved).
    var setCategoryRulesHandler: (([CategoryRuleRec]) throws -> Void)?
    var previewRuleHandler: ((CategoryRuleRec) throws -> RulePreviewRec)?
    /// Runs in `previewRule` after it is recorded, off the main thread: a
    /// test holds a preview back with it (always with a deadline).
    var beforePreview: (@Sendable (CategoryRuleRec) -> Void)?
    var otherReportHandler: (() throws -> OtherReportRec)?
    /// Thrown by every duplicates and category method while set.
    var dupesError: FfiError?
    /// `CategoryRulesPage.targets` (the categories a rule may move files
    /// into); the fake allows 1–16.
    var categoryTargets = Data((1...16).map { UInt8($0) })
    /// `CategoryRulesPage.notice` (a broken rules file set aside).
    var categoryNotice: String?
}

// MARK: - duplicates (stage 3c)
//
// Without a handler the duplicates calls work over `dupesPage` (empty by
// default): a strategy, keeper, Keep or Not now changes it and moves the
// stamp, as the engine's re-arrange would. `suggestions()` reports the
// page's totals as `duplicates` and adds them into `combined`. Every call
// is recorded with its queue, and `dupesError` makes each one throw.

/// The fake's duplicates and category state, behind `FakeEngine.lock`.
struct FakeDupesState {
    var page = DupesPage(groups: [], similar: [], totals: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                         status: DupesStatus(checking: false, percent: 100, unreadable: 0, stamp: 0),
                         strategy: .recommended)
    var strategies: [DupeStrategyRec] = []
    var keepers: [(group: String, node: NodeRef)] = []
    var keptGroups: [String] = []
    var notNowGroups: [String] = []
    var minSizes: [UInt64] = []
    var plannedTargets: [[NodeRef]] = []
    var rules: [CategoryRuleRec] = []
    var savedRules: [[CategoryRuleRec]] = []
    var previews: [CategoryRuleRec] = []
    var nextRuleId = 0
}

extension FakeEngine {
    /// What `duplicates()` answers (its `status` is `dupesStatus()`'s).
    var dupesPage: DupesPage {
        get { dupes { $0.page } }
        set { dupes { $0.page = newValue } }
    }
    /// Moves the duplicates stamp, as a finished re-check would.
    func bumpDupesStamp() { dupes { $0.page.status.stamp += 1 } }
    /// Every `setDupeStrategy`, `setKeeper`, `keepGroup`, `notNowGroup`,
    /// `setDupesMinSize` and `planDuplicates` call, in order.
    var strategies: [DupeStrategyRec] { dupes { $0.strategies } }
    var keepers: [(group: String, node: NodeRef)] { dupes { $0.keepers } }
    var keptGroups: [String] { dupes { $0.keptGroups } }
    var notNowGroups: [String] { dupes { $0.notNowGroups } }
    var minSizes: [UInt64] { dupes { $0.minSizes } }
    var plannedTargets: [[NodeRef]] { dupes { $0.plannedTargets } }

    private func dupesCall(_ method: String = #function) throws {
        recordQueue(method)
        if let dupesError { throw dupesError }
    }

    func dupesStatus() throws -> DupesStatus {
        try dupesCall()
        if let dupesStatusHandler { return try dupesStatusHandler() }
        return dupesPage.status
    }
    func duplicates() throws -> DupesPage {
        try dupesCall()
        if let duplicatesHandler { return try duplicatesHandler() }
        return dupesPage
    }
    func setDupeStrategy(strategy: DupeStrategyRec) throws {
        try dupesCall()
        dupes {
            $0.strategies.append(strategy)
            $0.page.strategy = strategy
            $0.page.status.stamp += 1
        }
    }
    func setKeeper(group: String, node: NodeRef) throws {
        try dupesCall()
        dupes { s in
            s.keepers.append((group, node))
            guard let g = s.page.groups.firstIndex(where: { $0.key == group }),
                  s.page.groups[g].copies.contains(where: { $0.node == node }) else {
                return
            }
            for c in s.page.groups[g].copies.indices {
                let keeps = s.page.groups[g].copies[c].node == node
                s.page.groups[g].copies[c].keeps = keeps
                // Only the keeper can't be removed (the fake has no
                // protected copies).
                s.page.groups[g].copies[c].canRemove = !keeps
                s.page.groups[g].copies[c].ticked = !keeps && s.page.groups[g].personal == .clear
            }
            s.page.status.stamp += 1
        }
        try setKeeperHandler?(group, node)
    }
    func keepGroup(group: String) throws {
        try dupesCall()
        dupes {
            $0.keptGroups.append(group)
            $0.page.groups.removeAll { $0.key == group }
            $0.page.status.stamp += 1
        }
    }
    func notNowGroup(group: String) throws {
        try dupesCall()
        dupes {
            $0.notNowGroups.append(group)
            $0.page.groups.removeAll { $0.key == group }
            $0.page.status.stamp += 1
        }
    }
    func setDupesMinSize(bytes: UInt64) throws {
        try dupesCall()
        guard [1_000_000, 10_000_000, 100_000_000].contains(bytes) else {
            throw FfiError.Invalid(message: "minimum size \(bytes)")
        }
        dupes { $0.minSizes.append(bytes) }
    }
    func planDuplicates(targets: [NodeRef]) throws -> DupePlan {
        try dupesCall()
        dupes { $0.plannedTargets.append(targets) }
        if let planDuplicatesHandler { return try planDuplicatesHandler(targets) }
        return DupePlan(trash: TrashPlan(items: [], bytes: 0, reclaimable: 0, onDisk: 0, shared: 0, refused: []),
                        skipped: [])
    }

    func verifyDuplicate(node: NodeRef) throws -> VerifiedTarget {
        record()
        if let verifyDuplicateHandler { return try verifyDuplicateHandler(node) }
        guard let verifyTargetHandler else { throw unscripted() }
        return try verifyTargetHandler(node)
    }

    // MARK: - category rules (stage 3c)
    //
    // Without a handler: the saved rules are kept and returned (an empty id
    // gets `rule-N`), a preview moves nothing and Other is empty.

    /// Every `setCategoryRules` list and `previewRule` rule, in order.
    var savedRules: [[CategoryRuleRec]] { dupes { $0.savedRules } }
    var previews: [CategoryRuleRec] { dupes { $0.previews } }

    func categoryRules() throws -> CategoryRulesPage {
        try dupesCall()
        return CategoryRulesPage(rules: dupes { $0.rules }, notice: categoryNotice, targets: categoryTargets)
    }
    func setCategoryRules(rules: [CategoryRuleRec]) throws -> CategoryRulesPage {
        try dupesCall()
        if let setCategoryRulesHandler { try setCategoryRulesHandler(rules) }
        let saved = dupes { s -> [CategoryRuleRec] in
            s.savedRules.append(rules)
            s.rules = rules.map { r in
                var r = r
                if r.id.isEmpty {
                    s.nextRuleId += 1
                    r.id = "rule-\(s.nextRuleId)"
                }
                return r
            }
            return s.rules
        }
        return CategoryRulesPage(rules: saved, notice: categoryNotice, targets: categoryTargets)
    }
    func previewRule(rule: CategoryRuleRec) throws -> RulePreviewRec {
        try dupesCall()
        dupes { $0.previews.append(rule) }
        beforePreview?(rule)
        if let previewRuleHandler { return try previewRuleHandler(rule) }
        return RulePreviewRec(bytes: 0, files: 0, from: [])
    }
    func otherReport() throws -> OtherReportRec {
        try dupesCall()
        if let otherReportHandler { return try otherReportHandler() }
        return OtherReportRec(otherBytes: 0, usedBytes: 0, folders: [], extensions: [])
    }
    // MARK: - live (milestone 4)

    func applyChanges(events: [FsChangeRecord], lastEventId: UInt64) throws -> ChangeSummary {
        record()
        lock.withLock { _live.batches.append((events, lastEventId)) }
        if let applyChangesHandler { return try applyChangesHandler(events, lastEventId) }
        return lock.withLock {
            let flags = events.reduce(0) { $0 | $1.flags }
            if flags & 0x20 != 0 {
                _liveState = .needsRescan(reason: "The change history can't be trusted")
            } else if flags & 0x10 != 0, _liveState == .catchingUp {
                _liveState = .watching
            }
            if case .needsRescan = _liveState {} else {
                _contentVersion += 1
                _startId = max(_startId, lastEventId)
            }
            return ChangeSummary(contentVersion: _contentVersion, appliedEventId: _startId, grew: 0,
                                 state: _liveState)
        }
    }
    func liveStartId() -> UInt64 { record(); return startId }
    func setViewing(viewing: Bool) { record(); lock.withLock { _live.viewing.append(viewing) } }
    func setLiveState(state: LiveState) {
        record()
        lock.withLock {
            _live.states.append(state)
            if case .needsRescan = _liveState, !(state.isNeedsRescan) { return }
            _liveState = state
        }
    }
    func liveState() -> LiveState { record(); return lock.withLock { _liveState } }
    /// A scan installed a new index: NeedsRescan clears, as the engine does.
    func clearNeedsRescan() { lock.withLock { _liveState = .watching } }
    /// What `compactIfIdle` answers (false: nothing to compact).
    var compacts: Bool {
        get { lock.withLock { _compacts } }
        set { lock.withLock { _compacts = newValue } }
    }
    func compactIfIdle() throws -> Bool {
        record()
        return lock.withLock {
            // A new generation: its content versions start again.
            if _compacts { _contentVersion = 0 }
            return _compacts
        }
    }
    func saveNow() throws { record(); lock.withLock { _live.saves += 1 } }
    func recordSample(reason: SampleReason) throws { record(); lock.withLock { _live.samples.append(reason) } }
    func flushHistory() { record(); lock.withLock { _live.flushes += 1 } }
    /// What `historyNotice` returns, once.
    var historyNoticeText: String? {
        get { lock.withLock { _historyNotice } }
        set { lock.withLock { _historyNotice = newValue } }
    }
    func historyNotice() -> String? {
        record()
        return lock.withLock {
            defer { _historyNotice = nil }
            return _historyNotice
        }
    }
    func setFrontmost(frontmost: String?, withWindows: [String]) {
        record()
        lock.withLock { _live.frontmost.append((frontmost, withWindows)) }
    }
    func setOverTimeSettings(s: OverTimeSettings) {
        record()
        lock.withLock { _live.overTimeSettings.append(s) }
    }

    // MARK: - over time (milestone 4): unscripted until their screens.

    func growth(range: GrowthRange, by: GrowthBy) throws -> Growth {
        record()
        guard let growthHandler else { throw unscripted() }
        return try growthHandler(range, by)
    }
    func sinceLastOpen(lastOpen: Int64) -> SinceLastOpen? {
        record()
        return sinceHandler?(lastOpen)
    }
    func liveActivity(by: ActivityBy, range: ActivityRange) throws -> Activity {
        record()
        guard let activityHandler else { throw unscripted() }
        return try activityHandler(by, range)
    }
    func recentAlerts() -> [AlertInfo] { record(); return alertsHandler?() ?? [] }
    func health() throws -> HealthInfo {
        record()
        guard let healthHandler else { throw unscripted() }
        return try healthHandler()
    }
    func dismissFinding(id: String) {
        record()
        lock.withLock { _dismissed.append(id) }
        dismissHandler?(id)
    }
    func restoreFinding(id: String) {
        record()
        lock.withLock { _restored.append(id) }
        restoreHandler?(id)
    }
    func pendingNotifications(now: Int64, scanning: Bool) -> [NotificationRequest] {
        record()
        lock.withLock { _pendingAsked.append((now, scanning)) }
        return pendingHandler?(now, scanning) ?? []
    }
}

extension LiveState {
    var isNeedsRescan: Bool {
        if case .needsRescan = self { return true }
        return false
    }
}
