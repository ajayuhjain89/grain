import AppKit
import Foundation
import SwiftUI
@preconcurrency import GrainFFI
import Testing
@testable import Grain

private let mb: UInt64 = 1_000_000
private let gb: UInt64 = 1_000_000_000

private func node(_ id: UInt32) -> NodeRef { NodeRef(generation: 1, id: id) }

private func copy(_ id: UInt32, _ path: String, keeps: Bool = false, ticked: Bool? = nil,
                  canRemove: Bool? = nil) -> DupeCopy {
    DupeCopy(node: node(id), path: path, keeps: keeps, ticked: ticked ?? !keeps, canRemove: canRemove ?? !keeps,
             modified: 1_700_000_000)
}

/// A group whose keeper is its first copy; `frees` = every removable copy.
private func dupeGroup(_ key: String, _ name: String, kind: DupeKindRec = .file, each: UInt64 = 100 * mb,
                       category: GrainCategory = .videos, copies: [DupeCopy], personal: PersonalRec = .clear,
                       frees: UInt64? = nil) -> DupeGroupRow {
    let removable = UInt64(copies.filter { $0.canRemove && !$0.keeps }.count)
    return DupeGroupRow(key: key, kind: kind, name: name, bytesEach: each, copies: copies,
                        frees: frees ?? each * removable, personal: personal, category: category.rawValue)
}

private func page(_ groups: [DupeGroupRow], similar: [SimilarProjectsRow] = [], checking: Bool = false,
                  percent: UInt8 = 100, stamp: UInt64 = 0, unreadable: UInt32 = 0) -> DupesPage {
    let frees = groups.reduce(UInt64(0)) { $0 + $1.frees }
    return DupesPage(groups: groups, similar: similar, totals: TotalsRec(onDisk: frees, reclaimable: frees, shared: 0),
                     status: DupesStatus(checking: checking, percent: percent, unreadable: unreadable, stamp: stamp),
                     strategy: .recommended)
}

/// Tokyo (3 copies, keeper 1) and Xcode (2 copies, keeper 4).
private func twoGroups(stamp: UInt64 = 0) -> DupesPage {
    page([
        dupeGroup("g1", "Tokyo trip export.mov", copies: [copy(1, "~/Movies/Exports/Tokyo trip export.mov", keeps: true),
                                                      copy(2, "~/Desktop/Tokyo trip export.mov"),
                                                      copy(3, "~/Downloads/Tokyo trip export.mov")]),
        dupeGroup("g2", "Xcode_26.dmg", category: .archives, copies: [copy(4, "~/Downloads/Xcode_26.dmg", keeps: true),
                                                                  copy(5, "~/Desktop/Installers/Xcode_26.dmg")]),
    ], stamp: stamp)
}

private struct Rig {
    let app: AppModel
    let fake: FakeEngine
    let mover: FakeMover
    let sidebar: SidebarModel
    @MainActor var model: DuplicatesModel { sidebar.dupes }
}

@MainActor
private func rig(_ dupes: DupesPage? = nil) -> Rig {
    let fake = FakeEngine()
    if let dupes { fake.dupesPage = dupes }
    // Each copy frees 100 MB (on disk 100 MB).
    fake.totalsHandler = { nodes in
        let n = UInt64(Set(nodes).count) * 100 * mb
        return TotalsRec(onDisk: n, reclaimable: n, shared: 0)
    }
    let mover = FakeMover()
    let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch(), mover: mover)
    let reclaim = ReclaimModel(app: app)
    let dupes = DuplicatesModel(app: app, reclaim: reclaim, poll: .milliseconds(20), debounce: .milliseconds(10))
    let sidebar = SidebarModel(app: app, reclaim: reclaim, dupes: dupes)
    return Rig(app: app, fake: fake, mover: mover, sidebar: sidebar)
}

private func summary() -> ScanSummary {
    ScanSummary(generation: 1, files: 1000, skipped: 0, elapsedMs: 10, snapshotSaved: false,
                disk: DiskInfo(name: "Macintosh HD", capacity: 994 * gb, free: 103 * gb, purgeable: nil,
                               used: 891 * gb, unattributed: 0, macos: 12 * gb, systemData: 22 * gb,
                               everythingElse: 0, categoryBytes: Array(repeating: 0, count: 17), files: 1000))
}

