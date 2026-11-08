import Darwin
import Foundation
import Observation
@preconcurrency import GrainFFI

/// How the app moves files: to the Trash, back, and what they are on disk.
/// The app's is `SystemFileMover`; tests use a fake.
protocol FileMover: Sendable {
    /// Move `url` to the Trash; returns where it is now.
    func trash(_ url: URL) throws -> URL
    /// The device and inode at `url` (`lstat`: a symlink is itself).
    func identity(_ url: URL) throws -> (dev: Int64, inode: UInt64)
    /// Move `from` to `to` (Put back, or a move straight back).
    func move(_ from: URL, to: URL) throws
    /// Whether `url` is a real folder (`lstat`: a symlink to one is not, so
    /// a move into it can't be sent somewhere else).
    func isFolder(_ url: URL) -> Bool
}

/// `FileManager.trashItem` and `moveItem`, and `lstat`. Nothing else: Grain
/// never deletes a file itself.
struct SystemFileMover: FileMover {
    func trash(_ url: URL) throws -> URL {
        var resulting: NSURL?
        try FileManager.default.trashItem(at: url, resultingItemURL: &resulting)
        guard let resulting else { throw CocoaError(.fileWriteUnknown) }
        return resulting as URL
    }

    func identity(_ url: URL) throws -> (dev: Int64, inode: UInt64) {
        var st = stat()
        guard lstat(url.path(percentEncoded: false), &st) == 0 else {
            throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .ENOENT)
        }
        return (Int64(st.st_dev), UInt64(st.st_ino))
    }

    func move(_ from: URL, to: URL) throws {
        try FileManager.default.moveItem(at: from, to: to)
    }

    func isFolder(_ url: URL) -> Bool {
        var st = stat()
        return lstat(url.path(percentEncoded: false), &st) == 0 && (st.st_mode & S_IFMT) == S_IFDIR
    }
}

/// An item a trash left alone, and why.
struct TrashSkip: Equatable, Sendable {
    var name: String
    var reason: String
    /// Where it is in the Trash, when it went there and couldn't be moved
    /// back (it changed during the move): it is not where it was.
    var inTrashAt: String?
}

/// What `TrashService.trash` did.
struct TrashOutcome: Equatable {
    /// The log's entries for the items moved (what Undo puts back).
    var entries: [HistoryEntry] = []
    /// The items moved, as recorded.
    var moved: [TrashedItem] = []
    var skipped: [TrashSkip] = []
    /// The confirmation was cancelled: nothing happened.
    var cancelled = false
    /// The disk has no Trash (an external volume).
    var unavailable = false
}

/// What `TrashService.putBack` did.
struct PutBackOutcome: Equatable {
    var putBack: [HistoryEntry] = []
    /// Entries refused, with the reason.
    var refused: [(id: String, reason: String)] = []

    static func == (a: PutBackOutcome, b: PutBackOutcome) -> Bool {
        a.putBack == b.putBack && a.refused.map(\.id) == b.refused.map(\.id)
            && a.refused.map(\.reason) == b.refused.map(\.reason)
    }
}

/// What changed on disk and in the index, for the app to follow.
enum TrashChange {
    /// Items went to the Trash: the index forgot them, `freed` bytes free.
    case trashed(freed: UInt64, entries: [HistoryEntry])
    /// Items came back; `freed` was what their trash had freed.
    case putBack(freed: UInt64, entries: [HistoryEntry])
    /// A Put back's folder can only be read again by a full rescan.
    case rescanNeeded
}

/// Move to Trash and Put back (constraints, "Deletion model"):
/// `plan_trash`, the confirmation above `confirmAboveBytes`, then per item
/// `verify_target` right before `trashItem` and a check that what landed
/// in the Trash is the verified item (else it goes straight back), then
/// `record_trashed` and a toast with Undo.
@MainActor
@Observable
final class TrashService {
    /// The confirmation showing, if any (`answer` replies).
    private(set) var confirmation: TrashConfirmation?

