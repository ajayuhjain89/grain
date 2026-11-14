import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

private func hit(_ name: String, group: HitGroup, bytes: UInt64, id: UInt32 = 0, view: UInt64 = 0) -> SearchHit {
    SearchHit(view: view, node: group == .category ? nil : NodeRef(generation: 1, id: id), group: group, name: name,
              path: "~/\(name)", bytes: bytes, category: 1)
}

@Test @MainActor func staleResultsAreDropped() async {
    let fake = FakeEngine()
    let gate = DispatchSemaphore(value: 0), secondGate = DispatchSemaphore(value: 0)
    fake.searchHandler = { query in
        if query == "a" {
            // The first query is slow: it answers only once the second
            // has been typed.
            gate.wait()
            return SearchResults(ready: true, hits: [hit("a-old", group: .file, bytes: 1, id: 1)], elapsedUs: 9_000)
        }
        secondGate.wait()
        return SearchResults(ready: true, hits: [hit("ab-new", group: .file, bytes: 2, id: 2)], elapsedUs: 1_200)
    }
    let search = SearchModel(engine: EngineClient(engine: fake))
    search.query = "a"
    let first = search.pending
    // The engine's search queue is serial: "a" must reach it before "ab"
    // is typed, or "ab" can take the queue first and block on its gate
    // with "a" waiting behind it (a hang under the parallel suite).
    let deadline = ContinuousClock.now + .seconds(30)
    while fake.searches.isEmpty && ContinuousClock.now < deadline {
        try? await Task.sleep(for: .milliseconds(5))
    }
    guard !fake.searches.isEmpty else {
        Issue.record("the first search never reached the engine")
        gate.signal()
        secondGate.signal()
        return
    }
    search.query = "ab"
    let second = search.pending
    #expect(search.seq == 2)
    gate.signal()
    await first?.value
    // The first answer arrived after the second was typed: dropped.
    #expect(search.results.isEmpty)
    secondGate.signal()
    await second?.value
    #expect(search.results.map(\.name) == ["ab-new"])
    #expect(search.elapsedText == "1 result in 1.2 ms")
    #expect(fake.searches.map(\.query) == ["a", "ab"])
    #expect(fake.searches.allSatisfy { $0.limit == SearchModel.limit })
}

@Test @MainActor func emptyQueryShowsLargeUnmodified() async {
    let fake = FakeEngine()
    fake.searchHandler = { _ in
        SearchResults(ready: true, hits: [
            hit("Old folder", group: .folder, bytes: 900, id: 1, view: 50),
            hit("a.dmg", group: .file, bytes: 10, id: 2),
            hit("b.mov", group: .file, bytes: 70, id: 3),
            hit("c.zip", group: .file, bytes: 40, id: 4),
            hit("d.pdf", group: .file, bytes: 5, id: 5),
            hit("e.mov", group: .file, bytes: 60, id: 6),
        ], elapsedUs: 300)
    }
    let search = SearchModel(engine: EngineClient(engine: fake))
    search.open()
    await search.pending?.value
    #expect(search.isOpen)
    #expect(fake.searches.last?.query == SearchModel.suggestionQuery)
    #expect(fake.searches.last?.within == nil)
    // Files only, the largest four.
    #expect(search.groups.map(\.title) == ["Large and not modified in a year"])
    #expect(search.rows.map(\.name) == ["b.mov", "e.mov", "c.zip", "a.dmg"])
    #expect(search.message == nil)

    // A query groups the hits; ↑↓ stay on the rows.
    fake.searchHandler = { _ in
        SearchResults(ready: true, hits: [
            hit("Videos", group: .category, bytes: 500, view: 7),
            hit("Screens", group: .folder, bytes: 90, id: 8, view: 60),
            hit("screen.mov", group: .file, bytes: 20, id: 9),
        ], elapsedUs: 15_400)
    }
    search.query = "scr"
    await search.pending?.value
    #expect(search.groups.map(\.title) == ["Categories", "Folders", "Files"])
    #expect(search.elapsedText == "3 results in 15 ms")
    search.move(1)
    search.move(1)
    search.move(1)
    #expect(search.selectedHit?.name == "screen.mov")
    search.move(-5)
    #expect(search.selectedHit?.name == "Videos")

    // A token chip appends to the query.
    fake.searchHandler = { _ in SearchResults(ready: true, hits: [], elapsedUs: 100) }
    search.append(token: ">1gb")
    #expect(search.query == "scr >1gb")
    await search.pending?.value
    #expect(search.message == SearchModel.noMatches)

    // While the name index is built: "Preparing search…".
    fake.searchHandler = { _ in SearchResults(ready: false, hits: [], elapsedUs: 10) }
    search.query = "x"
    await search.pending?.value
    #expect(search.message == "Preparing search…")
    search.close()
    #expect(!search.isOpen)
}

@Test @MainActor func scopedSearchPassesWithin() async {
    let fake = FakeEngine()
    fake.searchHandler = { _ in SearchResults(ready: true, hits: [], elapsedUs: 1) }
    let search = SearchModel(engine: EngineClient(engine: fake))
    // ⌘F: below the current level.
    search.open(within: 77, name: "Developer")
    await search.pending?.value
    search.query = "node_modules"
    await search.pending?.value
    #expect(fake.searches.last?.query == "node_modules")
    #expect(fake.searches.last?.within == 77)
    #expect(search.withinName == "Developer")
    // ⌘K: everything again, with an empty field.
    search.close()
    search.open()
    await search.pending?.value
    #expect(search.query.isEmpty)
    #expect(fake.searches.last?.within == nil)
    #expect(search.withinName == nil)
}

extension WindowRenderTests {
    @Test @MainActor func rendersThePalette() async throws {
        let fake = FakeEngine()
        fake.searchHandler = { _ in
            SearchResults(ready: true, hits: [
                hit("Videos", group: .category, bytes: 151_000_000_000, view: 7),
                hit("Screen recordings", group: .folder, bytes: 88_000_000_000, id: 8, view: 60),
                hit("Screen Recording 2024-03-02 at 10.41.22 with a very long name that will not fit.mov",
                    group: .file, bytes: 4_200_000_000, id: 9),
            ], elapsedUs: 2_300)
        }
        let search = SearchModel(engine: EngineClient(engine: fake))
        search.open()
        search.query = "screen"
        await search.pending?.value
        search.move(1)
        let view = SearchPalette(model: search, fly: { _ in }, reveal: { _ in })
            .frame(width: 900, height: 700)
            .background(Tokens.sheet)
        for (appearance, name) in [(NSAppearance.Name.aqua, "light"), (.darkAqua, "dark")] {
            let rep = try await Offscreen.renderInWindow(view, size: CGSize(width: 900, height: 700),
                                                         appearance: appearance, savingAs: "search-palette-\(name)")
            #expect(rep.pixelsWide > 0)
        }
    }
}