/// Waits for `condition` with a deadline; false when it never held.
@MainActor
private func waitUntil(timeout: Duration = .seconds(10), _ condition: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        if ContinuousClock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return true
}

/// A trash plan of `nodes`, `bytes` each.
private func trashPlan(_ nodes: [(UInt32, String)], bytes: UInt64 = 100 * mb) -> TrashPlan {
    let items = nodes.map { id, path in
        TrashItem(node: node(id), path: path, displayPath: path, name: URL(filePath: path).lastPathComponent,
                  bytes: bytes, reclaimable: bytes)
    }
    let total = bytes * UInt64(items.count)
    return TrashPlan(items: items, bytes: total, reclaimable: total, onDisk: total, shared: 0, refused: [])
}

/// Scripts the engine and the mover so that `nodes` can really be moved.
private func scriptTrash(_ r: Rig, _ nodes: [(UInt32, String)], bytes: UInt64 = 100 * mb,
                         skipped: [DupeSkip] = []) -> Locked<[[NodeRef]]> {
    let asked = Locked<[[NodeRef]]>([])
    let paths = Dictionary(uniqueKeysWithValues: nodes.map { (node($0.0), $0.1) })
    for (id, path) in nodes { r.mover.add(path, inode: UInt64(id)) }
    r.fake.planDuplicatesHandler = { _ in DupePlan(trash: trashPlan(nodes, bytes: bytes), skipped: skipped) }
    r.fake.planTrashHandler = { refs in
        asked.mutate { $0.append(refs) }
        return trashPlan(nodes.filter { refs.contains(node($0.0)) }, bytes: bytes)
    }
    r.fake.verifyTargetHandler = { ref in VerifiedTarget(path: paths[ref]!, dev: 1, inode: UInt64(ref.id)) }
    return asked
}

// MARK: - the sidebar

@Test @MainActor func sidebarHasDuplicatesBetweenSuggestionsAndJunk() {
    let r = rig()
    #expect(SidebarModel.sections.first { $0.title == "Free up space" }?.items == [.suggestions, .duplicates, .junk])
    #expect(SidebarItem.duplicates.title == "Duplicates")
    #expect(SidebarItem.duplicates.symbol == "doc.on.doc")
    #expect(SidebarItem(place: SidebarItem.duplicates.place) == .duplicates)
    r.sidebar.selection = .duplicates
    #expect(r.sidebar.screen == .duplicates)
    // While the snapshot loads it shows its own placeholders.
    #expect(DetailContent.of(phase: .launching, screen: .duplicates) == .screen(.duplicates))
}

@Test @MainActor func sidebarShowsCheckingThenTotal() async {
    let r = rig(page([], checking: true, percent: 40, stamp: 1))
    r.app.scanFinished(summary())
    await r.model.reload()
    #expect(r.sidebar.isChecking(.duplicates))
    #expect(r.sidebar.value(for: .duplicates) == nil)
    #expect(r.sidebar.checkingText(for: .duplicates) == "Checking for duplicates… 40 %")
    #expect(!r.sidebar.isChecking(.suggestions))
    // The check finishes: the poll sees the stamp move, reads the page and
    // the Free up space numbers again.
    var done = twoGroups(stamp: 2)
    done.status.checking = false
    r.fake.dupesPage = done
    guard await waitUntil({ r.sidebar.value(for: .duplicates) == "300 MB" }) else {
        Issue.record("the sidebar never showed the total: \(String(describing: r.sidebar.value(for: .duplicates)))")
        return
    }
    #expect(!r.sidebar.isChecking(.duplicates))
    #expect(r.model.page?.groups.count == 2)
}

@Test @MainActor func aRecheckKeepsTheLastTotalBesideTheSpinner() async {
    let r = rig(page([], checking: true, percent: 40, stamp: 1))
    r.app.scanFinished(summary())
    await r.model.reload()
    var done = twoGroups(stamp: 2)
    done.status.checking = false
    r.fake.dupesPage = done
    guard await waitUntil({ r.sidebar.value(for: .duplicates) == "300 MB" }) else {
        Issue.record("no total: \(String(describing: r.sidebar.value(for: .duplicates)))")
        return
    }
    // A trash or a save starts a re-check: the total stays, the spinner
    // shows beside it.
    var again = twoGroups(stamp: 3)
    again.status.checking = true
    again.status.percent = 20
    r.fake.dupesPage = again
    await r.model.reload()
    #expect(r.sidebar.isChecking(.duplicates))
    #expect(r.sidebar.value(for: .duplicates) == "300 MB")
}

