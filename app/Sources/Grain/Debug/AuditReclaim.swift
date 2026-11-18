#if DEBUG
import Foundation
@preconcurrency import GrainFFI

/// A Suggestions state the UI audit shows.
enum AuditSuggestions: String, CaseIterable, Sendable {
    /// The list with its header, pills and the admin-only note.
    case list
    /// Nothing to suggest.
    case empty
    /// Before the first page: placeholder rows, the inspector's "Finding
    /// suggestions…" and its grey ring.
    case loading
    /// "Clean N safe items" asking, with "Frees", "Stays" and what was left
    /// out.
    case confirm
    /// A trash rule's detail: an item unticked, one that needs an
    /// administrator, an open app, a date that is unknown.
    case detailTrash
    /// A command rule's detail ("Run docker command…", "By command").
    case detailCommand
    /// The command sheet asking: the exact command, "Affects N items",
    /// "This can't be undone".
    case commandSheet
    /// The command sheet after a Docker run: "Freed X", the Docker note,
    /// the output.
    case commandDone
    /// The command sheet while the tool runs: its output so far, the
    /// 10-minute note, Stop.
    case commandRunning
    /// Stop pressed, the tool not gone yet: "Stopping…", Stop disabled.
    case commandStopping
    /// The command sheet after Stop: "Stopped · freed X", the note.
    case commandStopped
    /// The trash detail with every item unticked: "Frees Zero KB", the
    /// action disabled.
    case detailNothingTicked
    /// "Clean N safe items" moving, Stop pressed: "Stopping after this
    /// item…".
    case trashStopping
    /// Smart groups as ordinary rows beside the packs, "Still reading N
    /// images", the quiet protected line at the end, and "How suggestions
    /// work" open on "How Grain decides" (stage 3b).
    case smart
    /// Spotlight off: the last-opened fallback's quiet note.
    case spotlightOff
    /// "Probably important to you" opened in place: categories, reasons,
    /// "Not sensitive", "Show more".
    case protectedList
    /// "Not sensitive" pressed in that list: its confirmation (final
    /// review I5).
    case notSensitiveAsk
    /// A smart group's detail: "Times opened", "never opened".
    case smartDetail

    /// Whether the state shows the command detail under a command sheet.
    var showsCommandSheet: Bool {
        [.commandSheet, .commandDone, .commandRunning, .commandStopping, .commandStopped].contains(self)
    }
}

/// A Junk files state the UI audit shows.
enum AuditJunk: String, CaseIterable, Sendable {
    /// The three tiers, a command rule with "Run…", the admin-only note.
    case list
    /// A rule open to its items.
    case expanded
    /// No junk left.
    case empty
    /// Before Junk files is read once: placeholder rows, "Finding junk…".
    case loading
}

/// A Your Mac screen the UI audit shows.
enum AuditYourMac: String, CaseIterable, Sendable {
    /// System Data: the four groups, every action, the unattributed line,
    /// the container in the inspector.
    case systemData = "system-data"
    /// System Data before it is measured: placeholder rows, "Measuring…".
    case systemDataLoading = "system-data-loading"
    /// macOS: the sealed parts, Details only.
    case macOS = "macos"
}

/// A Duplicates state the UI audit shows (stage 3c).
enum AuditDuplicates: String, CaseIterable, Sendable {
    /// Files, Folders, Similar projects and Clones (collapsed), the first
    /// group selected: the keeper, ticked copies, a personal group.
    case list = "duplicates"
    /// A check still running: "Checking for duplicates… 40 %" over the
    /// groups confirmed so far.
    case checking = "duplicates-checking"
    /// No duplicates left.
    case empty = "duplicates-empty"
    /// Every header line at once (purgeable space, the Trash pill,
    /// "Couldn't read N files") over many groups: the footer stays in the
    /// window, at the smallest window height too.
    case tallHeader = "duplicates-tall-header"
}

/// The audit's suggestions: the m3a mockups' rows (with the real disk's
/// long titles), seeded into a `ReclaimModel` without an engine that has
/// them.
@MainActor
enum AuditReclaim {
    static let gb: UInt64 = 1_000_000_000

    private static func row(_ id: String, _ title: String, _ reason: String, _ claim: String, _ source: String,
                            _ safety: SafetyLevel, _ confidence: ConfidenceLevel, _ reclaimable: Double,
                            onDisk: Double? = nil, items: UInt32 = 3, couldntTell: Bool = false) -> SuggestionRow {
        SuggestionRow(id: id, title: title, reason: reason,
                      topEvidence: EvidenceRec(claim: claim, source: source, reliable: true), safety: safety,
                      confidence: confidence, reclaimable: UInt64(reclaimable * Double(gb)),
                      onDisk: UInt64((onDisk ?? reclaimable) * Double(gb)), itemCount: items,
                      couldntTell: couldntTell)
    }

