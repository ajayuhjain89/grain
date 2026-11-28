import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// The UI audit (Task 40): every state of `AuditState.all`, from the
/// fixture scanned by the real engine, drawn offscreen light, dark, then
/// light again on one window, with no clipped text, no label under 4.5:1,
/// no hover arrow over glyphs, no empty inspector and no stale colours.
///
/// The suite draws in windows and holds the main thread, so `make
/// test-swift` runs it alone, after the parallel run (like
/// `WindowRenderTests`); `.serialized`: one state at a time, as the shared
/// app can show only one.
@Suite(.serialized) struct UIAuditTests {
    /// `GRAIN_AUDIT_ONLY=inside-0` audits only the states whose name holds
    /// it (while fixing one).
    static let states = AuditState.all.filter { state in
        ProcessInfo.processInfo.environment["GRAIN_AUDIT_ONLY"].map { state.name.contains($0) } ?? true
    }

    @Test(arguments: UIAuditTests.states) @MainActor
    func stateHasNoAuditIssuesInLightDarkLight(state: AuditState) async throws {
        let scene = try await AuditFixture.scene()
        let audit = UIAudit.shared
        audit.isEnabled = true
        audit.screen = state.name
        audit.clear(screen: state.name)
        try await scene.setUp(state)
        let host = OffscreenHost(scene.view(for: state), size: state.size)
        defer {
            host.close()
            scene.tearDown(state)
        }
        try await scene.prepare(state) { await host.settle() }
        var shown: ThemeID?
        for (i, theme) in [ThemeID.light, .dark, .light].enumerated() {
            // A switch redraws the canvas: the frame after it must be in
            // the new theme. (No switch, no redraw: the last frame stands.)
            if theme != shown { MapCanvas.lastFrame = nil }
            shown = theme
            host.setAppearance(theme)
            await host.settle()
            host.snapshot()
            host.save("\(state.name)-\(i)-\(theme)")
            if state.drawsMap {
                let drawn = try #require(MapCanvas.lastFrame, "\(state.name): no map frame")
                audit.recordTheme(expected: theme, drawn: drawn.theme, screen: state.name)
                checkMapPixels(host, theme: theme, state: state)
            }
            if case .inspector = state.surface, let inspector = scene.shownInspector {
                audit.recordInspector(empty: inspector.isEmpty, screen: state.name)
            }
            if case let .duplicates(kind) = state.surface, kind != .empty {
                // The screen's one action is always in the window.
                audit.recordInWindow("the Duplicates footer", frame: AuditHooks.shared.dupesFooter,
                                     size: state.size, screen: state.name)
            }
            let texts = audit.textIDs(screen: state.name)
            let issues = audit.drain(screen: state.name)
            #expect(issues.isEmpty, "\(state.name) \(theme): \(issues.map { "\($0.kind): \($0.detail)" })")
            #expect(!texts.isEmpty || state.surface == .gallery || state.drawsMap,
                    "\(state.name) \(theme): no probed text was laid out")
            if state.surface == .galleryCards {
                // The cards' own names were laid out (and checked), not
                // only the gallery's header.
                #expect(audit.shownStrings(screen: state.name).contains { $0.hasPrefix("Screenshot ") },
                        "\(state.name) \(theme): no gallery card was laid out")
            }
        }
    }

    /// At the Type root, in a window wide enough to dock the inspector: the
    /// canvas's empty right margin is the sheet, and the Videos block's
    /// top-left padding its first tone, in the theme shown.
    @MainActor private func checkMapPixels<V: View>(_ host: OffscreenHost<V>, theme: ThemeID, state: AuditState) {
        guard case .mapRoot(.type, .type) = state.surface, state.width >= 1100,
              let map = AuditHooks.shared.map else { return }
        let canvas = AuditHooks.shared.canvasFrame
        let audit = UIAudit.shared
        let margin = CGPoint(x: canvas.maxX - MapGeometry.inset.right / 2, y: canvas.midY)
        audit.recordPixel("the sheet's right margin", got: host.pixel(at: margin).asRGBA,
                          want: Tokens.rgba(.sheet, theme: theme), screen: state.name)
        if let videos = map.blocks.first(where: { $0.category == GrainCategory.videos.rawValue }) {
            let r = map.canvasRect(videos)
            let p = CGPoint(x: canvas.minX + r.minX + 6, y: canvas.minY + r.minY + 6)
            audit.recordPixel("the Videos block's padding", got: host.pixel(at: p).asRGBA,
                              want: Palette.fill(.videos, tone: Int(videos.tone), theme: theme), screen: state.name)
        }
    }

    @Test @MainActor func everyInspectorContentKindIsNonEmpty() async throws {
        let scene = try await AuditFixture.scene()
        let audit = UIAudit.shared
        audit.isEnabled = true
        for kind in AuditInspectorKind.allCases {
            let state = AuditState(surface: .inspector(kind), width: 1280)
            audit.screen = state.name
            audit.clear(screen: state.name)
            try await scene.setUp(state)
            if let inspector = scene.shownInspector {
                #expect(!inspector.isEmpty, "\(kind)")
                #expect(inspector.content.showsToggle, "\(kind)")
            }
            let host = OffscreenHost(scene.view(for: state), size: state.size)
            await host.settle()
            host.snapshot()
            #expect(!audit.textIDs(screen: state.name).isEmpty, "\(kind): the inspector drew no text")
            #expect(audit.drain(screen: state.name).isEmpty, "\(kind)")
            host.close()
            scene.tearDown(state)
        }
        // With nothing to show, the map screen hides the panel and its
        // toggle (§29).
        #expect(!InspectorContent.empty.showsToggle)
        #expect(!InspectorContent.empty.showsPanel(userHidden: false))
    }

    /// A fixture rescan running (held at 30 % of its bytes): switch to dark,
    /// then light. Each time the map frame is in the theme shown, the
    /// sheet's margin and the Videos block hold that theme's colours, and
    /// the scan inspector's title is in that theme's ink and none of the
    /// other's.
    @Test @MainActor func themeSwitchMidScanLeavesNoStaleColours() async throws {
        let data = TestDirs.temp()
        defer { TestDirs.remove(data) }
        let fixture = try await MapFixtures.sharedFixture()
        let engine = try HeldScanEngine(dataDir: data, fixture: fixture)
        let app = AppModel(launchArgs: LaunchArgs(["GrainDataDir": data.path, "GrainFixture": fixture.path],
                                                  release: false),
                           engine: EngineClient(engine: engine), settings: .scratch())
        await app.launch()
        for _ in 0..<1_500 where app.phase != .ready { try await Task.sleep(for: .milliseconds(20)) }
        #expect(app.phase == .ready)
        let width: CGFloat = 1280
        AuditHooks.shared.reset()
        let host = OffscreenHost(AuditWindow(sidebar: SidebarModel(app: app)) {
            MapArea(model: app, windowWidth: width)
        }, size: CGSize(width: width, height: 800))
        defer { host.close() }
        host.setAppearance(.light)
        for _ in 0..<100 where AuditHooks.shared.map?.hasLayout != true { await host.settle() }
        let map = try #require(AuditHooks.shared.map)

        // The rescan: held, then 30 % of the bytes read.
        engine.hold = true
        await app.scanTapped()
        #expect(app.phase == .scanning(firstScan: false))
        let disk = try #require(app.disk)
        let read = disk.categoryBytes.map { $0 * 3 / 10 }
        app.scanProgressed(ScanProgressInfo(files: disk.files * 3 / 10, bytes: read.reduce(0, +), current: "~/Movies",
                                            categoryBytes: read, topLevelDone: 2, topLevelTotal: 9, elapsedMs: 400))
        let fraction = try #require(app.scanFraction)
        #expect(abs(fraction - 0.3) < 0.05)
        // The scan inspector slides in (a 0.35 s spring).
        await host.settle(.milliseconds(700))
        #expect(AuditHooks.shared.inspector?.content.isScanning == true)

        var shown = ThemeID.light
        for theme in [ThemeID.light, .dark, .light] {
            // A switch redraws the canvas; the first pass is already light.
            if theme != shown { MapCanvas.lastFrame = nil }
            shown = theme
            host.setAppearance(theme)
            await host.settle()
            host.snapshot()
            host.save("midscan-\(theme)")
            #expect(MapCanvas.lastFrame?.theme == theme)
            let canvas = AuditHooks.shared.canvasFrame
            let margin = host.pixel(at: CGPoint(x: canvas.maxX - MapGeometry.inset.right / 2, y: canvas.midY))
            #expect(margin.matches(Tokens.rgba(.sheet, theme: theme)), "\(theme) margin \(margin)")
            let videos = try #require(map.blocks.first { $0.category == GrainCategory.videos.rawValue })
            let r = map.canvasRect(videos)
            let pad = host.pixel(at: CGPoint(x: canvas.minX + r.minX + 6, y: canvas.minY + r.minY + 6))
            #expect(pad.matches(Palette.fill(.videos, tone: Int(videos.tone), theme: theme)), "\(theme) Videos \(pad)")
            // The scan inspector (its 30 pt count in `ink`): some pixel is
            // this theme's ink; none is the other theme's, apart from
            // antialiasing between this ink and the sheet.
            let panel = CGRect(x: canvas.maxX + 20, y: canvas.minY + 10, width: 260, height: 480)
            let inks = pixels(host, in: panel)
            let ink = Tokens.rgba(.ink, theme: theme), sheet = Tokens.rgba(.sheet, theme: theme)
            let other = Tokens.rgba(.ink, theme: theme == .light ? .dark : .light)
            #expect(inks.contains { $0.matches(ink) }, "\(theme): no pixel of its ink")
            // A pixel the other ink's colour could also be one of this
            // theme's own fills (the light gray ramp's third tone is within
            // 3 of the dark ink): those are explained.
            let fills = GrainCategory.allCases.flatMap { c in (0..<3).map { Palette.fill(c, tone: $0, theme: theme) } }
            let stale = inks.filter { px in
                px.matches(other) && !px.isBlend(of: sheet, and: ink) && !fills.contains { px.matches($0) }
            }
            #expect(stale.isEmpty, "\(theme): the other theme's ink at \(stale.prefix(3))")
        }
        engine.release()
    }

    /// Every pixel of `rect` (points, top left), every point.
    @MainActor private func pixels<V: View>(_ host: OffscreenHost<V>, in rect: CGRect) -> [RGBA8] {
        var out: [RGBA8] = []
        for y in stride(from: rect.minY, to: rect.maxY, by: 1) {
            for x in stride(from: rect.minX, to: rect.maxX, by: 1) { out.append(host.pixel(at: CGPoint(x: x, y: y))) }
        }
        return out
    }

    @Test @MainActor func clipProbeFlagsATruncatedText() async {
        let audit = UIAudit.shared
        audit.isEnabled = true
        audit.screen = "probe-check"
        audit.clear(screen: "probe-check")
        let host = OffscreenHost(VStack(alignment: .leading) {
            Text("Screen recordings").lineLimit(1).auditText().frame(width: 40, alignment: .leading)
            Text("Fits").auditText()
        }.frame(width: 200, height: 80), size: CGSize(width: 200, height: 80))
        defer { host.close() }
        await host.settle()
        host.snapshot()
        let issues = audit.drain(screen: "probe-check")
        #expect(issues.count == 1)
        #expect(issues.first?.kind == .clipped)
        // Marked as truncating on purpose, it passes.
        audit.screen = "probe-allowed"
        let allowed = OffscreenHost(Text("Screen recordings").lineLimit(1).auditText(allowsTruncation: true)
            .frame(width: 40), size: CGSize(width: 60, height: 30))
        defer { allowed.close() }
        await allowed.settle()
        allowed.snapshot()
        #expect(audit.drain(screen: "probe-allowed").isEmpty)
        // Wrapped past its frame's height: clipped too.
        #expect(TextClipProbe.isClipped(visible: CGSize(width: 40, height: 16), wrapped: CGSize(width: 40, height: 48),
                                        line: CGSize(width: 120, height: 16)))
        #expect(!TextClipProbe.isClipped(visible: CGSize(width: 40, height: 48), wrapped: CGSize(width: 40, height: 48),
                                         line: CGSize(width: 120, height: 16)))
    }

    /// A wrapping text whose word is wider than its frame ("MATLAB_R2" /
    /// "026b") is an issue; the same text wrapping between words, or on
    /// one line ending in "…" on purpose, is not.
    @Test @MainActor func clipProbeFlagsABrokenWord() async {
        let audit = UIAudit.shared
        audit.isEnabled = true
        func issues(_ view: some View, _ screen: String) async -> [AuditIssue] {
            audit.screen = screen
            audit.clear(screen: screen)
            let host = OffscreenHost(view.frame(width: 200, height: 120, alignment: .topLeading),
                                     size: CGSize(width: 200, height: 120))
            defer { host.close() }
            await host.settle()
            host.snapshot()
            return audit.drain(screen: screen)
        }
        // The font as the app sets it, after the probe (the probe's word
        // measures read the environment's font).
        let broken = await issues(Text("MATLAB_R2026b").auditText().font(.system(size: 12))
            .fixedSize(horizontal: false, vertical: true).frame(width: 50, alignment: .leading), "probe-broken")
        #expect(broken.map(\.kind) == [.brokenWord], "\(broken)")
        let words = await issues(Text("Antigravity IDE").auditText().font(.system(size: 12))
            .fixedSize(horizontal: false, vertical: true).frame(width: 80, alignment: .leading), "probe-words")
        #expect(words.isEmpty, "\(words)")
        let cut = await issues(Text("MATLAB_R2026b").auditText(allowsTruncation: true).font(.system(size: 12))
            .lineLimit(1).frame(width: 50, alignment: .leading), "probe-cut")
        #expect(cut.isEmpty, "\(cut)")
        // A localized literal and an interpolation are read too.
        #expect(TextClipProbe.string(of: Text("Changes apply")) == "Changes apply")
        let n = 5
        #expect(TextClipProbe.string(of: Text("\(n) files")) == "5 files")
        #expect(TextClipProbe.words("MATLAB_R2026b · 3.1 GB") == ["3.1", "GB", "MATLAB_R2026b", "·"])
        #expect(TextClipProbe.words("~/Library/Caches") == ["Caches", "Library/", "~/"])
    }

    /// Stage 3b's states (ruling F45): cases of `AuditSuggestions` at every
    /// window size, each showing what it is there for; Settings › Cleanup
    /// with the learning controls.
    @Test @MainActor func smartStatesShowTheirContent() async throws {
        let expected: [AuditSuggestions: String] = [
            .smart: "312 files kept out because they look personal",
            .spotlightOff: SpotlightNote.how,
            .protectedList: ProtectedText.title,
            .notSensitiveAsk: ProtectedText.askText,
            .smartDetail: "Times opened",
        ]
        let scene = try await AuditFixture.scene()
        for (kind, marker) in expected {
            let names = AuditState.all.filter { $0.surface == .suggestions(kind) }.map(\.name)
            #expect(names.count == AuditState.windowSizes.count, "\(kind) at every window size")
            let state = AuditState(surface: .suggestions(kind), width: 1280)
            let audit = UIAudit.shared
            audit.isEnabled = true
            audit.screen = state.name
            audit.clear(screen: state.name)
            try await scene.setUp(state)
            let host = OffscreenHost(scene.view(for: state), size: CGSize(width: 1280, height: 1600))
            try await scene.prepare(state) { await host.settle() }
            await host.settle()
            let strings = audit.shownStrings(screen: state.name)
            #expect(strings.contains(marker), "\(state.name) shows \(marker)")
            _ = audit.drain(screen: state.name)
            audit.clear(screen: state.name)
            host.close()
            scene.tearDown(state)
        }
        #expect(AuditState.all.contains { $0.surface == .settings(.cleanup) })
        let cleanup = AuditReclaim.cleanup(scene.app)
        #expect(cleanup.learning == true)
    }

    /// While the snapshot loads (follow-ups, 2026-11-14): each screen at
    /// every window size shows its loading state, never the plain sheet,
    /// and the disk card says "Loading…".
    @Test @MainActor func launchingStatesShowALoadingState() async throws {
        let expected: [AuditLaunching: String] = [
            .map: MapPlaceholder.text,
            .history: HistoryPage.label,
            .suggestions: SuggestionsInspector.loadingText,
            .junk: SidebarModel.loadingText,
        ]
        let scene = try await AuditFixture.scene()
        #expect(scene.launching.phase == .launching)
        for (kind, marker) in expected {
            let names = AuditState.all.filter { $0.surface == .launching(kind) }.map(\.name)
            #expect(names.count == AuditState.windowSizes.count, "\(kind) at every window size")
            let state = AuditState(surface: .launching(kind), width: 1280)
            let audit = UIAudit.shared
            audit.isEnabled = true
            audit.screen = state.name
            audit.clear(screen: state.name)
            try await scene.setUp(state)
            let host = OffscreenHost(scene.view(for: state), size: state.size)
            try await scene.prepare(state) { await host.settle() }
            await host.settle()
            let strings = audit.shownStrings(screen: state.name)
            #expect(strings.contains(marker), "\(state.name) shows \(marker)")
            #expect(strings.contains(SidebarModel.loadingText), "\(state.name): the disk card says Loading…")
            #expect(!strings.contains("Not scanned yet"), "\(state.name)")
            _ = audit.drain(screen: state.name)
            audit.clear(screen: state.name)
            host.close()
            scene.tearDown(state)
        }
    }

    /// Stage 3c's states: Duplicates (the groups, a check running, none
    /// left) at every window size, and Settings › Categories.
    @Test @MainActor func duplicatesAndCategoriesStatesShowTheirContent() async throws {
        let expected: [(AuditState, String)] = [
            (AuditState(surface: .duplicates(.list), width: 1280), DuplicatesText.keeps),
            (AuditState(surface: .duplicates(.list), width: 1280), "Tokyo trip export.mov"),
            (AuditState(surface: .duplicates(.checking), width: 1280), DuplicatesText.checking(40)),
            (AuditState(surface: .duplicates(.empty), width: 1280), DuplicatesText.emptyTitle),
            (AuditState(surface: .settings(.categories), width: 520), CategoriesSettings.rulesHeading),
            (AuditState(surface: .settings(.categories), width: 520), "Folder is"),
        ]
        for kind in AuditDuplicates.allCases {
            let names = AuditState.all.filter { $0.surface == .duplicates(kind) }.map(\.name)
            // Every header line also at the smallest window height.
            let extra = kind == .tallHeader ? 2 : 0
            #expect(names.count == AuditState.windowSizes.count + extra, "\(kind) at every window size")
        }
        #expect(AuditState.all.map(\.name).contains("duplicates-tall-header@1280"))
        #expect(AuditState.all.map(\.name).contains("duplicates-tall-header@1000x620"))
        #expect(AuditState.all.map(\.name).contains("duplicates-tall-header@1280x620"))
        #expect(AuditState.all.map(\.name).contains("duplicates@1280"))
        #expect(AuditState.all.map(\.name).contains("duplicates-checking@1000"))
        #expect(AuditState.all.map(\.name).contains("duplicates-empty@1728"))
        #expect(AuditState.all.map(\.name).contains("settings-categories"))
        let scene = try await AuditFixture.scene()
        for (state, marker) in expected {
            let audit = UIAudit.shared
            audit.isEnabled = true
            audit.screen = state.name
            audit.clear(screen: state.name)
            try await scene.setUp(state)
            let host = OffscreenHost(scene.view(for: state), size: state.size)
            try await scene.prepare(state) { await host.settle() }
            await host.settle()
            let strings = audit.shownStrings(screen: state.name)
            #expect(strings.contains(marker), "\(state.name) shows \(marker)")
            _ = audit.drain(screen: state.name)
            audit.clear(screen: state.name)
            host.close()
            scene.tearDown(state)
        }
    }

    @Test func auditCoversAtLeast300Views() {
        #expect(AuditState.all.count * 3 >= 300)
        // Every window-wide state at the three window sizes.
        let sizes = Set(AuditState.all.filter { if case .mapRoot = $0.surface { true } else { false } }
            .map { CGSize(width: $0.width, height: $0.height) }.map { "\($0.width)x\($0.height)" })
        #expect(sizes == ["1000.0x650.0", "1280.0x800.0", "1728.0x1080.0"])
        #expect(Set(AuditState.all.map(\.name)).count == AuditState.all.count)
    }

    /// The audit's own checks catch what they are for: a clipped label, a
    /// label under 4.5:1, an arrow over glyphs, a stale frame.
    @Test @MainActor func auditFlagsEachKindOfIssue() {
        let audit = UIAudit.shared
        audit.isEnabled = true
        let screen = "self-check"
        audit.clear(screen: screen)
        var label = MapLabelLayout.layout(name: "Videos", context: nil, sizeText: "151 GB", percentText: "15% of disk",
                                          rect: CGRect(x: 0, y: 0, width: 300, height: 200),
                                          locked: false, scale: 2)
        label.clipped = true
        label.overlapsArrow = true
        label.splitWord = true
        let grey = RGBA(hex: "#777777")
        let frame = FrameRecord(theme: .light, labels: [
            (label, CGRect(x: 0, y: 0, width: 300, height: 200), grey, RGBA(hex: "#888888"), RGBA(hex: "#888888"),
             false, true),
        ])
        audit.record(frame: frame, screen: screen)
        audit.recordTheme(expected: .dark, drawn: .light, screen: screen)
        audit.recordInspector(empty: true, screen: screen)
        let kinds = Set(audit.drain(screen: screen).map(\.kind))
        #expect(kinds == [.clipped, .contrast, .arrowOverlap, .staleColour, .emptyInspector, .brokenWord])
    }
}

