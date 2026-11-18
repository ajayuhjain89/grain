import Foundation
@preconcurrency import GrainFFI
@testable import Grain

/// `FakeEngine`'s Suggestions, Junk files, command runs and System Data:
/// the numbers of `docs/mockups/m3a` (three-numbers option A: "You could
/// free 58 GB of 61 GB on disk · 3 GB is shared with other files", "Clean
/// 6 safe items · 41 GB", "Also 4.0 GB purgeable"), with Keep / Not now
/// and trashes that take items out, as the engine's overrides do.
///
/// Rows (reclaimable / on disk):
/// - Xcode DerivedData, safe: Grain 2.4 / 2.4, Signal 14.6 / 15.6, WebKit 10 / 10
/// - App caches, safe: Slack 8 / 8.5, Spotify 4 / 4.5, Chrome 2 / 2, and
///   icon services 0.5 under `/Library` (needs an administrator)
/// - Docker images, review, command: postgres:15 1.9, node:18-bullseye 1.1, grain-dev 2.4
/// - Docker build cache, review, command, all-or-nothing: 8.6
/// - MATLAB, review, low confidence: 3 / 4, unticked by default
/// - Slim GarageBand, review: 1.2 GB that needs an administrator (a row
///   at Zero KB, as the real disk shows)
/// - zoom.us, review, low confidence, "Couldn't tell": 1.5, never in a total
final class FakeReclaim: @unchecked Sendable {
    static let gb: UInt64 = 1_000_000_000

    struct Rule {
        var id: String
        var title: String
        var reason: String
        var evidence: [EvidenceRec]
        var safety: SafetyLevel
        var confidence: ConfidenceLevel
        var ruleId: String
        var ruleTitle: String
        var action: ActionRec
        var comesBack: ComesBackRec
        var consequence: String
        var stays: String?
        var allOrNothing = false
        /// An app with no last-used date: the "Couldn't tell" line.
        var couldntTell = false
        /// Listed in Junk files under this tier; `nil`: Suggestions only.
        var tier: JunkTier?
        var items: [DetailItem]
    }

    private let lock = NSLock()
    private var _rules: [Rule]
    /// Kept or not-now items, as the engine's overrides.
    private var _hidden: [ItemKeyRec: String] = [:]
    /// When each not-now item comes back (seconds since 1970).
    private var _until: [ItemKeyRec: Int64] = [:]
    /// Rules turned off in Settings › Cleanup (by rule id).
    private var _off: Set<String> = []
    /// Why a rule finds nothing (by rule id).
    private var _problems: [String: String] = ["simulators.unavailable": "xcrun found no simulators"]
    /// User rule files that were skipped.
    private var _loadErrors: [String] = []

    init() { _rules = Self.fixture() }

    // MARK: - fixture ids, for the tests

    static let derivedData = "xcode.derived_data:~/Library/Developer/Xcode/DerivedData"
    static let appCaches = "caches.apps:~/Library/Caches"
    static let dockerImages = "docker.unused_images:docker"
    static let buildCache = "docker.build_cache:docker"
    static let matlab = "apps.unused:/Applications/MATLAB_R2024a.app"
    static let garageBand = "apps.extras:/Applications/GarageBand.app"
    static let zoom = "apps.unused:/Applications/zoom.us.app"

    static func node(_ id: UInt32) -> NodeRef { NodeRef(generation: 1, id: id) }
    static func key(_ path: String) -> ItemKeyRec { ItemKeyRec(path: path, inode: 1) }

    /// The 2.4 GB DerivedData folder.
    static let grainDerived = key("/Users/me/Library/Developer/Xcode/DerivedData/Grain-abcdef")
    /// Slack's cache: Slack (`com.tinyspeck.slackmacgap`) owns it.
    static let slackCache = key("/Users/me/Library/Caches/com.tinyspeck.slackmacgap")
    /// The App caches item that needs an administrator.
    static let iconServices = key("/Library/Caches/com.apple.iconservices.store")
    static let slackBundle = "com.tinyspeck.slackmacgap"
    static let matlabNode = node(31)
    static let matlabKey = key("/Applications/MATLAB_R2024a.app")

