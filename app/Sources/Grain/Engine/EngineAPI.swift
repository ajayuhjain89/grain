import GrainFFI

/// What `refreshFolder` did.
enum RefreshOutcome: Sendable, Equatable {
    /// The folder was read again.
    case refreshed
    /// The index has grown too much since the scan (Rust's
    /// `FfiError::RescanNeeded`): start a full rescan instead.
    case rescanNeeded
}

/// Every method of the Rust `Engine`, as `async throws`: the app calls the
/// engine off the main thread through a conforming client (`EngineClient`),
/// and the tests through an `EngineClient` over `FakeEngine`.
protocol EngineAPI: Sendable {
    /// Load the snapshot as the next generation; `nil` when there is none.
    func loadSnapshot() async throws -> LoadInfo?
    /// The disk as the current generation sees it.
    func disk() async throws -> DiskInfo
    /// Start a scan; its progress and end arrive through `listener`.
    func startScan(req: ScanRequest, listener: ScanListener) async throws -> ScanTask
    /// The scan animation's map for the bytes read so far.
    func liveLayout(categoryBytes: [UInt64], capacity: UInt64, w: Float, h: Float) async throws -> [MapBlock]
    /// The fixed view id of a lens root.
    func rootView(lens: Lens) async throws -> UInt64
    /// Lay out a level in a `w × h` canvas.
    func layout(req: LayoutRequest) async throws -> [MapBlock]
    /// A page of a level as a sorted, filtered list.
    func children(req: ChildrenRequest) async throws -> ChildPage
    /// The same, synchronously: the one call allowed on the main thread, a
    /// page of at most 500 rows of an already sorted, cached list.
    func pageSync(_ req: ChildrenRequest) throws -> ChildPage
    /// The row index of `req.node` in its level's sorted, filtered list;
    /// `nil` when the level doesn't list it (a list fly-to scrolls to it).
    func indexInLevel(req: RowIndexRequest) async throws -> UInt32?
    /// The inspector's detail of a level.
    func inspect(view: UInt64) async throws -> Detail
    /// The inspector's detail of an item.
    func inspectNode(node: NodeRef) async throws -> Detail
    /// Whether the "N more" level `more` holds level `view`.
    func moreContains(more: UInt64, view: UInt64) async throws -> Bool
    /// Whether the "N more" level `more` holds item `node`.
    func moreContainsNode(more: UInt64, node: NodeRef) async throws -> Bool
    /// The levels from the Type root down to the one that lists `node`.
    func pathTo(node: NodeRef) async throws -> [UInt64]
    /// `node`'s real path, from the index (read-only; Reveal in Finder).
    func nodePath(node: NodeRef) async throws -> String
    /// Heap bytes the current generation holds.
    func memoryReport() async throws -> MemoryReport
    /// Search names (and categories) for `query`.
    func search(query: String, limit: UInt32, within: UInt64?) async throws -> SearchResults
    /// The search field opened: a name index behind live changes starts its
    /// rebuild now (the one in place answers meanwhile).
    func prepareSearch() async throws
    /// What trashing `nodes` would do.
    func planTrash(nodes: [NodeRef]) async throws -> TrashPlan
    /// Check `node` on disk right before it is trashed.
    func verifyTarget(node: NodeRef) async throws -> VerifiedTarget
    /// Record items the app moved to the Trash.
    func recordTrashed(items: [TrashedItem]) async throws -> [HistoryEntry]
    /// Every trash in the action log, newest first.
    func history() async throws -> [HistoryEntry]
    /// Record that the trashes `ids` were put back.
    func recordPutBack(ids: [String]) async throws
    /// Read the nearest folder of the index at or above `path` again;
    /// `.rescanNeeded` when only a full rescan will do.
    func refreshFolder(path: String) async throws -> RefreshOutcome
    /// The bytes trashed and not put back, over the whole log.
    func freedSince() async throws -> UInt64

    // MARK: - reclaim (milestone 3a)