// MARK: - ticks and keepers

@Test @MainActor func keeperIsMarkedAndNeverTickable() async {
    let r = rig(twoGroups())
    await r.model.reload()
    let g1 = r.model.page!.groups[0]
    let keeper = g1.copies[0]
    #expect(keeper.keeps)
    #expect(!r.model.isTickable(keeper))
    #expect(!r.model.isTicked(keeper))
    r.model.toggle(keeper.node)
    #expect(!r.model.isTicked(keeper))
    #expect(r.model.isTicked(g1.copies[1]))
    r.model.toggle(g1.copies[1].node)
    #expect(!r.model.isTicked(g1.copies[1]))
    r.model.toggle(g1.copies[1].node)
    #expect(r.model.isTicked(g1.copies[1]))
    // The keeper never reaches the trash.
    #expect(!r.model.tickedCopies.map(\.node).contains(keeper.node))
    #expect(DuplicatesText.keeps == "Keeps")
}

@Test @MainActor func clickingACopyMakesItTheKeeper() async {
    let r = rig(twoGroups())
    await r.model.reload()
    r.model.toggle(node(3))
    #expect(!r.model.isTicked(r.model.page!.groups[0].copies[2]))
    await r.model.makeKeeper(node(2), in: "g1")
    #expect(r.fake.keepers.map(\.group) == ["g1"])
    #expect(r.fake.keepers.map(\.node) == [node(2)])
    let g1 = r.model.page!.groups.first { $0.key == "g1" }!
    let byNode = Dictionary(uniqueKeysWithValues: g1.copies.map { ($0.node, $0) })
    #expect(byNode[node(2)]!.keeps)
    #expect(!r.model.isTicked(byNode[node(2)]!))
    // The old keeper can go now, and the group's ticks start again from
    // the engine's.
    #expect(r.model.isTicked(byNode[node(1)]!))
    #expect(r.model.isTicked(byNode[node(3)]!))
}

@Test @MainActor func personalGroupsShowTheLineAndStartUnticked() async {
    let r = rig(page([
        dupeGroup("p", "Passport scan.pdf", category: .documents,
              copies: [copy(1, "~/Documents/Passport scan.pdf", keeps: true),
                       copy(2, "~/Downloads/Passport scan.pdf", ticked: false)], personal: .personal),
        dupeGroup("c", "Notes.pdf", category: .documents,
              copies: [copy(3, "~/Documents/Notes.pdf", keeps: true),
                       copy(4, "~/Desktop/Notes.pdf", ticked: false)], personal: .checking),
    ]))
    await r.model.reload()
    let p = r.model.page!.groups[0]
    let c = r.model.page!.groups[1]
    #expect(r.model.personalLine(p) == "Holds personal files — tick the copies you want to remove")
    #expect(r.model.personalLine(c) == "Checking whether these are personal…")
    #expect(!r.model.isTicked(p.copies[1]))
    #expect(!r.model.isTicked(c.copies[1]))
    #expect(r.model.tickedCopies.isEmpty)
    // The user may tick them by hand.
    r.model.toggle(node(2))
    #expect(r.model.isTicked(r.model.page!.groups[0].copies[1]))
    // Once read and clear, an untouched copy takes the engine's tick.
    var read = r.fake.dupesPage
    read.groups[1].personal = .clear
    read.groups[1].copies[1].ticked = true
    read.status.stamp += 1
    r.fake.dupesPage = read
    await r.model.reload()
    #expect(r.model.personalLine(r.model.page!.groups[1]) == nil)
    #expect(r.model.isTicked(r.model.page!.groups[1].copies[1]))
}