    @ObservationIgnored let engine: any EngineAPI
    @ObservationIgnored let mover: any FileMover
    @ObservationIgnored let toasts: ToastCenter
    @ObservationIgnored let settings: SettingsStore
    /// Told after every change (the app refreshes the disk and the map).
    @ObservationIgnored var onChange: @MainActor (TrashChange) async -> Void
    @ObservationIgnored private var pending: CheckedContinuation<Bool, Never>?

    static let unavailableText = "Couldn't move to the Trash on this disk. Nothing was changed."
    /// An item skipped because its disk has no Trash.
    static let noTrashReason = "Its disk has no Trash"
    static let changedReason = "Changed since the scan"
    /// It went to the Trash as another item than the one checked, and the
    /// move straight back failed.
    static let notMovedBackReason = "Changed during the move; still in the Trash"
    static let putBackText = "Put back where it was"
    /// Put back's folder is gone, or isn't a real folder now (a symlink in
    /// its place).
    nonisolated static let noFolderReason = "The original folder no longer exists"

    init(engine: any EngineAPI, mover: any FileMover = SystemFileMover(), toasts: ToastCenter,
         settings: SettingsStore, onChange: @escaping @MainActor (TrashChange) async -> Void = { _ in }) {
        self.engine = engine
        self.mover = mover
        self.toasts = toasts
        self.settings = settings
        self.onChange = onChange
    }

    private var binary: Bool { settings.binary }

    // MARK: - the confirmation

    /// The sheet's answer: true moves, false cancels.
    func answer(_ move: Bool) {
        let waiting = pending
        pending = nil
        confirmation = nil
        waiting?.resume(returning: move)
    }

    private func confirm(_ ask: TrashConfirmation) async -> Bool {
        // A second trash while one asks cancels the first.
        answer(false)
        confirmation = ask
        return await withCheckedContinuation { pending = $0 }
    }

    // MARK: - trash

