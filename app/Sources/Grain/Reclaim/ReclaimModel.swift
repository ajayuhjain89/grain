import Foundation
import Observation
@preconcurrency import GrainFFI

/// An open suggestion (spec §5.2, detail option A): its items, which are
/// ticked, what the ticked items free, and the running apps that own any.
struct DetailState: Equatable {
    var detail: SuggestionDetail
    /// Ticked items. Items that need an administrator are never in it; an
    /// all-or-nothing rule's items are all in it and can't be unticked.
    var ticked: Set<ItemKeyRec>
    /// What the ticked items free: `Engine.totals` over their nodes (each
    /// file once) plus what the tool says a command item takes. Zero at
    /// once when nothing is ticked.
    var frees: TotalsRec
    /// Names of running apps that own ticked items, sorted: "<App> is
    /// open. Quit it first."
    var openApps: [String]

    /// The action button is enabled: something is ticked and no app that
    /// owns a ticked item is open.
    var canAct: Bool { !ticked.isEmpty && openApps.isEmpty }

    /// Whether `item` shows a tick box that works: not for an item that
    /// needs an administrator, not for an all-or-nothing command's items.
    func isTickable(_ item: DetailItem) -> Bool {
        !item.needsAdmin && !detail.allOrNothing
    }

    /// The ticked items, in the detail's order.
    var tickedItems: [DetailItem] { detail.items.filter { ticked.contains($0.key) } }
}

/// "Probably important to you" opened in place from Suggestions (spec
/// §6.5): the files Grain would have suggested but kept out because they
/// look personal, by category, 50 at a time per category.
struct ProtectedState: Equatable {
    struct Category: Equatable, Identifiable {
        /// The engine's stable id (`identity`, `financial`, …).
        var id: String
        /// Every file of the category, loaded or not.
        var count: Int
        /// The files read so far, in the engine's order.
        var items: [ProtectedItem]
        /// "Show more" is reading the next page.
        var loadingMore = false

        /// Files not read yet: "Show more" reads the next 50.
        var hasMore: Bool { items.count < count }
    }

    var categories: [Category] = []
    /// The categories have been read once (before that: placeholders).
    var loaded = false

    /// Every file shown, in the page's order (Quick Look browses these).
    var items: [ProtectedItem] { categories.flatMap(\.items) }
    /// Every file kept out, loaded or not.
    var total: Int { categories.reduce(0) { $0 + $1.count } }
}

/// What "Clean N safe items" trashes: the safe rows' items that can be
/// moved to the Trash now. It leaves out items that need an administrator,
/// items of open apps (`openApps` names them) and command items (they run
/// through the command sheet, not the Trash).
struct SafeClean: Equatable {
    var nodes: [NodeRef]
    var frees: TotalsRec
    /// Names of the open apps whose items were left out, sorted.
    var openApps: [String]
    /// How many items were left out because their app is open.
    var openAppItems = 0
    /// How many items were left out because they need an administrator.
    var needsAdminItems = 0
    /// The safe rules' "Stays" lines, once each, in the rows' order.
    var stays: [String] = []
    var count: Int { nodes.count }

    /// "Clean 6 safe items · 41 GB"
    func title(binary: Bool = false) -> String {
        let what = count == 1 ? "1 safe item" : "\(count) safe items"
        return "Clean \(what) · \(ByteFormat.string(frees.reclaimable, binary: binary))"
    }

    /// What was left out and why, for the confirmation: "Left out: 1 item
    /// of Slack, which is open · 1 item that needs an administrator".
    var leftOutLine: String? {
        var parts: [String] = []
        if openAppItems > 0 {
            let items = openAppItems == 1 ? "1 item" : "\(openAppItems) items"
            let apps = Self.list(openApps)
            parts.append("\(items) of \(apps), which \(openApps.count == 1 ? "is" : "are") open")
        }
        if needsAdminItems > 0 {
            parts.append(needsAdminItems == 1 ? "1 item that needs an administrator"
                : "\(needsAdminItems) items that need an administrator")
        }
        return parts.isEmpty ? nil : "Left out: " + parts.joined(separator: "; ")
    }

