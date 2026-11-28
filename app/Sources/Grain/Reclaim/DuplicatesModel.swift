import Foundation
import Observation
import os
@preconcurrency import GrainFFI

/// What the Duplicates screen says (spec §A3–§A6; the Copy list,
/// verbatim).
enum DuplicatesText {
    static let title = "Duplicates"
    static let keeps = "Keeps"
    static let personal = "Holds personal files — tick the copies you want to remove"
    static let checkingPersonal = "Checking whether these are personal…"
    static let keeperChanged = "The copy Grain was keeping changed — checked again"
    static let emptyTitle = "No duplicates left"
    static let emptyText = "Grain checks again after every scan."
    static let howFound = "How duplicates are found"

    /// "Checking for duplicates… 40 %"
    static func checking(_ percent: UInt8) -> String { "Checking for duplicates… \(percent) %" }

    /// "Couldn't read 3 files"; none at 0.
    static func unreadable(_ n: UInt32) -> String? {
        switch n {
        case 0: nil
        case 1: "Couldn't read 1 file"
        default: "Couldn't read \(Int(n).formatted()) files"
        }
    }

    /// A trash that couldn't start (no plan, or the engine isn't there).
    static let couldntTrash = "Couldn't move to the Trash. Nothing was changed."

    /// "Move 3 copies to Trash"
    static func action(_ n: Int) -> String { n == 1 ? "Move 1 copy to Trash" : "Move \(n) copies to Trash" }

    /// "frees 12 MB of 2.1 GB: clones share their space"
    static func clones(frees: String, of total: String) -> String { "frees \(frees) of \(total): clones share their space" }

    /// The strategy menu's names.
    static func strategy(_ s: DupeStrategyRec) -> String {
        switch s {
        case .recommended: "Recommended"
        case .newest: "Newest"
        case .oldest: "Oldest"
        case .shortestPath: "Shortest path"
        }
    }

    static let strategies: [DupeStrategyRec] = [.recommended, .newest, .oldest, .shortestPath]

    /// "3 months ago" for a modification time `seconds` ago.
    static func age(seconds: TimeInterval) -> String {
        let days = Int(max(0, seconds)) / 86_400
        switch days {
        case ..<60: return ScanAge.ago(seconds: seconds)
        case ..<730: return "\(days / 30) months ago"
        default: return "\(days / 365) years ago"
        }
    }
}

/// A section of the group list: "Files", "Folders", "Similar projects",
/// "Clones" (spec §A6), with the keys of its rows in order.
struct DupeSection: Equatable, Identifiable {
    enum Kind: String, CaseIterable { case files, folders, similar, clones }

    var kind: Kind
    var keys: [String]

    var id: Kind { kind }

    var title: String {
        switch kind {
        case .files: "Files"
        case .folders: "Folders"
        case .similar: "Similar projects"
        case .clones: "Clones"
        }
    }
}