    /// Suggestions: rows and the three numbers' totals.
    func suggestions() async throws -> SuggestionsPage
    /// A suggestion's items, evidence and action.
    func suggestionDetail(id: String) async throws -> SuggestionDetail
    /// Junk files, in their three tiers.
    func junkFindings() async throws -> [JunkGroup]
    /// Settings › Cleanup: every rule, load errors and kept items.
    func rules() async throws -> RulesPage
    /// Turn a rule on or off.
    func setRuleEnabled(id: String, on: Bool) async throws
    /// Never suggest this item again.
    func keep(key: ItemKeyRec) async throws
    /// Hide this item for 30 days.
    func notNow(key: ItemKeyRec) async throws
    /// Undo a Keep or a Not now.
    func clearOverride(key: ItemKeyRec) async throws
    /// The bundle paths of the apps running now: they are never unused
    /// apps, and System Data leaves their items out of its targets.
    func setRunningApps(paths: [String]) async throws
    /// The three numbers of `nodes`, each file once.
    func totals(nodes: [NodeRef]) async throws -> TotalsRec
    /// Why overrides.json couldn't be read, once.
    func overridesNotice() async throws -> String?
    /// The exact command for a command rule's ticked items.
    func planCommand(ruleId: String, items: [String]) async throws -> CommandPlan
    /// What a command rule's items take now, by its tool (up to 10 s).
    func measureCommand(ruleId: String) async throws -> UInt64
    /// Write a command run to Cleanup history.
    func recordCommand(rec: CommandRunRec) async throws -> HistoryEntry
    /// System Data's items by group, and the APFS container.
    func systemData() async throws -> SystemDataPage
    /// The macOS volumes, explained.
    func macosItems() async throws -> [SystemDataItem]

    // MARK: - relevance (stage 3b)

    /// The folders pass 1 queries (home's visible folders) and the roots it
    /// leaves out, after telling the engine the screenshot and download
    /// folders. `NotFound` before an index loads.
    func relevanceScope(screenshotDir: String, downloadDirs: [String]) async throws -> RelevanceScope
    /// A batch of pass-1 records (2,000 is good); kept until `endUsagePass`.
    func putUsage(batch: [FileUsageRec]) async throws
    /// The end of a pass 1 that ran: the batches become the feature store
    /// and Suggestions is brought up to date before it returns. Never after
    /// a failed or Spotlight-off query: with no records it empties the store.
    func endUsagePass() async throws
    /// Up to `limit` files pass 2 should read, newest first; applies what
    /// `putContent` sent since the last call first (reload after it).
    func needsContent(limit: UInt32) async throws -> [ContentRequest]
    /// The categories `text` (NFC) hits, in memory; only categories return.
    func textHits(text: String) async throws -> TextHitsRec
    /// What pass 2 read from the file at `key`.
    func putContent(key: FileKeyRec, content: ContentRec) async throws
    /// "Probably important to you": its categories with counts.
    func protectedFiles() async throws -> [ProtectedCategory]
    /// One page (at most 50) of a protected category, by path.
    func protectedPage(category: String, offset: UInt32, limit: UInt32) async throws -> [ProtectedItem]
    /// "Not sensitive" on one protected file; Suggestions is rebuilt in the
    /// background (watch `suggestionsStamp`).
    func markNotSensitive(key: ItemKeyRec) async throws
    /// "Protect again" (and the Undo of "Not sensitive"): takes the mark
    /// off; Suggestions is rebuilt in the background (watch
    /// `suggestionsStamp`).
    func unmarkNotSensitive(key: ItemKeyRec) async throws
    /// "Learn from my choices".
    func setLearning(on: Bool) async throws
    /// Whether "Learn from my choices" is on.
    func learningEnabled() async throws -> Bool
    /// "Reset what Grain learned".
    func resetLearning() async throws
    /// Moves whenever the engine installs a Suggestions page in the
    /// background (no `suggestions()` call asked for it).
    func suggestionsStamp() async throws -> UInt64

    // MARK: - duplicates (stage 3c)

