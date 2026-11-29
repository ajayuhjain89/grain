import AppKit
import Foundation
import Observation
@preconcurrency import GrainFFI

/// Where the app is between launch and a usable map.
enum AppPhase: Equatable, Sendable {
    /// Loading the snapshot.
    case launching
    /// No snapshot: the first-launch screen (design §10).
    case onboarding
    /// A scan is running; `firstScan` when there is no earlier index to
    /// show meanwhile.
    case scanning(firstScan: Bool)
    /// An index is loaded.
    case ready
}

/// The app's state shared by its windows.
@MainActor
@Observable
final class AppModel {
    let launchArgs: LaunchArgs
    /// Grain's folder: snapshots and the action log.
    let dataDir: URL
    let probe: any AccessProbe
    /// The settings (so far the excluded folders; Task 39 adds the rest).
    let settings: SettingsStore
    /// The menu bar's commands, handled by the map screen.
    let commands = CommandRouter()
    /// How often onboarding asks the probe whether access was granted.
    let accessPollInterval: Duration
    /// The wait between two asks (tests wake it themselves).
    @ObservationIgnored let sleeper: any Sleeper

    private(set) var phase: AppPhase = .launching
    /// The snapshot is still loading (the engine reads it off the main
    /// thread): every screen shows its loading state meanwhile.
    var isLoadingSnapshot: Bool { phase == .launching }
    /// The engine; made by `launch()` unless one was passed in.
    private(set) var engine: (any EngineAPI)?
    /// The disk as the loaded index sees it; `nil` before the first index.
    private(set) var disk: DiskInfo?
    /// The running scan's latest progress.
    private(set) var progress: ScanProgressInfo?
    /// Folders the last scan couldn't read.
    private(set) var skipped: UInt32 = 0
    /// The access probe said Full Disk Access was missing when the last
    /// scan finished. With it granted, macOS still keeps some folders from
    /// every app (SIP and root-only ones), so `skipped > 0` alone doesn't
    /// mean access is missing (hand check bug 13).
    private(set) var accessMissing = false
    /// When the loaded index was scanned.
    private(set) var lastScanned: Date?
    /// Bumped whenever a new index is loaded (a snapshot or a finished
    /// scan): the map forgets its layouts and view ids.
    private(set) var indexVersion = 0
    /// Why the last scan or launch failed, shown inline.
    private(set) var scanError: String?
    /// The disk as known when the running scan started: the previous
    /// index's, or before the first scan the container's own numbers. The
    /// scan's percentage and the sidebar's live bar are measured against it.
    private(set) var scanEstimate: DiskInfo?
    /// The running scan's animation (the live map on the first scan, the
    /// scan inspector, the count-ups); kept after it finishes so the
    /// finish can play out, replaced by the next scan.
    private(set) var scanAnimation: ScanAnimationModel?
    /// Bumped by every new index and every change to it in place (a trash,
    /// a Put back): lists, galleries and the inspector fetch again.
    private(set) var contentVersion = 0
    /// Bumped when Settings › Cleanup turns a rule on or off or un-keeps an
    /// item: Suggestions and Junk files read the engine again (the index
    /// didn't change, so the map doesn't).
    private(set) var rulesVersion = 0
    /// What Suggestions, Junk files and Duplicates follow: bumped with
    /// `contentVersion` by a scan, a trash, a Put back, a command run or a
    /// compaction, but by live changes at most once per `liveReclaimEvery`
    /// (they rebuild from the whole index; final review 1).
    private(set) var reclaimVersion = 0
    /// The least time between two live bumps of `reclaimVersion`.
    static let liveReclaimEvery: Duration = .seconds(120)
    /// The `contentVersion` a Put back made, if any: the list may select
    /// the put-back item again by its name and place.
    private(set) var putBackVersion: Int?
    /// An item another screen asked the map to fly to (Suggestions' item
    /// names); the map screen takes it once it is laid out.
    private(set) var flyRequest: NodeRef?
    /// The app's toasts (design §32).
    let toasts: ToastCenter
    /// Notifications and the one-time offer (spec §5.8).
    private(set) var notifications: NotificationService!
    /// Move to Trash and Put back; made with the engine.
    private(set) var trash: TrashService?
    @ObservationIgnored private let mover: any FileMover
    /// Live updates (milestone 4); made once an index is loaded, when
    /// `enableLive` was called (never under a fixture, the UI audit, a smoke
    /// or perf launch: `LiveController.allowed`).
    private(set) var live: LiveController?
    @ObservationIgnored private var liveConfig: LiveConfig?
    /// The engine's content version of the last applied batch, in the
    /// current generation (reset whenever a new index is installed).
    @ObservationIgnored private var liveContentVersion: UInt64?
    /// The pending live bump of `reclaimVersion`, if any.
    @ObservationIgnored private var liveReclaimTask: Task<Void, Never>?
    /// The wait before a live bump of `reclaimVersion` (tests wake it).
    @ObservationIgnored private let reclaimSleeper: any Sleeper
    /// Whether the last bump of `contentVersion` was a live change shown
    /// (the map then keeps the inspector's details, refetching only the
    /// one on screen), not a scan, trash or command.
    private(set) var lastChangeLive = false
    /// Live changes the screen doesn't show yet: nobody can see the window,
    /// or one was shown less than `liveShowEvery` ago.
    @ObservationIgnored private(set) var liveBehind = false
    /// The wait after a live change is shown, before the next one is.
    @ObservationIgnored private var liveShowTask: Task<Void, Never>?
    /// The wait between two shown live changes (tests wake it).
    @ObservationIgnored private let showSleeper: any Sleeper
    /// The least time between two live bumps of `contentVersion` while
    /// someone looks: each one re-lays out the map and refetches the
    /// inspector's detail (the window-open follow-up to on-screen finding
    /// F5; Live activity reads the engine every 1.5 s on its own).
    static let liveShowEvery: Duration = .seconds(5)
    @ObservationIgnored private var timeZoneObserver: (any NSObjectProtocol)?

