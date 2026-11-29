import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private let gb = FakeReclaim.gb

/// Running apps the test opens and quits.
private final class TestRunningApps: RunningApps, @unchecked Sendable {
    private let lock = NSLock()
    private var ids: Set<String>
    private var continuation: AsyncStream<Void>.Continuation?
    private let stream: AsyncStream<Void>

    init(_ ids: Set<String> = []) {
        self.ids = ids
        var c: AsyncStream<Void>.Continuation?
        stream = AsyncStream { c = $0 }
        continuation = c
    }

    func running() -> Set<String> { lock.withLock { ids } }
    func paths() -> [String] { lock.withLock { ids.map { "/Applications/\($0).app" } } }
    func changes() -> AsyncStream<Void> { stream }

    func quit(_ id: String) {
        _ = lock.withLock { ids.remove(id) }
        continuation?.yield()
    }
}

/// The app over `FakeEngine` (the m3a mockups' suggestions), its reclaim
/// model and the Suggestions screen's model; plans and verifies trashes of
/// the fixture's nodes and moves them with a `FakeMover`.
@MainActor
struct ReclaimRig {
    let fake: FakeEngine
    let app: AppModel
    let mover: FakeMover
    let reclaim: ReclaimModel
    let model: SuggestionsModel

    init(running: Set<String> = []) {
        fake = FakeEngine()
        mover = FakeMover()
        app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                       probe: FullDiskAccess(), settings: .scratch(), mover: mover)
        reclaim = ReclaimModel(app: app, runningApps: TestRunningApps(running))
        model = SuggestionsModel(reclaim: reclaim)
        Self.script(fake, mover: mover)
    }

    /// The fake's plan and verify answers, made outside the main actor (the
    /// engine's queue calls them).
    nonisolated static func script(_ fake: FakeEngine, mover: FakeMover) {
        let items = fake.reclaim.rules.flatMap(\.items).filter { $0.node != nil }
        for item in items { mover.add(item.path, inode: 100 + UInt64(item.node!.id)) }
        mover.add("/Users/me/Library/Caches", inode: 2)
        mover.add("/Users/me/Library/Developer/Xcode/DerivedData", inode: 3)
        fake.planTrashHandler = { nodes in
            let asked = items.filter { nodes.contains($0.node!) }
            let reclaimable = asked.reduce(UInt64(0)) { $0 + $1.reclaimable }
            let onDisk = asked.reduce(UInt64(0)) { $0 + $1.onDisk }
            return TrashPlan(items: asked.map {
                TrashItem(node: $0.node!, path: $0.path, displayPath: $0.path, name: $0.name, bytes: $0.onDisk,
                          reclaimable: $0.reclaimable)
            }, bytes: onDisk, reclaimable: reclaimable, onDisk: onDisk, shared: onDisk - reclaimable, refused: [])
        }
        fake.verifyTargetHandler = { node in
            let item = items.first { $0.node == node }!
            return VerifiedTarget(path: item.path, dev: 1, inode: 100 + UInt64(node.id))
        }
    }
}

/// Waits for `condition` with a deadline; false when it never held.
@MainActor
func reclaimWait(timeout: Duration = .seconds(20), _ condition: () -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        if ContinuousClock.now >= deadline { return false }
        try? await Task.sleep(for: .milliseconds(5))
    }
    return true
}

/// Draws `view` in an offscreen window with the audit's text probes on, and
/// returns the strings it laid out (and the bitmap).
@MainActor
func shownStrings<V: View>(_ view: V, size: CGSize, name: String) async -> (Set<String>, NSBitmapImageRep) {
    let audit = UIAudit.shared
    let wasEnabled = audit.isEnabled
    let wasScreen = audit.screen
    audit.isEnabled = true
    audit.screen = name
    audit.clear(screen: name)
    let host = OffscreenHost(view, size: size)
    await host.settle()
    await host.settle()
    let rep = host.snapshot()
    host.save(name)
    let strings = audit.shownStrings(screen: name)
    audit.clear(screen: name)
    audit.isEnabled = wasEnabled
    audit.screen = wasScreen
    host.close()
    return (strings, rep)
}

extension WindowRenderTests {
    /// Suggestions and its detail (Tasks 15–16), drawn in windows, so they
    /// run with the window suite, alone.
    @Suite @MainActor struct ReclaimRenderTests {
        private static let row = SuggestionRow(
            id: "docker.unused_images:docker", title: "Docker images not used by any container",
            reason: "Downloaded again with docker pull",
            topEvidence: EvidenceRec(claim: "No container uses them", source: "docker", reliable: true),
            safety: .review, confidence: .medium, reclaimable: 14 * gb, onDisk: 15 * gb, itemCount: 3, couldntTell: false)

        // MARK: - the header's three numbers

        @Test func headerHidesOnDiskWhenEqual() {
            let n = ReclaimNumbers(totals: TotalsRec(onDisk: 41 * gb, reclaimable: 41 * gb, shared: 0))
            #expect(n.headline == "41 GB")
            #expect(n.onDiskLine == nil)
            #expect(n.purgeablePill == nil)
            #expect(n.trashPill == nil)
        }

        @Test func headerShowsSharedLineWhenDifferent() {
            let n = ReclaimNumbers(totals: TotalsRec(onDisk: 61 * gb, reclaimable: 58 * gb, shared: 3 * gb))
            #expect(n.headline == "58 GB")
            #expect(n.onDiskLine == "of 61 GB on disk · 3.0 GB is shared with other files")
        }

        @Test func purgeablePillIsApartAndNotInTheHeadline() async {
            let totals = TotalsRec(onDisk: 61 * gb, reclaimable: 58 * gb, shared: 3 * gb)
            let none = ReclaimNumbers(totals: totals, purgeable: 0)
            let some = ReclaimNumbers(totals: totals, purgeable: 4 * gb)
            #expect(none.headline == some.headline)
            #expect(none.onDiskLine == some.onDiskLine)
            #expect(none.purgeablePill == nil)
            #expect(some.purgeablePill == "Also 4.0 GB purgeable · macOS frees it by itself")
            // Drawn: the pill is its own text, never part of the number.
            let (strings, _) = await shownStrings(ReclaimHeader(numbers: some) { Button("Clean") {} }
                .padding(20).frame(width: 900, alignment: .leading).background(Tokens.sheet),
                size: CGSize(width: 900, height: 160), name: "reclaim-header-purgeable")
            #expect(strings.contains("58 GB"))
            #expect(strings.contains("Also 4.0 GB purgeable · macOS frees it by itself"))
            #expect(!strings.contains { $0.contains("58") && $0.contains("purgeable") })
        }

        @Test func trashPillIsApartAndNotInTheHeadline() async {
            let totals = TotalsRec(onDisk: 61 * gb, reclaimable: 58 * gb, shared: 3 * gb)
            let empty = ReclaimNumbers(totals: totals, inTrash: 0)
            let full = ReclaimNumbers(totals: totals, purgeable: 4 * gb, inTrash: 6_200_000_000)
            #expect(empty.headline == full.headline)
            #expect(empty.trashPill == nil)
            #expect(full.trashPill == "6.2 GB in the Trash · empty it to free the space")
            let (strings, _) = await shownStrings(ReclaimHeader(numbers: full) { Button("Clean") {} }
                .padding(20).frame(width: 1000, alignment: .leading).background(Tokens.sheet),
                size: CGSize(width: 1000, height: 200), name: "reclaim-header-trash")
            #expect(strings.contains("6.2 GB in the Trash · empty it to free the space"))
            #expect(strings.contains("Show Trash"))
            #expect(strings.contains("58 GB"))
        }

        @Test func compactHeaderIsOneQuietLine() async {
            let totals = TotalsRec(onDisk: 61 * gb, reclaimable: 58 * gb, shared: 3 * gb)
            let n = ReclaimNumbers(totals: totals, purgeable: 4 * gb, inTrash: 6_200_000_000)
            #expect(n.onDiskShort == "of 61 GB on disk")
            #expect(n.sharedHelp == "3.0 GB is shared with other files")
            #expect(n.quietLine == "Also 4.0 GB purgeable · 6.2 GB in the Trash")
            #expect(ReclaimNumbers(totals: totals, purgeable: 4 * gb).quietLine == "Also 4.0 GB purgeable")
            #expect(ReclaimNumbers(totals: totals, inTrash: 6_200_000_000).quietLine == "Also 6.2 GB in the Trash")
            #expect(ReclaimNumbers(totals: totals).quietLine == nil)
            #expect(ReclaimNumbers(totals: TotalsRec(onDisk: gb, reclaimable: gb, shared: 0)).onDiskShort == nil)
            let (strings, _) = await shownStrings(ReclaimHeader(numbers: n, style: .compact) { Button("Clean") {} }
                .padding(20).frame(width: 900, alignment: .leading).background(Tokens.sheet),
                size: CGSize(width: 900, height: 140), name: "reclaim-header-compact")
            #expect(strings.contains("58 GB"))
            #expect(strings.contains("of 61 GB on disk"))
            #expect(strings.contains("Also 4.0 GB purgeable · 6.2 GB in the Trash"))
            #expect(strings.contains("Show Trash"))
            #expect(!strings.contains(n.purgeablePill ?? "-"))
            #expect(!strings.contains(n.trashPill ?? "-"))
            #expect(!strings.contains("Clean"))
        }

        // MARK: - rows