    /// "Slack", "Slack and Spotify", "Chrome, Slack and Spotify".
    static func list(_ names: [String]) -> String {
        guard names.count > 1 else { return names.first ?? "" }
        return names.dropLast().joined(separator: ", ") + " and " + names[names.count - 1]
    }
}

/// A suggestion another surface asked Suggestions to open (the menu bar's
/// Clean and Review): `act` goes on to the confirmation of its trash, as
/// "Move to Trash" on a safe row does. Never trashes by itself.
struct SuggestionOpenRequest: Equatable {
    let id = UUID()
    let row: SuggestionRow
    let act: Bool

    static func == (a: Self, b: Self) -> Bool { a.id == b.id }
}

/// Where a reclaim list is: before its first page (`loading`, placeholder
/// rows), unreadable with nothing to show (`failed`), read and empty
/// (`empty`), or with rows (`ready`). A reload never goes back to
/// `loading`: the last page stays until the new one replaces it.
enum ListState: Equatable { case loading, failed, empty, ready }

/// Suggestions, Junk files, System Data and macOS, over the engine
/// (spec §5): what the sidebar's "Free up space" and "Your Mac" sections
/// and their screens show. It reads everything again whenever the index
/// changes (`AppModel.reclaimVersion`: a scan, a trash, a Put back, and
/// live changes at most every two minutes), once
/// `start()` has been called: the app calls it at launch, so the pages are
/// read as soon as an index loads, before any of the screens opens. While
/// a reload runs, every page shows the last one it had (stale while it
/// revalidates); each is replaced only when its new one arrives.
@MainActor
@Observable
final class ReclaimModel {
    private(set) var page: SuggestionsPage?
    private(set) var junk: [JunkGroup] = []
    /// Junk files has been read once.
    private(set) var junkLoaded = false
    private(set) var systemData: SystemDataPage?
    private(set) var macos: [SystemDataItem] = []
    /// The open suggestion, if any.
    private(set) var detail: DetailState?
    /// "Probably important to you", while it is open in place (ruling
    /// F43). Never open together with `detail`.
    private(set) var protected: ProtectedState?
    /// The file "Not sensitive" was pressed on, while its confirmation
    /// asks (final review I5): nothing is changed until it is answered.
    private(set) var askingNotSensitive: ProtectedItem?
    /// What "Clean N safe items" moves now, read again after every reload.
    private(set) var safe: SafeClean?
    /// Why Suggestions couldn't be read, shown inline.
    private(set) var error: String?
    /// A suggestion to open once Suggestions shows (`takeOpenRequest`).
    private(set) var openRequest: SuggestionOpenRequest?

    @ObservationIgnored let app: AppModel
    @ObservationIgnored private let runningApps: any RunningApps
    @ObservationIgnored private let debounce: Duration
    @ObservationIgnored private var reloads = 0
    @ObservationIgnored private var opening: String?
    @ObservationIgnored private var freesTask: Task<Void, Never>?
    @ObservationIgnored private var appsTask: Task<Void, Never>?
    /// Waits for the engine's background rebuild (after "Not sensitive").
    @ObservationIgnored private var rebuildTask: Task<Void, Never>?
    /// The page stamp the last `refreshing` page was followed from.
    @ObservationIgnored private var followed: UInt64?
    @ObservationIgnored private let stampPoll: Duration
    @ObservationIgnored private let rebuildDeadline: Duration
    @ObservationIgnored private var watching = false
    /// The running apps' paths the engine last heard, sorted.
    @ObservationIgnored private var sentApps: [String]?

    init(app: AppModel, runningApps: any RunningApps = SystemRunningApps(), debounce: Duration = .milliseconds(50),
         stampPoll: Duration = .milliseconds(50), rebuildDeadline: Duration = .seconds(10)) {
        self.app = app
        self.runningApps = runningApps
        self.debounce = debounce
        self.stampPoll = stampPoll
        self.rebuildDeadline = rebuildDeadline
        // Made now, so a launch or quit right after init isn't missed.
        let changes = runningApps.changes()
        appsTask = Task { [weak self] in
            for await _ in changes {
                guard let self else { return }
                self.appsChanged()
            }
        }
    }