    static let rows: [SuggestionRow] = [
        row("xcode.derived_data:~/Library/Developer/Xcode/DerivedData", "Xcode DerivedData",
            "Rebuilt on the next build", "Build cache", "Xcode rule · 3 signals agree", .safe, .high, 27, onDisk: 28),
        row("caches.apps:~/Library/Caches", "App caches", "Apps rebuild them when needed", "Cache folders",
            "Caches rule", .safe, .high, 14, onDisk: 15),
        row("docker.unused_images:docker", "Docker images not used by any container",
            "Downloaded again with docker pull", "No container uses them", "docker", .review, .medium, 5.4),
        row("projects.dependencies:~/Developer", "Dependencies in idle projects",
            "Downloaded again with npm install", "Git untouched for 9 months", "git · 14 projects", .review,
            .medium, 11.2, items: 14),
        row("apps.unused:/Applications/MATLAB_R2026b.app", "MATLAB_R2026b",
            "Not opened in 7 months", "Last opened 12 April", "Spotlight · its data folders have no dates",
            .review, .low, 9.7, onDisk: 10.4, items: 1),
        row("apps.extras:/Applications/GarageBand.app", "Slim GarageBand", "Sound library you can download again",
            "Downloadable content", "GarageBand rule", .review, .medium, 0, items: 1),
        row("apps.unused:/Applications/zoom.us.app", "zoom.us", "Couldn't tell when it was last opened",
            "Last used: unknown", "Spotlight", .review, .low, 1.5, items: 1, couldntTell: true),
        row("apps.unused:/Applications/Microsoft Remote Desktop Beta Preview.app",
            "Microsoft Remote Desktop Beta Preview", "Couldn't tell when it was last opened", "Last used: unknown",
            "Spotlight", .review, .low, 0.4, items: 1, couldntTell: true),
    ]

    /// Smart groups (stage 3b) as the engine words them on the last-opened
    /// fallback ("Fairly sure", never "Sure").
    static let smartRows: [SuggestionRow] = [
        row("smart.screenshots:screenshots", "Screenshots you don't go back to",
            "You usually stop opening screenshots after 6 days. This one is 4 months old and was never reopened.",
            "You usually stop opening screenshots after 6 days.", "Last-opened date", .review, .medium, 1.9,
            items: 412),
        row("smart.ai_images:ai_images", "AI images you made once",
            "You usually stop opening AI images after 3 days. You last opened it 5 months ago.",
            "You usually stop opening AI images after 3 days.", "Last-opened date", .review, .medium, 2.1, items: 96),
        row("smart.downloads_unopened:downloads_unopened", "Downloads you never opened",
            "You usually stop opening PDFs and documents after 12 days. This one arrived 7 months ago, not opened "
                + "since.", "You usually stop opening PDFs and documents after 12 days.", "Last-opened date",
            .review, .medium, 0.8, items: 37),
    ]

    static func page(empty: Bool, smart: Bool = false) -> SuggestionsPage {
        var shown = empty ? [] : rows
        if smart {
            // Ranked like any review row: by what it frees.
            shown.insert(contentsOf: smartRows, at: 4)
        }
        // "Couldn't tell" rows are never in a total.
        let counted = shown.filter { !$0.couldntTell }
        let reclaimable = counted.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let onDisk = counted.reduce(UInt64(0)) { $0 + $1.onDisk }
        let safe = shown.filter { $0.safety == .safe }
        let safeR = safe.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let safeD = safe.reduce(UInt64(0)) { $0 + $1.onDisk }
        return SuggestionsPage(rows: shown, totals: TotalsRec(onDisk: onDisk, reclaimable: reclaimable,
                                                              shared: onDisk - reclaimable),
                               safeTotals: TotalsRec(onDisk: safeD, reclaimable: safeR, shared: safeD - safeR),
                               safeCount: empty ? 0 : 6, purgeable: empty ? 0 : 4 * gb,
                               inTrash: empty ? 0 : 6_200_000_000, needsAdmin: empty ? 0 : 1_700_000_000,
                               junkTicked: TotalsRec(onDisk: safeD, reclaimable: safeR, shared: safeD - safeR),
                               protectedCount: smart ? 312 : 0, pendingImages: smart ? 788 : 0,
                               refreshing: false, stamp: 0,
                               duplicates: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                               combined: TotalsRec(onDisk: onDisk, reclaimable: reclaimable,
                                                   shared: onDisk - reclaimable))
    }

    /// "Probably important to you": two categories, the first with more
    /// than a page, with the real disk's long names and paths.
    static func protectedState() -> ProtectedState {
        func file(_ path: String, _ inode: UInt64, _ reason: String) -> ProtectedItem {
            ProtectedItem(key: ItemKeyRec(path: path, inode: inode), name: URL(filePath: path).lastPathComponent,
                          path: path.replacingOccurrences(of: "/Users/me", with: "~"), reason: reason)
        }
        let docs = "/Users/me/Documents"
        let downloads = "/Users/me/Downloads"
        let identity = (0..<3).map { i in
            file("\(downloads)/Passport scan \(i + 1) – renewal application 2026 (front and back).pdf", 900 + UInt64(i),
                 "Looks like an identity document · text recognised on the Mac")
        }
        let financial = [
            file("\(docs)/Screenshot 2026-03-14 at 09.41.22.png", 910,
                 "Looks like a bank statement · text recognised on the Mac"),
            file("\(downloads)/Form16_FY2025-26_PartB_signed.pdf", 911, "Looks like a tax document · text read on the Mac"),
        ]
        let education = [
            file("\(downloads)/Curriculum Vitae – final version for the graduate programme application.docx", 920,
                 "Looks like a CV · text read on the Mac"),
        ]
        return ProtectedState(categories: [
            ProtectedState.Category(id: "identity", count: 52, items: identity),
            ProtectedState.Category(id: "financial", count: 2, items: financial),
            ProtectedState.Category(id: "education_work", count: 1, items: education),
        ], loaded: true)
    }