        @Test func rowIsTwoLinesWithoutTagOrEvidence() async {
            let text = SuggestionRowText(row: Self.row)
            #expect(text.evidence == "No container uses them · docker")
            #expect(text.sizeHelp == "15 GB on disk · 14 GB freed")
            #expect(text.actionTitle == "Review")
            // VoiceOver still reads safety, confidence and the evidence.
            #expect(text.accessibilityLabel.contains("review"))
            #expect(text.accessibilityLabel.contains("No container uses them"))
            #expect(ConfidenceDots(confidence: .medium).dots == [true, true, false])
            #expect(ConfidenceDots(confidence: .high).dots == [true, true, true])
            #expect(ConfidenceDots(confidence: .low).dots == [true, false, false])
            #expect(ConfidenceLevel.medium.help == "Medium confidence: 1 signal")
            #expect(ConfidenceLevel.high.help == "High confidence: 3 signals agree")
            let view = SuggestionRowView(row: Self.row, open: {}, act: {})
                .padding(.horizontal, 20).frame(width: 860).background(Tokens.sheet)
            let (strings, rep) = await shownStrings(view, size: CGSize(width: 860, height: 60), name: "suggestion-row")
            #expect(strings.contains("Docker images not used by any container"))
            #expect(strings.contains("Downloaded again with docker pull"))
            #expect(strings.contains("14 GB"))
            #expect(!strings.contains("review"))
            #expect(!strings.contains("No container uses them"))
            // Not sure enough to stay quiet: the word, not dots.
            #expect(strings.contains("Fairly sure"))
            #expect(rep.drawnSamples(pointWidth: 860, step: 2) > 200)
            #expect(ConfidenceLevel.high.rowWord == nil)
            #expect(ConfidenceLevel.medium.rowWord == "Fairly sure")
            #expect(ConfidenceLevel.low.rowWord == "Not sure")
        }

        private static func rows(_ n: Int, safety: SafetyLevel, each: UInt64) -> [SuggestionRow] {
            (0..<n).map { i in
                var r = Self.row
                r.id = "\(safety)-\(i):x"
                r.safety = safety
                r.reclaimable = each
                return r
            }
        }

