import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// One log for the engine's and the mover's calls, in order.
private final class CallLog: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String] = []
    var all: [String] { lock.withLock { items } }
    func append(_ s: String) { lock.withLock { items.append(s) } }
}

private struct Fixture {
    let fake: FakeEngine
    let mover: FakeMover
    let toasts: ToastCenter
    let service: TrashService
    let settings: SettingsStore
    let log: CallLog
    let changes: Changes
}

@MainActor
private final class Changes {
    var all: [TrashChange] = []
}

private func path(_ name: String) -> String { "/Users/me/Movies/\(name)" }

/// The fake's plan and verify answers (made outside the main actor: the
/// engine's queue calls them).
private func script(_ fake: FakeEngine, mover: FakeMover, names: [String], bytes: UInt64) {
    let items = names.enumerated().map { i, name in
        TrashItem(node: NodeRef(generation: 1, id: UInt32(i + 1)), path: path(name), displayPath: path(name),
                  name: name, bytes: bytes, reclaimable: bytes)
    }
    mover.add("/Users/me/Movies", inode: 2)
    for item in items { mover.add(item.path, inode: 100 + UInt64(item.node.id)) }
    fake.planTrashHandler = { nodes in
        let asked = items.filter { nodes.contains($0.node) }
        let reclaimable = asked.reduce(0) { $0 + $1.reclaimable }
        return TrashPlan(items: asked, bytes: asked.reduce(0) { $0 + $1.bytes },
                         reclaimable: reclaimable, onDisk: reclaimable, shared: 0, refused: [])
    }
    fake.verifyTargetHandler = { node in
        let item = items.first { $0.node == node }!
        return VerifiedTarget(path: item.path, dev: 1, inode: 100 + UInt64(node.id))
    }
}

/// A service over a fake engine whose plan holds `names` (node ids 1…n,
/// inode 100 + id) of `bytes` each, all present in the fake file system.
@MainActor
private func fixture(_ names: [String], bytes: UInt64 = 1_000_000_000) -> Fixture {
    let fake = FakeEngine()
    let mover = FakeMover()
    let log = CallLog()
    fake.onCall = { m in
        if ["planTrash", "verifyTarget", "recordTrashed", "recordPutBack", "refreshFolder"].contains(m) {
            log.append(m)
        }
    }
    mover.onCall = { log.append($0) }
    script(fake, mover: mover, names: names, bytes: bytes)
    let toasts = ToastCenter()
    let settings = SettingsStore(defaults: ScratchDefaults())
    let changes = Changes()
    let service = TrashService(engine: EngineClient(engine: fake), mover: mover, toasts: toasts, settings: settings) {
        changes.all.append($0)
    }
    return Fixture(fake: fake, mover: mover, toasts: toasts, service: service, settings: settings, log: log,
                   changes: changes)
}

private func nodes(_ n: Int) -> [NodeRef] { (1...n).map { NodeRef(generation: 1, id: UInt32($0)) } }

@MainActor
private func waitFor(_ condition: () -> Bool) async {
    // Generous: under the full parallel suite the main actor can be busy
    // for seconds, and a missed sheet would leave the trash task waiting.
    let deadline = ContinuousClock.now + .seconds(30)
    while !condition() && ContinuousClock.now < deadline {
        try? await Task.sleep(for: .milliseconds(5))
    }
}

@Test @MainActor func smallTrashSkipsTheSheetLargeTrashAsks() async {
    // 9.9 GB: no sheet, moved at once.
    let small = fixture(["a.mov"], bytes: 9_900_000_000)
    let moved = await small.service.trash(nodes(1), source: "Disk map")
    #expect(moved.moved.count == 1)
    #expect(small.service.confirmation == nil)
    #expect(small.toasts.current?.text == TrashService.movedText(9_900_000_000))
    #expect(small.toasts.current?.undo != nil)
    #expect(small.toasts.current?.kind == .trash)

    // 10 GB: the sheet asks; Cancel leaves everything as it was.
    let big = fixture(["b.mov", "c.mov", "d.mov", "e.mov"], bytes: 2_500_000_000)
    let run = Task { await big.service.trash(nodes(4), source: "Disk map") }
    await waitFor { big.service.confirmation != nil }
    let ask = big.service.confirmation
    #expect(ask?.title == "Move 10 GB to the Trash?")
    #expect(ask?.itemsLine == "b.mov, c.mov, d.mov, …")
    big.service.answer(false)
    let cancelled = await run.value
    #expect(cancelled.cancelled)
    #expect(big.mover.calls.isEmpty)
    #expect(!big.log.all.contains("verifyTarget"))
    #expect(big.toasts.current == nil)
    #expect(big.service.confirmation == nil)

    // Move to Trash goes ahead.
    let again = Task { await big.service.trash(nodes(4), source: "Disk map") }
    await waitFor { big.service.confirmation != nil }
    big.service.answer(true)
    #expect(await again.value.moved.count == 4)
    #expect(big.toasts.current?.text == TrashService.movedText(10_000_000_000))
}