    // MARK: - engine methods

    var rules: [Rule] { lock.withLock { _rules } }

    /// Pages say a newer one is on its way (`SuggestionsPage.refreshing`).
    var refreshing: Bool {
        get { lock.withLock { _refreshing } }
        set { lock.withLock { _refreshing = newValue } }
    }
    private var _refreshing = false

    /// Rule `id` now lists only its first `n` items, as a page the engine
    /// installed in the background would.
    func keepFirst(_ n: Int, of id: String) {
        lock.withLock {
            guard let at = _rules.firstIndex(where: { $0.id == id }) else { return }
            _rules[at].items = Array(_rules[at].items.prefix(n))
        }
    }

    /// The rules with kept and not-now items left out; a rule left with
    /// no items isn't listed.
    private func visible() -> [Rule] {
        lock.withLock {
            _rules.compactMap { rule in
                guard !_off.contains(rule.ruleId) else { return nil }
                var r = rule
                r.items = rule.items.filter { _hidden[$0.key] == nil }
                return r.items.isEmpty ? nil : r
            }
        }
    }

    private static func sums(_ items: [DetailItem]) -> TotalsRec {
        let usable = items.filter { !$0.needsAdmin }
        let reclaimable = usable.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let onDisk = usable.reduce(UInt64(0)) { $0 + $1.onDisk }
        return TotalsRec(onDisk: onDisk, reclaimable: reclaimable, shared: onDisk - reclaimable)
    }

    private static func row(_ r: Rule) -> SuggestionRow {
        let t = sums(r.items)
        return SuggestionRow(id: r.id, title: r.title, reason: r.reason, topEvidence: r.evidence[0], safety: r.safety,
                             confidence: r.confidence, reclaimable: t.reclaimable, onDisk: t.onDisk,
                             itemCount: UInt32(r.items.count), couldntTell: r.couldntTell)
    }

    func page() -> SuggestionsPage {
        let rules = visible()
        // "Couldn't tell" rows are listed, never in a total.
        let all = rules.filter { !$0.couldntTell }.flatMap(\.items)
        let safe = rules.filter { $0.safety == .safe }.flatMap(\.items)
        let admin = all.filter(\.needsAdmin).reduce(UInt64(0)) { $0 + $1.reclaimable }
        let junkTicked = rules.filter { $0.tier != nil && !$0.couldntTell }.flatMap(\.items)
            .filter { $0.tickedByDefault }
        return SuggestionsPage(rows: rules.map(Self.row), totals: Self.sums(all), safeTotals: Self.sums(safe),
                               safeCount: UInt32(safe.filter { !$0.needsAdmin }.count), purgeable: 4 * Self.gb,
                               inTrash: 6_200_000_000, needsAdmin: admin,
                               junkTicked: Self.sums(junkTicked), protectedCount: 0, pendingImages: 0,
                               refreshing: refreshing, stamp: 0,
                               duplicates: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                               combined: Self.sums(all))
    }

    func detail(_ id: String) throws -> SuggestionDetail {
        guard let r = visible().first(where: { $0.id == id }) else { throw FfiError.NotFound(path: id) }
        return SuggestionDetail(row: Self.row(r), items: r.items, evidence: r.evidence, consequence: r.consequence,
                                comesBack: r.comesBack, stays: r.stays, action: r.action, ruleId: r.ruleId,
                                ruleTitle: r.ruleTitle, allOrNothing: r.allOrNothing)
    }