    /// Where the duplicate check is; `stamp` moves whenever the page would
    /// change (reload `duplicates()` then).
    func dupesStatus() async throws -> DupesStatus
    /// The Duplicates page: groups, similar projects and their totals.
    func duplicates() async throws -> DupesPage
    /// Which copy every group keeps (forgets hand-picked keepers).
    func setDupeStrategy(strategy: DupeStrategyRec) async throws
    /// Keep `node` in group `group`, remembered.
    func setKeeper(group: String, node: NodeRef) async throws
    /// Never show group `group` again.
    func keepGroup(group: String) async throws
    /// Hide group `group` for 30 days.
    func notNowGroup(group: String) async throws
    /// "Check duplicates for files over": 1,000,000, 10,000,000 or
    /// 100,000,000 bytes; anything else is refused.
    func setDupesMinSize(bytes: UInt64) async throws
    /// What trashing the ticked copies `targets` would do; groups whose
    /// copies changed since the check are skipped with their reason.
    func planDuplicates(targets: [NodeRef]) async throws -> DupePlan
    /// `verifyTarget` for a duplicate copy, right before it moves: its
    /// group's kept copy is checked on disk again first. A kept copy that
    /// changed throws `FfiError.Invalid` with the reason to show.
    func verifyDuplicate(node: NodeRef) async throws -> VerifiedTarget

    // MARK: - category rules (stage 3c)

    /// Settings › Categories: the user's rules and the allowed targets.
    func categoryRules() async throws -> CategoryRulesPage
    /// Save the whole rule list; the map, sidebar and search follow.
    func setCategoryRules(rules: [CategoryRuleRec]) async throws -> CategoryRulesPage
    /// What `rule` would move. Only the latest call answers: one superseded
    /// by a newer call throws `CancellationError` (dropped, or never run).
    func previewRule(rule: CategoryRuleRec) async throws -> RulePreviewRec
    /// "What's still in Other".
    func otherReport() async throws -> OtherReportRec
    // MARK: - live (milestone 4)

    /// Apply a batch of FSEvents records to the index in place (the same
    /// generation). `NotFound` before anything is loaded.
    func applyChanges(events: [FsChangeRecord], lastEventId: UInt64) async throws -> ChangeSummary
    /// The event id the stream starts from (`sinceWhen`): the snapshot's or
    /// the scan's, or the last one applied; 0 before anything is loaded.
    func liveStartId() async throws -> UInt64
    /// What the app's stream is doing; a NeedsRescan stays until a scan.
    func setLiveState(state: LiveState) async throws
    /// The live state as the engine has it.
    func liveState() async throws -> LiveState
    /// Whether a window shows the index: with none open, live changes don't
    /// warm the lens cache or rebuild the name index (the next window does).
    func setViewing(_ viewing: Bool) async throws
    /// Drop removed nodes as a new generation (only with no window open).
    func compactIfIdle() async throws -> Bool
    /// Save the snapshot now with the latest applied event id.
    func saveNow() async throws
    /// Take a history sample (scan end, daily, quit, launch).
    func recordSample(reason: SampleReason) async throws
    /// Write the activity's buckets to the history file.
    func flushHistory() async throws
    /// "Grain couldn't read its history and started recording again." once,
    /// when the history file couldn't be read; else `nil`.
    func historyNotice() async throws -> String?
    /// The frontmost app and the apps with windows (bundle ids).
    func setFrontmost(frontmost: String?, withWindows: [String]) async throws
    /// Alerts, Storage Health and notification settings.
    func setOverTimeSettings(s: OverTimeSettings) async throws

    // MARK: - over time (milestone 4)

    func growth(range: GrowthRange, by: GrowthBy) async throws -> Growth
    func sinceLastOpen(lastOpen: Int64) async throws -> SinceLastOpen?
    func liveActivity(by: ActivityBy, range: ActivityRange) async throws -> Activity
    func recentAlerts() async throws -> [AlertInfo]
    func health() async throws -> HealthInfo
    func dismissFinding(id: String) async throws
    func restoreFinding(id: String) async throws
    func pendingNotifications(now: Int64, scanning: Bool) async throws -> [NotificationRequest]
}