        @Test func biggerGroupComesFirst() {
            let small = Self.rows(9, safety: .safe, each: gb)
            let big = Self.rows(3, safety: .review, each: 10 * gb)
            #expect(SuggestionGroups(rows: small + big).ordered.map(\.safety) == [.review, .safe])
            #expect(SuggestionGroups(rows: Self.rows(2, safety: .safe, each: 20 * gb) + big).ordered.map(\.safety)
                == [.safe, .review])
            // A tie: safe first. One group: only it.
            #expect(SuggestionGroups(rows: Self.rows(1, safety: .safe, each: gb) + Self.rows(1, safety: .review, each: gb))
                .ordered.map(\.safety) == [.safe, .review])
            #expect(SuggestionGroups(rows: big).ordered.map(\.safety) == [.review])
        }

        @Test func groupsShowFourThenMore() {
            let ten = Self.rows(10, safety: .review, each: gb)
            #expect(SuggestionGroups.visible(ten, expanded: false).map(\.id) == ten.prefix(4).map(\.id))
            #expect(SuggestionGroups.visible(ten, expanded: true).count == 10)
            #expect(SuggestionGroups.toggleLine(ten, expanded: false) == "Show 6 more · 6.0 GB")
            #expect(SuggestionGroups.toggleLine(ten, expanded: true) == "Show fewer")
            // Never "Show 1 more": five rows all show.
            let five = Self.rows(5, safety: .review, each: gb)
            #expect(SuggestionGroups.visible(five, expanded: false).count == 5)
            #expect(SuggestionGroups.toggleLine(five, expanded: false) == nil)
        }

        @Test @MainActor func moreLineOpensTheGroupAndItStaysOpen() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            guard var page = r.reclaim.page else { Issue.record("no page"); return }
            page.rows = Self.rows(10, safety: .review, each: gb)
            r.reclaim.auditSeed(page: page, safe: nil, detail: nil, protected: nil)
            let list = SuggestionsList(model: r.model).background(Tokens.sheet)
            let (closed, _) = await shownStrings(list, size: CGSize(width: 760, height: 1200), name: "suggestions-more")
            // The count in the accent, the hidden rows' size in the size
            // column.
            #expect(closed.contains("Show 6 more"))
            #expect(closed.contains("6.0 GB"))
            r.model.expandedGroups.insert("review")
            let (open, _) = await shownStrings(list, size: CGSize(width: 760, height: 1200), name: "suggestions-fewer")
            #expect(open.contains("Show fewer"))
            #expect(!open.contains("Show 6 more"))
        }

        @Test func groupsSplitBySafetyKeepingOrder() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let rows = r.reclaim.rows
            let groups = SuggestionGroups(rows: rows)
            #expect(groups.safe.map(\.id) == rows.filter { $0.safety == .safe }.map(\.id))
            #expect(groups.review.map(\.id) == rows.filter { $0.safety == .review }.map(\.id))
            #expect(!groups.safe.isEmpty && !groups.review.isEmpty)
            // Couldn't-tell rows sit only under their own line.
            let unsure = Set(r.reclaim.couldntTellRows.map(\.id))
            #expect(!unsure.isEmpty)
            #expect(groups.review.allSatisfy { !unsure.contains($0.id) })
            #expect(SuggestionGroups.heading(.safe, bytes: 7_300_000_000) == "Safe to clean · 7.3 GB")
            #expect(SuggestionGroups.heading(.review, bytes: 31 * gb) == "Review first · 31 GB")
        }

        @Test func suggestionsDrawsGroupHeadings() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let (strings, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                                  size: CGSize(width: 1052, height: 1400), name: "suggestions-groups")
            #expect(strings.contains("Safe to clean"))
            #expect(strings.contains("Review first"))
            #expect(strings.contains(SuggestionsList.cleanAllTitle))
            #expect(!strings.contains { $0.hasPrefix("Clean ") && $0.contains("safe items") })
            #expect(!strings.contains("safe"))
            #expect(!strings.contains("review"))
        }

        @Test func allReviewRowsShowNoSafeHeading() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            guard let page = r.reclaim.page else { Issue.record("no page"); return }
            var reviewOnly = page
            reviewOnly.rows = page.rows.filter { $0.safety == .review }
            r.reclaim.auditSeed(page: reviewOnly, safe: nil, detail: nil, protected: nil)
            // The list alone: the inspector's legend names both groups.
            let (strings, _) = await shownStrings(SuggestionsList(model: r.model).background(Tokens.sheet),
                                                  size: CGSize(width: 760, height: 1200), name: "suggestions-review-only")
            #expect(!strings.contains("Safe to clean"))
            #expect(!strings.contains(SuggestionsList.cleanAllTitle))
            #expect(strings.contains("Review first"))
        }

        // MARK: - the confirmation

        @Test @MainActor func confirmSheetShowsFreesAndOnDisk() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            #expect(r.reclaim.safe?.title() == "Clean 6 safe items · 41 GB")
            let run = Task { await r.model.cleanSafe() }
            guard await reclaimWait({ r.app.trash?.confirmation != nil }), let ask = r.app.trash?.confirmation else {
                Issue.record("no confirmation")
                return
            }
            #expect(ask.title == "Move 6 items to the Trash?")
            #expect(ask.freesText == "41 GB")
            #expect(ask.onDiskText == "43 GB")
            #expect(ask.sharedLine == "2.0 GB is shared with files that stay, so it isn't freed.")
            // Same on disk: no second row, no shared line.
            let even = TrashConfirmation(bytes: gb, names: ["a"], frees: gb, onDisk: gb)
            #expect(even.onDiskText == nil && even.sharedLine == nil)
            let (strings, _) = await shownStrings(ConfirmSheet(confirmation: ask) { _ in }
                .frame(width: 900, height: 640).background(Tokens.sheet),
                size: CGSize(width: 900, height: 640), name: "reclaim-confirm")
            #expect(strings.contains("Frees") && strings.contains("41 GB"))
            #expect(strings.contains("Size on disk") && strings.contains("43 GB"))
            r.app.trash?.answer(false)
            await run.value
            #expect(r.mover.calls.isEmpty)
        }

        @Test @MainActor func confirmSheetShowsStays() async {
            // Slack is open: its cache is left out, and so is the item that
            // needs an administrator.
            let r = ReclaimRig(running: [FakeReclaim.slackBundle])
            await r.reclaim.reload()
            #expect(r.reclaim.safe?.count == 5)
            let run = Task { await r.model.cleanSafe() }
            guard await reclaimWait({ r.app.trash?.confirmation != nil }), let ask = r.app.trash?.confirmation else {
                Issue.record("no confirmation")
                return
            }
            #expect(ask.staysLines == ["Stays: Your projects and Xcode", "Stays: Your apps and their settings"])
            #expect(ask.leftOut == "Left out: 1 item of Slack, which is open; 1 item that needs an administrator")
            let (strings, _) = await shownStrings(ConfirmSheet(confirmation: ask) { _ in }
                .frame(width: 900, height: 700).background(Tokens.sheet),
                size: CGSize(width: 900, height: 700), name: "reclaim-confirm-stays")
            #expect(strings.contains("Stays: Your projects and Xcode"))
            #expect(strings.contains(ask.leftOut ?? "-"))
            r.app.trash?.answer(false)
            await run.value
        }

        @Test @MainActor func cleanSafeItemsMovesThemWithSuggestionsAsTheSource() async {
            let r = ReclaimRig()
            let recorded = Locked<[TrashedItem]>([])
            r.fake.recordTrashedHandler = { @Sendable items in
                recorded.mutate { $0 += items }
                return []
            }
            await r.reclaim.reload()
            let run = Task { await r.model.cleanSafe() }
            guard await reclaimWait({ r.app.trash?.confirmation != nil }) else {
                Issue.record("no confirmation")
                return
            }
            r.app.trash?.answer(true)
            await run.value
            #expect(r.mover.calls.filter { $0 == "trash" }.count == 6)
            #expect(recorded.value.count == 6)
            #expect(recorded.value.allSatisfy { $0.source == "Suggestions" })
            #expect(r.app.toasts.current?.text == TrashService.movedText(43 * gb))
        }

        // MARK: - stoppable, honest trashes

        @Test @MainActor func stopAfterTwoOfFiveMovesTwoAndReportsThreeNotStarted() async {
            let fake = FakeEngine()
            let mover = FakeMover()
            let names = ["a", "b", "c", "d", "e"]
            let items = names.enumerated().map { i, n in
                TrashItem(node: NodeRef(generation: 1, id: UInt32(i + 1)), path: "/Users/me/\(n)",
                          displayPath: "/Users/me/\(n)", name: n, bytes: gb, reclaimable: gb)
            }
            mover.add("/Users/me", inode: 2)
            for item in items { mover.add(item.path, inode: 100 + UInt64(item.node.id)) }
            fake.planTrashHandler = { @Sendable nodes in
                let asked = items.filter { nodes.contains($0.node) }
                return TrashPlan(items: asked, bytes: UInt64(asked.count) * gb, reclaimable: UInt64(asked.count) * gb,
                                 onDisk: UInt64(asked.count) * gb, shared: 0, refused: [])
            }
            fake.verifyTargetHandler = { @Sendable node in
                VerifiedTarget(path: items[Int(node.id) - 1].path, dev: 1, inode: 100 + UInt64(node.id))
            }
            let toasts = ToastCenter()
            let service = TrashService(engine: EngineClient(engine: fake), mover: mover, toasts: toasts,
                                       settings: .scratch())
            var started = 0
            var lines: [String] = []
            let out = await service.trash(items.map(\.node), source: "Suggestions",
                                          progress: { current, total in
                                              started = current
                                              lines.append(TrashProgress(current: current, total: total).line)
                                          },
                                          stop: { started >= 2 })
            #expect(out.moved.map(\.originalPath) == ["/Users/me/a", "/Users/me/b"])
            #expect(out.notStarted == ["c", "d", "e"])
            #expect(out.entries.count == 2, "history has only what moved")
            #expect(mover.calls.filter { $0 == "trash" }.count == 2)
            #expect(lines == ["Moving 1 of 5…", "Moving 2 of 5…"])
            #expect(mover.exists("/Users/me/c") && mover.exists("/Users/me/e"))
            #expect(service.progress == nil)
            #expect(toasts.current?.text == TrashService.movedText(2 * gb))
            toasts.dismiss()
            #expect(toasts.current?.text == "Stopped · 3 items weren't started")
        }

        @Test @MainActor func stopInTheSheetFinishesTheItemInProgress() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.derivedData)
            let run = Task { await r.model.trashTicked() }
            guard await reclaimWait({ r.app.trash?.confirmation != nil }), let trash = r.app.trash else {
                Issue.record("no confirmation")
                return
            }
            // Stop as the first item starts: it finishes, the others don't.
            trash.answer(true)
            #expect(trash.progress != nil)
            trash.answer(false)
            #expect(trash.progress?.stopping == true)
            await run.value
            #expect(r.mover.calls.filter { $0 == "trash" }.count <= 1)
            #expect(trash.confirmation == nil && trash.progress == nil)
        }

        @Test func trashToastNeverSaysFreed() {
            for bytes: UInt64 in [1, 900_000, 6_200_000_000, 58 * gb] {
                let text = TrashService.movedText(bytes)
                #expect(!text.lowercased().contains("freed"))
                #expect(!text.lowercased().contains("frees"))
                #expect(text.hasSuffix(" to the Trash · Empty the Trash to get the space back"))
            }
            #expect(TrashService.movedText(6_200_000_000)
                == "Moved 6.2 GB to the Trash · Empty the Trash to get the space back")
        }

        // MARK: - the list

        @Test @MainActor func suggestionsScreenRendersTheListAndItsInspector() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let view = SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model)
            let (strings, rep) = await shownStrings(view, size: CGSize(width: 1052, height: 800),
                                                    name: "suggestions-list")
            #expect(strings.contains("You could free"))
            #expect(strings.contains("58 GB"))
            // The hero's colour key, not a line of numbers joined by dots.
            #expect(strings.contains(SuggestionsList.safeKey))
            #expect(strings.contains(SuggestionsList.reviewKey))
            #expect(!strings.contains { $0.hasPrefix("of 61 GB on disk") })
            #expect(strings.contains(SuggestionsList.cleanAllTitle))
            #expect(r.reclaim.safe?.title() == "Clean 6 safe items · 41 GB")
            #expect(strings.contains("Xcode DerivedData"))
            // The inspector shows what the page can't (design 2026-11-20).
            #expect(strings.contains("Last cleanup"))
            #expect(strings.contains("On this disk"))
            #expect(!strings.contains("Biggest wins"))
            #expect(!strings.contains("frees"))
            #expect(strings.contains(SuggestionsList.adminNote(r.reclaim.adminOnlyRows) ?? "-"))
            #expect(rep.drawnSamples(pointWidth: 1052) > 500)
        }

        @Test @MainActor func biggestWinsIsADonutOfTheLargestRows() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let inspector = SuggestionsInspector(rows: r.reclaim.rows)
            let w = inspector.wins
            // DerivedData 27, App caches 14, Docker build cache 8.6, Docker
            // images 5.4; MATLAB folded into "1 more". No "Couldn't tell" row.
            #expect(w.legend.map(\.name) == ["Xcode DerivedData", "App caches", "Docker build cache",
                                              "Docker images not used by any container", "1 more"])
            #expect(w.arcs.count == 5)
            #expect(inspector.topShare == "47%")
            // Neighbouring safe rows differ in tone.
            #expect(w.legend[0].tone != w.legend[1].tone)
            let (strings, _) = await shownStrings(inspector.frame(width: 300, height: 800).background(Tokens.sheet),
                                                  size: CGSize(width: 300, height: 800), name: "suggestions-inspector")
            // The biggest rows lead the page's wells; the inspector doesn't
            // repeat them.
            #expect(!strings.contains("Biggest wins"))
            #expect(strings.contains("Last cleanup"))
            #expect(strings.contains("Nothing cleaned yet"))
            #expect(strings.contains("Purgeable"))
            #expect(strings.contains("In the Trash"))
        }

        @Test @MainActor func emptyListSaysAllCaughtUp() async {
            let r = ReclaimRig()
            r.reclaim.auditSeed(page: SuggestionsPage(rows: [], totals: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                                                      safeTotals: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                                                      safeCount: 0, purgeable: 0, inTrash: 0, needsAdmin: 0,
                                                      junkTicked: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                                                      protectedCount: 0, pendingImages: 0, refreshing: false, stamp: 0,
                                                      duplicates: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0),
                                                      combined: TotalsRec(onDisk: 0, reclaimable: 0, shared: 0)),
                                safe: nil, detail: nil)
            let (strings, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, model: r.model),
                                                  size: CGSize(width: 1052, height: 600), name: "suggestions-empty")
            #expect(strings.contains(SuggestionsList.emptyTitle))
            #expect(strings.contains(SuggestionsList.emptyText))
        }

        // MARK: - the detail view (Task 16)

        private func detailView(_ r: ReclaimRig) -> some View {
            SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model)
        }

        @Test func detailShowsUnknownForMissingDates() async {
            #expect(DetailText.lastUsed(nil) == "unknown")
            #expect(DetailText.lastUsed(0) == "unknown")
            let now = Date()
            #expect(DetailText.lastUsed(Int64(now.timeIntervalSince1970) - 86_400, now: now) == "yesterday")
            #expect(DetailText.lastUsed(Int64(now.timeIntervalSince1970) - 4 * 30 * 86_400, now: now) == "4 months ago")
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.buildCache)
            #expect(r.reclaim.detail?.detail.items.first?.lastUsed == nil)
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 700),
                                                  name: "suggestion-detail-unknown")
            #expect(strings.contains("unknown"))
            #expect(strings.contains("Suggestions"))
            #expect(strings.contains("Docker build cache"))
            #expect(strings.contains("Fairly sure, 0 of 1 signal"))
        }

        @Test func footerFollowsTicks() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.derivedData)
            guard let d = r.reclaim.detail else {
                Issue.record("no detail")
                return
            }
            var f = DetailFooter(state: d)
            #expect(f.tickedLine == "3 of 3 ticked")
            #expect(f.freesLine == "Frees 27 GB")
            #expect(f.actionTitle == "Move to Trash")
            #expect(f.actionEnabled)
            r.reclaim.toggle(FakeReclaim.grainDerived)
            guard await reclaimWait({ r.reclaim.detail?.frees.reclaimable == 24_600_000_000 }),
                  let after = r.reclaim.detail else {
                Issue.record("frees didn't follow the tick")
                return
            }
            f = DetailFooter(state: after)
            #expect(f.tickedLine == "2 of 3 ticked")
            #expect(f.freesLine == "Frees 25 GB")
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 700),
                                                  name: "suggestion-detail-footer")
            #expect(strings.contains("2 of 3 ticked"))
            #expect(strings.contains("Frees 25 GB"))
        }

        @Test func nothingTickedDisablesAction() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.derivedData)
            for item in r.reclaim.detail?.detail.items ?? [] { r.reclaim.toggle(item.key) }
            guard let d = r.reclaim.detail else {
                Issue.record("no detail")
                return
            }
            let f = DetailFooter(state: d)
            #expect(!f.actionEnabled)
            #expect(f.freesLine == "Frees nothing")
            #expect(f.tickedLine == "0 of 3 ticked")
            // The action does nothing: no plan, no sheet, nothing moved.
            await r.model.act()
            await r.model.trashTicked()
            #expect(r.app.trash?.confirmation == nil)
            #expect(!r.fake.calls.contains { $0.method == "planTrash" })
            #expect(r.mover.calls.isEmpty)
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 700),
                                                  name: "suggestion-detail-nothing")
            #expect(strings.contains("Frees nothing"))
        }

        @Test func backReturnsToTheListAtTheSameScroll() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            r.model.listAnchor = FakeReclaim.matlab
            await r.model.open(r.reclaim.rows.first { $0.id == FakeReclaim.matlab }!)
            #expect(r.reclaim.detail != nil)
            #expect(r.model.perform(.back))
            #expect(r.reclaim.detail == nil)
            #expect(r.model.listAnchor == FakeReclaim.matlab)
            // Drawn: the list comes back scrolled to MATLAB, not at its top.
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 260),
                                                  name: "suggestions-list-scrolled")
            #expect(strings.contains("MATLAB"))
            let scrolled = r.model.listOffset
            #expect(scrolled > 200, "scrolled \(scrolled) pt")
            #expect(r.model.listAnchor == FakeReclaim.matlab)
            // The control: without the anchor, the list is at its top.
            r.model.listAnchor = nil
            _ = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 260), name: "suggestions-list-top")
            #expect(r.model.listOffset < 1)
        }

        @Test func whyInspectorShowsCommandForByCommand() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.dockerImages)
            guard let d = r.reclaim.detail?.detail else {
                Issue.record("no detail")
                return
            }
            #expect(WhyInspector.comesBack(d.comesBack) == ("By command, when needed", "docker pull"))
            #expect(WhyInspector.comesBack(.automatically) == ("Automatically", nil))
            #expect(WhyInspector.comesBack(.no) == ("No", nil))
            #expect(DetailFooter(state: r.reclaim.detail!).actionTitle == "Run docker command…")
            let (strings, _) = await shownStrings(WhyInspector(detail: d).frame(width: 300, height: 700)
                .background(Tokens.sheet), size: CGSize(width: 300, height: 700), name: "why-command")
            #expect(strings.contains(WhyInspector.title))
            #expect(strings.contains("No container uses them"))
            #expect(strings.contains("By command, when needed"))
            #expect(strings.contains("docker pull"))
            #expect(strings.contains("turn off in Settings › Cleanup"))
        }

        @Test func whyInspectorShowsStays() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.dockerImages)
            guard let docker = r.reclaim.detail?.detail else {
                Issue.record("no detail")
                return
            }
            let (strings, _) = await shownStrings(WhyInspector(detail: docker).frame(width: 300, height: 700)
                .background(Tokens.sheet), size: CGSize(width: 300, height: 700), name: "why-stays")
            #expect(strings.contains("Stays"))
            #expect(strings.contains("Containers and volumes"))
            // MATLAB's rule has no "Stays": the section is hidden.
            await r.reclaim.open(FakeReclaim.matlab)
            guard let matlab = r.reclaim.detail?.detail else {
                Issue.record("no MATLAB detail")
                return
            }
            let (none, _) = await shownStrings(WhyInspector(detail: matlab).frame(width: 300, height: 700)
                .background(Tokens.sheet), size: CGSize(width: 300, height: 700), name: "why-no-stays")
            #expect(!none.contains("Stays"))
            #expect(none.contains("No"))
        }

        @Test func needsAdminRowIsDisabledWithItsHelp() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.appCaches)
            guard let d = r.reclaim.detail,
                  let icon = d.detail.items.first(where: { $0.key == FakeReclaim.iconServices }) else {
                Issue.record("no App caches detail")
                return
            }
            #expect(icon.needsAdmin)
            #expect(!d.isTickable(icon))
            #expect(!d.ticked.contains(icon.key))
            r.reclaim.toggle(icon.key)
            #expect(r.reclaim.detail?.ticked.contains(icon.key) == false)
            #expect(DetailText.adminHelp == "Needs an administrator, which comes with the admin helper")
            let f = DetailFooter(state: d)
            #expect(f.adminLine == "500 MB needs an administrator")
            #expect(f.tickedLine == "3 of 4 ticked")
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 700),
                                                  name: "suggestion-detail-admin")
            #expect(strings.contains("500 MB needs an administrator"))
        }

        @Test func footerSaysWhichAppIsOpen() async {
            let r = ReclaimRig(running: [FakeReclaim.slackBundle])
            await r.reclaim.open(FakeReclaim.appCaches)
            guard let d = r.reclaim.detail else {
                Issue.record("no detail")
                return
            }
            let f = DetailFooter(state: d)
            #expect(f.openLine == "Slack is open. Quit it first.")
            #expect(!f.actionEnabled)
            await r.model.act()
            #expect(r.app.trash?.confirmation == nil)
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 700),
                                                  name: "suggestion-detail-open-app")
            #expect(strings.contains("Slack is open. Quit it first."))
            // Unticking Slack's cache frees the action.
            r.reclaim.toggle(FakeReclaim.slackCache)
            #expect(r.reclaim.detail.map { DetailFooter(state: $0).actionEnabled } == true)
        }

        @Test func commandActionAsksForTheCommandSheet() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.dockerImages)
            await r.model.act()
            #expect(r.model.commandRequest?.ruleId == "docker.unused_images")
            #expect(r.model.commandRequest?.items == ["postgres:15", "node:18-bullseye", "grain-dev"])
            #expect(r.model.commandRequest?.tool == "docker")
            #expect(r.app.trash?.confirmation == nil)
        }

        @Test func commandSheetShowsTheExactCommandAndCantBeUndone() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.dockerImages)
            await r.model.act()
            guard let sheet = r.model.commandSheet else {
                Issue.record("no sheet")
                return
            }
            await sheet.plan()
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1280, height: 800),
                                                  name: "command-sheet")
            #expect(strings.contains("docker image rm --force postgres:15 node:18-bullseye grain-dev"))
            #expect(strings.contains("Affects 3 items"))
            #expect(strings.contains("This can't be undone"))
            #expect(strings.contains("Stays: Containers and volumes"))
            #expect(strings.contains("Run") && strings.contains("Cancel"))
            #expect(r.fake.recordedCommands.isEmpty, "nothing runs before Run")
        }

        @Test func commandSheetShowsTheResultWithTheDockerNote() async {
            let r = ReclaimRig()
            r.model.launcher = OutputLauncher(lines: ["Deleted: sha256:a1b2"])
            await r.reclaim.open(FakeReclaim.dockerImages)
            await r.model.act()
            guard let sheet = r.model.commandSheet else {
                Issue.record("no sheet")
                return
            }
            await sheet.plan()
            await sheet.run()
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1280, height: 800),
                                                  name: "command-sheet-done")
            // FakeReclaim measures before it records, so the size is
            // whatever it measured; the title is "Freed X".
            #expect(strings.contains { $0.hasPrefix("Freed ") })
            #expect(strings.contains("Docker may take a while to hand this space back to macOS."))
            #expect(strings.contains("Done"))
        }

        // MARK: - Junk files (Task 18)

        private func junkView(_ r: ReclaimRig, _ model: JunkModel) -> some View {
            JunkScreen(reclaim: r.reclaim, windowWidth: 1280, model: model)
        }

        /// The rig with the audit's junk (all three tiers, build output and
        /// dependencies apart), totals summed without the engine.
        private func seededJunk() -> (ReclaimRig, JunkModel) {
            let r = ReclaimRig()
            r.reclaim.auditSeedJunk(AuditReclaim.junkGroups())
            let model = JunkModel(reclaim: r.reclaim)
            model.totalsFromEngine = false
            return (r, model)
        }

        @Test func junkGroupsByTier() async {
            let groups = AuditReclaim.junkGroups()
            // In order, whatever order they come in.
            #expect(JunkModel.tiers(groups.reversed()).map(\.tier) == [.nothingBreaks, .comesBack, .goneForGood])
            // An empty tier, or one whose rules all need an administrator,
            // is hidden.
            let noGone = groups.filter { $0.tier != .goneForGood }
                + [JunkGroup(tier: .goneForGood, rules: groups[2].rules.filter { $0.totals.reclaimable == 0 })]
            #expect(JunkModel.tiers(noGone).map(\.tier) == [.nothingBreaks, .comesBack])
            #expect(JunkModel.tiers([]).isEmpty)
            let (r, model) = seededJunk()
            #expect(model.adminNote == "Slim GarageBand needs an administrator, which comes with the admin helper.")
            let (strings, _) = await shownStrings(junkView(r, model), size: CGSize(width: 1280, height: 900),
                                                  name: "junk-tiers")
            #expect(strings.contains("Nothing breaks"))
            #expect(strings.contains("Comes back if you need it"))
            #expect(strings.contains("Gone for good"))
            #expect(strings.contains("Run command…"), "a command rule runs, it isn't trashed")
            // Over the engine's junk (no "Gone for good" rule), two tiers.
            let rig = ReclaimRig()
            await rig.reclaim.reload()
            let fake = JunkModel(reclaim: rig.reclaim)
            #expect(fake.groups.map(\.tier) == [.nothingBreaks, .comesBack])
            let (two, _) = await shownStrings(junkView(rig, fake), size: CGSize(width: 1280, height: 800),
                                              name: "junk-two-tiers")
            #expect(!two.contains("Gone for good"))
        }

        @Test func tierBoxTicksTheWholeTier() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let model = JunkModel(reclaim: r.reclaim)
            guard let tier = model.groups.first(where: { $0.rules.count > 1 }) else {
                Issue.record("no tier with two rules"); return
            }
            #expect(model.tierTick(tier) == .all)
            model.toggleTier(tier)
            #expect(model.tierTick(tier) == .none)
            #expect(tier.rules.allSatisfy { !model.isTicked($0) })
            model.toggle(tier.rules[0])
            #expect(model.tierTick(tier) == .some)
            model.toggleTier(tier)
            #expect(model.tierTick(tier) == .all)
        }

        @Test func junkRowsAreOneLineInCards() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let model = JunkModel(reclaim: r.reclaim)
            let (strings, _) = await shownStrings(junkView(r, model), size: CGSize(width: 1280, height: 800),
                                                  name: "junk-cards")
            for tier in model.groups.map(\.tier) {
                #expect(strings.contains(tier.title))
                #expect(strings.contains(tier.note))
                #expect(!strings.contains(tier.subtitle))
            }
            for rule in model.rules {
                #expect(strings.contains(rule.title))
                #expect(!strings.contains(rule.explanation), "\(rule.id) explanation is a tooltip now")
            }
            #expect(!strings.contains("By rule"))
        }

        @Test func untickingARuleUpdatesTheHeader() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let model = JunkModel(reclaim: r.reclaim)
            // What the engine ticks by default (D4): here every rule, the
            // commands too.
            #expect(model.tickedRules == ["xcode.derived_data", "caches.apps", "docker.unused_images",
                                          "docker.build_cache"])
            await model.refreshTotals()
            // The header counts what the sidebar does (D6): 27 GB
            // DerivedData + 14 GB App caches, each file once, + 14 GB of
            // Docker.
            #expect(model.totals.reclaimable == 55 * gb)
            #expect(model.totals.reclaimable == r.reclaim.page?.junkTicked.reclaimable)
            #expect(model.totals.onDisk == 57 * gb)
            #expect(model.actionTitle == "Move 6 items to Trash")
            let caches = model.rules.first { $0.id == "caches.apps" }!
            model.toggle(caches)
            // The header follows on its own (Engine.totals, off the main
            // thread).
            #expect(await reclaimWait { model.totals.reclaimable == 41 * gb })
            #expect(model.actionTitle == "Move 3 items to Trash")
            let (strings, _) = await shownStrings(junkView(r, model), size: CGSize(width: 1280, height: 800),
                                                  name: "junk-unticked")
            #expect(strings.contains("41 GB"))
            #expect(strings.contains(JunkList.heroLabel))
            #expect(strings.contains(JunkTier.nothingBreaks.keyTitle))
            // Nothing ticked: nothing to move, and the header says so.
            for id in ["xcode.derived_data", "docker.unused_images", "docker.build_cache"] {
                model.toggle(model.rules.first { $0.id == id }!)
            }
            #expect(await reclaimWait { model.totals.reclaimable == 0 })
            #expect(model.movable.isEmpty)
            await model.moveTicked()
            #expect(r.app.trash?.confirmation == nil, "never an empty trash")
            // And a command rule with nothing ticked runs nothing.
            let docker = model.rules.first { $0.id == "docker.unused_images" }!
            #expect(!model.canRun(docker))
            model.run(docker)
            #expect(model.commandRequest == nil)
        }

        @Test func junkTicksItemsByTheirDefaultAndOneAppIsOneEntry() async {
            let r = ReclaimRig()
            let lib = "/Users/me/Library"
            func item(_ path: String, _ node: UInt32, ticked: Bool) -> DetailItem {
                DetailItem(key: ItemKeyRec(path: path, inode: UInt64(node)), node: NodeRef(generation: 1, id: node),
                           commandItem: nil, name: URL(filePath: path).lastPathComponent, path: path, lastUsed: nil,
                           reclaimable: gb, onDisk: gb, ownerBundleId: nil, ownerName: nil, needsAdmin: false,
                           tickedByDefault: ticked, canKeep: true, timesOpened: nil, reason: nil)
            }
            let leftovers = [item("\(lib)/Application Support/com.old.App", 1, ticked: false),
                             item("\(lib)/Containers/com.old.App", 2, ticked: false)]
            let apps = [item("/Applications/Old.app", 3, ticked: false)]
            func rule(_ id: String, _ ruleId: String, _ title: String, _ items: [DetailItem]) -> JunkRule {
                JunkRule(id: id, ruleId: ruleId, title: title, explanation: "", stays: nil,
                         totals: TotalsRec(onDisk: UInt64(items.count) * gb, reclaimable: UInt64(items.count) * gb,
                                           shared: 0),
                         items: items, action: .trash, allOrNothing: false, tickedByDefault: false)
            }
            r.reclaim.auditSeedJunk([JunkGroup(tier: .goneForGood, rules: [
                rule("leftovers.deleted_apps", "leftovers.deleted_apps", "Leftovers of deleted apps", leftovers),
                rule("apps.unused:/Applications/Old.app", "apps.unused", "Old", apps),
            ])])
            let model = JunkModel(reclaim: r.reclaim)
            model.totalsFromEngine = false
            // Nothing the engine leaves unticked starts ticked.
            #expect(model.tickedItems.isEmpty)
            #expect(model.movable.isEmpty)
            // One app is one entry: ticking it takes that app alone.
            model.toggle(model.rules.first { $0.ruleId == "apps.unused" }!)
            #expect(model.movable.map(\.path) == ["/Applications/Old.app"])
            // An item's own box takes one item.
            let rule = model.rules.first { $0.ruleId == "leftovers.deleted_apps" }!
            model.toggleItem(leftovers[1], in: rule)
            #expect(model.isTicked(rule))
            #expect(Set(model.movable.map(\.path)) == ["/Applications/Old.app", "\(lib)/Containers/com.old.App"])
            // The rule's box with one item ticked unticks it.
            model.toggle(rule)
            #expect(!model.isTicked(rule))
        }

        @Test func buildOutputAndDependenciesAreSeparateRows() async {
            let (r, model) = seededJunk()
            let build = model.groups.first { $0.rules.contains { $0.id == "projects.build_output" } }
            let deps = model.groups.first { $0.rules.contains { $0.id == "projects.dependencies" } }
            #expect(build?.tier == .nothingBreaks)
            #expect(deps?.tier == .comesBack)
            let (strings, _) = await shownStrings(junkView(r, model), size: CGSize(width: 1280, height: 900),
                                                  name: "junk-build-deps")
            #expect(strings.contains("Build output in idle projects"))
            #expect(strings.contains("Dependencies in idle projects"))
        }

        @Test func expandingARuleListsItsItems() async {
            let (r, model) = seededJunk()
            let path = "/Users/me/Developer/rust-toy/target"
            let (closed, _) = await shownStrings(junkView(r, model), size: CGSize(width: 1280, height: 900),
                                                 name: "junk-closed")
            #expect(!closed.contains(path))
            let rule = model.rules.first { $0.id == "projects.build_output" }!
            model.toggleExpanded(rule)
            let (open, _) = await shownStrings(junkView(r, model), size: CGSize(width: 1280, height: 900),
                                               name: "junk-expanded")
            #expect(open.contains(path))
            #expect(open.contains("target"))
            #expect(open.contains("4.2 GB"))
            #expect(open.contains("Keep") && open.contains("Not now"))
            #expect(open.contains("Stays: Your source code"))
        }

        @Test func moveTickedAsksForTheTrashRulesOnly() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let model = JunkModel(reclaim: r.reclaim)
            await model.refreshTotals()
            let run = Task { await model.moveTicked() }
            guard await reclaimWait({ r.app.trash?.confirmation != nil }), let ask = r.app.trash?.confirmation else {
                Issue.record("no confirmation")
                return
            }
            #expect(ask.names.count == 6, "DerivedData and App caches, not the icon cache that needs an admin")
            #expect(ask.staysLines == ["Stays: Your projects and Xcode", "Stays: Your apps and their settings"])
            #expect(ask.leftOut == "Left out: 1 item that needs an administrator")
            r.app.trash?.answer(false)
            await run.value
            #expect(r.mover.calls.isEmpty)
            // A command rule's "Run command…" asks for the command sheet, every item.
            let docker = model.rules.first { $0.id == "docker.unused_images" }!
            model.run(docker)
            #expect(model.commandRequest?.items == ["postgres:15", "node:18-bullseye", "grain-dev"])
            #expect(model.commandSheet != nil)
            #expect(model.perform(.escape))
            #expect(model.commandSheet == nil)
        }

        // MARK: - System Data and macOS (Task 19)

        @Test func everySystemDataItemHasAnExplanationAndAnAction() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            guard let page = r.reclaim.systemData else {
                Issue.record("no System Data")
                return
            }
            // Items and unattributed add up to System Settings' figure.
            #expect(page.items.reduce(UInt64(0)) { $0 + $1.bytes } + page.unattributed == page.total)
            for item in page.items {
                #expect(!item.explanation.isEmpty, "\(item.name) explains itself")
                #expect(!SystemActionSpec.of(item).title.isEmpty)
            }
            let flown = Locked<[NodeRef]>([])
            let reviewed = Locked(0)
            let model = SystemDataModel(reclaim: r.reclaim, fly: { node in flown.mutate { $0.append(node) } },
                                        review: { reviewed.mutate { $0 += 1 } })
            let (strings, _) = await shownStrings(SystemDataScreen(reclaim: r.reclaim, windowWidth: 1280, model: model),
                                                  size: CGSize(width: 1280, height: 900), name: "system-data")
            #expect(strings.contains("22 GB"), "System Settings' figure")
            for g in SystemGroup.ordered { #expect(strings.contains(g.title)) }
            for item in page.items {
                #expect(strings.contains(item.name))
                // One line: the short note shows, the explanation and the
                // path are the tooltip and Details.
                if let note = item.shortNote { #expect(strings.contains(note)) }
                #expect(!strings.contains(item.path))
            }
            for title in ["Details", SystemActionSpec.trashTitle, "Show in map", "Unlock"] {
                #expect(strings.contains(title))
            }
            #expect(strings.contains { $0.hasPrefix("Plus 1.0 GB unattributed") })
            #expect(strings.contains("Why System Data is big"))
            #expect(strings.contains("Whole disk"))

            // Move to Trash… never trashes at once: it opens the items'
            // suggestion in Suggestions (per-item ticks, the open-app guard,
            // "Stays"), and plans nothing.
            let caches = page.items.first { $0.group == .safeToClear }!
            await model.trash(caches)
            #expect(r.reclaim.detail?.detail.row.id == FakeReclaim.appCaches)
            #expect(reviewed.value == 1, "the window switches to Suggestions")
            #expect(r.app.trash?.confirmation == nil)
            #expect(!r.fake.calls.contains { $0.method == "planTrash" })
            #expect(r.mover.calls.isEmpty)
            // Show in map flies to the node.
            model.show(page.items.first { $0.group == .worthReviewing }!)
            #expect(flown.value == [FakeReclaim.node(60)])
        }

        @Test func unlockIsDisabledWithItsHelp() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let admin = r.reclaim.systemData!.items.first { $0.group == .needsAdmin }!
            let spec = SystemActionSpec.of(admin)
            #expect(spec == SystemActionSpec(title: "Unlock", enabled: false, help: "Comes with the admin helper"))
            // Nothing a click on it can start.
            let model = SystemDataModel(reclaim: r.reclaim)
            await model.trash(admin)
            #expect(r.app.trash?.confirmation == nil)
        }

        @Test func managedItemsSayMacOSFreesThis() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let (strings, _) = await shownStrings(SystemDataScreen(reclaim: r.reclaim, windowWidth: 1280),
                                                  size: CGSize(width: 1280, height: 900), name: "system-data-managed")
            // Once, on the group, not on every row.
            #expect(strings.contains(SystemGroup.shrinksOnItsOwn.title))
            #expect(!strings.contains("macOS frees this"))
            #expect(strings.contains("Swap"))
            // Only beside the managed item, and never a "you could free".
            #expect(!strings.contains(ReclaimNumbers.label))
            #expect(!strings.contains { $0.contains("You could free") })
            let managed = r.reclaim.systemData!.items.filter { $0.group == .shrinksOnItsOwn }
            #expect(managed.allSatisfy { SystemActionSpec.of($0).title == "Details" })
        }

        @Test func macOSHasNoDestructiveActions() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            #expect(!r.reclaim.macos.isEmpty)
            // Even an item the engine marks otherwise is Details here.
            var odd = r.reclaim.macos[0]
            odd.action = .trash
            for item in r.reclaim.macos + [odd] {
                #expect(SystemActionSpec.of(item, readOnly: true).title == "Details")
            }
            let (strings, _) = await shownStrings(MacOSScreen(reclaim: r.reclaim, windowWidth: 1280),
                                                  size: CGSize(width: 1280, height: 800), name: "macos")
            #expect(strings.contains(MacOSVersion.sealedLine))
            #expect(strings.contains("Details"))
            #expect(strings.contains("13 GB"), "the parts' sum")
            for title in ["Move to Trash", "Show in map", "Unlock", "macOS frees this"] {
                #expect(!strings.contains(title))
            }
            #expect(strings.contains("Can it get smaller?"))
        }

        // MARK: - keyboard and accessibility (final review I7, I9, M5)

        @Test func commandDeleteInTheDetailAsksToMoveTheTickedItems() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            #expect(SuggestionsModel.actions.contains(.trash))
            #expect(!r.model.perform(.trash), "the list has nothing ⌘⌫ trashes")
            await r.reclaim.open(FakeReclaim.derivedData)
            #expect(r.model.perform(.trash))
            guard await reclaimWait({ r.app.trash?.confirmation != nil }), let ask = r.app.trash?.confirmation else {
                Issue.record("⌘⌫ asked nothing")
                return
            }
            #expect(ask.freesText == "27 GB")
            #expect(!ask.returnMoves, "Return doesn't trash from a reclaim screen")
            r.app.trash?.answer(false)
            #expect(await reclaimWait { r.app.trash?.confirmation == nil })
            #expect(r.mover.calls.isEmpty)
            // A command rule's detail: ⌘⌫ runs nothing.
            await r.reclaim.open(FakeReclaim.dockerImages)
            #expect(!r.model.perform(.trash))
            #expect(r.model.commandRequest == nil)
            // The map's confirmation still answers Return.
            #expect(TrashConfirmation(bytes: 1, names: ["a"]).returnMoves)
        }

        @Test func aVoiceOverPressOnARowOnlyOpensIt() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let host = OffscreenHost(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                     size: CGSize(width: 1052, height: 800))
            defer {
                host.close()
                setAppAccessibility(false)
            }
            let elements = await settledAccessibility(host)
            let labels = elements.compactMap { $0.accessibilityLabel() }
            guard let row = elements.first(where: { ($0.accessibilityLabel() ?? "").hasPrefix("Xcode DerivedData, ") })
            else {
                Issue.record("no named element for the row: \(labels)")
                return
            }
            #expect(row.accessibilityRole() == .button)
            // The label is the row's AXDescription; no "Opens it" hint as its
            // AXHelp (final review M1); its id is the row's.
            #expect(row.accessibilityHelp() != "Opens it")
            // The evidence line's tooltip reaches AXHelp once, never once
            // per piece of the line (hand check 2026-11-15: "X, X").
            for shown in r.reclaim.rows {
                guard let el = elements.first(where: { $0.accessibilityIdentifier() == shown.id }) else { continue }
                let evidence = SuggestionRowText(row: shown).evidence
                let help = el.accessibilityHelp() ?? ""
                #expect(help.components(separatedBy: evidence).count - 1 <= 1, "\(shown.id) AXHelp: \(help)")
                #expect(!help.hasPrefix(", ") && !help.hasSuffix(", "), "\(shown.id) AXHelp: \(help)")
            }
            #expect(row.accessibilityIdentifier() == FakeReclaim.derivedData)
            #expect(labels.contains("Move to Trash: Xcode DerivedData"), "the row's action is its own element")
            _ = row.accessibilityPerformPress()
            guard await reclaimWait({ r.reclaim.detail?.detail.row.id == FakeReclaim.derivedData }) else {
                Issue.record("pressing the row didn't open it")
                return
            }
            try? await Task.sleep(for: .milliseconds(200))
            #expect(r.app.trash?.confirmation == nil, "a press on the row never asks to trash")
        }

        @Test func aSidebarPressWhileTheSnapshotLoadsSelects() async {
            let r = ReclaimRig()
            #expect(r.app.isLoadingSnapshot, "nothing launched: still loading")
            let sidebar = SidebarModel(app: r.app, reclaim: r.reclaim)
            let host = OffscreenHost(SidebarView(model: sidebar).frame(height: 700),
                                     size: CGSize(width: 228, height: 700))
            defer {
                host.close()
                setAppAccessibility(false)
            }
            let elements = await settledAccessibility(host)
            guard let row = elements.first(where: { $0.accessibilityLabel() == "Suggestions" }) else {
                Issue.record("no Suggestions row: \(elements.compactMap { $0.accessibilityLabel() })")
                return
            }
            _ = row.accessibilityPerformPress()
            guard await reclaimWait({ sidebar.selection == .suggestions }) else {
                Issue.record("the press was ignored while loading")
                return
            }
            #expect(DetailContent.of(phase: r.app.phase, screen: sidebar.screen) == .screen(.suggestions))
        }

        @Test func aSidebarPressInTheWindowWhileTheSnapshotLoadsShowsTheSection() async {
            let fake = FakeEngine()
            let gate = DispatchSemaphore(value: 0)
            fake.loadSnapshotHandler = {
                _ = gate.wait(timeout: .now() + 20)
                return nil
            }
            let app = AppModel(launchArgs: LaunchArgs([:], release: false), engine: EngineClient(engine: fake),
                               probe: FullDiskAccess(), settings: .scratch())
            let host = OffscreenHost(MainWindow(model: app), size: CGSize(width: 1280, height: 800))
            defer {
                gate.signal()
                host.close()
                setAppAccessibility(false)
            }
            guard await reclaimWait({ fake.calls.contains { $0.method == "loadSnapshot" } }) else {
                Issue.record("the load never started")
                return
            }
            let elements = await settledAccessibility(host)
            #expect(app.isLoadingSnapshot)
            guard let row = elements.first(where: { $0.accessibilityLabel() == "Suggestions" }) else {
                Issue.record("no Suggestions row: \(elements.compactMap { $0.accessibilityLabel() })")
                return
            }
            _ = row.accessibilityPerformPress()
            var shown = false
            let deadline = ContinuousClock.now + .seconds(5)
            while ContinuousClock.now < deadline, !shown {
                await host.settle(.milliseconds(100))
                shown = accessibilityElements(host.host).contains {
                    $0.accessibilityLabel() == SuggestionsList.loadingText
                }
            }
            #expect(shown, "the press during the load didn't show Suggestions' loading state")
            #expect(app.isLoadingSnapshot, "still loading")
        }

        @Test func everyTickBoxInTheDetailHasAName() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.appCaches)
            let host = OffscreenHost(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                     size: CGSize(width: 1052, height: 800))
            defer {
                host.close()
                setAppAccessibility(false)
            }
            let boxes = await settledAccessibility(host).filter { $0.accessibilityRole() == .checkBox }
            let names = boxes.map { $0.accessibilityLabel() ?? "" }
            #expect(boxes.count == 5, "the header box and four items: \(names)")
            #expect(names.allSatisfy { !$0.isEmpty && !$0.contains(", ") }, "named once each: \(names)")
            #expect(names.contains(DetailText.tickAll))
            #expect(names.contains("com.tinyspeck.slackmacgap"))
        }

        @Test func everyPutBackInCleanupHistoryIsReachable() async {
            let model = AuditScene.historyModel()
            let pressed = Locked<[String]>([])
            let host = OffscreenHost(HistoryPage(model: model, putBack: { e in pressed.mutate { $0.append(e.id) } })
                .background(Tokens.sheet), size: CGSize(width: 900, height: 1200))
            defer {
                host.close()
                setAppAccessibility(false)
            }
            let elements = await settledAccessibility(host)
            let putBack = elements.filter { ($0.accessibilityLabel() ?? "").hasPrefix("Put back ") }
            // "a" (today) and "d" (16 days ago) are still in the Trash.
            #expect(putBack.count == 2, "\(elements.compactMap { $0.accessibilityLabel() })")
            // The older one can be pressed on its own.
            guard let older = putBack.first(where: { $0.accessibilityLabel() == "Put back Wedding edit.fcpbundle" }) else {
                Issue.record("the older Put back isn't reachable")
                return
            }
            older.accessibilityPerformPress()
            #expect(await reclaimWait { pressed.value == ["d"] }, "pressed: \(pressed.value)")
        }

        @Test func allOrNothingItemsOfferNoKeep() async {
            let r = ReclaimRig()
            await r.reclaim.open(FakeReclaim.buildCache)
            let (strings, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 700),
                                                  name: "suggestion-detail-all-or-nothing")
            #expect(strings.contains("build-cache"))
            #expect(!strings.contains("Keep"))
            #expect(!strings.contains("Not now"))
            await r.reclaim.open(FakeReclaim.dockerImages)
            let (docker, _) = await shownStrings(detailView(r), size: CGSize(width: 1052, height: 700),
                                                 name: "suggestion-detail-keep")
            #expect(docker.contains("Keep") && docker.contains("Not now"))
        }

        @Test func couldntTellAppsShowOnTheirOwnLine() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let (strings, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                                  size: CGSize(width: 1052, height: 1400), name: "suggestions-couldnt-tell")
            #expect(strings.contains(SuggestionsList.couldntTellTitle))
            #expect(strings.contains(SuggestionsList.couldntTellText))
            #expect(strings.contains("zoom.us"))
            // Its reason says it once: no "Last used: unknown" under it.
            #expect(strings.contains("Couldn't tell when it was last opened"))
            #expect(!strings.contains("Last used: unknown"))
            let text = SuggestionRowText(row: r.reclaim.couldntTellRows[0])
            #expect(!text.showsEvidence)
            #expect(text.actionTitle == "Review")
        }

        @Test func moveToTrashOnASafeRowGoesStraightToTheConfirmation() async {
            let r = ReclaimRig()
            await r.reclaim.reload()
            let row = r.reclaim.rows.first { $0.id == FakeReclaim.derivedData }!
            let run = Task { await r.model.open(row, act: true) }
            guard await reclaimWait({ r.app.trash?.confirmation != nil }), let ask = r.app.trash?.confirmation else {
                Issue.record("no confirmation")
                return
            }
            #expect(r.reclaim.detail?.detail.row.id == FakeReclaim.derivedData)
            #expect(ask.staysLines == ["Stays: Your projects and Xcode"])
            #expect(ask.freesText == "27 GB")
            r.app.trash?.answer(false)
            await run.value
        }
    }
}