    static func safe() -> SafeClean {
        SafeClean(nodes: (1...6).map { NodeRef(generation: 1, id: UInt32($0)) },
                  frees: TotalsRec(onDisk: 43 * gb, reclaimable: 41 * gb, shared: 2 * gb), openApps: ["Slack"],
                  openAppItems: 1, needsAdminItems: 1,
                  stays: ["Your projects and Xcode", "Your apps and their settings"])
    }

    /// "Clean 6 safe items" asking.
    static func confirmation() -> TrashConfirmation {
        let s = safe()
        return TrashConfirmation(bytes: 43 * gb, names: ["Grain-abcdef", "Signal-ghijkl", "WebKit-mnopqr",
                                                          "com.spotify.client", "com.google.Chrome", "Arc"],
                                 frees: s.frees.reclaimable, onDisk: s.frees.onDisk, stays: s.stays,
                                 leftOut: s.leftOutLine)
    }

    private static func item(_ path: String, node: UInt32?, command: String? = nil, _ reclaimable: Double,
                             daysAgo: Int64?, owner: (String, String)? = nil, needsAdmin: Bool = false,
                             ticked: Bool = true, canKeep: Bool = true) -> DetailItem {
        let now = Int64(Date().timeIntervalSince1970)
        return DetailItem(key: ItemKeyRec(path: command.map { "docker:\($0)" } ?? path, inode: UInt64(node ?? 0)),
                          node: node.map { NodeRef(generation: 1, id: $0) }, commandItem: command,
                          name: command ?? URL(filePath: path).lastPathComponent, path: command == nil ? path : "",
                          lastUsed: daysAgo.map { now - $0 * 86_400 }, reclaimable: UInt64(reclaimable * Double(gb)),
                          onDisk: UInt64(reclaimable * Double(gb)), ownerBundleId: owner?.0, ownerName: owner?.1,
                          needsAdmin: needsAdmin, tickedByDefault: ticked && !needsAdmin, canKeep: canKeep,
                          timesOpened: nil, reason: nil)
    }

    static func detail(_ kind: AuditSuggestions) -> DetailState? {
        switch kind {
        case .detailTrash:
            let caches = "/Users/me/Library/Caches"
            let items = [
                item("\(caches)/com.tinyspeck.slackmacgap", node: 21, 8, daysAgo: 2,
                     owner: ("com.tinyspeck.slackmacgap", "Slack")),
                item("\(caches)/com.spotify.client", node: 22, 4, daysAgo: 40),
                item("\(caches)/com.microsoft.VSCode.ShipIt/update.1.96.2", node: 23, 2, daysAgo: nil),
                item("/Library/Caches/com.apple.iconservices.store", node: 24, 0.5, daysAgo: 400, needsAdmin: true),
            ]
            let d = SuggestionDetail(row: rows[1], items: items,
                                     evidence: [EvidenceRec(claim: "Cache folders", source: "Caches rule", reliable: true),
                                                EvidenceRec(claim: "Apps rebuild them", source: "App lens", reliable: true),
                                                EvidenceRec(claim: "Last used: unknown for 1 folder", source: "",
                                                            reliable: false)],
                                     consequence: "Apps may start a little slower once while they rebuild their caches.",
                                     comesBack: .automatically, stays: "Your apps and their settings", action: .trash,
                                     ruleId: "caches.apps", ruleTitle: "App caches", allOrNothing: false)
            let ticked = Set([items[0].key, items[1].key])
            return DetailState(detail: d, ticked: ticked, frees: TotalsRec(onDisk: 12 * gb, reclaimable: 12 * gb, shared: 0),
                               openApps: ["Slack"])
        case .detailCommand:
            let items = [
                item("", node: nil, command: "postgres:15", 1.9, daysAgo: 120),
                item("", node: nil, command: "node:18-bullseye", 1.1, daysAgo: 210),
                item("", node: nil, command: "grain-dev", 2.4, daysAgo: 1),
            ]
            let d = SuggestionDetail(row: rows[2], items: items,
                                     evidence: [EvidenceRec(claim: "No container uses these images", source: "docker",
                                                            reliable: true),
                                                EvidenceRec(claim: "Not pulled or run in 4+ months", source: "docker",
                                                            reliable: true),
                                                EvidenceRec(claim: "Build cache has no reliable date", source: "",
                                                            reliable: false)],
                                     consequence: "The next docker run of these images downloads them again (minutes, a "
                                         + "few GB of bandwidth). Containers and volumes are not touched.",
                                     comesBack: .byCommand(command: "docker pull postgres:15 node:18-bullseye"),
                                     stays: "Containers and volumes",
                                     action: .command(tool: "docker", args: ["image", "rm", "--force"]),
                                     ruleId: "docker.unused_images", ruleTitle: "Docker", allOrNothing: false)
            return DetailState(detail: d, ticked: Set([items[0].key, items[1].key]),
                               frees: TotalsRec(onDisk: 3 * gb, reclaimable: 3 * gb, shared: 0), openApps: [])
        case .smartDetail:
            let docs = "/Users/me/Documents"
            func shot(_ name: String, _ node: UInt32, _ mb: Double, daysAgo: Int64?, opened: UInt32?,
                      _ reason: String?) -> DetailItem {
                var it = item("\(docs)/\(name)", node: node, mb / 1000, daysAgo: daysAgo, ticked: false)
                it.timesOpened = opened
                it.reason = reason
                return it
            }
            let habit = "You usually stop opening screenshots after 6 days."
            let items = [
                shot("Screenshot 2026-07-02 at 14.03.51.png", 101, 4.2, daysAgo: nil, opened: 0,
                     "\(habit) This one arrived 4 months ago, not opened since."),
                shot("Screenshot 2026-06-18 at 10.22.07.png", 102, 3.8, daysAgo: 131, opened: 1,
                     "\(habit) You last opened it 4 months ago."),
                shot("Screenshot 2026-05-30 at 21.47.13 – long name kept by the screenshot tool.png", 103, 5.1,
                     daysAgo: 160, opened: 2, "\(habit) You last opened it 5 months ago."),
                shot("Screenshot 2026-04-11 at 08.15.40.png", 104, 2.9, daysAgo: 200, opened: nil, nil),
            ]
            let d = SuggestionDetail(row: smartRows[0], items: items,
                                     evidence: [EvidenceRec(claim: "You usually stop opening screenshots after 6 days.",
                                                            source: "Last-opened date", reliable: true),
                                                EvidenceRec(claim: "No personal content found · read on the Mac",
                                                            source: "Content", reliable: true)],
                                     consequence: "These screenshots are gone unless you have another copy.",
                                     comesBack: .no,
                                     stays: "Anything you renamed, tagged, filed or keep opening, and anything that "
                                         + "looks personal", action: .trash, ruleId: "smart.screenshots",
                                     ruleTitle: "Screenshots you don't go back to", allOrNothing: false)
            return DetailState(detail: d, ticked: [], frees: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                               openApps: [])
        case .detailNothingTicked:
            guard let d = detail(.detailTrash) else { return nil }
            return DetailState(detail: d.detail, ticked: [], frees: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                               openApps: [])
        default:
            return nil
        }
    }