/// Free up space › Duplicates (spec §A3–§A6): the engine's groups, which
/// copies are ticked, the selected group, what the ticked copies free, and
/// the trashes it starts.
///
/// Ticks: a copy the user never touched follows the engine's default
/// (`DupeCopy.ticked`: off while a group is checked for personal files, for
/// personal groups and clones); one the user ticked or unticked keeps that
/// choice across reloads. The keeper, and a copy that can't be removed,
/// are never ticked, whatever was clicked (the engine refuses them too).
///
/// While the check runs (`DupesStatus.checking`) it asks `dupes_status()`
/// every `poll` (until `pollDeadline`) and reads the page again whenever its
/// stamp moves; when a check ends it reads Suggestions again too, so the
/// sidebar's total and Free up space's combined figure follow.
@MainActor
@Observable
final class DuplicatesModel {
    private(set) var page: DupesPage?
    /// The group (or similar projects) whose copies show on the right.
    var selection: String?
    /// The last status read: the percent moves between pages.
    private(set) var status: DupesStatus? {
        didSet { if status?.checking == false { finishedOnce = true } }
    }
    /// A check has finished at least once: a re-check keeps showing the
    /// last total (with a spinner beside it) instead of a spinner alone.
    private(set) var finishedOnce = false
    /// The user's own ticks, by copy.
    private(set) var picks: [NodeRef: Bool] = [:]
    /// What the ticked copies free (`Engine.totals`, each file once).
    private(set) var frees = TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)
    /// Groups the last trash left out, and why (`DupePlan.skipped`).
    private(set) var skips: [String: String] = [:]
    /// A trash this screen started is running.
    private(set) var trashing = false
    /// The Clones section is open (it starts collapsed).
    var clonesOpen = false
    /// Why the page couldn't be read.
    private(set) var error: String?

    @ObservationIgnored let app: AppModel
    @ObservationIgnored let reclaim: ReclaimModel
    @ObservationIgnored private let poll: Duration
    @ObservationIgnored private let pollDeadline: Duration
    @ObservationIgnored private let debounce: Duration
    @ObservationIgnored private var reloads = 0
    @ObservationIgnored private var watching = false
    @ObservationIgnored private var pollTask: Task<Void, Never>?
    @ObservationIgnored private var freesTask: Task<Void, Never>?

    static let source = "Duplicates"

    init(app: AppModel, reclaim: ReclaimModel, poll: Duration = .seconds(1), pollDeadline: Duration = .seconds(1_800),
         debounce: Duration = .milliseconds(50)) {
        self.app = app
        self.reclaim = reclaim
        self.poll = poll
        self.pollDeadline = pollDeadline
        self.debounce = debounce
    }

    isolated deinit {
        pollTask?.cancel()
        freesTask?.cancel()
    }

    private var engine: (any EngineAPI)? { app.engine }

    // MARK: - what shows

    var groups: [DupeGroupRow] { page?.groups ?? [] }
    var similar: [SimilarProjectsRow] { page?.similar ?? [] }

    /// A check runs (or none has finished yet).
    var checking: Bool { status?.checking ?? page?.status.checking ?? false }

    /// Placeholders until the first page, and while the first check has
    /// found nothing yet; then the groups, or the empty state.
    var state: ListState {
        guard page != nil else { return error == nil ? .loading : .failed }
        if groups.isEmpty && similar.isEmpty { return checking ? .loading : .empty }
        return .ready
    }

    /// "Checking for duplicates… 40 %" while a check runs.
    var checkingLine: String? {
        guard checking else { return nil }
        return DuplicatesText.checking(status?.percent ?? page?.status.percent ?? 0)
    }

    /// "Couldn't read 3 files" once a check is done.
    var unreadableLine: String? {
        guard !checking else { return nil }
        return DuplicatesText.unreadable(status?.unreadable ?? page?.status.unreadable ?? 0)
    }

    /// The sections that have rows, in the screen's order.
    var sections: [DupeSection] {
        let kinds: [(DupeSection.Kind, [String])] = [
            (.files, groups.filter { $0.kind == .file }.map(\.key)),
            (.folders, groups.filter { $0.kind == .folder }.map(\.key)),
            (.similar, similar.map(\.key)),
            (.clones, groups.filter { $0.kind == .clone }.map(\.key)),
        ]
        return kinds.filter { !$0.1.isEmpty }.map { DupeSection(kind: $0.0, keys: $0.1) }
    }

    func group(_ key: String) -> DupeGroupRow? { groups.first { $0.key == key } }
    func similarRow(_ key: String) -> SimilarProjectsRow? { similar.first { $0.key == key } }

    /// The selected group, if a group is selected.
    var selectedGroup: DupeGroupRow? { selection.flatMap(group) }
    var selectedSimilar: SimilarProjectsRow? { selection.flatMap(similarRow) }

    /// "frees 12 MB of 2.1 GB: clones share their space": what removing the
    /// clones frees, of their size.
    var clonesLine: String? {
        let clones = groups.filter { $0.kind == .clone }
        guard !clones.isEmpty else { return nil }
        let frees = clones.reduce(UInt64(0)) { $0.saturatingAdd($1.frees) }
        let size = clones.reduce(UInt64(0)) { $0.saturatingAdd($1.bytesEach.multipliedReportingOverflow(
            by: UInt64($1.copies.count)).partialValue) }
        return DuplicatesText.clones(frees: format(frees), of: format(size))
    }

    /// The line a group shows about personal files, if any.
    func personalLine(_ group: DupeGroupRow) -> String? {
        switch group.personal {
        case .clear: nil
        case .checking: DuplicatesText.checkingPersonal
        case .personal: DuplicatesText.personal
        }
    }

    /// Why the last trash left `group` out.
    func skipReason(_ group: String) -> String? { skips[group] }

    // MARK: - ticks

    /// Whether `copy` shows a tick box that works: not the keeper, and
    /// removable.
    func isTickable(_ copy: DupeCopy) -> Bool { copy.canRemove && !copy.keeps }

    func isTicked(_ copy: DupeCopy) -> Bool { isTickable(copy) && (picks[copy.node] ?? copy.ticked) }

    /// Every copy that may be ticked, in the groups' order, each once.
    var tickable: [DupeCopy] {
        var seen = Set<NodeRef>()
        return groups.flatMap(\.copies).filter { isTickable($0) && seen.insert($0.node).inserted }
    }

    /// The ticked copies, in the groups' order: what the trash takes.
    var tickedCopies: [DupeCopy] { tickable.filter(isTicked) }

    var canAct: Bool { !tickedCopies.isEmpty && !trashing }

    /// "2 of 5 ticked, frees 4.2 GB"; "0 of 5 ticked" with nothing
    /// ticked (not "Frees Zero KB").
    var footer: String {
        let ticked = tickedCopies.count
        let line = "\(ticked) of \(tickable.count) ticked"
        return ticked == 0 ? line : "\(line), frees \(format(frees.reclaimable))"
    }

    /// "Move 3 copies to Trash"
    var actionTitle: String { DuplicatesText.action(tickedCopies.count) }

    /// Tick or untick `copy` (never the keeper). "Frees" follows.
    func toggle(_ copy: NodeRef) {
        guard let c = groups.lazy.flatMap(\.copies).first(where: { $0.node == copy }), isTickable(c) else { return }
        picks[copy] = !isTicked(c)
        refreshFrees()
    }

    // MARK: - reading

    /// Read the page again whenever the index or the category rules change
    /// (Settings › Categories colours the donut), and now when an index is
    /// loaded.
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

    /// The page again. A reload a newer one overtook drops its result.
    func reload() async {
        // The demo disk's screens are seeded (`DemoDisk`): nothing reads over them.
        if app.launchArgs.demo { return }
        guard let engine else { return }
        reloads += 1
        let mine = reloads
        let fresh: DupesPage
        do {
            fresh = try await engine.duplicates()
        } catch {
            guard mine == reloads else { return }
            if page == nil { self.error = "Duplicates couldn't be read." }
            report("couldn't read duplicates", error)
            return
        }
        guard mine == reloads else { return }
        Self.log.info("reload: stamp \(fresh.status.stamp), checking \(fresh.status.checking), \(fresh.groups.count) groups")
        let wasChecking = page?.status.checking ?? false
        page = fresh
        status = fresh.status
        error = nil
        adopt()
        refreshFrees()
        if fresh.status.checking { watchStatus() }
        // A check ended: the sidebar's total and the combined figures.
        if wasChecking, !fresh.status.checking { await reclaim.reload() }
    }

    /// After a reload: forget picks and skips of copies and groups that are
    /// gone, and keep a selection that still exists (else the first row).
    private func adopt() {
        let nodes = Set(groups.flatMap(\.copies).map(\.node))
        picks = picks.filter { nodes.contains($0.key) }
        let keys = Set(groups.map(\.key))
        skips = skips.filter { keys.contains($0.key) }
        let all = sections.flatMap(\.keys)
        if selection.map({ !all.contains($0) }) ?? true { selection = all.first }
    }

    /// Ask `dupes_status()` every `poll` while a check runs, and read the
    /// page when its stamp moves or the check ends. Never past
    /// `pollDeadline`; the waits are suspensions, never the main thread's.
    private func watchStatus() {
        guard pollTask == nil, let engine else { return }
        let poll = poll
        let deadline = ContinuousClock.now + pollDeadline
        pollTask = Task { [weak self] in
            while ContinuousClock.now < deadline {
                try? await Task.sleep(for: poll)
                guard !Task.isCancelled, let self else { return }
                guard let s = try? await engine.dupesStatus() else { break }
                self.status = s
                let shown = self.page?.status
                if s.stamp != shown?.stamp || s.checking != shown?.checking { await self.reload() }
                if !s.checking { break }
            }
            self?.pollTask = nil
        }
    }

    // MARK: - Frees

    /// What the ticked copies free: their own estimate at once (each
    /// group's `frees` over its removable copies), then the engine's count
    /// (`Engine.totals`, each file once) after `debounce`.
    private func refreshFrees() {
        freesTask?.cancel()
        let ticked = tickedCopies
        guard !ticked.isEmpty else {
            frees = TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)
            return
        }
        frees = estimate(ticked)
        guard let engine else { return }
        let wait = debounce
        nonisolated(unsafe) let nodes = ticked.map(\.node)
        freesTask = Task { [weak self] in
            try? await Task.sleep(for: wait)
            guard !Task.isCancelled, let t = try? await engine.totals(nodes: nodes) else { return }
            guard !Task.isCancelled, let self, self.tickedCopies.map(\.node) == nodes else { return }
            self.frees = t
        }
    }

    private func estimate(_ copies: [DupeCopy]) -> TotalsRec {
        let wanted = Set(copies.map(\.node))
        var sum: UInt64 = 0
        for g in groups {
            let removable = g.copies.filter(isTickable)
            guard !removable.isEmpty else { continue }
            let n = UInt64(removable.filter { wanted.contains($0.node) }.count)
            sum = sum.saturatingAdd(g.frees / UInt64(removable.count) * n)
        }
        return TotalsRec(onDisk: sum, reclaimable: sum, shared: 0)
    }

    // MARK: - keepers and groups

    /// Keep `copy` in `group` instead (a click on its row): the engine
    /// remembers it while the group's files stay the same. The group's
    /// ticks start again from the engine's.
    func makeKeeper(_ copy: NodeRef, in group: String) async {
        guard let engine, let g = self.group(group), let c = g.copies.first(where: { $0.node == copy }), !c.keeps
        else { return }
        do {
            try await engine.setKeeper(group: group, node: copy)
        } catch {
            report("couldn't keep \(c.path)", error)
            app.toasts.info("Couldn't keep this copy. Nothing was changed.")
            return
        }
        for other in g.copies { picks[other.node] = nil }
        skips[group] = nil
        await reload()
    }

    /// The header's strategy menu: how every group picks its keeper. Copies
    /// picked by hand are forgotten (the engine forgets them too).
    func setStrategy(_ s: DupeStrategyRec) async {
        guard let engine, s != page?.strategy else { return }
        do {
            try await engine.setDupeStrategy(strategy: s)
        } catch {
            report("couldn't set the strategy", error)
            app.toasts.info("Couldn't change which copy is kept. Nothing was changed.")
            return
        }
        picks = [:]
        await reload()
    }

    /// Keep: never show `group` again (its files still show in Suggestions
    /// and Junk files).
    func keep(_ group: String) async {
        await hide(group, keep: true)
    }

    /// Not now: hide `group` for 30 days.
    func notNow(_ group: String) async {
        await hide(group, keep: false)
    }

    private func hide(_ key: String, keep: Bool) async {
        guard let engine else { return }
        let name = group(key)?.name ?? similarRow(key).map { _ in "these projects" } ?? "this group"
        do {
            if keep { try await engine.keepGroup(group: key) } else { try await engine.notNowGroup(group: key) }
        } catch {
            report(keep ? "couldn't keep group \(key)" : "couldn't hide group \(key)", error)
            app.toasts.info("Couldn't change \(name). Nothing was changed.")
            return
        }
        app.toasts.show(Toast(keep ? "Kept \(name) · Grain won't show it as a duplicate again"
            : "Hidden \(name) for 30 days", kind: keep ? .check : .exclude))
        await reload()
    }

    // MARK: - the trash

    /// "Move N copies to Trash": `plan_duplicates` checks each group first
    /// (the keeper untouched and unchanged, each copy unchanged since it was
    /// checked); a group that fails is left out and says why. What passed
    /// goes through `TrashService` (verify, trash, record, Undo), which asks
    /// first above Settings' threshold (10 GB).
    func trashTicked() async {
        let log = Self.log
        log.notice("trashTicked: start, trashing \(self.trashing), ticked \(self.tickedCopies.count)")
        // The button is disabled while a trash runs or nothing is ticked.
        guard !trashing else {
            log.notice("trashTicked: return, a trash is running")
            return
        }
        let targets = tickedCopies.map(\.node)
        guard !targets.isEmpty else {
            log.notice("trashTicked: return, nothing ticked")
            return
        }
        guard let engine, let service = app.trash else {
            // Never silent: the press says it did nothing.
            log.error("trashTicked: return, no engine or trash service")
            report("no engine to move the duplicates with", CocoaError(.featureUnsupported))
            app.toasts.info(DuplicatesText.couldntTrash)
            return
        }
        trashing = true
        defer { trashing = false }
        nonisolated(unsafe) let asked = targets
        let plan: DupePlan
        log.notice("trashTicked: planning \(targets.count) copies")
        do {
            plan = try await engine.planDuplicates(targets: asked)
        } catch {
            log.error("trashTicked: return, plan failed: \(String(describing: error), privacy: .public)")
            report("couldn't plan the duplicates trash", error)
            app.toasts.info(DuplicatesText.couldntTrash)
            return
        }
        log.notice("""
            trashTicked: planned \(plan.trash.items.count) items, \(plan.trash.refused.count) refused, \
            \(plan.skipped.count) groups skipped
            """)
        for s in plan.skipped { skips[s.group] = s.reason }
        // Refused items go too: the trash's own plan says why each stays.
        let nodes = plan.trash.items.map(\.node) + plan.trash.refused.map(\.node)
        if nodes.isEmpty {
            log.notice("trashTicked: return, nothing to move")
            // The plan always says why a copy stays; if it ever says
            // nothing, the press still answers.
            if plan.skipped.isEmpty { app.toasts.info(DuplicatesText.couldntTrash) }
            showSkips(plan.skipped, after: false)
            return
        }
        // Each copy is checked again right before it moves, its kept copy
        // too: the confirm sheet may have stayed open a long time.
        let out = await service.trash(nodes, source: Self.source,
                                      verify: { node in try await engine.verifyDuplicate(node: node) })
        log.notice("""
            trashTicked: return, moved \(out.moved.count), skipped \(out.skipped.count), \
            cancelled \(out.cancelled)
            """)
        showSkips(plan.skipped, after: !out.moved.isEmpty || !out.skipped.isEmpty)
    }

    /// Breadcrumbs for the trash (`log show --predicate 'subsystem ==
    /// "app.grain"'`).
    nonisolated static let log = Logger(subsystem: "app.grain", category: "duplicates")

    /// "Skipped Tokyo trip export.mov · The copy Grain was keeping changed —
    /// checked again", or one line per reason with its count.
    private func showSkips(_ skipped: [DupeSkip], after: Bool) {
        guard !skipped.isEmpty else { return }
        var reasons: [(String, Int)] = []
        for s in skipped {
            if let i = reasons.firstIndex(where: { $0.0 == s.reason }) { reasons[i].1 += 1 } else {
                reasons.append((s.reason, 1))
            }
        }
        let text: String
        if skipped.count == 1 {
            text = "Skipped \(group(skipped[0].group)?.name ?? "1 group") · \(skipped[0].reason)"
        } else if reasons.count == 1 {
            text = "\(skipped.count) groups were skipped · \(reasons[0].0)"
        } else {
            text = "\(skipped.count) groups were skipped · "
                + reasons.map { "\($0.0) (\($0.1))" }.joined(separator: ", ")
        }
        if after { app.toasts.enqueue(Toast(text)) } else { app.toasts.info(text) }
    }

    // MARK: - helpers

    private func format(_ b: UInt64) -> String { ByteFormat.string(b, binary: app.settings.binary) }

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }
}

#if DEBUG
extension DuplicatesModel {
    /// The UI audit's duplicates, without an engine that has them.
    func auditSeed(_ page: DupesPage?) {
        reloads += 1
        self.page = page
        status = page?.status
        adopt()
        frees = estimate(tickedCopies)
    }
}
#endif