    /// Move `nodes` to the Trash; `source` is where it was asked from
    /// ("Disk map", "List", "Gallery"), as Cleanup history shows it.
    /// `shown` is the size the block or row it was asked from shows: when
    /// the plan moves well more (`movesMoreThanShown`: a folder seen in a
    /// scope, such as an app's Apps bytes of a container full of photos),
    /// the confirmation asks with the real size, whatever the threshold.
    @discardableResult
    func trash(_ nodes: [NodeRef], source: String, shown: UInt64? = nil) async -> TrashOutcome {
        var out = TrashOutcome()
        guard !nodes.isEmpty else { return out }
        nonisolated(unsafe) let asked = nodes
        let plan: TrashPlan
        do {
            plan = try await engine.planTrash(nodes: asked)
        } catch {
            report("couldn't plan the trash", error)
            toasts.info("Couldn't move to the Trash. Nothing was changed.")
            return out
        }
        out.skipped = plan.refused.map { TrashSkip(name: $0.name, reason: $0.message) }
        guard !plan.items.isEmpty else {
            showSkipped(out.skipped, after: false)
            return out
        }
        let more = shown.map { Self.movesMoreThanShown(plan: plan.bytes, shown: $0) } ?? false
        if plan.bytes >= settings.confirmAboveBytes || more {
            let ask = TrashConfirmation(bytes: plan.bytes, names: plan.items.map(\.name), binary: binary,
                                        shown: more ? shown : nil)
            guard await confirm(ask) else {
                out.cancelled = true
                out.skipped = []
                return out
            }
        }
        let mover = mover
        for (at, item) in plan.items.enumerated() {
            // Checked on disk immediately before the move.
            let verified: VerifiedTarget
            do {
                verified = try await engine.verifyTarget(node: item.node)
            } catch {
                out.skipped.append(TrashSkip(name: item.name, reason: Self.reason(error)))
                continue
            }
            let original = URL(filePath: verified.path)
            let resulting: URL
            do {
                resulting = try await Task.detached { try mover.trash(original) }.value
            } catch where Self.isNoTrash(error) {
                out.unavailable = true
                out.skipped += plan.items[at...].map { TrashSkip(name: $0.name, reason: Self.noTrashReason) }
                break
            } catch {
                out.skipped.append(TrashSkip(name: item.name, reason: error.localizedDescription))
                continue
            }
            // Lost a race with another change: put it straight back.
            let landed = try? await Task.detached { try mover.identity(resulting) }.value
            guard let landed, landed.dev == verified.dev, landed.inode == verified.inode else {
                do {
                    try await Task.detached { try mover.move(resulting, to: original) }.value
                    out.skipped.append(TrashSkip(name: item.name, reason: Self.changedReason))
                } catch {
                    report("couldn't move \(resulting.path) back", error)
                    out.skipped.append(TrashSkip(name: item.name, reason: Self.notMovedBackReason,
                                                 inTrashAt: resulting.path(percentEncoded: false)))
                }
                continue
            }
            out.moved.append(TrashedItem(node: item.node, originalPath: verified.path,
                                         trashPath: resulting.path(percentEncoded: false), bytes: item.bytes,
                                         reclaimable: item.reclaimable, dev: verified.dev, inode: verified.inode,
                                         source: source))
        }
        if out.moved.isEmpty {
            if out.unavailable, out.skipped.allSatisfy({ $0.reason == Self.noTrashReason }) {
                toasts.info(Self.unavailableText)
            } else {
                showSkipped(out.skipped, after: false)
            }
            return out
        }
        nonisolated(unsafe) let items = out.moved
        do {
            out.entries = try await engine.recordTrashed(items: items)
        } catch {
            // The items are in the Trash and out of the index; only the
            // log couldn't be written.
            report("couldn't record the trash", error)
        }
        let freed = out.moved.reduce(UInt64(0)) { $0 &+ $1.reclaimable }
        await onChange(.trashed(freed: freed, entries: out.entries))
        let bytes = out.moved.reduce(UInt64(0)) { $0 &+ $1.bytes }
        let size = ByteFormat.string(bytes, binary: binary)
        let what = out.moved.count == 1 ? Self.name(of: out.moved[0]) : "\(out.moved.count) items"
        nonisolated(unsafe) let entries = out.entries
        var undo: (@MainActor () -> Void)?
        if !entries.isEmpty {
            undo = { [weak self] in
                guard let self else { return }
                Task { await self.putBack(entries) }
            }
        }
        toasts.show(Toast("Moved \(what) to Trash · \(size)", kind: .trash, undo: undo))
        showSkipped(out.skipped, after: true)
        return out
    }

    /// Whether a trash of `plan` bytes moves well more than the `shown`
    /// bytes it was asked from: more than a tenth more, and at least 1 MB.
    nonisolated static func movesMoreThanShown(plan: UInt64, shown: UInt64) -> Bool {
        plan > shown && plan - shown >= max(shown / 10, 1_000_000)
    }

    /// The skipped items' toasts, after the trash's own toast when there is
    /// one (`skippedTexts`).
    private func showSkipped(_ skipped: [TrashSkip], after: Bool) {
        for (i, text) in Self.skippedTexts(skipped).enumerated() {
            if i == 0, !after { toasts.info(text) } else { toasts.enqueue(Toast(text)) }
        }
    }