/// Final review 2, I4: a block or row showing less than what its trash
/// moves (a one-unit app's Apps bytes of a container full of photos) asks
/// first with the real size, below the threshold too; one showing what
/// moves (or nearly) doesn't.
@Test @MainActor func aTrashMovingWellMoreThanShownAsksWithTheRealSize() async {
    #expect(TrashService.movesMoreThanShown(plan: 3_000_000_000, shown: 80_000_000))
    #expect(!TrashService.movesMoreThanShown(plan: 80_000_000, shown: 80_000_000))
    #expect(!TrashService.movesMoreThanShown(plan: 85_000_000, shown: 80_000_000))
    #expect(!TrashService.movesMoreThanShown(plan: 500_000, shown: 100))
    #expect(!TrashService.movesMoreThanShown(plan: 70_000_000, shown: 80_000_000))

    let f = fixture(["ru.keepcoder.Telegram"], bytes: 3_000_000_000)
    let run = Task { await f.service.trash(nodes(1), source: "Disk map", shown: 80_000_000) }
    await waitFor { f.service.confirmation != nil }
    // No sheet: fail rather than wait forever on a task nobody answers.
    guard let ask = f.service.confirmation else {
        Issue.record("no confirmation sheet")
        run.cancel()
        return
    }
    #expect(ask.title == "Move 3.0 GB to the Trash?")
    #expect(ask.shownLine == "Shown here as 80 MB: the whole folder moves.")
    f.service.answer(false)
    #expect(await run.value.cancelled)
    #expect(f.mover.calls.isEmpty)

    // Shown whole: no sheet below the threshold, as before.
    let whole = fixture(["a.mov"], bytes: 3_000_000_000)
    let moved = await whole.service.trash(nodes(1), source: "List", shown: 3_000_000_000)
    #expect(moved.moved.count == 1)
    #expect(whole.service.confirmation == nil)
}

@Test @MainActor func verifyRunsImmediatelyBeforeEachMove() async {
    let f = fixture(["a.mov", "b.mov", "c.mov"])
    await f.service.trash(nodes(3), source: "List")
    #expect(f.log.all == ["planTrash"] + Array(repeating: ["verifyTarget", "trash", "identity"], count: 3).flatMap { $0 }
        + ["recordTrashed"])
    // The record says what was verified and where it landed.
    let recorded = f.fake.calls.filter { $0.method == "recordTrashed" }
    #expect(recorded.count == 1)
    #expect(recorded.allSatisfy { !$0.onMain })
}

@Test @MainActor func changedItemIsSkippedAndReportedRestContinue() async {
    let f = fixture(["a.mov", "b.mov", "c.mov"])
    f.fake.verifyTargetHandler = { @Sendable node in
        if node.id == 2 { throw FfiError.Changed(path: path("b.mov")) }
        return VerifiedTarget(path: path(["", "a.mov", "b.mov", "c.mov"][Int(node.id)]), dev: 1,
                              inode: 100 + UInt64(node.id))
    }
    let out = await f.service.trash(nodes(3), source: "Disk map")
    #expect(out.moved.map(\.originalPath) == [path("a.mov"), path("c.mov")])
    #expect(out.skipped == [TrashSkip(name: "b.mov", reason: "Changed since the scan")])
    #expect(f.mover.exists(path("b.mov")))
    #expect(!f.mover.exists(path("a.mov")) && !f.mover.exists(path("c.mov")))
    // The trash's toast, then the info toast about the skipped one.
    #expect(f.toasts.current?.text == TrashService.movedText(2_000_000_000))
    f.toasts.dismiss()
    #expect(f.toasts.current?.text == "1 item changed since the scan and was skipped")
    #expect(f.toasts.current?.undo == nil)
}

