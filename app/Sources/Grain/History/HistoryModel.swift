import Foundation
import Observation
@preconcurrency import GrainFFI

/// One day of Cleanup history.
struct HistoryDay: Identifiable {
    let title: String
    var entries: [HistoryEntry]
    var id: String { title }
}

/// Cleanup history (design §29, §32): every trash in the action log by
/// day, what Grain has freed, by month and by source, and which items can
/// still be put back.
@Observable
final class HistoryModel {
    /// Every trash, newest first (the engine's order).
    private(set) var entries: [HistoryEntry]
    /// Ids whose item is still in the Trash.
    private(set) var inTrash: Set<String>
    /// The bytes trashed and not put back (`freed_since`).
    private(set) var freedTotal: UInt64
    /// The row under the pointer: the inspector shows it.
    var hovered: HistoryEntry?
    /// Why the last load failed, shown inline.
    private(set) var error: String?

    @ObservationIgnored let now: () -> Date
    @ObservationIgnored let calendar: Calendar
    @ObservationIgnored let locale: Locale

    init(entries: [HistoryEntry] = [], inTrash: Set<String> = [], now: @escaping () -> Date = Date.init,
         calendar: Calendar = .current, locale: Locale = .current) {
        self.entries = entries
        self.inTrash = inTrash
        self.now = now
        self.calendar = calendar
        self.locale = locale
        freedTotal = Self.freed(entries)
    }

    /// Read the log, the freed total, and which items are still in the
    /// Trash (an `lstat` each, off the main thread, matching the inode the
    /// log recorded).
    @MainActor
    func load(engine: any EngineAPI, mover: any FileMover) async {
        do {
            // Trashes and command runs (no item to put back; "Stopped"
            // when the user stopped one).
            let fresh = try await engine.history()
            let total = try await engine.freedSince()
            nonisolated(unsafe) let all = fresh
            let present = await Task.detached { () -> Set<String> in
                var ids = Set<String>()
                for e in all where e.kind == .trash && e.putBackAt == nil {
                    if let id = try? mover.identity(URL(filePath: e.trashPath)), id.dev == e.dev, id.inode == e.inode {
                        ids.insert(e.id)
                    }
                }
                return ids
            }.value
            entries = fresh
            inTrash = present
            freedTotal = total
            error = nil
            if let h = hovered { hovered = fresh.first { $0.id == h.id } }
        } catch {
            self.error = "Cleanup history couldn't be read."
            FileHandle.standardError.write(Data("Grain: couldn't read the history: \(error)\n".utf8))
        }
    }

    // MARK: - rows

    /// Whether Put back can be offered: the item is still in the Trash and
    /// wasn't put back.
    func canPutBack(_ e: HistoryEntry) -> Bool {
        e.kind == .trash && e.putBackAt == nil && inTrash.contains(e.id)
    }

    /// The item left the Trash (emptied, or moved away) without a Put back.
    func isEmptied(_ e: HistoryEntry) -> Bool {
        e.kind == .trash && e.putBackAt == nil && !inTrash.contains(e.id)
    }

    /// The entries by day, newest first: "Today", "Yesterday", then the
    /// date as "21 October" in the user's locale.
    var days: [HistoryDay] {
        var out: [HistoryDay] = []
        var lastDay: Date?
        // The log's order (newest written first) keeps one second's trashes in order.
        for e in entries {
            let day = calendar.startOfDay(for: Self.date(e))
            if day == lastDay {
                out[out.count - 1].entries.append(e)
            } else {
                out.append(HistoryDay(title: dayTitle(day), entries: [e]))
                lastDay = day
            }
        }
        return out
    }

    func dayTitle(_ day: Date) -> String {
        let today = calendar.startOfDay(for: now())
        if day == today { return "Today" }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: today), day == yesterday {
            return "Yesterday"
        }
        let f = DateFormatter()
        f.locale = locale
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.setLocalizedDateFormatFromTemplate("dMMMM")
        return f.string(from: day)
    }

    /// "14:05" (the user's locale decides 12 or 24 hours).
    func time(_ e: HistoryEntry) -> String {
        let f = DateFormatter()
        f.locale = locale
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.setLocalizedDateFormatFromTemplate("jjmm")
        return f.string(from: Self.date(e))
    }

    /// "Today, 14:05".
    func when(_ e: HistoryEntry) -> String {
        "\(dayTitle(calendar.startOfDay(for: Self.date(e)))), \(time(e))"
    }

    /// The row's name: the last path component; a command run's command.
    static func name(_ e: HistoryEntry) -> String {
        if e.kind == .command {
            guard let tool = e.command.first else { return e.source }
            return CommandText.line(tool: tool, args: Array(e.command.dropFirst()))
        }
        return URL(filePath: e.originalPath).lastPathComponent
    }

    /// Under the name: "Moved to Trash at 14:05 · from Suggestions", or for
    /// a command run "Ran at 14:05 · docker.unused_images".
    func line(_ e: HistoryEntry) -> (String, String) {
        e.kind == .command ? ("Ran at \(time(e))", e.source) : ("Moved to Trash at \(time(e))", "from \(e.source)")
    }

    static func date(_ e: HistoryEntry) -> Date { Date(timeIntervalSince1970: TimeInterval(e.time)) }

    // MARK: - the inspector

    /// Trashes (one action, possibly several items) not put back.
    var cleanups: Int {
        Set(entries.filter { $0.putBackAt == nil }.map { "\($0.time)|\($0.source)" }).count
    }

    /// The freed bytes of each of the last six months, oldest first, with
    /// the month's short name ("Oct").
    var byMonth: [(String, UInt64)] {
        let thisMonth = calendar.dateInterval(of: .month, for: now())?.start ?? now()
        let f = DateFormatter()
        f.locale = locale
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.setLocalizedDateFormatFromTemplate("MMM")
        return (0..<6).reversed().compactMap { back -> (String, UInt64)? in
            guard let start = calendar.date(byAdding: .month, value: -back, to: thisMonth),
                  let end = calendar.date(byAdding: .month, value: 1, to: start) else { return nil }
            let bytes = entries.filter { e in
                let d = Self.date(e)
                return e.putBackAt == nil && d >= start && d < end
            }.reduce(UInt64(0)) { $0 &+ $1.reclaimable }
            return (f.string(from: start), bytes)
        }
    }

    /// The freed bytes by where they were cleaned from, largest first.
    var bySource: [(String, UInt64)] {
        var sums: [String: UInt64] = [:]
        for e in entries where e.putBackAt == nil {
            sums[e.source, default: 0] &+= e.reclaimable
        }
        return sums.sorted { $0.value != $1.value ? $0.value > $1.value : $0.key < $1.key }.map { ($0.key, $0.value) }
    }

    /// What trashes not put back free: the clone- and hard-link-aware
    /// `reclaimable` ("Frees"), as the map's Free block grows by, not the
    /// items' allocated size.
    static func freed(_ entries: [HistoryEntry]) -> UInt64 {
        entries.filter { $0.putBackAt == nil }.reduce(UInt64(0)) { $0 &+ $1.reclaimable }
    }
}