    func junk() -> [JunkGroup] {
        let rules = visible()
        return [JunkTier.nothingBreaks, .comesBack, .goneForGood].compactMap { tier in
            let these = rules.filter { $0.tier == tier }.map { r in
                JunkRule(id: r.ruleId, ruleId: r.ruleId, title: r.ruleTitle, explanation: r.reason, stays: r.stays,
                         totals: Self.sums(r.items), items: r.items, action: r.action, allOrNothing: r.allOrNothing,
                         tickedByDefault: r.items.contains { $0.tickedByDefault })
            }
            return these.isEmpty ? nil : JunkGroup(tier: tier, rules: these)
        }
    }

    /// The items' sums, each node once (the fixture has no shared blocks
    /// between items).
    func totals(_ nodes: [NodeRef]) -> TotalsRec {
        let wanted = Set(nodes)
        var seen = Set<NodeRef>()
        let items = rules.flatMap(\.items).filter { item in
            guard let n = item.node, wanted.contains(n) else { return false }
            return seen.insert(n).inserted
        }
        let reclaimable = items.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let onDisk = items.reduce(UInt64(0)) { $0 + $1.onDisk }
        return TotalsRec(onDisk: onDisk, reclaimable: reclaimable, shared: onDisk - reclaimable)
    }

    func hide(_ key: ItemKeyRec, as why: String) throws {
        guard let item = rules.flatMap(\.items).first(where: { $0.key == key }) else {
            throw FfiError.NotFound(path: key.path)
        }
        guard item.canKeep else { throw FfiError.Invalid(message: "the command removes it anyway") }
        lock.withLock {
            _hidden[key] = why
            _until[key] = Int64(Date().timeIntervalSince1970) + 30 * 86_400
        }
    }

    // MARK: - Settings › Cleanup

    /// Script why `ruleId` finds nothing (`nil`: it works).
    func setProblem(_ ruleId: String, _ problem: String?) { lock.withLock { _problems[ruleId] = problem } }
    func setLoadErrors(_ errors: [String]) { lock.withLock { _loadErrors = errors } }

    /// Every rule by its pack (the rule id's first part), what it finds,
    /// its problem; the skipped files; the kept items.
    func rulesPage() -> RulesPage {
        lock.withLock {
            var infos: [RuleInfo] = []
            for rule in _rules where !infos.contains(where: { $0.id == rule.ruleId }) {
                let count = rule.items.filter { _hidden[$0.key] == nil }.count
                let problem = _problems[rule.ruleId] ?? nil
                infos.append(RuleInfo(id: rule.ruleId, title: rule.ruleTitle,
                                      pack: String(rule.ruleId.prefix { $0 != "." }), on: !_off.contains(rule.ruleId),
                                      itemCount: problem == nil ? UInt32(count) : 0, problem: problem))
            }
            infos.append(RuleInfo(id: "simulators.unavailable", title: "Unavailable simulators", pack: "simulators",
                                  on: !_off.contains("simulators.unavailable"), itemCount: 0,
                                  problem: _problems["simulators.unavailable"] ?? nil))
            let kept = _hidden.filter { $0.value == "keep" }.keys.sorted { $0.path < $1.path }.map {
                KeptItem(key: $0, name: URL(filePath: $0.path).lastPathComponent, keptAt: 0)
            }
            let notNow = _hidden.filter { $0.value == "notNow" }.keys.sorted { $0.path < $1.path }.map {
                NotNowItem(key: $0, name: URL(filePath: $0.path).lastPathComponent, until: _until[$0] ?? 0)
            }
            return RulesPage(rules: infos, loadErrors: _loadErrors, kept: kept, notNow: notNow, notSensitive: [])
        }
    }

    func setEnabled(_ ruleId: String, on: Bool) throws {
        try lock.withLock {
            guard _rules.contains(where: { $0.ruleId == ruleId }) || ruleId == "simulators.unavailable" else {
                throw FfiError.NotFound(path: ruleId)
            }
            if on { _off.remove(ruleId) } else { _off.insert(ruleId) }
        }
    }