/// An accessibility element of a hosted SwiftUI view, asked through the
/// Objective-C accessibility methods (SwiftUI's nodes aren't
/// `NSAccessibilityElement`s).
@MainActor
struct AXNode {
    let object: AnyObject

    func accessibilityLabel() -> String? { object.accessibilityLabel?() }
    func accessibilityRole() -> NSAccessibility.Role? { object.accessibilityRole?() }
    /// AXHelp: a hint lands here and hides the children's tooltips.
    func accessibilityHelp() -> String? { object.accessibilityHelp?() }
    func accessibilityIdentifier() -> String? { object.accessibilityIdentifier?() }
    @discardableResult
    func accessibilityPerformPress() -> Bool { object.accessibilityPerformPress?() ?? false }
    var children: [Any] { (object.accessibilityChildren?() ?? nil) ?? [] }
}

/// Every accessibility element under `root`, depth first.
@MainActor
func accessibilityElements(_ root: NSView) -> [AXNode] {
    var out: [AXNode] = []
    func walk(_ node: AXNode, depth: Int) {
        guard depth < 60 else { return }
        for child in node.children {
            let n = AXNode(object: child as AnyObject)
            out.append(n)
            walk(n, depth: depth + 1)
        }
    }
    walk(AXNode(object: root), depth: 0)
    return out
}

