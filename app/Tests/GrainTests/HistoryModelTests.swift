import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private var utc: Calendar {
    var c = Calendar(identifier: .gregorian)
    c.timeZone = TimeZone(identifier: "UTC")!
    return c
}

/// 2026-11-06 15:00 UTC.
private let now = Date(timeIntervalSince1970: 1_793_977_200)

private func entry(_ id: String, hoursAgo: Double, bytes: UInt64 = 1_000_000_000, frees: UInt64? = nil,
                   source: String = "Disk map", name: String? = nil, putBack: Bool = false) -> HistoryEntry {
    let t = Int64(now.timeIntervalSince1970 - hoursAgo * 3_600)
    return HistoryEntry(kind: .trash, id: id, time: t, source: source, originalPath: "/Users/me/Movies/\(name ?? id).mov",
                        trashPath: "/Users/me/.Trash/\(name ?? id).mov", bytes: bytes, reclaimable: frees ?? bytes, dev: 1,
                        inode: 7, putBackAt: putBack ? t + 60 : nil, command: [], exit: nil, stopped: false)
}

private func model(_ entries: [HistoryEntry], inTrash: Set<String>? = nil) -> HistoryModel {
    HistoryModel(entries: entries, inTrash: inTrash ?? Set(entries.map(\.id)), now: { now }, calendar: utc,
                 locale: Locale(identifier: "en_GB"))
}

@Test func groupsByDayWithTodayAndYesterday() {
    let m = model([
        entry("a", hoursAgo: 1), entry("b", hoursAgo: 3),
        entry("c", hoursAgo: 20), // 19:00 yesterday
        entry("d", hoursAgo: 16 * 24),
    ])
    let days = m.days
    #expect(days.map(\.title) == ["Today", "Yesterday", "21 October"])
    #expect(days.map { $0.entries.map(\.id) } == [["a", "b"], ["c"], ["d"]])
    #expect(m.time(entry("x", hoursAgo: 1)) == "14:00")
    #expect(m.when(entry("x", hoursAgo: 20)) == "Yesterday, 19:00")
    #expect(HistoryModel.name(entry("x", hoursAgo: 1, name: "Tokyo trip")) == "Tokyo trip.mov")
    // An empty log: no days (the page shows its empty state).
    #expect(model([]).days.isEmpty)
}

@Test func putBackHidesTheButtonAndDimsTheRow() {
    let kept = entry("a", hoursAgo: 1)
    let back = entry("b", hoursAgo: 2, putBack: true)
    let m = model([kept, back])
    #expect(m.canPutBack(kept))
    #expect(!m.canPutBack(back))
    #expect(!m.isEmptied(back), "a Put back row says \"Put back\", not \"Emptied\"")
    #expect(HistoryRowState(m, back) == .putBack)
    #expect(HistoryRowState(m, kept) == .inTrash)
    // A put-back item no longer counts as freed.
    #expect(m.freedTotal == 1_000_000_000)
    #expect(m.cleanups == 1)
}

@Test func emptiedItemsCannotBePutBack() {
    let gone = entry("a", hoursAgo: 1)
    let m = model([gone], inTrash: [])
    #expect(!m.canPutBack(gone))
    #expect(m.isEmptied(gone))
    #expect(HistoryRowState(m, gone) == .emptied)
    // Still freed: it left the disk with the Trash.
    #expect(m.freedTotal == 1_000_000_000)
}

@Test func byMonthCoversSixMonths() {
    let m = model([
        entry("now", hoursAgo: 1, bytes: 3, source: "Gallery"),
        entry("oct", hoursAgo: 20 * 24, bytes: 5),
        entry("jul", hoursAgo: 120 * 24, bytes: 7, source: "List"), // early July
        entry("old", hoursAgo: 200 * 24, bytes: 11), // April: before the six months
        entry("back", hoursAgo: 2, bytes: 13, putBack: true),
    ])
    let months = m.byMonth
    #expect(months.map { $0.0 } == ["Jun", "Jul", "Aug", "Sept", "Oct", "Nov"] || months.map { $0.0 } == ["Jun", "Jul", "Aug", "Sep", "Oct", "Nov"])
    #expect(months.map { $0.1 } == [0, 7, 0, 0, 5, 3])
    #expect(m.bySource.map { $0.0 } == ["Disk map", "List", "Gallery"])
    #expect(m.bySource.map { $0.1 } == [16, 7, 3])
    #expect(m.freedTotal == 26)
}

@Test func freedCountsWhatTheTrashFreesNotTheSize() {
    // A clone (frees 1 of its 10) and a hard-linked file (frees nothing).
    let m = model([
        entry("clone", hoursAgo: 1, bytes: 10, frees: 1, source: "Gallery"),
        entry("link", hoursAgo: 2, bytes: 20, frees: 0),
        entry("plain", hoursAgo: 3, bytes: 5),
    ])
    #expect(m.freedTotal == 6)
    #expect(HistoryModel.freed(m.entries) == 6)
    #expect(m.byMonth.last?.1 == 6)
    #expect(m.bySource.map { $0.1 } == [5, 1])
}

extension WindowRenderTests {
    /// The page and its inspector (summary and a hovered row), both themes.
    @Test @MainActor func rendersCleanupHistory() async throws {
        let m = model([
            entry("a", hoursAgo: 1, bytes: 4_200_000_000, name: "Screen Recording 2024-03-02 at 10.41.22"),
            entry("b", hoursAgo: 3, bytes: 812_000_000, source: "Gallery", putBack: true),
            entry("c", hoursAgo: 20, bytes: 21_000_000_000, source: "List", name: "Old projects"),
            entry("d", hoursAgo: 16 * 24, bytes: 2_000_000_000),
        ], inTrash: ["a", "d"])
        let page = HStack(spacing: 0) {
            HistoryPage(model: m, putBack: { _ in })
            InspectorPanel(placement: .docked(width: 300)) { HistoryInspector(model: m) }
        }
        .frame(width: 1100, height: 700)
        .background(Tokens.sheet)
        for (appearance, name) in [(NSAppearance.Name.aqua, "light"), (.darkAqua, "dark")] {
            let rep = try await Offscreen.renderInWindow(page, size: CGSize(width: 1100, height: 700),
                                                         appearance: appearance, savingAs: "history-\(name)")
            #expect(rep.pixelsWide > 0)
        }
        m.hovered = m.entries[2]
        let rep = try await Offscreen.renderInWindow(page, size: CGSize(width: 1100, height: 700), appearance: .aqua,
                                                     savingAs: "history-hover-light")
        #expect(rep.pixelsWide > 0)
        let empty = HistoryPage(model: model([]), putBack: { _ in }).frame(width: 800, height: 300)
            .background(Tokens.sheet)
        _ = try await Offscreen.renderInWindow(empty, size: CGSize(width: 800, height: 300), appearance: .aqua,
                                               savingAs: "history-empty-light")
    }
}