    /// The trash sheet's progress for `kind` (Stop pressed on item 3 of 6).
    static func progress(_ kind: AuditSuggestions) -> TrashProgress? {
        kind == .trashStopping ? TrashProgress(current: 3, total: 6, stopping: true) : nil
    }

    // MARK: - Junk files

    private static func junkRule(_ id: String, _ title: String, _ explanation: String, stays: String?,
                                 action: ActionRec = .trash, allOrNothing: Bool = false,
                                 _ items: [DetailItem]) -> JunkRule {
        let usable = items.filter { !$0.needsAdmin }
        let r = usable.reduce(UInt64(0)) { $0 + $1.reclaimable }
        let d = usable.reduce(UInt64(0)) { $0 + $1.onDisk }
        return JunkRule(id: id, ruleId: String(id.prefix { $0 != ":" }), title: title, explanation: explanation, stays: stays,
                        totals: TotalsRec(onDisk: d, reclaimable: r, shared: d - r), items: items,
                        action: action, allOrNothing: allOrNothing,
                        tickedByDefault: items.contains { $0.tickedByDefault })
    }

    /// The tiers of the mockup's Junk screen, with the real disk's rules.
    static func junkGroups() -> [JunkGroup] {
        let lib = "/Users/me/Library"
        let dev = "/Users/me/Developer"
        return [
            JunkGroup(tier: .nothingBreaks, rules: [
                junkRule("caches.apps", "App caches", "Data apps keep for speed. Re-created as needed.",
                         stays: "Your apps and their settings",
                         [item("\(lib)/Caches/com.spotify.client", node: 22, 4, daysAgo: 40),
                          item("\(lib)/Caches/com.google.Chrome", node: 23, 8.1, daysAgo: 1),
                          item("/Library/Caches/com.apple.iconservices.store", node: 24, 0.5, daysAgo: nil,
                               needsAdmin: true)]),
                junkRule("xcode.derived_data", "Xcode DerivedData", "Build products Xcode makes again on the next build.",
                         stays: "Your projects and Xcode",
                         [item("\(lib)/Developer/Xcode/DerivedData/Grain-abcdef", node: 11, 14.6, daysAgo: 30)]),
                junkRule("projects.build_output", "Build output in idle projects",
                         "target/, build/ and dist/ folders in projects untouched for 6 months.", stays: "Your source code",
                         [item("\(dev)/old-site/dist", node: 81, 1.3, daysAgo: 300),
                          item("\(dev)/rust-toy/target", node: 82, 4.2, daysAgo: 400)]),
            ]),
            JunkGroup(tier: .comesBack, rules: [
                junkRule("projects.dependencies", "Dependencies in idle projects",
                         "Downloaded again with npm install (or your package manager).", stays: "Your source code",
                         [item("\(dev)/old-site/node_modules", node: 83, 2.2, daysAgo: 300)]),
                junkRule("docker.build_cache", "Docker build cache", "Rebuilt by the next docker build.",
                         stays: "Images, containers and volumes",
                         action: .command(tool: "docker", args: ["builder", "prune", "--force"]), allOrNothing: true,
                         [item("", node: nil, command: "build-cache", 8.6, daysAgo: nil, canKeep: false)]),
            ]),
            JunkGroup(tier: .goneForGood, rules: [
                junkRule("smart.installers_used", "Installers you already used",
                         "Disk images and installer packages in your downloads folder that you already opened, or "
                            + "never opened while you open other downloads there.",
                         stays: "Anything you renamed, tagged, filed or keep opening, and anything that looks personal",
                         [item("/Users/me/Downloads/Xcode_26.dmg", node: 91, 4.1, daysAgo: 90, ticked: false)]),
                junkRule("apps.unused:/Applications/MATLAB_R2026b.app", "MATLAB_R2026b",
                         "Not opened in 7 months.", stays: nil,
                         [item("/Applications/MATLAB_R2026b.app", node: 92, 9.7, daysAgo: 210, ticked: false)]),
                junkRule("apps.extras", "Slim GarageBand", "Sound library you can download again.",
                         stays: "GarageBand",
                         [item("/Library/Application Support/GarageBand", node: 41, 1.2, daysAgo: nil,
                               needsAdmin: true)]),
            ]),
        ]
    }