@Test @MainActor func footerCountsTickedAndFrees() async {
    let r = rig(twoGroups())
    await r.model.reload()
    guard await waitUntil({ r.model.footer == "3 of 3 ticked · Frees 300 MB" }) else {
        Issue.record("footer: \(r.model.footer)")
        return
    }
    #expect(r.model.actionTitle == "Move 3 copies to Trash")
    r.model.toggle(node(5))
    guard await waitUntil({ r.model.footer == "2 of 3 ticked · Frees 200 MB" }) else {
        Issue.record("footer: \(r.model.footer)")
        return
    }
    #expect(r.model.actionTitle == "Move 2 copies to Trash")
    r.model.toggle(node(2))
    r.model.toggle(node(3))
    #expect(r.model.footer == "0 of 3 ticked")
    #expect(!r.model.canAct)
}

// MARK: - the trash

@Test @MainActor func trashGoesThroughPlanDuplicatesAndTrashService() async {
    let r = rig(twoGroups())
    await r.model.reload()
    r.model.toggle(node(5))
    let asked = scriptTrash(r, [(2, "/Users/me/Desktop/Tokyo trip export.mov"),
                                (3, "/Users/me/Downloads/Tokyo trip export.mov")])
    await r.model.trashTicked()
    #expect(r.fake.plannedTargets == [[node(2), node(3)]])
    #expect(asked.value == [[node(2), node(3)]])
    #expect(r.mover.calls.filter { $0 == "trash" }.count == 2)
    #expect(r.fake.calls.contains { $0.method == "recordTrashed" })
    #expect(r.app.toasts.current?.text.hasPrefix("Moved 200 MB to the Trash") == true)
    #expect(r.app.toasts.current?.undo != nil)
    // Small: no confirmation.
    #expect(r.app.trash?.confirmation == nil)
}

/// A plan that moves nothing and says nothing still answers the press.
@Test @MainActor func anEmptyPlanSaysNothingWasChanged() async {
    let r = rig(twoGroups())
    await r.model.reload()
    r.fake.planDuplicatesHandler = { _ in DupePlan(trash: trashPlan([]), skipped: []) }
    await r.model.trashTicked()
    #expect(r.fake.plannedTargets.count == 1)
    #expect(r.app.toasts.current?.text == DuplicatesText.couldntTrash)
    #expect(!r.model.trashing)
}

@Test @MainActor func keeperChangedShowsTheReason() async {
    let r = rig(twoGroups())
    await r.model.reload()
    let reason = "The copy Grain was keeping changed — checked again"
    let asked = scriptTrash(r, [(5, "/Users/me/Desktop/Installers/Xcode_26.dmg")],
                            skipped: [DupeSkip(group: "g1", reason: reason)])
    await r.model.trashTicked()
    #expect(r.fake.plannedTargets == [[node(2), node(3), node(5)]])
    // Only the other group's copy goes; g1 is skipped and says why.
    #expect(asked.value == [[node(5)]])
    #expect(r.mover.calls.filter { $0 == "trash" }.count == 1)
    #expect(r.model.skipReason("g1") == reason)
    #expect(r.model.skipReason("g2") == nil)
    // Nothing of g1 moved: both of its other copies are still there.
    #expect(!r.mover.exists("/Users/me/Desktop/Installers/Xcode_26.dmg"))
    #expect(DuplicatesText.keeperChanged == reason)
}

@Test @MainActor func keeperDeletedWhileTheSheetIsOpenSkipsItsCopies() async {
    let r = rig(twoGroups())
    await r.model.reload()
    r.model.toggle(node(5))
    let reason = "The copy Grain was keeping changed — checked again"
    _ = scriptTrash(r, [(2, "/Users/me/Desktop/Tokyo trip export.mov"),
                        (3, "/Users/me/Downloads/Tokyo trip export.mov"),
                        (5, "/Users/me/Desktop/Installers/Xcode_26.dmg")], bytes: 4 * gb)
    let running = Task { await r.model.trashTicked() }
    guard await waitUntil({ r.app.trash?.confirmation != nil }) else {
        Issue.record("a 12 GB trash didn't ask")
        running.cancel()
        return
    }
    // While the sheet is open, g1's kept copy is deleted: the engine's
    // check right before each move refuses g1's copies.
    r.fake.verifyDuplicateHandler = { @Sendable node in
        if node == NodeRef(generation: 1, id: 2) || node == NodeRef(generation: 1, id: 3) {
            throw FfiError.Invalid(message: reason)
        }
        return VerifiedTarget(path: "/Users/me/Desktop/Installers/Xcode_26.dmg", dev: 1, inode: UInt64(node.id))
    }
    r.app.trash?.answer(true)
    await running.value
    #expect(r.fake.calls.filter { $0.method == "verifyDuplicate" }.count == 3)
    #expect(!r.fake.calls.contains { $0.method == "verifyTarget" })
    #expect(r.mover.calls.filter { $0 == "trash" }.count == 1)
    #expect(r.mover.exists("/Users/me/Desktop/Tokyo trip export.mov"))
    #expect(r.mover.exists("/Users/me/Downloads/Tokyo trip export.mov"))
    #expect(!r.mover.exists("/Users/me/Desktop/Installers/Xcode_26.dmg"))
    #expect(TrashService.reason(FfiError.Invalid(message: reason)) == reason)
}