@Test @MainActor func postTrashIdentityMismatchMovesItemBack() async {
    let f = fixture(["a.mov", "b.mov"])
    // What landed in the Trash for b.mov is another inode.
    f.mover.swapInodeOnTrash = [path("b.mov")]
    let seen = CallLog()
    f.fake.recordTrashedHandler = { @Sendable items in
        items.forEach { seen.append($0.originalPath) }
        return []
    }
    let out = await f.service.trash(nodes(2), source: "Disk map")
    #expect(f.mover.calls == ["trash", "identity", "trash", "identity", "move"])
    #expect(f.mover.exists(path("b.mov")), "moved straight back")
    #expect(!f.mover.exists("\(FakeMover.trashDir)/b.mov"))
    #expect(seen.all == [path("a.mov")], "nothing recorded for b.mov")
    #expect(out.skipped == [TrashSkip(name: "b.mov", reason: "Changed since the scan")])
}

@Test @MainActor func anItemThatCouldntBeMovedBackSaysItIsInTheTrash() async {
    let f = fixture(["a.mov", "b.mov"])
    f.mover.swapInodeOnTrash = [path("b.mov")]
    f.mover.failMove = true
    let out = await f.service.trash(nodes(2), source: "Disk map")
    #expect(out.moved.map(\.originalPath) == [path("a.mov")])
    #expect(out.skipped == [TrashSkip(name: "b.mov", reason: TrashService.notMovedBackReason,
                                      inTrashAt: "\(FakeMover.trashDir)/b.mov")])
    #expect(f.toasts.current?.text == TrashService.movedText(1_000_000_000))
    f.toasts.dismiss()
    // Its own toast, saying plainly where it is: never "changed and skipped".
    #expect(f.toasts.current?.title == "b.mov is still in the Trash")
    #expect(f.toasts.current?.detail?.hasSuffix("It's at /Trash/b.mov") == true)
    f.toasts.dismiss()
    #expect(f.toasts.current == nil)
}

@Test @MainActor func skippedToastsSayTheRealReason() {
    typealias S = TrashService
    func skip(_ name: String, _ reason: String) -> TrashSkip { TrashSkip(name: name, reason: reason) }
    #expect(S.skippedTexts([]).isEmpty)
    // Changed since the scan: the plan's wording, singular and plural.
    #expect(S.skippedTexts([skip("a", S.changedReason)]) == ["1 item changed since the scan and was skipped"])
    #expect(S.skippedTexts([skip("a", S.changedReason), skip("b", S.changedReason)])
        == ["2 items changed since the scan and were skipped"])
    // One item: its name and its own reason.
    #expect(S.skippedTexts([skip("b.mov", "Grain never touches this")])
        == ["Couldn't move b.mov · Grain never touches this"])
    #expect(S.skippedTexts([skip("x", "Managed by macOS")]) == ["Couldn't move x · Managed by macOS"])
    #expect(S.skippedTexts([skip("c", "Not downloaded")]) == ["Couldn't move c · Not downloaded"])
    #expect(S.skippedTexts([skip("d", "No longer there")]) == ["Couldn't move d · No longer there"])
    #expect(S.skippedTexts([skip("e", "You don't have permission.")])
        == ["Couldn't move e · You don't have permission."])
    #expect(S.skippedTexts([skip("f", S.noTrashReason)]) == ["Couldn't move f · Its disk has no Trash"])
    // Several of one reason, then mixed reasons with their counts.
    #expect(S.skippedTexts([skip("a", "No longer there"), skip("b", "No longer there")])
        == ["2 items were skipped · No longer there"])
    #expect(S.skippedTexts([skip("a", S.changedReason), skip("b", "Grain never touches this"),
                            skip("c", S.changedReason)])
        == ["3 items were skipped · Changed since the scan (2), Grain never touches this (1)"])
    // Left in the Trash: its own toast first, then the rest.
    let stuck = TrashSkip(name: "b.mov", reason: S.notMovedBackReason, inTrashAt: "/Users/me/.Trash/b.mov")
    let texts = S.skippedTexts([skip("a", S.changedReason), stuck])
    #expect(texts.count == 2)
    #expect(texts[0].hasPrefix("b.mov is still in the Trash · "))
    #expect(texts[0].hasSuffix("It's at /Users/me/.Trash/b.mov"))
    #expect(texts[1] == "1 item changed since the scan and was skipped")
}