/// Turn the app's accessibility tree on or off, as an assistive app does
/// (the old attribute setter, by selector: it is deprecated). Off again
/// after each test: left on, it slows every later window render.
@MainActor
func setAppAccessibility(_ on: Bool) {
    let set = NSSelectorFromString("accessibilitySetValue:forAttribute:")
    for attribute in ["AXEnhancedUserInterface", "AXManualAccessibility"] {
        _ = NSApplication.shared.perform(set, with: NSNumber(value: on), with: attribute as NSString)
    }
}

/// The hosted view's accessibility elements once SwiftUI has built them;
/// the caller turns the tree off again (`setAppAccessibility(false)`).
@MainActor
func settledAccessibility<V: View>(_ host: OffscreenHost<V>) async -> [AXNode] {
    // What an assistive app sets: without it SwiftUI builds no tree.
    setAppAccessibility(true)
    await host.settle()
    var out = accessibilityElements(host.host)
    let deadline = ContinuousClock.now + .seconds(5)
    while ContinuousClock.now < deadline {
        await host.settle(.milliseconds(100))
        out = accessibilityElements(host.host)
        if out.contains(where: { !($0.accessibilityLabel() ?? "").isEmpty }) { break }
    }
    return out
}

/// Prints `lines` and exits 0, running nothing.
private struct OutputLauncher: ProcessLauncher {
    let lines: [String]
    func run(_ tool: String, _ args: [String], timeout: Duration,
             output: @escaping @Sendable (String) -> Void) async -> Int32 {
        for line in lines { output(line) }
        return 0
    }
}