    isolated deinit {
        appsTask?.cancel()
        freesTask?.cancel()
        rebuildTask?.cancel()
    }

    private var engine: (any EngineAPI)? { app.engine }

    // MARK: - the list

    /// Ask Suggestions to open `row` when it next shows, and with `act` to
    /// ask to move it to the Trash (the confirmation decides).
    func requestOpen(_ row: SuggestionRow, act: Bool) {
        openRequest = SuggestionOpenRequest(row: row, act: act)
    }

    /// The pending request, taken once.
    func takeOpenRequest() -> SuggestionOpenRequest? {
        defer { openRequest = nil }
        return openRequest
    }

    /// The rows that free something, in the engine's order, without the
    /// "Couldn't tell" ones.
    var rows: [SuggestionRow] { page?.rows.filter { $0.reclaimable > 0 && !$0.couldntTell } ?? [] }

    /// Apps Spotlight has no date for: Grain couldn't tell whether they are
    /// used. Their own line below the rows; never ticked, never in "Clean
    /// N safe items" or a total.
    var couldntTellRows: [SuggestionRow] { page?.rows.filter { $0.reclaimable > 0 && $0.couldntTell } ?? [] }

    /// Suggestions: placeholders until the first page, then its rows (or
    /// the empty state); the last page stays through every reload.
    var suggestionsState: ListState {
        guard page != nil else { return error == nil ? .loading : .failed }
        return rows.isEmpty ? .empty : .ready
    }

    /// Junk files: placeholders until it is read once.
    var junkState: ListState {
        guard junkLoaded else { return .loading }
        return junk.contains { !$0.rules.isEmpty } ? .ready : .empty
    }

    /// System Data: placeholders until it is measured once.
    var systemState: ListState {
        guard let systemData else { return .loading }
        return systemData.items.isEmpty ? .empty : .ready
    }

    /// Rows whose every item needs an administrator ("Slim GarageBand" at
    /// Zero KB): left out of `rows`, for a quiet note of their own.
    var adminOnlyRows: [SuggestionRow] { page?.rows.filter { $0.reclaimable == 0 && !$0.couldntTell } ?? [] }

    /// Read everything again whenever the index or the rules change
    /// (Settings › Cleanup), and now when an index is loaded.
    func start() {
        guard !watching else { return }
        watching = true
        watchContent()
        if app.hasIndex { Task { await reload() } }
    }