/// The scanned fixture the audit's states share, made once per process.
@MainActor
enum AuditFixture {
    private static var made: Task<AuditScene, any Error>?

    static func scene() async throws -> AuditScene {
        if let made { return try await made.value }
        let task = Task { @MainActor () throws -> AuditScene in
            let fixture = try await MapFixtures.sharedFixture()
            let data = TestDirs.temp()
            let app = AppModel(launchArgs: LaunchArgs(["GrainDataDir": data.path, "GrainFixture": fixture.path],
                                                      release: false), settings: .scratch())
            await app.launch()
            return try await AuditScene.make(app: app, onboardingData: TestDirs.temp())
        }
        made = task
        return try await task.value
    }
}

/// The real engine over the fixture, except that while `hold` is set a
/// scan starts and then never ends: a rescan to show mid-way.
final class HeldScanEngine: EngineProtocol, @unchecked Sendable {
    private let real: Engine
    var hold = false
    private var held: ScanListener?

    init(dataDir: URL, fixture: URL) throws {
        real = try Engine(config: EngineConfig(dataDir: dataDir.path, fixtureRoot: fixture.path))
    }

    /// End the held scan, cancelled.
    func release() {
        held?.onFailed(e: .Cancelled)
        held = nil
    }

    func startScan(req: ScanRequest, listener: ScanListener) throws -> ScanTask {
        guard hold else { return try real.startScan(req: req, listener: listener) }
        held = listener
        return ScanTask(noPointer: .init())
    }