// MARK: - Smart suggestions (stage 3b, Task 12)

extension WindowRenderTests.ReclaimRenderTests {
    /// The rig with the audit's smart page (312 kept out, 788 images to read).
    @MainActor private func smartRig(protected: ProtectedState? = nil, detail: DetailState? = nil) -> ReclaimRig {
        let r = ReclaimRig()
        r.reclaim.auditSeed(page: AuditReclaim.page(empty: false, smart: true), safe: nil, detail: detail,
                            protected: protected)
        return r
    }

    @Test @MainActor func suggestionsEndsWithTheProtectedLine() async {
        #expect(SuggestionsList.protectedLine(0) == nil)
        #expect(SuggestionsList.protectedLine(1) == "1 file kept out because it looks personal")
        #expect(SuggestionsList.protectedLine(312) == "312 files kept out because they look personal")
        let r = smartRig()
        // Smart groups are ordinary rows, ranked with the packs.
        #expect(r.reclaim.rows.contains { $0.title == "Screenshots you don't go back to" })
        let (strings, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                              size: CGSize(width: 1052, height: 1600), name: "suggestions-smart")
        #expect(strings.contains("Screenshots you don't go back to"))
        #expect(strings.contains("AI images you made once"))
        #expect(strings.contains("312 files kept out because they look personal"))
        #expect(strings.contains(SuggestionsList.adminNote(r.reclaim.adminOnlyRows) ?? "-"))
        // The line opens the page in place; ⌘[ and Esc go back.
        r.fake.protectedFilesHandler = { [ProtectedCategory(category: "identity", count: 1)] }
        r.fake.protectedPageHandler = { _, _, _ in
            [ProtectedItem(key: ItemKeyRec(path: "/Users/me/Downloads/passport.pdf", inode: 9), name: "passport.pdf",
                           path: "~/Downloads/passport.pdf", reason: "Looks like an identity document")]
        }
        await r.model.openProtected()
        #expect(r.reclaim.protected?.loaded == true)
        #expect(r.reclaim.protected?.categories.first?.items.first?.name == "passport.pdf")
        let (page, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                           size: CGSize(width: 1052, height: 800), name: "protected-open")
        #expect(page.contains(ProtectedText.title))
        #expect(page.contains("Suggestions"), "the breadcrumb back")
        #expect(page.contains("Last cleanup"), "the inspector stays Suggestions'")
        #expect(r.model.perform(.back))
        #expect(r.reclaim.protected == nil)
        await r.model.openProtected()
        #expect(r.model.perform(.escape))
        #expect(r.reclaim.protected == nil)
        #expect(!r.model.perform(.escape), "nothing left to close")
    }