    static func seedJunk(_ reclaim: ReclaimModel, _ kind: AuditJunk) {
        guard kind != .loading else { return }
        reclaim.auditSeedJunk(kind == .empty ? [] : junkGroups(), page: page(empty: kind == .empty))
    }

    /// The expanded state opens "Build output in idle projects".
    static func prepareJunk(_ model: JunkModel, _ kind: AuditJunk) {
        model.totalsFromEngine = false
        model.adopt()
        if kind == .expanded, let rule = model.rules.first(where: { $0.id == "projects.build_output" }) {
            model.toggleExpanded(rule)
        }
    }

    // MARK: - System Data and macOS

    private static func sys(_ group: SystemGroup, _ name: String, _ explanation: String, _ path: String,
                            _ gbs: Double, _ action: SystemAction, node: UInt32? = nil,
                            targets: [UInt32] = [], suggestions: [String] = []) -> SystemDataItem {
        SystemDataItem(group: group, name: name, explanation: explanation, path: path,
                       bytes: UInt64(gbs * Double(gb)), action: action,
                       node: node.map { NodeRef(generation: 1, id: $0) },
                       targets: targets.map { NodeRef(generation: 1, id: $0) }, suggestionIds: suggestions)
    }

    /// The mockup's System Data, with the real disk's long paths.
    static func systemDataPage() -> SystemDataPage {
        let items = [
            sys(.shrinksOnItsOwn, "Swap and sleep image", "Memory macOS moved to disk. It shrinks when apps quit.",
                "/System/Volumes/VM", 6.4, .details),
            sys(.shrinksOnItsOwn, "Spotlight index", "Makes search fast. macOS rebuilds it automatically.",
                "/System/Volumes/Data/.Spotlight-V100", 1.8, .details),
            sys(.shrinksOnItsOwn, "Apple Intelligence models", "Models macOS downloads and removes as it needs them.",
                "/System/Library/AssetsV2/com_apple_MobileAsset_UAF_FM_GenerativeModels", 4.9, .details),
            sys(.safeToClear, "App caches", "Data apps keep for speed. Re-created as needed.",
                "/Users/me/Library/Caches", 5.2, .trash, node: 50, targets: [51, 52],
                suggestions: ["caches.apps:~/Library/Caches"]),
            sys(.safeToClear, "Logs and crash reports", "App logs and crash reports. Safe to remove.",
                "/Users/me/Library/Logs", 0.6, .trash, node: 53, targets: [54],
                suggestions: ["logs.apps:~/Library/Logs"]),
            sys(.worthReviewing, "Temporary files", "Files apps left in the temporary folder.",
                "/private/var/folders/zz/zyxvpxvq6csfxvn_n0000000000000/T", 3.1, .showInMap, node: 60),
            sys(.worthReviewing, "Docker", "Docker's virtual disk: images, volumes and build cache.",
                "/Users/me/Library/Containers/com.docker.docker/Data/vms/0/data", 9.4, .showInMap, node: 61),
            sys(.needsAdmin, "Other accounts", "Files in other users' home folders. Only an administrator can "
                + "remove them.", "/Users/guest", 2.2, .unlock, node: 70),
            sys(.needsAdmin, "System caches", "Caches macOS keeps for every user. Only an administrator can "
                + "remove them.", "/Library/Caches", 1.3, .unlock, node: 71),
        ]
        let sum = items.reduce(UInt64(0)) { $0 + $1.bytes }
        let unattributed: UInt64 = 1_200_000_000
        let container = ContainerRec(capacity: 994 * gb, free: 103 * gb, purgeable: 21 * gb,
                                     volumes: [VolumeRec(name: "Macintosh HD", roles: ["System"], inUse: 14 * gb),
                                               VolumeRec(name: "Macintosh HD – Data", roles: ["Data"],
                                                         inUse: 846 * gb),
                                               VolumeRec(name: "Preboot", roles: ["Preboot"], inUse: 7 * gb),
                                               VolumeRec(name: "Recovery", roles: ["Recovery"],
                                                         inUse: 1_300_000_000),
                                               VolumeRec(name: "VM", roles: ["VM"], inUse: 6_400_000_000)],
                                     snapshots: ["com.apple.TimeMachine.2026-11-13-090000.local"])
        return SystemDataPage(total: sum + unattributed, unattributed: unattributed, items: items,
                              container: container)
    }

