import Foundation
import Observation
@preconcurrency import GrainFFI

/// ⌘K search (design §16, Task 35): the query, its hits grouped as
/// Categories, Folders and Files, the selected row and the timing line.
/// Every keystroke bumps `seq` and searches on the engine's search queue;
/// an answer is shown only while its `seq` is still the latest, so a slow
/// query never overwrites a newer one. ⌘K searches everything; ⌘F only
/// below the current level (`within`).
@MainActor
@Observable
final class SearchModel {
    /// One group of hits under its header.
    struct Group: Identifiable {
        var id: String { title }
        var title: String
        var hits: [SearchHit]
    }

    /// Hits asked for per query.
    static let limit: UInt32 = 40
    /// The empty query's suggestion: files not modified in a year, the
    /// largest four. Folders come first in Rust's order, so it asks for
    /// more than it keeps.
    static let suggestionQuery = "older:1y"
    static let suggestionLimit: UInt32 = 200
    static let suggestionCount = 4
    static let suggestionTitle = "Large and not modified in a year"
    /// The tokens offered under the field, each appended on click.
    static let tokens = [">1gb", "older:1y", "kind:developer", "ext:dmg"]
    static let placeholder = "Search files, folders and categories"
    static let noMatches = "No matches. Try a size like >1gb or a kind like kind:videos."
    static let preparing = "Preparing search…"

    let engine: any EngineAPI

    /// The text in the field. Setting it searches.
    var query = "" {
        didSet {
            if query != oldValue { run() }
        }
    }

    /// The hits shown, in Rust's order (categories, folders, then files,
    /// larger first); for the empty query, the suggestion.
    private(set) var results: [SearchHit] = []
    /// Index into `rows` of the highlighted hit.
    private(set) var selected = 0
    /// "{n} results in {ms} ms" for the answer shown; "" before one.
    private(set) var elapsedText = ""
    /// False while the name index is still being built.
    private(set) var ready = true
    /// Whether the palette shows.
    private(set) var isOpen = false
    /// The level a ⌘F search stays below; `nil` for ⌘K.
    private(set) var within: UInt64?
    /// The name of that level, for the field's scope chip.
    private(set) var withinName: String?
    /// Why the last search failed.
    private(set) var error: String?
    /// Bumped by every search; only the latest one's answer is shown.
    @ObservationIgnored private(set) var seq = 0
    /// The search running now (tests await it).
    @ObservationIgnored private(set) var pending: Task<Void, Never>?

    init(engine: any EngineAPI) {
        self.engine = engine
    }

    // MARK: - opening

    /// ⌘K: search everything.
    func open() {
        open(within: nil, name: nil)
    }

    /// Open the palette, scoped to level `within` (⌘F) or not (⌘K), with an
    /// empty field.
    func open(within: UInt64?, name: String?) {
        self.within = within
        withinName = within == nil ? nil : name
        isOpen = true
        // Live changes since the name index was built: its rebuild starts
        // now, while the query is typed.
        let engine = engine
        Task { try? await engine.prepareSearch() }
        if query.isEmpty {
            run()
        } else {
            query = ""
        }
    }

    func close() {
        isOpen = false
        pending?.cancel()
        seq += 1
    }

    /// A token chip: append it to the query.
    func append(token: String) {
        let trimmed = query.trimmingCharacters(in: .whitespaces)
        query = trimmed.isEmpty ? token : "\(trimmed) \(token)"
    }

    // MARK: - the rows

    /// The groups shown: Categories, Folders, Files, each only when it has
    /// hits; for the empty query, the suggestion.
    var groups: [Group] {
        if isSuggestion {
            return results.isEmpty ? [] : [Group(title: Self.suggestionTitle, hits: results)]
        }
        let order: [(HitGroup, String)] = [(.category, "Categories"), (.folder, "Folders"), (.file, "Files")]
        return order.compactMap { group, title in
            let hits = results.filter { $0.group == group }
            return hits.isEmpty ? nil : Group(title: title, hits: hits)
        }
    }

    /// Every hit in the order the rows show (the ↑↓ order).
    var rows: [SearchHit] { groups.flatMap(\.hits) }

    var selectedHit: SearchHit? {
        let rows = rows
        return rows.indices.contains(selected) ? rows[selected] : nil
    }

    /// The empty query shows the suggestion.
    var isSuggestion: Bool { query.trimmingCharacters(in: .whitespaces).isEmpty }

    /// The line in place of the rows, if any: "Preparing search…" while
    /// the index builds, the no-match hint for a query with no hits.
    var message: String? {
        if let error { return error }
        if !ready && results.isEmpty { return Self.preparing }
        if !isSuggestion && results.isEmpty && !elapsedText.isEmpty { return Self.noMatches }
        return nil
    }

    /// ↑ (−1) or ↓ (+1): move the highlight, staying on the rows.
    func move(_ step: Int) {
        let count = rows.count
        guard count > 0 else { return }
        selected = min(max(selected + step, 0), count - 1)
    }

    func select(_ index: Int) {
        if rows.indices.contains(index) { selected = index }
    }

    // MARK: - searching

    /// Search for the current query on the search queue.
    private func run() {
        seq += 1
        let mine = seq
        let text = query.trimmingCharacters(in: .whitespaces)
        let suggestion = text.isEmpty
        let (q, limit) = suggestion ? (Self.suggestionQuery, Self.suggestionLimit) : (text, Self.limit)
        let within = within
        let engine = engine
        let token = Signposts.shared.begin(.search)
        pending = Task { [weak self] in
            do {
                let found = try await engine.search(query: q, limit: limit, within: within)
                self?.apply(found, seq: mine, suggestion: suggestion)
                Signposts.shared.end(token)
            } catch {
                self?.fail(error, seq: mine)
            }
        }
    }

    private func apply(_ found: SearchResults, seq mine: Int, suggestion: Bool) {
        guard mine == seq else { return }
        var hits = found.hits
        if suggestion {
            hits = Array(hits.filter { $0.group == .file }.sorted { $0.bytes > $1.bytes }
                .prefix(Self.suggestionCount))
        }
        results = hits
        ready = found.ready
        selected = 0
        error = nil
        elapsedText = Self.elapsed(count: hits.count, micros: found.elapsedUs)
        if !found.ready {
            // The name index is still being built: ask again shortly, so
            // the hits appear without another keystroke.
            Task { [weak self] in
                try? await Task.sleep(for: Self.retryDelay)
                if let self, self.seq == mine { self.run() }
            }
        }
    }

    /// How long to wait before asking again while the index builds.
    static let retryDelay: Duration = .milliseconds(200)

    private func fail(_ error: any Error, seq mine: Int) {
        guard mine == seq else { return }
        results = []
        selected = 0
        self.error = "Grain couldn't search."
        FileHandle.standardError.write(Data("Grain: search failed: \(error)\n".utf8))
    }

    /// "{n} results in {ms} ms": one decimal under 10 ms.
    static func elapsed(count: Int, micros: UInt64) -> String {
        let ms = Double(micros) / 1_000
        let time = ms < 10 ? String(format: "%.1f", ms) : String(Int(ms.rounded()))
        return "\(count) result\(count == 1 ? "" : "s") in \(time) ms"
    }
}