@Test @MainActor func undoPutsBackAndRefreshes() async {
    let f = fixture(["a.mov"])
    let refreshed = CallLog()
    f.fake.refreshFolderHandler = { @Sendable in refreshed.append($0) }
    await f.service.trash(nodes(1), source: "Disk map")
    #expect(!f.mover.exists(path("a.mov")))
    if case let .trashed(freed, entries)? = f.changes.all.first {
        #expect(freed == 1_000_000_000)
        #expect(entries.count == 1)
    } else {
        Issue.record("no trash change: \(f.changes.all)")
    }
    // Undo in the toast.

    f.toasts.undo()
    await waitFor { f.mover.exists(path("a.mov")) && f.toasts.current != nil }
    #expect(f.mover.exists(path("a.mov")))
    #expect(!f.mover.exists("\(FakeMover.trashDir)/a.mov"))
    #expect(f.log.all.suffix(2) == ["recordPutBack", "refreshFolder"])
    // The item alone is read again, not its folder.
    #expect(refreshed.all == [path("a.mov")])
    #expect(f.toasts.current?.text == "Put back where it was")
    #expect(f.toasts.current?.undo == nil)
    #expect(f.changes.all.count == 2)
}

@Test @MainActor func putBackRefusesWhenOriginalExists() async {
    let f = fixture(["a.mov"])
    let out = await f.service.trash(nodes(1), source: "Disk map")
    let entry = out.entries[0]
    // Something new is at the original path.
    f.mover.add(path("a.mov"), inode: 999)
    let refused = await f.service.putBack([entry])
    #expect(refused.putBack.isEmpty)
    #expect(refused.refused.map(\.reason) == ["Already in its original place"])
    #expect(f.mover.exists("\(FakeMover.trashDir)/a.mov"), "left in the Trash")
    #expect(!f.log.all.contains("recordPutBack"))
    #expect(f.toasts.current?.text == "Couldn't put it back. Already in its original place.")

    // Gone from the Trash, or another item in its place there.
    var other = entry
    other.inode = 12_345
    let swapped = fixture(["x.mov"])
    swapped.mover.add(other.trashPath, inode: 1)
    #expect(await swapped.service.putBack([other]).refused.map(\.reason) == ["No longer in the Trash"])
    var missing = entry
    missing.trashPath = "/Trash/nothing.mov"
    #expect(await swapped.service.putBack([missing]).refused.map(\.reason) == ["No longer in the Trash"])

    // The folder it was in is gone.
    var homeless = entry
    homeless.originalPath = "/Users/gone/folder/a.mov"
    #expect(await f.service.putBack([homeless]).refused.map(\.reason) == ["The original folder no longer exists"])

    // A symlink stands where its folder was: the move would follow it.
    let linked = fixture(["l.mov"])
    let trashed = await linked.service.trash(nodes(1), source: "Disk map").entries[0]
    linked.mover.symlinks = ["/Users/me/Movies"]
    #expect(await linked.service.putBack([trashed]).refused.map(\.reason) == ["The original folder no longer exists"])
    #expect(linked.mover.exists("\(FakeMover.trashDir)/l.mov"), "still in the Trash")
    #expect(!linked.mover.calls.contains("move"))
}

@Test @MainActor func trashOnADiskWithoutATrashChangesNothing() async {
    let f = fixture(["a.mov"])
    f.mover.noTrash = true
    let out = await f.service.trash(nodes(1), source: "Disk map")
    #expect(out.unavailable && out.moved.isEmpty)
    #expect(f.mover.exists(path("a.mov")))
    #expect(!f.log.all.contains("recordTrashed"))
    #expect(f.toasts.current?.text == "Couldn't move to the Trash on this disk. Nothing was changed.")
    #expect(f.changes.all.isEmpty)
}