@Test @MainActor func bigTrashShowsTheConfirmSheet() async {
    let r = rig(twoGroups())
    await r.model.reload()
    _ = scriptTrash(r, [(2, "/Users/me/Desktop/Tokyo trip export.mov"),
                        (3, "/Users/me/Downloads/Tokyo trip export.mov"),
                        (5, "/Users/me/Desktop/Installers/Xcode_26.dmg")], bytes: 4 * gb)
    let running = Task { await r.model.trashTicked() }
    guard await waitUntil({ r.app.trash?.confirmation != nil }) else {
        Issue.record("a 12 GB trash didn't ask")
        running.cancel()
        return
    }
    #expect(r.app.trash?.confirmation?.title == "Move 12 GB to the Trash?")
    r.app.trash?.answer(false)
    await running.value
    #expect(!r.mover.calls.contains("trash"))
    #expect(!r.model.trashing)
}

// MARK: - what shows

@Test @MainActor func emptyStateWhenNoGroups() async {
    let r = rig(page([], checking: true, percent: 10, stamp: 1))
    #expect(r.model.state == .loading)
    await r.model.reload()
    // Still checking with nothing found yet: placeholder rows.
    #expect(r.model.state == .loading)
    #expect(r.model.checkingLine == "Checking for duplicates… 10 %")
    r.fake.dupesPage = page([], stamp: 2, unreadable: 3)
    await r.model.reload()
    #expect(r.model.state == .empty)
    #expect(DuplicatesText.emptyTitle == "No duplicates left")
    #expect(DuplicatesText.emptyText == "Grain checks again after every scan.")
    #expect(r.model.unreadableLine == "Couldn't read 3 files")
    #expect(r.model.footer == "0 of 0 ticked")
}

@Test @MainActor func clonesStartCollapsed() async {
    let clone = dupeGroup("k", "Library.band", kind: .clone, each: 1_050 * mb,
                      copies: [copy(7, "~/Music/Library.band", keeps: true),
                               copy(8, "~/Desktop/Library.band", ticked: false)], frees: 12 * mb)
    var p = twoGroups()
    p.groups.append(clone)
    let r = rig(p)
    await r.model.reload()
    #expect(r.model.sections.map(\.title) == ["Files", "Clones"])
    #expect(!r.model.clonesOpen)
    #expect(r.model.clonesLine == "frees 12 MB of 2.1 GB: clones share their space")
    // Clones are never ticked by default.
    #expect(!r.model.isTicked(clone.copies[1]))
    r.model.clonesOpen = true
    #expect(r.model.clonesOpen)
    // Row identifiers are the group keys.
    #expect(r.model.sections.flatMap(\.keys) == ["g1", "g2", "k"])
}

// MARK: - The screen fits its window