    func children(req: ChildrenRequest) throws -> ChildPage { try real.children(req: req) }
    func disk() throws -> DiskInfo { try real.disk() }
    func freedSince() throws -> UInt64 { try real.freedSince() }
    func history() throws -> [HistoryEntry] { try real.history() }
    func indexInLevel(req: RowIndexRequest) throws -> UInt32? { try real.indexInLevel(req: req) }
    func inspect(view: UInt64) throws -> Detail { try real.inspect(view: view) }
    func inspectNode(node: NodeRef) throws -> Detail { try real.inspectNode(node: node) }
    func layout(req: LayoutRequest) throws -> [MapBlock] { try real.layout(req: req) }
    func liveLayout(categoryBytes: [UInt64], capacity: UInt64, w: Float, h: Float) throws -> [MapBlock] {
        try real.liveLayout(categoryBytes: categoryBytes, capacity: capacity, w: w, h: h)
    }
    func loadSnapshot() throws -> LoadInfo? { try real.loadSnapshot() }
    func memoryReport() throws -> MemoryReport { try real.memoryReport() }
    func moreContains(more: UInt64, view: UInt64) throws -> Bool { try real.moreContains(more: more, view: view) }
    func moreContainsNode(more: UInt64, node: NodeRef) throws -> Bool {
        try real.moreContainsNode(more: more, node: node)
    }
    func nodePath(node: NodeRef) throws -> String { try real.nodePath(node: node) }
    func pathTo(node: NodeRef) throws -> [UInt64] { try real.pathTo(node: node) }
    func planTrash(nodes: [NodeRef]) throws -> TrashPlan { try real.planTrash(nodes: nodes) }
    func recordPutBack(ids: [String]) throws { try real.recordPutBack(ids: ids) }
    func recordTrashed(items: [TrashedItem]) throws -> [HistoryEntry] { try real.recordTrashed(items: items) }
    func refreshFolder(path: String) throws { try real.refreshFolder(path: path) }
    func rootView(lens: Lens) throws -> UInt64 { try real.rootView(lens: lens) }
    func search(query: String, limit: UInt32, within: UInt64?) throws -> SearchResults {
        try real.search(query: query, limit: limit, within: within)
    }
    func prepareSearch() { real.prepareSearch() }
    func verifyTarget(node: NodeRef) throws -> VerifiedTarget { try real.verifyTarget(node: node) }
    func suggestions() throws -> SuggestionsPage { try real.suggestions() }
    func suggestionDetail(id: String) throws -> SuggestionDetail { try real.suggestionDetail(id: id) }
    func junkFindings() throws -> [JunkGroup] { try real.junkFindings() }
    func rules() throws -> RulesPage { try real.rules() }
    func setRuleEnabled(id: String, on: Bool) throws { try real.setRuleEnabled(id: id, on: on) }
    func keep(key: ItemKeyRec) throws { try real.keep(key: key) }
    func notNow(key: ItemKeyRec) throws { try real.notNow(key: key) }
    func setRunningApps(paths: [String]) throws { try real.setRunningApps(paths: paths) }
    func clearOverride(key: ItemKeyRec) throws { try real.clearOverride(key: key) }
    func totals(nodes: [NodeRef]) throws -> TotalsRec { try real.totals(nodes: nodes) }
    func overridesNotice() throws -> String? { try real.overridesNotice() }
    func planCommand(ruleId: String, items: [String]) throws -> CommandPlan {
        try real.planCommand(ruleId: ruleId, items: items)
    }
    func measureCommand(ruleId: String) throws -> UInt64 { try real.measureCommand(ruleId: ruleId) }
    func recordCommand(rec: CommandRunRec) throws -> HistoryEntry { try real.recordCommand(rec: rec) }
    func systemData() throws -> SystemDataPage { try real.systemData() }
    func macosItems() throws -> [SystemDataItem] { try real.macosItems() }
    func relevanceScope(screenshotDir: String, downloadDirs: [String]) throws -> RelevanceScope {
        try real.relevanceScope(screenshotDir: screenshotDir, downloadDirs: downloadDirs)
    }
    func putUsage(batch: [FileUsageRec]) throws { try real.putUsage(batch: batch) }
    func applyChanges(events: [FsChangeRecord], lastEventId: UInt64) throws -> ChangeSummary {
        try real.applyChanges(events: events, lastEventId: lastEventId)
    }
    func liveStartId() -> UInt64 { real.liveStartId() }
    func setViewing(viewing: Bool) { real.setViewing(viewing: viewing) }
    func setLiveState(state: LiveState) { real.setLiveState(state: state) }
    func liveState() -> LiveState { real.liveState() }
    func compactIfIdle() throws -> Bool { try real.compactIfIdle() }
    func saveNow() throws { try real.saveNow() }
    func recordSample(reason: SampleReason) throws { try real.recordSample(reason: reason) }
    func flushHistory() { real.flushHistory() }
    func historyNotice() -> String? { real.historyNotice() }
    func setFrontmost(frontmost: String?, withWindows: [String]) {
        real.setFrontmost(frontmost: frontmost, withWindows: withWindows)
    }
    func setOverTimeSettings(s: OverTimeSettings) { real.setOverTimeSettings(s: s) }
    func growth(range: GrowthRange, by: GrowthBy) throws -> Growth { try real.growth(range: range, by: by) }
    func sinceLastOpen(lastOpen: Int64) -> SinceLastOpen? { real.sinceLastOpen(lastOpen: lastOpen) }
    func liveActivity(by: ActivityBy, range: ActivityRange) throws -> Activity {
        try real.liveActivity(by: by, range: range)
    }
    func recentAlerts() -> [AlertInfo] { real.recentAlerts() }
    func health() throws -> HealthInfo { try real.health() }
    func dismissFinding(id: String) { real.dismissFinding(id: id) }
    func restoreFinding(id: String) { real.restoreFinding(id: id) }
    func pendingNotifications(now: Int64, scanning: Bool) -> [NotificationRequest] {
        real.pendingNotifications(now: now, scanning: scanning)
    }
    func endUsagePass() throws { try real.endUsagePass() }
    func needsContent(limit: UInt32) throws -> [ContentRequest] { try real.needsContent(limit: limit) }
    func textHits(text: String) throws -> TextHitsRec { try real.textHits(text: text) }
    func putContent(key: FileKeyRec, content: ContentRec) throws { try real.putContent(key: key, content: content) }
    func protectedFiles() throws -> [ProtectedCategory] { try real.protectedFiles() }
    func protectedPage(category: String, offset: UInt32, limit: UInt32) throws -> [ProtectedItem] {
        try real.protectedPage(category: category, offset: offset, limit: limit)
    }
    func markNotSensitive(key: ItemKeyRec) throws { try real.markNotSensitive(key: key) }
    func unmarkNotSensitive(key: ItemKeyRec) throws { try real.unmarkNotSensitive(key: key) }
    func setLearning(on: Bool) throws { try real.setLearning(on: on) }
    func learningEnabled() throws -> Bool { try real.learningEnabled() }
    func resetLearning() throws { try real.resetLearning() }
    func suggestionsStamp() throws -> UInt64 { try real.suggestionsStamp() }
    func dupesStatus() throws -> DupesStatus { try real.dupesStatus() }
    func duplicates() throws -> DupesPage { try real.duplicates() }
    func setDupeStrategy(strategy: DupeStrategyRec) throws { try real.setDupeStrategy(strategy: strategy) }
    func setKeeper(group: String, node: NodeRef) throws { try real.setKeeper(group: group, node: node) }
    func keepGroup(group: String) throws { try real.keepGroup(group: group) }
    func notNowGroup(group: String) throws { try real.notNowGroup(group: group) }
    func setDupesMinSize(bytes: UInt64) throws { try real.setDupesMinSize(bytes: bytes) }
    func planDuplicates(targets: [NodeRef]) throws -> DupePlan { try real.planDuplicates(targets: targets) }
    func verifyDuplicate(node: NodeRef) throws -> VerifiedTarget { try real.verifyDuplicate(node: node) }
    func categoryRules() throws -> CategoryRulesPage { try real.categoryRules() }
    func setCategoryRules(rules: [CategoryRuleRec]) throws -> CategoryRulesPage {
        try real.setCategoryRules(rules: rules)
    }
    func previewRule(rule: CategoryRuleRec) throws -> RulePreviewRec { try real.previewRule(rule: rule) }
    func otherReport() throws -> OtherReportRec { try real.otherReport() }
}