    static func macosItems() -> [SystemDataItem] {
        [
            sys(.shrinksOnItsOwn, "Sealed system volume",
                "A read-only snapshot of macOS, cryptographically verified at every start.", "/", 14.2, .details),
            sys(.shrinksOnItsOwn, "Preboot", "Files needed before macOS starts, plus Cryptexes.",
                "/System/Volumes/Preboot", 7.1, .details),
            sys(.shrinksOnItsOwn, "Recovery", "macOS Recovery, used to repair or reinstall.",
                "/System/Volumes/Recovery", 1.3, .details),
            sys(.shrinksOnItsOwn, "Update", "A downloaded macOS update waiting to install.",
                "/System/Volumes/Update", 0.4, .details),
        ]
    }

    // MARK: - Settings › Cleanup

    /// The Cleanup tab with the real disk's packs: a rule off, a tool that
    /// isn't running, a skipped rule file, two kept items, two put off
    /// with Not now, the notice.
    static func cleanup(_ app: AppModel) -> CleanupSettingsModel {
        func rule(_ id: String, _ title: String, on: Bool = true, _ count: UInt32, problem: String? = nil) -> RuleInfo {
            RuleInfo(id: id, title: title, pack: String(id.prefix { $0 != "." }), on: on, itemCount: count,
                     problem: problem)
        }
        let rules = [
            rule("xcode.derived_data", "Xcode DerivedData", 3),
            rule("xcode.archives", "Old Xcode archives", 0),
            rule("caches.apps", "App caches", 41),
            rule("docker.unused_images", "Docker images not used by any container", 0,
                 problem: "Docker isn't running. Start Docker Desktop to see its images."),
            rule("docker.build_cache", "Docker build cache", 0,
                 problem: "Docker isn't running. Start Docker Desktop to see its images."),
            rule("simulators.unavailable", "Unavailable simulators", 0, problem: "xcrun found no simulators"),
            rule("apps.unused", "Apps you haven't opened in 6 months", on: false, 4),
        ]
        let kept = [
            KeptItem(key: ItemKeyRec(path: "/Applications/MATLAB_R2026b.app", inode: 31), name: "MATLAB_R2026b.app",
                     keptAt: 0),
            KeptItem(key: ItemKeyRec(path: "/Users/me/Library/Caches/com.microsoft.VSCode.ShipIt", inode: 23),
                     name: "com.microsoft.VSCode.ShipIt", keptAt: 0),
        ]
        let model = CleanupSettingsModel(app: app)
        let now = Int64(Date().timeIntervalSince1970)
        let notNow = [
            NotNowItem(key: ItemKeyRec(path: "/Users/me/Library/Caches/com.spotify.client", inode: 22),
                       name: "com.spotify.client", until: now + 21 * 86_400),
            NotNowItem(key: ItemKeyRec(path: "/Users/me/Developer/old-site/node_modules", inode: 83),
                       name: "node_modules", until: now + 29 * 86_400),
        ]
        let notSensitive = [
            NotSensitiveItem(key: ItemKeyRec(path: "/Users/me/Documents/Screenshot 2026-03-14 at 09.41.22.png",
                                             inode: 910),
                             name: "Screenshot 2026-03-14 at 09.41.22.png", current: true),
            NotSensitiveItem(key: ItemKeyRec(path: "/Users/me/Downloads/Form16_FY2025-26_PartB_signed.pdf", inode: 911),
                             name: "Form16_FY2025-26_PartB_signed.pdf", current: false),
        ]
        model.auditSeed(RulesPage(rules: rules, loadErrors: ["mine.toml:3: unknown key `globs`"], kept: kept,
                                  notNow: notNow, notSensitive: notSensitive),
                        notice: nil, learning: true)
        return model
    }

    static func seedYourMac(_ reclaim: ReclaimModel) {
        reclaim.auditSeedSystem(systemDataPage(), macos: macosItems())
    }

    static func seed(_ reclaim: ReclaimModel, _ kind: AuditSuggestions) {
        guard kind != .loading else { return }
        let shown: AuditSuggestions = kind.showsCommandSheet ? .detailCommand : kind
        let smart = [.smart, .spotlightOff, .protectedList, .notSensitiveAsk, .smartDetail].contains(kind)
        let list = [.protectedList, .notSensitiveAsk].contains(kind) ? protectedState() : nil
        reclaim.auditSeed(page: page(empty: kind == .empty, smart: smart), safe: kind == .empty ? nil : safe(),
                          detail: detail(shown), protected: list,
                          askingNotSensitive: kind == .notSensitiveAsk ? list?.categories.first?.items.first : nil)
    }