    private func watchContent() {
        withObservationTracking {
            // Not every live batch: `reclaimVersion` follows those at
            // most every two minutes (final review 1).
            _ = app.reclaimVersion
            _ = app.rulesVersion
        } onChange: { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.watchContent()
                if self.app.hasIndex { await self.reload() }
            }
        }
    }

    /// Suggestions, Junk files, System Data and macOS again, then the open
    /// detail. A reload that a newer one overtook drops its results.
    func reload() async {
        // The demo disk's screens are seeded (`DemoDisk`): nothing reads over them.
        if app.launchArgs.demo { return }
        guard let engine else { return }
        reloads += 1
        let mine = reloads
        func current() -> Bool { mine == reloads }
        await sendRunningApps()
        do {
            let fresh = try await engine.suggestions()
            guard current() else { return }
            page = fresh
            error = nil
            if fresh.refreshing { follow(fresh.stamp) }
        } catch {
            guard current() else { return }
            self.error = "Suggestions couldn't be read."
            report("couldn't read suggestions", error)
        }
        if let groups = try? await engine.junkFindings() {
            guard current() else { return }
            junk = groups
            junkLoaded = true
        }
        let system = try? await engine.systemData()
        guard current() else { return }
        if let system { systemData = system }
        if let items = try? await engine.macosItems() {
            guard current() else { return }
            macos = items
        }
        if page != nil {
            let fresh = await safeClean()
            guard current() else { return }
            safe = fresh
        }
        if let id = detail?.detail.row.id { await refreshDetail(id) }
        if protected != nil { await refreshProtected() }
    }

    // MARK: - the detail

    /// Open suggestion `id` with the items the engine ticks by default
    /// ticked (`DetailItem.tickedByDefault`).
    func open(_ id: String) async {
        guard let engine else { return }
        opening = id
        do {
            let fetched = try await engine.suggestionDetail(id: id)
            let ticked = Set(fetched.items.filter { DetailState.startsTicked($0, in: fetched) }.map(\.key))
            let frees = await Self.frees(of: fetched.items.filter { ticked.contains($0.key) }, engine: engine)
            guard opening == id else { return }
            freesTask?.cancel()
            protected = nil
            detail = DetailState(detail: fetched, ticked: ticked, frees: frees,
                                 openApps: openApps(fetched.items.filter { ticked.contains($0.key) }))
            // The engine installed a newer page than the list shows: read
            // it, so the row says what its detail lists (hand check
            // 2026-11-15: "These 6", 2 MB, over a detail of 108 files).
            if let shown = page?.rows.first(where: { $0.id == id }), shown != fetched.row {
                await reload()
            }
        } catch {
            guard opening == id else { return }
            report("couldn't open suggestion \(id)", error)
            app.toasts.info("Couldn't open this suggestion. It may have changed since the scan.")
        }
    }

    /// Back to the list.
    func close() {
        opening = nil
        freesTask?.cancel()
        detail = nil
    }

    /// Tick or untick `key`. "Frees" follows 50 ms after the last change
    /// (at once when nothing is left ticked).
    func toggle(_ key: ItemKeyRec) {
        guard var d = detail, let item = d.detail.items.first(where: { $0.key == key }), d.isTickable(item) else {
            return
        }
        if d.ticked.contains(key) { d.ticked.remove(key) } else { d.ticked.insert(key) }
        d.openApps = openApps(d.tickedItems)
        if d.ticked.isEmpty {
            freesTask?.cancel()
            d.frees = TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)
        }
        detail = d
        if !d.ticked.isEmpty { scheduleFrees() }
    }

    /// The header tick box: tick every tickable item (`on`), or none.
    func tickAll(_ on: Bool) {
        guard var d = detail, !d.detail.allOrNothing else { return }
        d.ticked = on ? Set(d.detail.items.filter(d.isTickable).map(\.key)) : []
        d.openApps = openApps(d.tickedItems)
        if d.ticked.isEmpty {
            freesTask?.cancel()
            d.frees = TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)
        }
        detail = d
        if !d.ticked.isEmpty { scheduleFrees() }
    }

    private func scheduleFrees() {
        freesTask?.cancel()
        guard let engine, let d = detail else { return }
        let id = d.detail.row.id
        let ticked = d.ticked
        let items = d.tickedItems
        let wait = debounce
        freesTask = Task { [weak self] in
            try? await Task.sleep(for: wait)
            guard !Task.isCancelled else { return }
            let frees = await Self.frees(of: items, engine: engine)
            guard !Task.isCancelled, let self, self.detail?.detail.row.id == id, self.detail?.ticked == ticked else {
                return
            }
            self.detail?.frees = frees
        }
    }

    /// The open detail again (after a reload): items Grain still lists keep
    /// their tick, new ones take their default; gone entirely, the detail
    /// closes.
    private func refreshDetail(_ id: String) async {
        guard let engine else { return }
        do {
            let fetched = try await engine.suggestionDetail(id: id)
            guard let old = detail, old.detail.row.id == id else { return }
            let known = Set(old.detail.items.map(\.key))
            let ticked = Set(fetched.items.filter { item in
                guard known.contains(item.key), !fetched.allOrNothing else {
                    return DetailState.startsTicked(item, in: fetched)
                }
                return old.ticked.contains(item.key) && !item.needsAdmin
            }.map(\.key))
            let chosen = fetched.items.filter { ticked.contains($0.key) }
            let frees = await Self.frees(of: chosen, engine: engine)
            guard detail?.detail.row.id == id else { return }
            freesTask?.cancel()
            detail = DetailState(detail: fetched, ticked: ticked, frees: frees, openApps: openApps(chosen))
        } catch FfiError.NotFound {
            if detail?.detail.row.id == id { close() }
        } catch {
            report("couldn't read suggestion \(id) again", error)
        }
    }

    // MARK: - Keep and Not now

    /// Never suggest `key` again; the toast offers Undo.
    func keep(_ key: ItemKeyRec) async {
        await override(key, keep: true)
    }

    /// Hide `key` for 30 days; the toast offers Undo.
    func notNow(_ key: ItemKeyRec) async {
        await override(key, keep: false)
    }

    private func override(_ key: ItemKeyRec, keep: Bool) async {
        guard let engine else { return }
        let name = itemName(key)
        do {
            if keep { try await engine.keep(key: key) } else { try await engine.notNow(key: key) }
        } catch {
            report(keep ? "couldn't keep \(key.path)" : "couldn't hide \(key.path)", error)
            app.toasts.info("Couldn't change \(name). Nothing was changed.")
            return
        }
        // Out of the open detail at once; the reload settles every total.
        if var d = detail, d.detail.items.contains(where: { $0.key == key }) {
            d.detail.items.removeAll { $0.key == key }
            d.ticked.remove(key)
            d.openApps = openApps(d.tickedItems)
            detail = d
        }
        let text = keep ? "Kept \(name) · Grain won't suggest it again" : "Hidden \(name) for 30 days"
        app.toasts.show(Toast(text, kind: keep ? .check : .exclude, undo: { [weak self] in
            Task { await self?.clearOverride(key) }
        }))
        await reload()
    }

    /// Undo a Keep or a Not now.
    func clearOverride(_ key: ItemKeyRec) async {
        guard let engine else { return }
        do {
            try await engine.clearOverride(key: key)
        } catch {
            report("couldn't undo the override of \(key.path)", error)
            app.toasts.info("Couldn't undo. Settings › Cleanup lists kept items.")
            return
        }
        await reload()
    }

    // MARK: - Smart suggestions (stage 3b)

    /// Files per category per page (spec §6.5).
    static let protectedPageSize: UInt32 = 50

    /// Open "Probably important to you" in place: at once, with
    /// placeholders until the categories and their first 50 files arrive.
    func openProtected() async {
        opening = nil
        freesTask?.cancel()
        detail = nil
        protected = ProtectedState()
        await refreshProtected()
    }

    /// Back to the list.
    func closeProtected() {
        protected = nil
        askingNotSensitive = nil
    }

    /// The categories again, each with as many files as were shown (at
    /// least its first page). A read that fails keeps what showed.
    private func refreshProtected() async {
        guard let engine, let old = protected else { return }
        do {
            let fresh = try await engine.protectedFiles()
            var categories: [ProtectedState.Category] = []
            for c in fresh {
                let shown = old.categories.first { $0.id == c.category }?.items.count ?? 0
                let want = max(Int(Self.protectedPageSize), shown)
                var items: [ProtectedItem] = []
                while items.count < min(want, Int(c.count)) {
                    let page = try await engine.protectedPage(category: c.category, offset: UInt32(items.count),
                                                              limit: Self.protectedPageSize)
                    if page.isEmpty { break }
                    items += page
                }
                categories.append(ProtectedState.Category(id: c.category, count: Int(c.count), items: items))
            }
            guard protected != nil else { return }
            protected = ProtectedState(categories: categories, loaded: true)
        } catch {
            report("couldn't read the protected list", error)
            guard protected != nil else { return }
            protected?.loaded = true
        }
    }

    /// "Show more": the category's next 50 files.
    func moreProtected(_ category: String) async {
        guard let engine, let i = protected?.categories.firstIndex(where: { $0.id == category }),
              let c = protected?.categories[i], c.hasMore, !c.loadingMore else { return }
        protected?.categories[i].loadingMore = true
        let page = try? await engine.protectedPage(category: category, offset: UInt32(c.items.count),
                                                   limit: Self.protectedPageSize)
        guard let j = protected?.categories.firstIndex(where: { $0.id == category }) else { return }
        protected?.categories[j].loadingMore = false
        guard let page else {
            app.toasts.info("Couldn't read more files. Try again in a moment.")
            return
        }
        let known = Set(protected?.categories[j].items.map(\.key) ?? [])
        protected?.categories[j].items += page.filter { !known.contains($0.key) }
        // The engine has fewer than it said: the count follows.
        if page.count < Int(Self.protectedPageSize), let n = protected?.categories[j].items.count {
            protected?.categories[j].count = n
        }
    }

    /// "Not sensitive" pressed: the confirmation asks first (final review
    /// I5), since this is the one way a file that looks personal can be
    /// suggested.
    func askNotSensitive(_ item: ProtectedItem) {
        askingNotSensitive = item
    }

    /// The confirmation's Cancel (or Esc): nothing changes.
    func cancelNotSensitive() {
        askingNotSensitive = nil
    }

    /// The confirmation's "Not sensitive": the mark is applied.
    func confirmNotSensitive() async {
        guard let item = askingNotSensitive else { return }
        askingNotSensitive = nil
        await notSensitive(item)
    }

    /// "Not sensitive" on a file of the list: out of the list at once,
    /// and Suggestions follows once the engine has rebuilt. The toast's
    /// Undo protects it again (`protectAgain`).
    func notSensitive(_ item: ProtectedItem) async {
        guard await markNotSensitive(item.key) else { return }
        if var p = protected {
            for i in p.categories.indices where p.categories[i].items.contains(where: { $0.key == item.key }) {
                p.categories[i].items.removeAll { $0.key == item.key }
                p.categories[i].count = max(p.categories[i].count - 1, p.categories[i].items.count)
            }
            p.categories.removeAll { $0.count == 0 }
            protected = p
        }
        app.toasts.show(Toast("\(item.name) is no longer kept out · Grain may suggest it if you stop using it",
                              kind: .check, undo: { [weak self] in
                                  Task { await self?.protectAgain(item.key) }
                              }))
    }

    /// Undo of "Not sensitive" (and Settings › Cleanup's "Protect again"):
    /// the file is kept out again. The engine rebuilds in the background;
    /// Suggestions and the open list are read again once it is in. False
    /// when nothing was changed.
    @discardableResult
    func protectAgain(_ key: ItemKeyRec) async -> Bool {
        guard let engine else { return false }
        let before = try? await engine.suggestionsStamp()
        do {
            try await engine.unmarkNotSensitive(key: key)
        } catch {
            report("couldn't protect \(key.path) again", error)
            app.toasts.info("Couldn't protect \(itemName(key)) again. Settings › Cleanup lists it.")
            return false
        }
        watchRebuild(since: before)
        return true
    }

    /// "Not sensitive" on a file of "Probably important to you" (ruling
    /// F22): it leaves that list at once, and the engine rebuilds
    /// Suggestions in the background; the page is read again when that
    /// rebuild is in (`watchRebuild`). False when nothing was changed.
    @discardableResult
    func markNotSensitive(_ key: ItemKeyRec) async -> Bool {
        guard let engine else { return false }
        // Read before the mark, so a rebuild that finishes at once is seen.
        let before = try? await engine.suggestionsStamp()
        do {
            try await engine.markNotSensitive(key: key)
        } catch {
            report("couldn't mark \(key.path) not sensitive", error)
            app.toasts.info("Couldn't change \(itemName(key)). Nothing was changed.")
            return false
        }
        watchRebuild(since: before)
        return true
    }

    /// Reload once the engine installs a page in the background, that is
    /// once `suggestionsStamp` moves past `stamp` (read before the call that
    /// started the rebuild): no timed guess. The stamp is a quick read on
    /// the interactive queue, asked every `stampPoll`; after
    /// `rebuildDeadline` the page is read once anyway. A newer watch
    /// replaces this one. Nothing here runs on, or holds up, the main
    /// thread's drawing: the waits are suspensions.
    func watchRebuild(since stamp: UInt64?) {
        rebuildTask?.cancel()
        guard let engine else { return }
        let poll = stampPoll
        let deadline = ContinuousClock.now + rebuildDeadline
        rebuildTask = Task { [weak self] in
            if let stamp {
                while ContinuousClock.now < deadline {
                    try? await Task.sleep(for: poll)
                    guard !Task.isCancelled else { return }
                    if let now = try? await engine.suggestionsStamp(), now != stamp { break }
                }
            }
            guard !Task.isCancelled, let self else { return }
            await self.reload()
        }
    }

    /// A page the engine built over an out-of-date smart layer
    /// (`SuggestionsPage.refreshing`): read Suggestions again once the
    /// newer page is in. Once per stamp, so a refresh that never lands
    /// costs one read after `rebuildDeadline`, not a loop.
    private func follow(_ stamp: UInt64) {
        guard stamp != followed else { return }
        followed = stamp
        watchRebuild(since: stamp)
    }

    private func itemName(_ key: ItemKeyRec) -> String {
        detail?.detail.items.first { $0.key == key }?.name ?? URL(filePath: key.path).lastPathComponent
    }

    // MARK: - Clean N safe items

    /// The safe rows' items "Clean N safe items" moves to the Trash now.
    func safeClean() async -> SafeClean {
        guard let engine, let page else { return SafeClean(nodes: [], frees: Self.zero, openApps: []) }
        let running = runningApps.running()
        var nodes: [NodeRef] = []
        var seen = Set<NodeRef>()
        var open = Set<String>()
        var openItems = 0
        var adminItems = 0
        var stays: [String] = []
        for row in page.rows where row.safety == .safe && row.reclaimable > 0 && !row.couldntTell {
            guard let d = try? await engine.suggestionDetail(id: row.id), case .trash = d.action else { continue }
            var took = false
            for item in d.items {
                guard let node = item.node else { continue }
                // Only what the detail view would tick (D4).
                guard item.tickedByDefault || item.needsAdmin else { continue }
                if item.needsAdmin {
                    adminItems += 1
                    continue
                }
                if let owner = item.ownerBundleId, running.contains(owner) {
                    open.insert(item.ownerName ?? owner)
                    openItems += 1
                    continue
                }
                if seen.insert(node).inserted {
                    nodes.append(node)
                    took = true
                }
            }
            if took, let line = d.stays, !stays.contains(line) { stays.append(line) }
        }
        nonisolated(unsafe) let asked = nodes
        let frees = asked.isEmpty ? Self.zero : ((try? await engine.totals(nodes: asked)) ?? Self.zero)
        return SafeClean(nodes: nodes, frees: frees, openApps: open.sorted(), openAppItems: openItems,
                         needsAdminItems: adminItems, stays: stays)
    }

    // MARK: - running apps

    /// Names of running apps that own any of `items`, sorted.
    func openApps(_ items: [DetailItem]) -> [String] {
        let owners = items.compactMap { item in item.ownerBundleId.map { ($0, item.ownerName ?? $0) } }
        guard !owners.isEmpty else { return [] }
        let running = runningApps.running()
        return Set(owners.filter { running.contains($0.0) }.map(\.1)).sorted()
    }

    /// Tell the engine which apps run now, when that changed since it last
    /// heard: a running app is never an unused one (spec §3.5). True when
    /// it heard something new.
    @discardableResult
    private func sendRunningApps() async -> Bool {
        guard let engine else { return false }
        let paths = Array(Set(runningApps.paths())).sorted()
        guard paths != sentApps else { return false }
        sentApps = paths
        do {
            try await engine.setRunningApps(paths: paths)
            return true
        } catch {
            sentApps = nil
            report("couldn't tell the engine which apps run", error)
            return false
        }
    }

    /// An app launched or quit: the engine hears it (Suggestions read
    /// again when the running apps changed), the open detail's guard
    /// again, and what "Clean N safe items" can take.
    private func appsChanged() {
        let mine = reloads
        Task { [weak self] in
            guard let self else { return }
            if await self.sendRunningApps(), self.app.hasIndex, self.watching {
                await self.reload()
                return
            }
            guard self.safe != nil, mine == self.reloads else { return }
            let fresh = await self.safeClean()
            // A reload that started meanwhile has newer numbers.
            guard mine == self.reloads else { return }
            self.safe = fresh
        }
        guard var d = detail else { return }
        let open = openApps(d.tickedItems)
        guard open != d.openApps else { return }
        d.openApps = open
        detail = d
    }

    // MARK: - helpers

    private static let zero = TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)

    /// The items' own sums, leaving out those that need an administrator
    /// (no engine to count shared files once).
    static func sums(_ items: [DetailItem]) -> TotalsRec {
        let usable = items.filter { !$0.needsAdmin }
        let r = usable.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
        let d = usable.reduce(UInt64(0)) { $0.saturatingAdd($1.onDisk) }
        return TotalsRec(onDisk: d, reclaimable: r, shared: d.saturatingSubtract(r))
    }

    /// What `items` free: `Engine.totals` over their nodes (each file
    /// once) plus what the tool says each command item takes. If the engine
    /// can't answer, the items' own sums.
    static func frees(of items: [DetailItem], engine: any EngineAPI) async -> TotalsRec {
        let commands = items.filter { $0.node == nil }
        var reclaimable = commands.reduce(UInt64(0)) { $0.saturatingAdd($1.reclaimable) }
        var onDisk = commands.reduce(UInt64(0)) { $0.saturatingAdd($1.onDisk) }
        // The UniFFI records carry no `Sendable` conformance.
        nonisolated(unsafe) let nodes = items.compactMap(\.node)
        if !nodes.isEmpty {
            if let t = try? await engine.totals(nodes: nodes) {
                reclaimable = reclaimable.saturatingAdd(t.reclaimable)
                onDisk = onDisk.saturatingAdd(t.onDisk)
            } else {
                let files = items.filter { $0.node != nil }
                reclaimable = files.reduce(reclaimable) { $0.saturatingAdd($1.reclaimable) }
                onDisk = files.reduce(onDisk) { $0.saturatingAdd($1.onDisk) }
            }
        }
        return TotalsRec(onDisk: onDisk, reclaimable: reclaimable, shared: onDisk.saturatingSubtract(reclaimable))
    }

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }
}