    func clear(_ key: ItemKeyRec) { _ = lock.withLock { _hidden.removeValue(forKey: key) } }

    /// The trashed nodes are gone from every rule (a trash elsewhere).
    func remove(_ nodes: [NodeRef]) {
        let gone = Set(nodes)
        lock.withLock {
            for i in _rules.indices { _rules[i].items.removeAll { $0.node.map(gone.contains) ?? false } }
        }
    }

    func planCommand(_ ruleId: String, items: [String]) throws -> CommandPlan {
        guard let r = visible().first(where: { $0.ruleId == ruleId }) else { throw FfiError.NotFound(path: ruleId) }
        guard case let .command(_, args) = r.action else { throw FfiError.Invalid(message: "not a command rule") }
        let picked = r.allOrNothing ? r.items : r.items.filter { $0.commandItem.map(items.contains) ?? false }
        guard !picked.isEmpty else { throw FfiError.Invalid(message: "nothing ticked") }
        let ids = r.allOrNothing ? [] : picked.compactMap(\.commandItem)
        return CommandPlan(ruleId: ruleId, toolPath: "/usr/local/bin/docker", args: args + ids, items: picked,
                           estimated: picked.reduce(0) { $0 + $1.reclaimable }, undoable: false,
                           allOrNothing: r.allOrNothing)
    }

    func measure(_ ruleId: String) throws -> UInt64 {
        guard let r = rules.first(where: { $0.ruleId == ruleId }) else { throw FfiError.NotFound(path: ruleId) }
        return r.items.reduce(0) { $0 + $1.reclaimable }
    }

    /// A run that exits 0 removes the rule's items whose ids it was given
    /// (all of an all-or-nothing rule's).
    func record(_ rec: CommandRunRec) -> HistoryEntry {
        if rec.exit == 0 {
            lock.withLock {
                for i in _rules.indices where _rules[i].ruleId == rec.ruleId {
                    let all = _rules[i].allOrNothing
                    _rules[i].items.removeAll { all || ($0.commandItem.map(rec.args.contains) ?? false) }
                }
            }
        }
        let freed = rec.exit == 0 || rec.stopped ? rec.bytesBefore - min(rec.bytesBefore, rec.bytesAfter) : 0
        return HistoryEntry(kind: .command, id: "c\(rec.ruleId)", time: 0, source: rec.ruleId, originalPath: "",
                            trashPath: "", bytes: freed, reclaimable: freed, dev: 0, inode: 0, putBackAt: nil,
                            command: ["docker"] + rec.args, exit: rec.exit, stopped: rec.stopped)
    }

    // MARK: - System Data and macOS (design plan §23, §27)

    func systemData() -> SystemDataPage {
        let items = [
            SystemDataItem(group: .shrinksOnItsOwn, name: "Swap", explanation: "Memory macOS moved to disk. It shrinks when apps quit.",
                           path: "/System/Volumes/VM", bytes: 4 * Self.gb, action: .details, node: nil, targets: [], suggestionIds: []),
            SystemDataItem(group: .safeToClear, name: "App caches", explanation: "Apps rebuild them when needed.",
                           path: "~/Library/Caches", bytes: 6 * Self.gb, action: .trash, node: Self.node(50),
                           targets: [Self.node(21), Self.node(22), Self.node(23)], suggestionIds: [Self.appCaches]),
            SystemDataItem(group: .worthReviewing, name: "App data", explanation: "Settings and data of your apps.",
                           path: "~/Library/Application Support", bytes: 9 * Self.gb, action: .showInMap,
                           node: Self.node(60), targets: [], suggestionIds: []),
            SystemDataItem(group: .needsAdmin, name: "System logs",
                           explanation: "Logs macOS keeps. Only an administrator can remove them.",
                           path: "/private/var/log", bytes: 2 * Self.gb, action: .unlock, node: Self.node(70), targets: [], suggestionIds: []),
        ]
        let container = ContainerRec(capacity: 994 * Self.gb, free: 103 * Self.gb, purgeable: 4 * Self.gb,
                                     volumes: [VolumeRec(name: "Macintosh HD", roles: ["System"], inUse: 12 * Self.gb),
                                               VolumeRec(name: "Data", roles: ["Data"], inUse: 860 * Self.gb),
                                               VolumeRec(name: "VM", roles: ["VM"], inUse: 4 * Self.gb)],
                                     snapshots: [])
        return SystemDataPage(total: 22 * Self.gb, unattributed: Self.gb, items: items, container: container)
    }