    /// Pass 1's outcome for `kind`: Spotlight off with the last-opened
    /// fallback in the Spotlight-off state.
    static func relevance(_ app: AppModel, _ reclaim: ReclaimModel, _ kind: AuditSuggestions) -> RelevanceScheduler {
        let scheduler = RelevanceScheduler(app: app, reclaim: reclaim)
        scheduler.auditSeed(spotlightOff: kind == .spotlightOff, fallback: kind == .spotlightOff)
        return scheduler
    }

    /// The command sheet of `kind`, over the command detail, without
    /// running anything.
    static func seedCommand(_ model: SuggestionsModel, _ kind: AuditSuggestions) {
        guard kind.showsCommandSheet, let d = detail(.detailCommand) else { return }
        model.commandRequest = CommandRequest(ruleId: d.detail.ruleId, title: d.detail.row.title, tool: "docker",
                                              items: d.tickedItems.compactMap(\.commandItem), allOrNothing: false,
                                              stays: d.detail.stays)
        let plan = CommandPlan(ruleId: d.detail.ruleId, toolPath: "/usr/local/bin/docker",
                               args: ["image", "rm", "--force"] + d.tickedItems.compactMap(\.commandItem),
                               items: d.tickedItems, estimated: 3 * gb, undoable: false, allOrNothing: false)
        let output = ["Untagged: postgres:15", "Deleted: sha256:4f6b1a0c2e9d", "Untagged: node:18-bullseye",
                      "Deleted: sha256:9a2c7e5b1d03"]
        switch kind {
        case .commandSheet:
            model.commandSheet?.auditSeed(.ready(plan))
        case .commandRunning:
            model.commandSheet?.auditSeed(.running(plan), lines: Array(output.prefix(3)))
        case .commandStopping:
            model.commandSheet?.auditSeed(.running(plan), lines: Array(output.prefix(3)), stopping: true)
        case .commandStopped:
            model.commandSheet?.auditSeed(.done(plan, CommandResult(exit: 15, freed: 1_400_000_000,
                                                                    output: output.prefix(2).joined(separator: "\n"),
                                                                    stopped: true)))
        default:
            model.commandSheet?.auditSeed(.done(plan, CommandResult(exit: 0, freed: 2_900_000_000,
                                                                    output: output.joined(separator: "\n"))))
        }
    }
}

// MARK: - Duplicates and Settings › Categories (stage 3c)

extension AuditReclaim {
    private static func dupeCopy(_ id: UInt32, _ path: String, keeps: Bool = false, ticked: Bool? = nil,
                                 daysAgo: Double) -> DupeCopy {
        DupeCopy(node: NodeRef(generation: 1, id: id), path: path, keeps: keeps, ticked: ticked ?? !keeps,
                 canRemove: !keeps, modified: Int64(Date().timeIntervalSince1970 - daysAgo * 86_400))
    }

    private static func dupeGroup(_ key: String, _ kind: DupeKindRec, _ name: String, _ each: Double,
                                  _ category: GrainCategory, personal: PersonalRec = .clear,
                                  _ copies: [DupeCopy]) -> DupeGroupRow {
        let bytes = UInt64(each * Double(gb))
        let removable = UInt64(copies.filter { !$0.keeps }.count)
        // A clone frees only its private bytes.
        let frees = kind == .clone ? bytes / 20 : bytes * removable
        return DupeGroupRow(key: key, kind: kind, name: name, bytesEach: bytes, copies: copies, frees: frees,
                            personal: personal, category: category.rawValue)
    }

    /// The mockup's groups, with the real disk's long names and deep paths.
    static func duplicateGroups() -> [DupeGroupRow] {
        [
            dupeGroup("f:tokyo", .file, "Tokyo trip export.mov", 2.1, .videos, [
                dupeCopy(101, "~/Movies/Exports/Tokyo trip export.mov", keeps: true, daysAgo: 40),
                dupeCopy(102, "~/Desktop/Tokyo trip export.mov", daysAgo: 38),
                dupeCopy(103, "~/Downloads/Tokyo trip export.mov", daysAgo: 38),
            ]),
            dupeGroup("f:xcode", .file, "Xcode_26.dmg", 4.1, .archives, [
                dupeCopy(104, "~/Downloads/Xcode_26.dmg", keeps: true, daysAgo: 90),
                dupeCopy(105, "~/Library/Mobile Documents/com~apple~CloudDocs/Installers/Xcode_26.dmg",
                         daysAgo: 120),
            ]),
            dupeGroup("f:passport", .file, "Passport scan 2026 (front and back, high resolution).pdf", 0.012,
                      .documents, personal: .personal, [
                          dupeCopy(106, "~/Documents/Personal/Travel/Passport scan 2026 (front and back, high "
                              + "resolution).pdf", keeps: true, ticked: false, daysAgo: 300),
                          dupeCopy(107, "~/Downloads/Passport scan 2026 (front and back, high resolution).pdf",
                                   ticked: false, daysAgo: 300),
                      ]),
            dupeGroup("d:wedding", .folder, "Wedding photos – originals", 6.8, .photos, [
                dupeCopy(108, "~/Pictures/Wedding photos – originals", keeps: true, daysAgo: 700),
                dupeCopy(109, "/Volumes/Backup/Pictures/Wedding photos – originals", daysAgo: 690),
            ]),
            dupeGroup("c:matlab", .clone, "toolbox_cache_R2026b_maci64_full_index.db", 3.4, .developer, [
                dupeCopy(110, "~/Library/Application Support/MathWorks/MATLAB/R2026b/toolbox_cache/maci64/"
                    + "toolbox_cache_R2026b_maci64_full_index.db", keeps: true, ticked: false, daysAgo: 20),
                dupeCopy(111, "~/Library/Application Support/MathWorks/MATLAB/R2026a/toolbox_cache/maci64/"
                    + "toolbox_cache_R2026b_maci64_full_index.db", ticked: false, daysAgo: 200),
            ]),
        ]
    }