    /// When Grain was last open before this visit: what "Since you last
    /// opened Grain" compares from. Set at launch (the last close or quit)
    /// and when the window comes back after more than 12 h; cleared when
    /// the card is dismissed.
    private(set) var sinceReference: Date?
    @ObservationIgnored private var terminateObserver: (any NSObjectProtocol)?

    @ObservationIgnored private var scanTask: ScanTask?
    @ObservationIgnored private var accessPoll: Task<Void, Never>?
    @ObservationIgnored private var smokeDone = false

    init(launchArgs: LaunchArgs = .current, engine: (any EngineAPI)? = nil,
         probe: any AccessProbe = FullDiskAccess(), accessPollInterval: Duration = .seconds(2),
         settings: SettingsStore = SettingsStore(), mover: any FileMover = SystemFileMover(),
         toasts: ToastCenter = ToastCenter(), sleeper: any Sleeper = TaskSleeper(),
         notificationCenter: (any NotificationCenterAPI)? = nil, reclaimSleeper: any Sleeper = TaskSleeper(),
         showSleeper: any Sleeper = TaskSleeper()) {
        self.sleeper = sleeper
        self.reclaimSleeper = reclaimSleeper
        self.showSleeper = showSleeper
        self.launchArgs = launchArgs
        self.engine = engine
        self.mover = mover
        self.toasts = toasts
        self.probe = probe
        self.settings = settings
        sinceReference = settings.lastOpenedAt
        self.accessPollInterval = accessPollInterval
        dataDir = launchArgs.dataDir ?? URL.applicationSupportDirectory.appending(
            path: "Grain", directoryHint: .isDirectory)
        if let engine { makeTrashService(engine) }
        let center: any NotificationCenterAPI = notificationCenter
            ?? (SystemNotificationCenter.isAvailable(launchArgs) ? SystemNotificationCenter()
                : UnavailableNotificationCenter())
        notifications = NotificationService(
            center: center, settings: settings, engine: { [weak self] in self?.engine },
            scanning: { [weak self] in
                if case .scanning = self?.phase { return true }
                return false
            },
            caughtUp: { [weak self] in
                guard let self else { return false }
                return hasIndex && liveState != .catchingUp
            }, sleeper: sleeper)
        settings.onOverTimeSettings = { [weak self] _ in
            Task { await self?.pushOverTimeSettings() }
        }
        settings.onDupesMinBytes = { [weak self] _ in
            Task { await self?.pushDupesMinSize() }
        }
        settings.onKeepUpToDate = { [weak self] _ in
            Task { await self?.live?.settingChanged() }
        }
        // The engine's day boundaries follow this Mac's time zone (final
        // review 8); the live tick also sends it again when the offset moves
        // (daylight saving).
        timeZoneObserver = NotificationCenter.default.addObserver(
            forName: .NSSystemTimeZoneDidChange, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                Task { await self.pushOverTimeSettings() }
            }
        }
        if launchArgs.perfReport != nil {
            Signposts.shared.onLaunch = { [weak self] in
                self?.writePerfReport()
                // The UI's memory once the engine has settled (below).
                Task { await self?.writePerfReportWhenSettled() }
            }
            NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil,
                                                   queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.writePerfReport(uiMemory: true) }
            }
        }
    }

    /// How often, and how many times, the perf report asks whether the
    /// engine has settled after a launch.
    static let settlePoll: Duration = .milliseconds(250)
    static let settlePolls = 240

    /// `-GrainPerfReport`, again once the engine has settled: its name index
    /// is built (`SearchResults.ready`). Right after the first frame the
    /// engine is still building that index and dropping the snapshot's
    /// decode buffers; that memory is in the process's footprint but not yet
    /// in `memory_report`, so `ui_bytes` taken then counted it as the UI's
    /// (the 161 MB of the hand check). Task 41's memory test waits the same
    /// way. Gives up after `settlePolls`.
    func writePerfReportWhenSettled() async {
        guard launchArgs.perfReport != nil, let engine else { return }
        for _ in 0..<Self.settlePolls {
            if (try? await engine.search(query: "a", limit: 1, within: nil))?.ready == true {
                writePerfReport(uiMemory: true)
                return
            }
            do { try await sleeper.sleep(for: Self.settlePoll) } catch { return }
        }
    }

    /// `-GrainPerfReport`: the timings so far as JSON, and the UI's memory
    /// when `uiMemory` (only once the engine has settled; see
    /// `writePerfReportWhenSettled`).
    func writePerfReport(uiMemory: Bool = false) {
        guard let url = launchArgs.perfReport else { return }
        let report = uiMemory ? ((engine as? EngineClient)?.engine).flatMap { try? $0.memoryReport() } : nil
        let perf = Signposts.shared.report(uiBytes: report.map { MemoryProbe.uiBytes(engine: $0) })
        do {
            try Signposts.write(perf, to: url)
        } catch {
            self.report("couldn't write the perf report", error)
        }
    }

    /// Whether an index is loaded (so a scan can show it meanwhile).
    var hasIndex: Bool { lastScanned != nil }

    /// Show "Some folders couldn't be read. Grant Full Disk Access" above
    /// the map: only when the scan missed folders and the probe says Full
    /// Disk Access is missing.
    var showsPartialAccessBanner: Bool {
        skipped > 0 && accessMissing && phase == .ready
    }

    /// With Full Disk Access granted, the quiet line about the folders
    /// macOS keeps from every app; never a call to grant access.
    var unreadableNote: String? {
        guard skipped > 0, !accessMissing, phase == .ready else { return nil }
        return Self.unreadableNote(skipped)
    }

    /// "236 folders weren't scanned: macOS doesn't let apps read them".
    static func unreadableNote(_ n: UInt32) -> String {
        n == 1 ? "1 folder wasn't scanned: macOS doesn't let apps read it"
            : "\(n.formatted()) folders weren't scanned: macOS doesn't let apps read them"
    }

    /// How far the running scan is, 0…0.99 (1 only once it has finished):
    /// bytes read over the space in use outside the macOS volumes. `nil`
    /// before the first progress or without an estimate.
    var scanFraction: Double? {
        guard case .scanning = phase, let progress, let estimate = scanEstimate else { return nil }
        let expected = estimate.used.saturatingSubtract(estimate.macos)
        guard expected > 0 else { return nil }
        return min(0.99, Double(progress.bytes) / Double(expected))
    }

    /// The context bar during a rescan: the map is the previous index.
    var scanContextLine: String? {
        guard case .scanning(firstScan: false) = phase else { return nil }
        return "Showing the last scan until this one finishes"
    }

    /// Show `text` as a toast: 2.6 s, or with `undo` an Undo button and
    /// 5 s (design §32).
    func showInfo(_ text: String, kind: ToastKind = .info, undo: (@MainActor () -> Void)? = nil) {
        toasts.show(Toast(text, kind: kind, undo: undo))
    }

    // MARK: - trash

    private func makeTrashService(_ engine: any EngineAPI) {
        trash = TrashService(engine: engine, mover: mover, toasts: toasts, settings: settings) { [weak self] change in
            await self?.trashChanged(change)
        }
    }

    /// Move `nodes` to the Trash (asked from `source`, from a block or row
    /// showing `shown` bytes; see `TrashService.trash`).
    func moveToTrash(_ nodes: [NodeRef], source: String, shown: UInt64? = nil) async {
        await trash?.trash(nodes, source: source, shown: shown)
    }

    /// The index changed in place: the disk's numbers again (the engine
    /// counts what was trashed as free until it is put back or the next
    /// scan; the map's Free block reads the same), and everything that
    /// shows the index fetches again.
    private func trashChanged(_ change: TrashChange) async {
        if case .rescanNeeded = change {
            await scanTapped()
            return
        }
        if let engine, let fresh = try? await engine.disk() {
            disk = fresh
        }
        contentChanged()
        if case .putBack = change { putBackVersion = contentVersion }
    }

    /// A command run finished (`CommandRunner`): read the tool's data
    /// folder again when it has one, so the map follows, then the disk's
    /// numbers, and everything that shows the index fetches again
    /// (Suggestions and Junk files list the tools again).
    func commandRan(folder: String?) async {
        guard let engine else { return }
        if let folder {
            do {
                // A folder grown past what a refresh can read waits for the
                // next scan: a full rescan after every command is too much.
                _ = try await engine.refreshFolder(path: folder)
            } catch {
                report("couldn't read \(folder) again", error)
            }
        }
        if let fresh = try? await engine.disk() { disk = fresh }
        contentChanged()
    }

    /// The rules or the kept items changed (Settings › Cleanup).
    func rulesChanged() {
        rulesVersion += 1
    }

    /// Settings › Categories saved the rules: the engine already shows
    /// the bytes in their new categories and cleared its caches, so the
    /// disk's numbers again (the sidebar's bars) and everything that shows
    /// the index fetches again.
    func categoriesChanged() async {
        if let engine, let fresh = try? await engine.disk() { disk = fresh }
        contentChanged()
    }

    /// The index changed (not by a live batch): everything that shows it,
    /// Suggestions included, reads it again now. A pending live bump of
    /// Suggestions is covered by this one.
    private func contentChanged() {
        lastChangeLive = false
        contentVersion += 1
        reclaimVersion += 1
        liveReclaimTask?.cancel()
        liveReclaimTask = nil
        // Everything reads again now: live changes waiting are in it.
        liveShowTask?.cancel()
        liveShowTask = nil
        liveBehind = false
    }

    /// A new index was installed (a snapshot, a scan, a compaction): every
    /// ref and view id of the old one is stale, so everything reads again,
    /// and the engine's content versions start again.
    private func indexInstalled() {
        indexVersion += 1
        liveContentVersion = nil
        contentChanged()
    }

    /// Send Settings › Scanning's "Check duplicates for files over" to the
    /// engine (at launch and on every change); a refusal is only logged.
    func pushDupesMinSize() async {
        guard let engine else { return }
        do {
            try await engine.setDupesMinSize(bytes: settings.dupesMinBytes)
        } catch {
            report("couldn't set the duplicates minimum size", error)
        }
    }

    /// Send Settings › Notifications' alert, low-space, Storage Health and
    /// notification settings to the engine, with this Mac's time zone: once
    /// the engine is made, on every change and when the time zone changes
    /// (the live controller also sends them at start and when the offset
    /// moves); a refusal is only logged.
    func pushOverTimeSettings() async {
        guard let engine else { return }
        // A time zone change is only seen after the cached one is reset.
        NSTimeZone.resetSystemTimeZone()
        do {
            try await engine.setOverTimeSettings(s: settings.overTimeSettings())
        } catch {
            report("couldn't set the alert settings", error)
        }
    }

    /// Ask the map to fly to `node` (it shows next).
    func requestFly(to node: NodeRef) {
        flyRequest = node
    }

    /// The map takes the fly request (once).
    func takeFlyRequest() -> NodeRef? {
        defer { flyRequest = nil }
        return flyRequest
    }

    /// Reveal in Finder: select `node` (named `name`) in a Finder window.
    /// Its path comes from the index (`Engine.nodePath`, read-only); when
    /// the ref is stale, the node is gone or nothing is at the path any
    /// more, a toast says so instead.
    func reveal(_ node: NodeRef, name: String,
                select: ([URL]) -> Void = { NSWorkspace.shared.activateFileViewerSelecting($0) }) async {
        guard let engine else { return }
        let url = try? await URL(filePath: engine.nodePath(node: node))
        guard let url, FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) else {
            showInfo("Couldn't find \(name). It may have changed since the scan.")
            return
        }
        select([url])
        showInfo("Revealed \(name) in Finder", kind: .reveal)
    }

    /// "Last scanned 2 days ago", once the index is more than an hour old.
    func snapshotAgeLine(now: Date) -> String? {
        guard phase == .ready, let lastScanned else { return nil }
        let age = now.timeIntervalSince(lastScanned)
        guard age > 3_600 else { return nil }
        return "Last scanned \(ScanAge.ago(seconds: age))"
    }

    // MARK: - live updates

    /// The live state: `.paused` while no stream runs (before an index, or
    /// with live updates not enabled).
    var liveState: LiveState { live?.state ?? .paused }

    /// The sidebar's live status line.
    var liveStatusLine: String { Self.statusLine(liveState) }

    nonisolated static func statusLine(_ state: LiveState) -> String {
        switch state {
        case .watching: "Watching"
        case .catchingUp: "Catching up…"
        case .paused: "Paused"
        case .needsRescan: "Needs a rescan"
        }
    }

    /// Watch the disk for changes with `config`, from the next loaded index
    /// on (at once when one is loaded).
    func enableLive(_ config: LiveConfig) async {
        liveConfig = config
        await startLive()
    }

    /// An index is loaded: start the live controller, or tell it a new index
    /// was installed.
    private func startLive() async {
        guard let config = liveConfig, let engine, hasIndex else { return }
        if let live {
            await live.indexChanged()
            return
        }
        let made = LiveController(engine: engine, config: config, keepUpToDate: { [weak self] in
            self?.settings.keepUpToDate ?? false
        }, overTimeSettings: { [weak self] in
            self?.settings.overTimeSettings() ?? .defaults(tzOffsetSecs: Int32(TimeZone.autoupdatingCurrent.secondsFromGMT()))
        })
        made.onSummary = { [weak self] summary in self?.liveApplied(summary) }
        made.setIdle(!viewing)
        if !viewing { try? await engine.setViewing(false) }
        live = made
        await made.start()
    }

    /// A batch was applied: when the content moved, the disk's numbers
    /// again and everything that shows the index fetches again.
    private func liveApplied(_ summary: ChangeSummary) {
        guard summary.contentVersion != liveContentVersion else { return }
        liveContentVersion = summary.contentVersion
        // Suggestions follow at their own pace, unless nobody can see the
        // window (they follow once someone can).
        if !(windowOpen && !seen) { scheduleLiveReclaim() }
        showLive()
        Task {
            if let engine, let fresh = try? await engine.disk() { disk = fresh }
        }
    }

    /// A live change to show. With no window open it is shown at once
    /// (only the menu bar's models read, at their own rate limits, and
    /// batches come once a minute). With a window open nobody can see, it
    /// waits until someone can (`setSeen`). Else at once, then at most once
    /// per `liveShowEvery`: what comes in meanwhile is shown together.
    private func showLive() {
        if windowOpen && !seen {
            liveBehind = true
            return
        }
        guard windowOpen else {
            bumpLive()
            return
        }
        guard liveShowTask == nil else {
            liveBehind = true
            return
        }
        bumpLive()
        let sleeper = showSleeper
        liveShowTask = Task { [weak self] in
            while true {
                do { try await sleeper.sleep(for: Self.liveShowEvery) } catch { return }
                guard let self, !Task.isCancelled else { return }
                guard self.liveBehind, self.viewing else {
                    self.liveShowTask = nil
                    return
                }
                self.bumpLive()
            }
        }
    }

    private func bumpLive() {
        liveBehind = false
        lastChangeLive = true
        contentVersion += 1
    }

    /// Suggestions follow live changes `liveReclaimEvery` after the first
    /// one not yet shown: one reload for every change in that time.
    private func scheduleLiveReclaim() {
        guard liveReclaimTask == nil else { return }
        let sleeper = reclaimSleeper
        liveReclaimTask = Task { [weak self] in
            do { try await sleeper.sleep(for: Self.liveReclaimEvery) } catch { return }
            guard let self, !Task.isCancelled else { return }
            self.liveReclaimTask = nil
            self.reclaimVersion += 1
        }
    }

    // MARK: - menu bar and quit (spec §5.7)

    /// Whether a window is open (the main window or Settings), as
    /// `Lifecycle` counts them. With none, live batches come less often and
    /// the engine skips the work only a window reads (on-screen finding F5).
    private(set) var windowOpen = true
    /// Whether someone can see the main window (`ViewingObserver`: shown,
    /// not covered, the screen awake and unlocked).
    @ObservationIgnored private(set) var seen = true
    /// Someone can see a window: live batches every 1.5 s and live changes
    /// shown; else a batch a minute, and the screen catches up once
    /// someone can see it again.
    var viewing: Bool { windowOpen && seen }

    /// The app's windows changed: tell the live controller and the engine.
    func windowsOpen(_ open: Bool) async {
        guard open != windowOpen else { return }
        let was = viewing
        windowOpen = open
        await viewingChanged(from: was)
    }

    /// Whether someone can see the main window changed (`ViewingObserver`).
    func setSeen(_ seen: Bool) async {
        guard seen != self.seen else { return }
        let was = viewing
        self.seen = seen
        await viewingChanged(from: was)
    }

    /// Tell the live controller and the engine; someone seeing the window
    /// again gets what waited at once: the engine warms the map's caches
    /// first, then the screen reads again.
    private func viewingChanged(from was: Bool) async {
        let now = viewing
        guard now != was else { return }
        if !now {
            live?.setIdle(true)
            liveShowTask?.cancel()
            liveShowTask = nil
        }
        if hasIndex, let engine { try? await engine.setViewing(now) }
        // Not seen again while the engine was told: that call's own turn.
        guard now, viewing else { return }
        live?.setIdle(false)
        if liveBehind && liveShowTask == nil {
            scheduleLiveReclaim()
            showLive()
        }
    }

    /// No window is open any more (Grain stays in the menu bar): the engine
    /// compacts its index if it is idle and enough was removed.
    func compactIfIdle() async {
        guard hasIndex, let engine else { return }
        do {
            // A new generation: every model that outlived the window reads
            // again, and the relevance pass runs for it (final review 4).
            if try await engine.compactIfIdle() {
                if let fresh = try? await engine.disk() { disk = fresh }
                flyRequest = nil
                indexInstalled()
            }
        } catch {
            report("couldn't compact the index", error)
        }
    }

    /// The app is quitting: save the snapshot, take the Quit sample and
    /// flush the history's write buckets, in that order.
    func prepareToQuit() async {
        guard hasIndex, let engine else { return }
        // The quick and lasting first (the day's sample, the history); the
        // snapshot last: if the quit's time runs out it is the one cut short,
        // and the next launch catches up from the previous one.
        do { try await engine.recordSample(reason: .quit) } catch { report("couldn't take the quit sample", error) }
        do { try await engine.flushHistory() } catch { report("couldn't flush the history", error) }
        do { try await engine.saveNow() } catch { report("couldn't save on quit", error) }
    }

    // MARK: - launch

    /// Load the snapshot: with one, the map is ready at once; without one,
    /// onboarding. In fixture mode the fixture is built if missing and
    /// scanned at once.
    func launch() async {
        guard phase == .launching else { return }
        guard let engine = await makeEngine() else {
            phase = .onboarding
            startAccessPolling()
            return
        }
        // The time zone before anything takes a sample or reads Storage
        // Health: the first scan's sample counts the local day (final
        // review 8).
        await pushOverTimeSettings()
        // Not awaited: the snapshot load doesn't wait on it (the engine
        // also keeps the size itself; this only lines it up with Settings).
        Task { await pushDupesMinSize() }
        do {
            if let info = try await engine.loadSnapshot() {
                disk = info.disk
                lastScanned = Date(timeIntervalSinceNow: -Double(info.ageSecs))
                indexInstalled()
                phase = .ready
                await startLive()
            } else {
                phase = .onboarding
            }
        } catch {
            report("couldn't load the snapshot", error)
            phase = .onboarding
        }
        if launchArgs.fixture != nil {
            await scanTapped()
        } else if phase == .onboarding {
            startAccessPolling()
        }
    }

    /// The engine passed in, or a new one over the data dir (and, in fixture
    /// mode, the fixture, built first if missing).
    private func makeEngine() async -> (any EngineAPI)? {
        if let engine { return engine }
        let fixture = launchArgs.fixture
        do {
            #if DEBUG
            if let fixture {
                try await Task.detached(priority: .userInitiated) {
                    try FixtureBuilder.buildIfMissing(at: fixture)
                }.value
            }
            #endif
            let config = EngineConfig(dataDir: launchArgs.dataDir?.path, fixtureRoot: fixture?.path,
                                      demo: launchArgs.demo)
            let client = try EngineClient(config: config)
            engine = client
            makeTrashService(client)
            return client
        } catch {
            report("couldn't start the engine", error)
            scanError = "Grain couldn't start: \(error)"
            return nil
        }
    }

    // MARK: - scanning

    /// Start a scan of the disk (or the fixture). Returns once it has
    /// started; progress and the end arrive through the bridge.
    func scanTapped() async {
        if case .scanning = phase { return }
        guard let engine else { return }
        stopAccessPolling()
        phase = .scanning(firstScan: !hasIndex)
        progress = nil
        scanError = nil
        scanEstimate = disk
        scanAnimation?.stop()
        scanAnimation = nil
        if let disk { startScanAnimation(capacity: disk.capacity) }
        let bridge = ScanBridge(
            onProgress: { [weak self] p in self?.scanProgressed(p) },
            onFinished: { [weak self] s in self?.scanFinished(s) },
            onFailed: { [weak self] e in self?.scanFailed(e) })
        do {
            let task = try await engine.startScan(req: ScanRequest(root: nil, excluded: settings.excludedFolders),
                                                  listener: bridge)
            // The scan may already have ended while this call returned.
            guard case .scanning = phase else { return }
            scanTask = task
            if scanEstimate == nil {
                // Nothing loaded: the engine answers with the container's
                // numbers (in fixture mode, a quick walk of the fixture).
                let estimate = try? await engine.disk()
                if case .scanning = phase, scanEstimate == nil { scanEstimate = estimate }
                if case .scanning = phase, scanAnimation == nil {
                    startScanAnimation(capacity: scanEstimate?.capacity ?? 0)
                }
            }
        } catch let error as FfiError {
            scanFailed(error)
        } catch {
            report("couldn't start the scan", error)
            scanFailed(.Io(path: "", message: "\(error)"))
        }
    }

    /// The scan read more.
    func scanProgressed(_ p: ScanProgressInfo) {
        guard case .scanning = phase else { return }
        progress = p
        scanAnimation?.apply(p)
    }

    /// The scan's animation, against the loaded index's bytes when there is
    /// one (a rescan).
    private func startScanAnimation(capacity: UInt64) {
        let animation = ScanAnimationModel(expected: disk?.categoryBytes, capacity: capacity, engine: engine,
                                           reduceMotion: Motion.reduceMotion)
        animation.onInfo = { [weak self] text in self?.showInfo(text) }
        if let progress { animation.apply(progress) }
        animation.start()
        scanAnimation = animation
    }

    /// The scan finished and its index is loaded.
    func scanFinished(_ summary: ScanSummary) {
        scanAnimation?.finish(final: summary.disk.categoryBytes)
        scanTask = nil
        progress = nil
        scanEstimate = nil
        disk = summary.disk
        skipped = summary.skipped
        accessMissing = summary.skipped > 0 && !probe.hasFullDiskAccess()
        lastScanned = Date()
        indexInstalled()
        scanError = nil
        phase = .ready
        Task { await startLive() }
    }

    /// The scan ended without an index: back to what was there before.
    func scanFailed(_ error: FfiError) {
        scanAnimation?.stop()
        scanAnimation = nil
        scanTask = nil
        progress = nil
        scanEstimate = nil
        if case .Cancelled = error {
            scanError = nil
        } else {
            report("the scan failed", error)
            scanError = "The scan didn't finish."
        }
        if hasIndex {
            phase = .ready
        } else {
            phase = .onboarding
            startAccessPolling()
        }
    }

    // MARK: - Full Disk Access

    /// While onboarding, ask the probe every `accessPollInterval`; when
    /// access turns from missing to granted, start the scan (design §10).
    private func startAccessPolling() {
        accessPoll?.cancel()
        let probe = probe
        let interval = accessPollInterval
        let sleeper = sleeper
        // Asked now, not when the task first runs: a grant in between still
        // counts as a change.
        var had = probe.hasFullDiskAccess()
        accessPoll = Task { [weak self] in
            while !Task.isCancelled {
                try? await sleeper.sleep(for: interval)
                guard !Task.isCancelled, let self, self.phase == .onboarding else { return }
                let has = probe.hasFullDiskAccess()
                if has, !had {
                    await self.scanTapped()
                    return
                }
                had = has
            }
        }
    }

    /// The running access poll, for tests to wait on.
    var accessPollTask: Task<Void, Never>? { accessPoll }

    private func stopAccessPolling() {
        accessPoll?.cancel()
        accessPoll = nil
    }

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }

    #if DEBUG
    /// The UI audit's partial-access state: `n` folders couldn't be read.
    func auditSetSkipped(_ n: UInt32) {
        skipped = n
        accessMissing = n > 0 && !probe.hasFullDiskAccess()
    }
    #endif

    // MARK: - since you last opened Grain

    /// How long the window has to have been away to count as a new visit.
    static let reopenGap: TimeInterval = 12 * 3600

    /// The window opened at `now`: after more than 12 h away, the visit
    /// compares from when it closed (a launch already does).
    func noteWindowOpened(now: Date) {
        guard sinceReference == nil, let last = settings.lastOpenedAt,
              now.timeIntervalSince(last) > Self.reopenGap else { return }
        sinceReference = last
    }

    /// The window closed or the app is quitting: this is when Grain was
    /// last open.
    func recordLastOpened(_ now: Date = Date()) {
        settings.lastOpenedAt = now
    }

    /// The card was dismissed: this visit has nothing more to compare.
    func finishSinceReference() {
        sinceReference = nil
    }

    // MARK: - smoke test

    /// The first window appeared: under `-GrainSmoke YES`, write the smoke
    /// marker and quit.
    func windowAppeared(now: Date = Date()) {
        noteWindowOpened(now: now)
        if terminateObserver == nil {
            terminateObserver = NotificationCenter.default.addObserver(
                forName: NSApplication.willTerminateNotification, object: nil, queue: .main
            ) { [weak self] _ in MainActor.assumeIsolated { self?.recordLastOpened() } }
        }
        guard launchArgs.smoke, !smokeDone else { return }
        smokeDone = true
        do {
            try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
            try Data("smoke-ok\n".utf8).write(to: dataDir.appending(path: "smoke-ok"))
        } catch {
            FileHandle.standardError.write(Data("Grain: couldn't write the smoke marker: \(error)\n".utf8))
        }
        NSApplication.shared.terminate(nil)
    }
}

extension UInt64 {
    /// `self + other`, or `UInt64.max` above it.
    func saturatingAdd(_ other: UInt64) -> UInt64 {
        let (sum, over) = addingReportingOverflow(other)
        return over ? .max : sum
    }

    /// `self − other`, or 0 below zero.
    func saturatingSubtract(_ other: UInt64) -> UInt64 {
        self > other ? self - other : 0
    }
}

/// How long ago something happened, in whole units: "just now",
/// "5 minutes ago", "1 hour ago", "2 days ago".
enum ScanAge {
    static func ago(seconds: TimeInterval) -> String {
        let s = Int(max(0, seconds))
        func count(_ n: Int, _ unit: String) -> String { "\(n) \(unit)\(n == 1 ? "" : "s") ago" }
        switch s {
        case ..<60: return "just now"
        case ..<3_600: return count(s / 60, "minute")
        case ..<86_400: return count(s / 3_600, "hour")
        default: return count(s / 86_400, "day")
        }
    }
}