    func macosItems() -> [SystemDataItem] {
        [
            SystemDataItem(group: .shrinksOnItsOwn, name: "macOS", explanation: "The sealed system volume. It can't be changed.",
                           path: "/", bytes: 12 * Self.gb, action: .details, node: nil, targets: [], suggestionIds: []),
            SystemDataItem(group: .shrinksOnItsOwn, name: "Recovery", explanation: "Starts your Mac when macOS can't.",
                           path: "/System/Volumes/Recovery", bytes: Self.gb, action: .details, node: nil, targets: [], suggestionIds: []),
        ]
    }

    // MARK: - the fixture

    private static func item(_ path: String, node: UInt32? = nil, command: String? = nil, _ reclaimable: Double,
                             onDisk: Double? = nil, lastUsed: Int64? = nil, owner: (String, String)? = nil,
                             needsAdmin: Bool = false, ticked: Bool = true, canKeep: Bool = true) -> DetailItem {
        let name = command ?? URL(filePath: path).lastPathComponent
        return DetailItem(key: key(command.map { "docker:\($0)" } ?? path), node: node.map(Self.node), commandItem: command,
                          name: name, path: command == nil ? path : "", lastUsed: lastUsed,
                          reclaimable: UInt64(reclaimable * Double(gb)),
                          onDisk: UInt64((onDisk ?? reclaimable) * Double(gb)), ownerBundleId: owner?.0,
                          ownerName: owner?.1, needsAdmin: needsAdmin, tickedByDefault: ticked && !needsAdmin,
                          canKeep: canKeep, timesOpened: nil, reason: nil)
    }