    static func similarProjects() -> [SimilarProjectsRow] {
        [
            SimilarProjectsRow(key: "s:storefront", folders: [
                dupeCopy(120, "~/Developer/Storefront", ticked: false, daysAgo: 3),
                dupeCopy(121, "~/Developer/old/Storefront copy (before the 2026 redesign)", ticked: false,
                         daysAgo: 400),
            ], newestPath: "~/Developer/Storefront", reason: "Same first commit"),
        ]
    }

    /// The Duplicates page `kind` shows.
    static func duplicatesPage(_ kind: AuditDuplicates) -> DupesPage {
        let groups: [DupeGroupRow] = switch kind {
        case .list: duplicateGroups()
        case .tallHeader: [eightCopies()] + (0..<8).flatMap { _ in duplicateGroups() }.enumerated().map { i, g in
                var g = g
                g.key = "\(g.key)-\(i)"
                return g
            }
        case .checking: Array(duplicateGroups().prefix(2))
        case .empty: []
        }
        let similar = kind == .list || kind == .tallHeader ? similarProjects() : []
        let frees = groups.reduce(UInt64(0)) { $0 + $1.frees }
        let status = DupesStatus(checking: kind == .checking, percent: kind == .checking ? 40 : 100,
                                 unreadable: kind == .list || kind == .tallHeader ? 34 : 0, stamp: 1)
        // The real disk's header: part of what the copies use is shared
        // with other files, so the on-disk line shows too.
        let shared = kind == .tallHeader ? frees / 3 : 0
        return DupesPage(groups: groups, similar: similar,
                         totals: TotalsRec(onDisk: frees + shared, reclaimable: frees, shared: shared), status: status,
                         strategy: .recommended)
    }

    /// A group of eight copies still being checked for personal files
    /// (its line over the copies), first in the list so it shows.
    private static func eightCopies() -> DupeGroupRow {
        let name = "IMG_4521 (edited, exported for the family album).heic"
        let places = ["Pictures/Exports", "Desktop", "Downloads", "Documents/Family", "Pictures/Album/2026",
                      "Library/Mobile Documents/com~apple~CloudDocs/Photos", "Documents/Old Mac/Pictures", "Movies"]
        let copies = places.enumerated().map { i, place in
            dupeCopy(140 + UInt32(i), "~/\(place)/\(name)", keeps: i == 0, daysAgo: 30 + Double(i))
        }
        return dupeGroup("f:img4521", .file, name, 0.009, .photos, personal: .checking, copies)
    }

    /// The Categories tab: three rules (one with a long folder path), the
    /// report of what's still in Other.
    static func categories(_ app: AppModel) -> CategoriesSettingsModel {
        let model = CategoriesSettingsModel(app: app)
        let rules = [
            CategoryRuleRec(id: "r1", kind: .folderIs, value: "~/Library/Application Support/MathWorks/MATLAB/R2026b",
                            target: GrainCategory.developer.rawValue, subgroup: "MATLAB", moves: 18 * gb),
            CategoryRuleRec(id: "r2", kind: .extensionIs, value: "braw, r3d", target: GrainCategory.videos.rawValue,
                            subgroup: "Renders", moves: 4_200_000_000),
            CategoryRuleRec(id: "r3", kind: .nameContains, value: "invoice", target: GrainCategory.documents.rawValue,
                            subgroup: nil, moves: 120_000_000),
        ]
        let targets = GrainCategory.allCases.filter {
            ![.macOS, .systemInternals, .otherAccounts, .unattributed].contains($0)
        }
        let report = OtherReportRec(otherBytes: 31 * gb, usedBytes: 846 * gb, folders: [
            OtherFolder(node: NodeRef(generation: 1, id: 130), path: "~/Library/Containers/com.docker.docker/Data",
                        bytes: 9_400_000_000),
            OtherFolder(node: NodeRef(generation: 1, id: 131),
                        path: "~/Library/Application Support/Antigravity IDE/User/workspaceStorage",
                        bytes: 3_100_000_000),
            OtherFolder(node: NodeRef(generation: 1, id: 132), path: "~/Downloads", bytes: 1_200_000_000),
        ], extensions: [
            OtherExt(ext: "vmdk", bytes: 6_400_000_000), OtherExt(ext: "bin", bytes: 2_100_000_000),
            OtherExt(ext: "dat", bytes: 900_000_000),
        ])
        model.auditSeed(rules: rules, targets: targets, notice: nil, report: report)
        return model
    }
}
#endif