    @Test @MainActor func protectedCategoriesPageFifty() async {
        let r = smartRig()
        func file(_ category: String, _ i: Int) -> ProtectedItem {
            ProtectedItem(key: ItemKeyRec(path: "/Users/me/Documents/\(category)-\(i).pdf", inode: UInt64(1000 + i)),
                          name: "\(category)-\(i).pdf", path: "~/Documents/\(category)-\(i).pdf",
                          reason: "Looks like an identity document · text read on the Mac")
        }
        let all = ["identity": (0..<120).map { file("identity", $0) }, "financial": (0..<3).map { file("financial", $0) }]
        let asked = Locked<[(String, UInt32, UInt32)]>([])
        r.fake.protectedFilesHandler = {
            [ProtectedCategory(category: "identity", count: 120), ProtectedCategory(category: "financial", count: 3)]
        }
        r.fake.protectedPageHandler = { category, offset, limit in
            asked.mutate { $0.append((category, offset, limit)) }
            let items = all[category] ?? []
            let start = min(Int(offset), items.count)
            return Array(items[start..<min(start + Int(limit), items.count)])
        }
        await r.model.openProtected()
        guard let p = r.reclaim.protected else {
            Issue.record("the page didn't open")
            return
        }
        #expect(p.categories.map(\.id) == ["identity", "financial"])
        #expect(p.categories[0].items.count == 50)
        #expect(p.categories[0].hasMore)
        #expect(p.categories[1].items.count == 3)
        #expect(!p.categories[1].hasMore)
        #expect(asked.value.allSatisfy { $0.2 == 50 }, "every page asks for 50")
        // Drawn with the first category cut to 3 files, so "Show more" is on
        // screen (the list is lazy).
        var shown = p
        shown.categories[0].items = Array(p.categories[0].items.prefix(3))
        #expect(ProtectedText.more(p.categories[0]) == "Show 70 more")
        let (strings, _) = await shownStrings(ProtectedListView(model: r.model, state: shown)
            .frame(width: 760, height: 900).background(Tokens.sheet), size: CGSize(width: 760, height: 900),
            name: "protected-fifty")
        #expect(strings.contains("Identity documents"))
        #expect(strings.contains("120"))
        #expect(strings.contains("Show 117 more"))
        #expect(strings.contains("Not sensitive"))
        #expect(strings.contains("Looks like an identity document · text read on the Mac"))
        await r.reclaim.moreProtected("identity")
        #expect(r.reclaim.protected?.categories[0].items.count == 100)
        #expect(asked.value.last?.1 == 50, "the next page starts after the first")
        await r.reclaim.moreProtected("identity")
        #expect(r.reclaim.protected?.categories[0].items.count == 120)
        #expect(r.reclaim.protected?.categories[0].hasMore == false)
        // No file twice.
        #expect(Set(r.reclaim.protected?.categories[0].items.map(\.key) ?? []).count == 120)
    }