    /// What the toasts say about `skipped`, each by its real reason:
    /// - an item left in the Trash (it changed during the move and couldn't
    ///   be moved back) gets a toast of its own, first, naming where it is;
    /// - the rest in one toast: all changed since the scan, the plan's
    ///   "{k} items changed since the scan and were skipped"; one item,
    ///   "Couldn't move {name} · {reason}"; several of one reason, "{k}
    ///   items were skipped · {reason}"; mixed, each reason with its count.
    static func skippedTexts(_ skipped: [TrashSkip]) -> [String] {
        var texts = skipped.compactMap { s in
            s.inTrashAt.map { "\(s.name) is still in the Trash · It changed as it was moved, and Grain couldn't "
                + "move it back. It's at \($0)" }
        }
        let rest = skipped.filter { $0.inTrashAt == nil }
        guard let first = rest.first else { return texts }
        var reasons: [(String, Int)] = []
        for s in rest {
            if let at = reasons.firstIndex(where: { $0.0 == s.reason }) {
                reasons[at].1 += 1
            } else {
                reasons.append((s.reason, 1))
            }
        }
        if reasons.count == 1, first.reason == changedReason {
            texts.append(rest.count == 1
                ? "1 item changed since the scan and was skipped"
                : "\(rest.count) items changed since the scan and were skipped")
        } else if rest.count == 1 {
            texts.append("Couldn't move \(first.name) · \(first.reason)")
        } else if reasons.count == 1 {
            texts.append("\(rest.count) items were skipped · \(first.reason)")
        } else {
            let each = reasons.map { "\($0.0) (\($0.1))" }.joined(separator: ", ")
            texts.append("\(rest.count) items were skipped · \(each)")
        }
        return texts
    }

    // MARK: - Put back

    /// Put `entries` back where they were: each only while it is still in
    /// the Trash as the same item, its place is free and its folder exists.
    @discardableResult
    func putBack(_ entries: [HistoryEntry]) async -> PutBackOutcome {
        var out = PutBackOutcome()
        let mover = mover
        for e in entries {
            let trashed = URL(filePath: e.trashPath)
            let original = URL(filePath: e.originalPath)
            let (dev, inode) = (e.dev, e.inode)
            let refusal: String? = await Task.detached { () -> String? in
                if (try? mover.identity(original)) != nil { return "Already in its original place" }
                guard let id = try? mover.identity(trashed), id.dev == dev, id.inode == inode else {
                    return "No longer in the Trash"
                }
                guard mover.isFolder(original.deletingLastPathComponent()) else {
                    return Self.noFolderReason
                }
                do {
                    try mover.move(trashed, to: original)
                } catch {
                    return "Couldn't move it back: \(error.localizedDescription)"
                }
                return nil
            }.value
            if let refusal {
                out.refused.append((e.id, refusal))
            } else {
                out.putBack.append(e)
            }
        }
        if !out.putBack.isEmpty {
            do {
                try await engine.recordPutBack(ids: out.putBack.map(\.id))
            } catch {
                report("couldn't record the Put back", error)
            }
            // Each item is read again where it is now, by itself: not its
            // whole folder (which could be the home folder).
            var rescan = false
            var seen = Set<String>()
            for e in out.putBack {
                guard seen.insert(e.originalPath).inserted else { continue }
                do {
                    if try await engine.refreshFolder(path: e.originalPath) == .rescanNeeded { rescan = true }
                } catch {
                    report("couldn't read \(e.originalPath) again", error)
                }
            }
            let freed = out.putBack.reduce(UInt64(0)) { $0 &+ $1.reclaimable }
            await onChange(.putBack(freed: freed, entries: out.putBack))
            if rescan { await onChange(.rescanNeeded) }
            toasts.show(Toast(Self.putBackText, kind: .check))
        } else if let first = out.refused.first {
            let text = out.refused.count == 1
                ? "Couldn't put it back. \(first.reason)."
                : "Couldn't put back \(out.refused.count) items"
            toasts.info(text)
        }
        return out
    }

    // MARK: - helpers

    static func name(of item: TrashedItem) -> String {
        URL(filePath: item.originalPath).lastPathComponent
    }

    /// A verify failure as a row's reason.
    static func reason(_ error: any Error) -> String {
        switch error as? FfiError {
        case .NotFound?: "No longer there"
        case .Protected?: "Grain never touches this"
        default: changedReason
        }
    }

    /// `trashItem` on a volume without a Trash.
    static func isNoTrash(_ error: any Error) -> Bool {
        let ns = error as NSError
        return ns.domain == NSCocoaErrorDomain && ns.code == CocoaError.featureUnsupported.rawValue
    }

    private func report(_ what: String, _ error: any Error) {
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }
}