@Test @MainActor func toastTimingAndHoverPause() {
    nonisolated(unsafe) var now: TimeInterval = 100
    let center = ToastCenter(clock: { now })
    // An info toast: 2.6 s.
    center.info("Path copied", kind: .copy)
    #expect(center.current?.title == "Path copied" && center.current?.detail == nil)
    #expect(center.remaining() == 2.6)
    now += 2.0
    center.tick()
    #expect(center.current != nil)
    now += 0.6
    center.tick()
    #expect(center.current == nil)

    // An undoable toast: 5 s, title and detail split at " · ".
    center.show(Toast("Moved a.mov to Trash · 2.4 GB", kind: .trash, undo: {}))
    #expect(center.current?.title == "Moved a.mov to Trash")
    #expect(center.current?.detail == "2.4 GB")
    #expect(center.remaining() == 5)
    now += 3
    #expect(abs(center.fraction() - 0.4) < 1e-9)
    // Hovering holds the countdown however long the pointer stays.
    center.pause()
    now += 60
    center.tick()
    #expect(center.current != nil)
    #expect(abs(center.remaining() - 2) < 1e-9)
    center.resume()
    now += 1.9
    center.tick()
    #expect(center.current != nil)
    now += 0.1
    center.tick()
    #expect(center.current == nil)

    // A queued toast waits for the one showing; a shown one replaces it.
    center.info("first")
    center.enqueue(Toast("second"))
    #expect(center.current?.title == "first")
    center.dismiss()
    #expect(center.current?.title == "second")
    center.enqueue(Toast("third"))
    center.info("fourth")
    center.dismiss()
    #expect(center.current == nil, "a shown toast drops what was waiting")

    // Undo runs once and dismisses.
    nonisolated(unsafe) var undone = 0
    center.show(Toast("Excluded · /x", kind: .exclude, undo: { undone += 1 }))
    center.undo()
    center.undo()
    #expect(undone == 1)
    #expect(center.current == nil)
}

extension WindowRenderTests {
    /// The toast (with Undo, and an info one) and the confirmation, drawn
    /// in both themes for a look by eye.
    @Test @MainActor func rendersTheToastAndTheConfirmation() async throws {
        let center = ToastCenter()
        center.show(Toast("Moved Screen Recording 2024-03-02.mov to Trash · 4.2 GB", kind: .trash, undo: {}))
        let ask = TrashConfirmation(bytes: 121_000_000_000,
                                    names: ["Tokyo trip.fcpbundle", "Wedding edit.fcpbundle", "Docker", "Images"])
        let view = ZStack {
            Tokens.sheet
            ConfirmSheet(confirmation: ask) { _ in }
        }
        .toasts(center)
        .frame(width: 900, height: 600)
        // Where the card (centred) and the toast (at the bottom) draw.
        let card = CGRect(x: 280, y: 170, width: 340, height: 180)
        let toast = CGRect(x: 230, y: 528, width: 440, height: 40)
        for (appearance, name) in [(NSAppearance.Name.aqua, "light"), (.darkAqua, "dark")] {
            // Shown again for each theme: late in the window suite a render
            // can outlast the toast's 5 s.
            center.show(Toast("Moved Screen Recording 2024-03-02.mov to Trash · 4.2 GB", kind: .trash, undo: {}))
            let rep = try await Offscreen.renderInWindow(view, size: CGSize(width: 900, height: 600),
                                                         appearance: appearance, savingAs: "trash-confirm-\(name)")
            // Most of each area differs from the veil: they are drawn.
            #expect(rep.drawnSamples(in: card, pointWidth: 900) > 500, "\(name): the confirmation")
            #expect(rep.drawnSamples(in: toast, pointWidth: 900) > 150, "\(name): the toast")
        }
        // A block that showed less than what moves (final review 2, I4).
        let shownAsk = TrashConfirmation(bytes: 3_000_000_000, names: ["ru.keepcoder.Telegram"],
                                         shown: 80_000_000)
        let shownView = ZStack { Tokens.sheet; ConfirmSheet(confirmation: shownAsk) { _ in } }
            .frame(width: 900, height: 600)
        let shownRep = try await Offscreen.renderInWindow(shownView, size: CGSize(width: 900, height: 600),
                                                          appearance: .aqua, savingAs: "trash-confirm-shown")
        #expect(shownRep.drawnSamples(in: card, pointWidth: 900) > 500, "the confirmation, shown less")
        center.info("Path copied", kind: .copy)
        let info = Tokens.sheet.frame(width: 700, height: 160).toasts(center)
        let rep = try await Offscreen.renderInWindow(info, size: CGSize(width: 700, height: 160), appearance: .aqua,
                                                     savingAs: "toast-info-light")
        #expect(rep.drawnSamples(pointWidth: 700, step: 4) > 100, "the info toast")
    }
}