    private static func fixture() -> [Rule] {
        let dd = "/Users/me/Library/Developer/Xcode/DerivedData"
        let caches = "/Users/me/Library/Caches"
        let month: Int64 = 30 * 86_400
        let now = Int64(Date().timeIntervalSince1970)
        return [
            Rule(id: derivedData, title: "Xcode DerivedData", reason: "Rebuilt on the next build",
                 evidence: [EvidenceRec(claim: "Build cache", source: "Xcode rule", reliable: true)], safety: .safe,
                 confidence: .high, ruleId: "xcode.derived_data", ruleTitle: "Xcode DerivedData", action: .trash,
                 comesBack: .automatically, consequence: "Xcode rebuilds it on the next build.",
                 stays: "Your projects and Xcode", tier: .nothingBreaks,
                 items: [item("\(dd)/Grain-abcdef", node: 11, 2.4, lastUsed: now - month),
                         item("\(dd)/Signal-ghijkl", node: 12, 14.6, onDisk: 15.6, lastUsed: now - 2 * month),
                         item("\(dd)/WebKit-mnopqr", node: 13, 10, lastUsed: now - 3 * month)]),
            Rule(id: appCaches, title: "App caches", reason: "Apps rebuild them when needed",
                 evidence: [EvidenceRec(claim: "Cache folders", source: "Caches rule", reliable: true)], safety: .safe,
                 confidence: .high, ruleId: "caches.apps", ruleTitle: "App caches", action: .trash,
                 comesBack: .automatically, consequence: "Apps may start a little slower once.",
                 stays: "Your apps and their settings", tier: .nothingBreaks,
                 items: [item("\(caches)/com.tinyspeck.slackmacgap", node: 21, 8, onDisk: 8.5,
                              owner: (slackBundle, "Slack")),
                         item("\(caches)/com.spotify.client", node: 22, 4, onDisk: 4.5,
                              owner: ("com.spotify.client", "Spotify")),
                         item("\(caches)/com.google.Chrome", node: 23, 2, owner: ("com.google.Chrome", "Google Chrome")),
                         item("/Library/Caches/com.apple.iconservices.store", node: 24, 0.5, needsAdmin: true)]),
            Rule(id: dockerImages, title: "Docker images not used by any container",
                 reason: "Downloaded again with docker pull",
                 evidence: [EvidenceRec(claim: "No container uses them", source: "docker", reliable: true)],
                 safety: .review, confidence: .medium, ruleId: "docker.unused_images", ruleTitle: "Docker",
                 action: .command(tool: "docker", args: ["image", "rm", "--force"]),
                 comesBack: .byCommand(command: "docker pull"),
                 consequence: "The next docker run of these images downloads them again.",
                 stays: "Containers and volumes", tier: .comesBack,
                 items: [item("", command: "postgres:15", 1.9, lastUsed: now - 4 * month),
                         item("", command: "node:18-bullseye", 1.1, lastUsed: now - 7 * month),
                         item("", command: "grain-dev", 2.4, lastUsed: now - 86_400)]),
            Rule(id: buildCache, title: "Docker build cache", reason: "Rebuilt by the next docker build",
                 evidence: [EvidenceRec(claim: "Build cache has no reliable date", source: "docker", reliable: false)],
                 safety: .review, confidence: .medium, ruleId: "docker.build_cache", ruleTitle: "Docker build cache",
                 action: .command(tool: "docker", args: ["builder", "prune", "--force"]),
                 comesBack: .byCommand(command: "docker build"), consequence: "The next build takes longer.",
                 stays: "Images, containers and volumes", allOrNothing: true, tier: .comesBack,
                 items: [item("", command: "build-cache", 8.6, canKeep: false)]),
            Rule(id: matlab, title: "MATLAB", reason: "Not opened in 7 months",
                 evidence: [EvidenceRec(claim: "Last opened 12 April", source: "Spotlight", reliable: true)],
                 safety: .review, confidence: .low, ruleId: "apps.unused", ruleTitle: "Apps you don't use",
                 action: .trash, comesBack: .no, consequence: "You'd need to install MATLAB again.", stays: nil,
                 items: [item("/Applications/MATLAB_R2024a.app", node: 31, 3, onDisk: 4, lastUsed: now - 7 * month,
                              owner: ("com.mathworks.matlab", "MATLAB"), ticked: false)]),
            Rule(id: garageBand, title: "Slim GarageBand", reason: "Sound library you can download again",
                 evidence: [EvidenceRec(claim: "Downloadable content", source: "GarageBand rule", reliable: true)],
                 safety: .review, confidence: .medium, ruleId: "apps.extras", ruleTitle: "App extras", action: .trash,
                 comesBack: .byCommand(command: "GarageBand › Sound Library"),
                 consequence: "GarageBand downloads the sounds again when you use them.", stays: "GarageBand",
                 items: [item("/Library/Application Support/GarageBand", node: 41, 1.2, needsAdmin: true)]),
            Rule(id: zoom, title: "zoom.us", reason: "Couldn't tell when it was last opened",
                 evidence: [EvidenceRec(claim: "Last used: unknown", source: "Spotlight", reliable: false)],
                 safety: .review, confidence: .low, ruleId: "apps.unused", ruleTitle: "Apps you don't use",
                 action: .trash, comesBack: .no, consequence: "You'd need to install zoom.us again.", stays: nil,
                 couldntTell: true,
                 items: [item("/Applications/zoom.us.app", node: 32, 1.5, owner: ("us.zoom.xos", "zoom.us"),
                              ticked: false)]),
        ]
    }
}