extension WindowRenderTests {
    /// The real window (sidebar, split view, Duplicates and its inspector)
    /// in a titled, resizable window, with the real disk's shape of data:
    /// 41 groups in Files, Folders, Similar projects and Clones, one of 8
    /// copies (selected, its personal check running), "Couldn't read 34
    /// files", purgeable space, the Trash pill, the on-disk line and "How
    /// duplicates are found" open. The header's top and the footer (the
    /// ticked line and Move) lie inside the window at 1280×800 and at the
    /// smallest window. The audit's offscreen host fixes its view's frame,
    /// so it never saw the window's minimum size grow past the window.
    @Suite(.serialized) @MainActor struct DuplicatesWindowTests {
        private func window(height: CGFloat,
                            while shown: (@MainActor (NSWindow, FakeEngine, AppModel) async -> Void)? = nil) async
            -> (header: CGRect?, footer: CGRect?, content: CGSize, min: CGSize) {
            let fake = FakeEngine()
            fake.dupesPage = AuditReclaim.duplicatesPage(.tallHeader)
            fake.loadSnapshotHandler = { LoadInfo(generation: 1, nodes: 1000, ageSecs: 60, disk: summary().disk) }
            let settings = SettingsStore.scratch()
            settings.openAt = .lastPlace
            settings.lastPlace = SidebarItem.duplicates.place
            let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                               probe: FullDiskAccess(), settings: settings, mover: FakeMover())
            AuditHooks.shared.reset()
            let controller = NSHostingController(rootView: MainWindow(model: app))
            let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 1280, height: height),
                                  styleMask: [.titled, .resizable, .closable, .fullSizeContentView],
                                  backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentViewController = controller
            window.setContentSize(CGSize(width: 1280, height: height))
            window.setFrameOrigin(CGPoint(x: -20_000, y: -20_000))
            window.orderBack(nil)
            defer {
                window.orderOut(nil)
                window.contentViewController = nil
                window.close()
            }
            let deadline = ContinuousClock.now + .seconds(10)
            while ContinuousClock.now < deadline {
                controller.view.layoutSubtreeIfNeeded()
                try? await Task.sleep(for: .milliseconds(50))
                let hooks = AuditHooks.shared
                if app.phase == .ready, hooks.dupesFooter != nil, hooks.dupesHeader != nil { break }
            }
            // Let the pages land and the layout settle.
            for _ in 0..<10 {
                controller.view.layoutSubtreeIfNeeded()
                try? await Task.sleep(for: .milliseconds(50))
            }
            await shown?(window, fake, app)
            return (AuditHooks.shared.dupesHeader, AuditHooks.shared.dupesFooter, controller.view.frame.size,
                    window.contentMinSize)
        }

        @Test(arguments: [800.0, 620.0])
        func headerAndFooterAreInsideTheWindow(height: Double) async throws {
            let shown = await window(height: height)
            let header = try #require(shown.header, "the header never showed")
            let footer = try #require(shown.footer, "the footer never showed")
            let bounds = CGRect(origin: .zero, size: shown.content)
            // The window keeps the size asked for, or grows only to the
            // app's own minimum (every screen's, not this one's).
            #expect(shown.content.height <= max(height, 680), "window \(shown.content), min \(shown.min)")
            #expect(shown.min.height <= 680, "the window's minimum height grew to \(shown.min.height)")
            #expect(header.minY >= 0, "header at \(header) in \(bounds)")
            #expect(bounds.contains(footer), "footer at \(footer) in \(bounds)")
        }

        /// AppKit asks for the content's minimum with a zero width: the
        /// header laid out that narrow must not make the screen taller
        /// than the smallest window.
        @Test func theScreensMinimumHeightFitsTheSmallestWindow() async {
            let r = rig(AuditReclaim.duplicatesPage(.tallHeader))
            r.sidebar.reclaim.auditSeed(page: AuditReclaim.page(empty: false), safe: nil, detail: nil)
            await r.model.reload()
            #expect(r.model.state == .ready)
            for width in [0.0, 300.0, 772.0, 1052.0] {
                let size = NSHostingController(rootView: DuplicatesScreen(model: r.model, windowWidth: 1280))
                    .sizeThatFits(in: CGSize(width: width, height: 0))
                #expect(size.height <= 300, "at a \(width) pt proposal the screen needs \(size.height) pt")
            }
        }

        /// "Move N copies to Trash" is what lies under its own centre: the
        /// copies' and the groups' lists end above the footer. With the
        /// footer in the panes' bottom safe-area inset, the lists ran on
        /// under it, and accessibility (VoiceOver, System Events' `click
        /// at`) found the copies' scroll area at the button's centre, so a
        /// click there never reached the button.
        @Test func theMoveButtonIsWhatLiesUnderItsCentre() async throws {
            // Scroll views that run on under the footer.
            var found: [String] = []
            var planned: [[NodeRef]] = []
            _ = await window(height: 800) { window, fake, _ in
                fake.planDuplicatesHandler = { _ in DupePlan(trash: trashPlan([]), skipped: []) }
                guard let footer = AuditHooks.shared.dupesFooter, let content = window.contentView else { return }
                // The button's right part (its right edge is the footer's
                // padding in from the footer's), the footer's middle.
                let inWindow = CGPoint(x: footer.maxX - 44 - 24, y: content.bounds.height - footer.midY)
                // Every list's scroll view (SwiftUI's are AppKit's), in
                // window coordinates (bottom-left origin), against the
                // footer's band.
                func scrollViews(_ v: NSView) -> [NSScrollView] {
                    (v as? NSScrollView).map { [$0] } ?? [] + v.subviews.flatMap(scrollViews)
                }
                let band = CGRect(x: footer.minX, y: content.bounds.height - footer.maxY, width: footer.width,
                                  height: footer.height).insetBy(dx: 1, dy: 1)
                for sv in scrollViews(content) where !sv.isHidden {
                    let r = sv.convert(sv.bounds, to: nil)
                    if r.intersects(band) { found.append("\(r) under the footer \(band)") }
                }
                // A real click there trashes what is ticked.
                for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                    if let ev = NSEvent.mouseEvent(with: type, location: inWindow, modifierFlags: [],
                                                   timestamp: ProcessInfo.processInfo.systemUptime,
                                                   windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                                                   clickCount: 1, pressure: 1) {
                        window.sendEvent(ev)
                    }
                    try? await Task.sleep(for: .milliseconds(30))
                }
                for _ in 0..<40 where fake.plannedTargets.isEmpty { try? await Task.sleep(for: .milliseconds(25)) }
                planned = fake.plannedTargets
            }
            #expect(found.isEmpty, "lists under the footer: \(found)")
            #expect(planned.count == 1, "the click never reached the trash: \(planned)")
        }

        /// Move acts while the page keeps reloading under it (a re-check
        /// running: its stamp moves at every poll, the real disk's case).
        @Test func moveActsOnALivePage() async throws {
            var planned: [[NodeRef]] = []
            var reloads = 0
            _ = await window(height: 800) { window, fake, app in
                let stamp = Locked<UInt64>(1)
                let base = fake.dupesPage
                fake.dupesStatusHandler = {
                    stamp.mutate { $0 += 1 }
                    return DupesStatus(checking: true, percent: 50, unreadable: 0, stamp: stamp.value)
                }
                fake.duplicatesHandler = {
                    var p = base
                    p.status = DupesStatus(checking: true, percent: 50, unreadable: 0, stamp: stamp.value)
                    return p
                }
                fake.planDuplicatesHandler = { _ in DupePlan(trash: trashPlan([]), skipped: []) }
                guard let footer = AuditHooks.shared.dupesFooter, let content = window.contentView else { return }
                let before = fake.calls.filter { $0.method == "duplicates" }.count
                // A reload that finds the check running starts the polling;
                // let a few reloads land.
                app.rulesChanged()
                window.contentViewController?.view.layoutSubtreeIfNeeded()
                try? await Task.sleep(for: .milliseconds(2_500))
                let inWindow = CGPoint(x: footer.maxX - 44 - 24, y: content.bounds.height - footer.midY)
                for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                    if let ev = NSEvent.mouseEvent(with: type, location: inWindow, modifierFlags: [],
                                                   timestamp: ProcessInfo.processInfo.systemUptime,
                                                   windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                                                   clickCount: 1, pressure: 1) {
                        window.sendEvent(ev)
                    }
                    try? await Task.sleep(for: .milliseconds(30))
                }
                for _ in 0..<80 where fake.plannedTargets.isEmpty { try? await Task.sleep(for: .milliseconds(25)) }
                planned = fake.plannedTargets
                reloads = fake.calls.filter { $0.method == "duplicates" }.count - before
            }
            #expect(reloads >= 2, "the page never reloaded: \(reloads)")
            #expect(planned.count == 1, "the click never reached the trash: \(planned), \(reloads) reloads")
        }
    }
}