#if DEBUG
extension ReclaimModel {
    /// The UI audit's suggestions, without an engine that has them (the
    /// audit fixture's files match few rules).
    func auditSeed(page: SuggestionsPage?, safe: SafeClean?, detail: DetailState?,
                   protected: ProtectedState? = nil, askingNotSensitive: ProtectedItem? = nil) {
        reloads += 1
        self.page = page
        self.safe = safe
        self.detail = detail
        self.protected = protected
        self.askingNotSensitive = askingNotSensitive
        error = nil
    }

    /// System Data and macOS without an engine that has them (the UI
    /// audit).
    func auditSeedSystem(_ page: SystemDataPage?, macos: [SystemDataItem]) {
        reloads += 1
        systemData = page
        self.macos = macos
    }

    /// Junk files without an engine that has them (the UI audit, render
    /// tests).
    func auditSeedJunk(_ groups: [JunkGroup], page: SuggestionsPage? = nil) {
        reloads += 1
        junk = groups
        junkLoaded = true
        if let page { self.page = page }
    }
}
#endif

extension DetailState {
    /// Whether `item` starts ticked: what the engine ticks by default
    /// (never an item that needs an administrator, a "Couldn't tell" app or
    /// a low-confidence one, user decision D4). An all-or-nothing command's
    /// items have no tick box: all of them that don't need an administrator.
    static func startsTicked(_ item: DetailItem, in detail: SuggestionDetail) -> Bool {
        guard !item.needsAdmin else { return false }
        return detail.allOrNothing || item.tickedByDefault
    }

    /// The header tick box: every tickable item ticked, none, or some.
    enum AllTicked: Equatable { case all, none, some }

    var allTicked: AllTicked {
        let tickable = detail.items.filter(isTickable)
        let n = tickable.filter { ticked.contains($0.key) }.count
        if n == 0 { return .none }
        return n == tickable.count ? .all : .some
    }
}