    @Test @MainActor func notSensitiveAsksFirst() async {
        let r = smartRig(protected: AuditReclaim.protectedState())
        guard let item = r.reclaim.protected?.categories.first(where: { $0.id == "financial" })?.items.first else {
            Issue.record("no protected file")
            return
        }
        // The press only asks: nothing is marked yet.
        r.reclaim.askNotSensitive(item)
        #expect(r.reclaim.askingNotSensitive == item)
        #expect(r.fake.notSensitive.isEmpty)
        let (asking, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                             size: CGSize(width: 1052, height: 800), name: "protected-not-sensitive-ask")
        #expect(asking.contains(ProtectedText.askTitle(item.name)))
        #expect(asking.contains(ProtectedText.askText))
        #expect(asking.contains("Cancel"))
        // Esc cancels the question, not the page; ⌘[ does nothing meanwhile.
        #expect(!r.model.perform(.back))
        #expect(r.model.trashKeyContext().confirming)
        #expect(r.model.perform(.escape))
        #expect(r.reclaim.askingNotSensitive == nil)
        #expect(r.reclaim.protected != nil)
        #expect(r.fake.notSensitive.isEmpty, "Cancel marks nothing")
        // Confirmed: marked, and the toast offers Undo, which protects it
        // again.
        r.reclaim.askNotSensitive(item)
        await r.reclaim.confirmNotSensitive()
        #expect(r.reclaim.askingNotSensitive == nil)
        #expect(r.fake.notSensitive == [item.key])
        #expect(r.app.toasts.current?.undo != nil)
        r.app.toasts.undo()
        #expect(await reclaimWait { r.fake.unmarked == [item.key] })
        // A failed undo says where to go.
        r.fake.unmarkNotSensitiveHandler = { _ in throw FfiError.NotFound(path: "gone") }
        #expect(await r.reclaim.protectAgain(item.key) == false)
        #expect(r.app.toasts.current?.text.contains("Settings › Cleanup") == true)
    }

    @Test @MainActor func smartRowsAndTheProtectedLineAreReadable() async {
        let r = smartRig()
        let host = OffscreenHost(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                 size: CGSize(width: 1052, height: 1600))
        defer {
            host.close()
            setAppAccessibility(false)
        }
        let labels = await settledAccessibility(host).compactMap { $0.accessibilityLabel() }
        #expect(labels.contains { $0.hasPrefix("Screenshots you don't go back to, ") }, "\(labels)")
        #expect(labels.contains("312 files kept out because they look personal"), "\(labels)")
        // The open list reads each file as one element, and its button.
        let p = smartRig(protected: AuditReclaim.protectedState())
        let page = OffscreenHost(SuggestionsScreen(reclaim: p.reclaim, windowWidth: 1280, model: p.model),
                                 size: CGSize(width: 1052, height: 900))
        defer { page.close() }
        let files = await settledAccessibility(page).compactMap { $0.accessibilityLabel() }
        #expect(files.contains { $0.hasPrefix("Form16_FY2025-26_PartB_signed.pdf, ~/Downloads/") && $0.contains("tax") },
                "\(files)")
        #expect(files.contains("Not sensitive: Form16_FY2025-26_PartB_signed.pdf"), "\(files)")
    }

    @Test @MainActor func otherCategoryHasAName() {
        #expect(ProtectedText.category("other") == "Other personal files")
        #expect(ProtectedText.category("identity") == "Identity documents")
    }

    @Test @MainActor func notSensitiveCallsTheEngine() async {
        let r = smartRig(protected: AuditReclaim.protectedState())
        r.fake.markNotSensitiveHandler = { [fake = r.fake] _ in fake.bumpStamp() }
        guard let item = r.reclaim.protected?.categories.first(where: { $0.id == "financial" })?.items.first else {
            Issue.record("no protected file")
            return
        }
        let before = r.fake.calls.filter { $0.method == "suggestions" }.count
        await r.reclaim.notSensitive(item)
        #expect(r.fake.notSensitive == [item.key])
        // Out of the list at once, the count follows.
        let financial = r.reclaim.protected?.categories.first { $0.id == "financial" }
        #expect(financial?.count == 1)
        #expect(financial?.items.contains { $0.key == item.key } == false)
        // Suggestions is read again once the engine's rebuild is in.
        #expect(await reclaimWait { r.fake.calls.filter { $0.method == "suggestions" }.count > before })
        // A failed mark changes nothing.
        r.fake.markNotSensitiveHandler = { _ in throw FfiError.NotFound(path: "gone") }
        let education = r.reclaim.protected?.categories.first { $0.id == "education_work" }?.items.first
        if let education {
            await r.reclaim.notSensitive(education)
            #expect(r.reclaim.protected?.categories.first { $0.id == "education_work" }?.items.count == 1)
        }
    }

    @Test @MainActor func spotlightOffShowsTheNote() async {
        let r = smartRig()
        let relevance = RelevanceScheduler(app: r.app, reclaim: r.reclaim)
        relevance.auditSeed(spotlightOff: true, fallback: true)
        r.model.howStartsOpen = true
        r.model.aboutStartsOpen = true
        let (strings, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, relevance: relevance,
                                                                windowWidth: 1280, model: r.model),
                                              size: CGSize(width: 1052, height: 1800), name: "suggestions-spotlight-off")
        #expect(strings.contains(SpotlightNote.text(fallback: true)))
        #expect(SpotlightNote.more(fallback: true).contains("Fairly sure"))
        #expect(strings.contains(SpotlightNote.more(fallback: true)))
        #expect(strings.contains(SpotlightNote.showHow))
        #expect(strings.contains(SpotlightNote.how))
        #expect(strings.contains("Still reading 788 images"))
        // "How Grain decides" folds into "How suggestions work".
        #expect(strings.contains(SuggestionsInspector.decidesTitle))
        for section in SuggestionsInspector.decides { #expect(strings.contains(section.title)) }
        // Spotlight on: no note.
        relevance.auditSeed(spotlightOff: false, fallback: false)
        let (on, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, relevance: relevance,
                                                           windowWidth: 1280, model: r.model),
                                         size: CGSize(width: 1052, height: 1800), name: "suggestions-spotlight-on")
        #expect(!on.contains(SpotlightNote.text(fallback: true)))
        #expect(!on.contains(SpotlightNote.showHow))
        #expect(SuggestionsList.readingLine(0) == nil)
        #expect(SuggestionsList.readingLine(1) == "Still reading 1 image")
    }

    @Test @MainActor func detailShowsTimesOpenedAndNeverOpened() async {
        #expect(DetailText.timesOpened(nil) == "unknown")
        #expect(DetailText.timesOpened(0) == "0")
        #expect(DetailText.timesOpened(2) == "2")
        guard let smart = AuditReclaim.detail(.smartDetail) else {
            Issue.record("no smart detail")
            return
        }
        #expect(DetailText.isSmart(smart.detail))
        #expect(DetailText.lastUsed(smart.detail.items[0]) == "never opened")
        let r = smartRig(detail: smart)
        let (strings, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                              size: CGSize(width: 1052, height: 700), name: "suggestion-detail-smart")
        #expect(strings.contains("Times opened"))
        #expect(strings.contains("never opened"))
        // Each item's own words, without the habit they all share (the
        // row's reason, in the inspector, says it).
        #expect(DetailText.sharedHabit(smart.detail.items) == "You usually stop opening screenshots after 6 days.")
        #expect(strings.contains("This one arrived 4 months ago, not opened since."))
        #expect(strings.contains("You last opened it 4 months ago."))
        #expect(!strings.contains("You usually stop opening screenshots after 6 days. This one arrived 4 months ago, "
                + "not opened since."))
        #expect(strings.contains("unknown"), "the fallback counts no opens")
        #expect(strings.contains("2"))
        // Space previews the hovered file, else the first.
        var files = r.model.previewFiles()
        #expect(files.urls.count == 4)
        #expect(files.current == 0)
        r.model.hoveredPath = smart.detail.items[2].path
        files = r.model.previewFiles()
        #expect(files.urls[files.current].path == smart.detail.items[2].path)
        // A 3a rule's detail has no "Times opened".
        await r.reclaim.open(FakeReclaim.derivedData)
        let (pack, _) = await shownStrings(SuggestionsScreen(reclaim: r.reclaim, windowWidth: 1280, model: r.model),
                                           size: CGSize(width: 1052, height: 700), name: "suggestion-detail-pack")
        #expect(!pack.contains("Times opened"))
    }

    @Test func itemReasonsKeepTheirOwnWords() {
        func item(_ reason: String?) -> DetailItem {
            var it = AuditReclaim.detail(.smartDetail)!.detail.items[0]
            it.reason = reason
            return it
        }
        let a = item("You usually stop opening screenshots after 6 days. You last opened it 1 year ago.")
        let b = item("You usually stop opening screenshots after 6 days. This one is 4 months old and was never reopened.")
        let other = item("You usually stop opening videos after 9 days. You last opened it 2 years ago.")
        #expect(DetailText.sharedHabit([a, b]) == "You usually stop opening screenshots after 6 days.")
        #expect(DetailText.sharedHabit([a, other]) == nil, "no habit shared: each says all of it")
        #expect(DetailText.sharedHabit([a]) == nil, "one item keeps its whole sentence")
        #expect(DetailText.reason(a, dropping: DetailText.sharedHabit([a, b])) == "You last opened it 1 year ago.")
        #expect(DetailText.reason(a) == a.reason)
        #expect(DetailText.reason(item(nil)) == nil)
        #expect(DetailText.reason(item("  ")) == nil)
    }
}
