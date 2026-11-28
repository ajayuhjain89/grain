#if DEBUG
import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// Where the map screen hands its models to the UI audit (DEBUG only): the
/// audit drives the real screen through them, as a user would.
@MainActor
final class AuditHooks {
    static let shared = AuditHooks()
    weak var map: MapViewModel?
    weak var inspector: InspectorModel?
    weak var search: SearchModel?
    /// The gallery while it shows (the grid style at a level of files).
    weak var gallery: GalleryModel?
    /// The map canvas's frame in its window's content view (top-left
    /// origin), for the pixel checks.
    var canvasFrame: CGRect = .zero
    /// The Duplicates footer's frame in its window's content view (top-left
    /// origin), checked to lie inside the window.
    var dupesFooter: CGRect?
    /// The Duplicates header's frame, likewise.
    var dupesHeader: CGRect?

    func reset() {
        dupesFooter = nil
        dupesHeader = nil
        map = nil
        inspector = nil
        search = nil
        gallery = nil
        canvasFrame = .zero
    }
}

/// An inspector content kind the audit renders (Task 40).
enum AuditInspectorKind: String, CaseIterable, Sendable {
    case scanning, diskSummary
    case category, group, owner, ageBucket, folder, file, protectedFile, managed, more, macOSVolume, unattributed,
         vmLeaf, longNames
    case history, historyItem
    case health
    case growth
    case activity
}

enum AuditSettingsTab: String, CaseIterable, Sendable {
    case general, scanning, appearance, cleanup, categories
}

/// What one audited state shows.
enum AuditSurface: Hashable, Sendable {
    /// The map at the root for a lens and a colour mode.
    case mapRoot(Lens, ColorMode)
    /// Inside the Type root's block `n` (largest first).
    case inside(Int)
    /// One level below that block: inside its largest block that opens.
    case below(Int)
    /// The Type root with block `n` hovered.
    case hovered(Int)
    case listRoot, listFolder, gallery
    /// The gallery's cards: Photos › Screenshots › 2025 (2,000 files) shown
    /// as a grid (`gallery` is the first level of files the largest blocks
    /// reach, which opens as a list).
    case galleryCards
    case inspector(AuditInspectorKind)
    case filterPopover
    case search(String)
    case confirm, undoToast, infoToast
    case history(entries: Bool)
    case settings(AuditSettingsTab)
    case onboarding, partialAccess
    /// Free up space › Suggestions.
    case suggestions(AuditSuggestions)
    /// Free up space › Junk files.
    case junk(AuditJunk)
    /// Free up space › Duplicates.
    case duplicates(AuditDuplicates)
    /// Your Mac › System Data or macOS.
    case yourMac(AuditYourMac)
    /// A screen while the snapshot loads (follow-ups, 2026-11-14).
    case launching(AuditLaunching)
    /// Over time › Storage Health.
    case health(AuditHealth)
    /// Over time › Growth.
    case growth(AuditGrowth)
    /// Over time › Live activity.
    case activity(AuditActivity)
    /// The menu bar popover (320 pt).
    case menuBar(AuditMenuBar)
}

/// The screens audited while the snapshot loads: the map's and history's
/// placeholders, Suggestions' and Junk files' placeholder rows, and the
/// sidebar's "Loading…" and value placeholders beside each.
enum AuditLaunching: String, CaseIterable, Sendable {
    case map, suggestions, junk, history

    var item: SidebarItem {
        switch self {
        case .map: .disk
        case .suggestions: .suggestions
        case .junk: .junk
        case .history: .history
        }
    }
}

/// One state of the UI audit: a surface at a window width.
struct AuditState: Hashable, Sendable, CustomStringConvertible {
    var surface: AuditSurface
    var width: CGFloat
    /// The window's height (the inspector panel's, for an inspector state).
    var height: CGFloat = 800

    init(surface: AuditSurface, width: CGFloat, height: CGFloat? = nil) {
        self.surface = surface
        self.width = width
        self.height = height ?? Self.windowSizes.first { $0.width == width }?.height ?? 800
    }
    /// The window sizes every window-wide state is audited at: the
    /// smallest window (the inspector overlaid), the design's 1280 × 800
    /// (docked 300 pt) and a large 1728 × 1080 (docked 340 pt).
    static let windowSizes: [CGSize] = [CGSize(width: 1000, height: 650), CGSize(width: 1280, height: 800),
                                        CGSize(width: 1728, height: 1080)]
    /// The fixture's Type root has 7 blocks that open (Other, Photos,
    /// Videos, Projects, Archives, Documents, Audio) at every width.
    static let rootBlocks = 7
    /// The main window's minimum height (`GrainApp`).
    static let minHeight: CGFloat = 620
    /// A query with no hits.
    static let noMatches = "zzqxv"

    /// Every audited state.
    static let all: [AuditState] = {
        var surfaces: [AuditSurface] = []
        for lens in [Lens.type, .app, .age] {
            for mode in ColorMode.allCases { surfaces.append(.mapRoot(lens, mode)) }
        }
        for n in 0..<rootBlocks { surfaces += [.inside(n), .below(n), .hovered(n)] }
        surfaces += [.listRoot, .listFolder, .gallery, .galleryCards]
        surfaces += AuditInspectorKind.allCases.map(AuditSurface.inspector)
        surfaces += [.search("screen"), .search(noMatches), .confirm, .undoToast, .infoToast,
                     .history(entries: false), .history(entries: true), .onboarding, .partialAccess]
        surfaces += AuditSuggestions.allCases.map(AuditSurface.suggestions)
        surfaces += AuditJunk.allCases.map(AuditSurface.junk)
        surfaces += AuditDuplicates.allCases.map(AuditSurface.duplicates)
        surfaces += AuditYourMac.allCases.map(AuditSurface.yourMac)
        surfaces += AuditLaunching.allCases.map(AuditSurface.launching)
        surfaces += AuditHealth.allCases.map(AuditSurface.health)
        surfaces += AuditGrowth.allCases.map(AuditSurface.growth)
        surfaces += AuditActivity.allCases.map(AuditSurface.activity)
        var out: [AuditState] = []
        for s in surfaces {
            for size in windowSizes { out.append(AuditState(surface: s, width: size.width, height: size.height)) }
        }
        // Every header line at the smallest window height (620 pt): the
        // footer must still show.
        for width in [1000.0, 1280.0] {
            out.append(AuditState(surface: .duplicates(.tallHeader), width: width, height: minHeight))
        }
        out.append(AuditState(surface: .filterPopover, width: 360))
        out += AuditSettingsTab.allCases.map { AuditState(surface: .settings($0), width: 520) }
        out += AuditMenuBar.allCases.map { AuditState(surface: .menuBar($0), width: AuditMenuBar.size.width) }
        return out
    }()

    var name: String {
        let standard = Self.windowSizes.contains { $0.width == width && $0.height == height }
        let w = "@\(Int(width))" + (standard ? "" : "x\(Int(height))")
        switch surface {
        case let .mapRoot(lens, mode): return "map-\(lens)-\(mode)\(w)"
        case let .inside(n): return "inside-\(n)\(w)"
        case let .below(n): return "below-\(n)\(w)"
        case let .hovered(n): return "hovered-\(n)\(w)"
        case .listRoot: return "list-root\(w)"
        case .listFolder: return "list-folder\(w)"
        case .gallery: return "gallery\(w)"
        case .galleryCards: return "gallery-cards\(w)"
        case let .inspector(kind): return "inspector-\(kind.rawValue)\(w)"
        case .filterPopover: return "filter-popover"
        case let .search(q): return "search-\(q == Self.noMatches ? "none" : q)\(w)"
        case .confirm: return "confirm\(w)"
        case .undoToast: return "toast-undo\(w)"
        case .infoToast: return "toast-info\(w)"
        case let .history(entries): return "history-\(entries ? "entries" : "empty")\(w)"
        case let .settings(tab): return "settings-\(tab.rawValue)"
        case .onboarding: return "onboarding\(w)"
        case .partialAccess: return "partial-access\(w)"
        case let .suggestions(kind): return "suggestions-\(kind.rawValue)\(w)"
        case let .junk(kind): return "junk-\(kind.rawValue)\(w)"
        case let .duplicates(kind): return "\(kind.rawValue)\(w)"
        case let .yourMac(kind): return "\(kind.rawValue)\(w)"
        case let .launching(kind): return "launching-\(kind.rawValue)\(w)"
        case let .health(kind): return "health-\(kind.rawValue)\(w)"
        case let .growth(kind): return "growth-\(kind.rawValue)\(w)"
        case let .activity(kind): return "activity-\(kind.rawValue)\(w)"
        case let .menuBar(kind): return "menubar-\(kind.rawValue)"
        }
    }

    var description: String { name }

    /// The rendered size: a window, an inspector panel, or a fixed-size
    /// surface.
    var size: CGSize {
        switch surface {
        case .inspector: CGSize(width: InspectorPlacement(windowWidth: width).width, height: height)
        case .filterPopover: CGSize(width: 360, height: 420)
        case .settings: CGSize(width: 520, height: 380)
        case .menuBar: AuditMenuBar.size
        default: CGSize(width: width, height: height)
        }
    }

    /// Whether the state draws the map canvas (its frame is checked).
    var drawsMap: Bool {
        switch surface {
        case .mapRoot, .inside, .below, .hovered, .search, .confirm, .undoToast, .infoToast, .partialAccess: true
        default: false
        }
    }
}

/// The main window as `MainWindow` lays it out (the sidebar, then the
/// detail), without the split view's own chrome, for the audit.
struct AuditWindow<Detail: View>: View {
    let sidebar: SidebarModel
    @ViewBuilder let detail: () -> Detail

    var body: some View {
        HStack(spacing: 0) {
            SidebarView(model: sidebar)
                .frame(width: 228)
                .frame(maxHeight: .infinity)
                .background(Tokens.glass)
            Rectangle().fill(Tokens.line).frame(width: 0.5)
            detail()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Tokens.sheet)
        }
    }
}

/// The audit's world: the app scanned over the fixture with the real
/// engine, and what each state is built from. The offscreen tests and the
/// in-app pass share it.
@MainActor
final class AuditScene {
    let app: AppModel
    let sidebar: SidebarModel
    let engine: any EngineAPI
    let disk: DiskInfo
    /// The app with no snapshot: onboarding.
    let onboarding: AppModel
    /// The app before its snapshot has loaded: never launched, so it stays
    /// `.launching`.
    let launching: AppModel

    /// The inspector states' models, made by `prepare`.
    private var inspector: InspectorModel?
    private var scan: ScanAnimationModel?
    private var synthetic: DetailLayout?
    private var history: HistoryModel?
    private var healthInspector: HealthModel?
    private var growthInspector: GrowthModel?
    private var activityInspector: ActivityModel?

    /// A scene over `app`, once its fixture scan has finished.
    static func make(app: AppModel, onboardingData: URL) async throws -> AuditScene {
        struct NotReady: Error {}
        for _ in 0..<1_500 where app.phase != .ready || app.engine == nil {
            try await Task.sleep(for: .milliseconds(20))
        }
        guard app.phase == .ready, let engine = app.engine, let disk = app.disk else { throw NotReady() }
        let empty = try EngineClient(config: EngineConfig(dataDir: onboardingData.path, fixtureRoot: nil))
        let onboarding = AppModel(launchArgs: LaunchArgs(["GrainDataDir": onboardingData.path], release: false),
                                  engine: empty, probe: NoAccess())
        await onboarding.launch()
        return AuditScene(app: app, engine: engine, disk: disk, onboarding: onboarding)
    }

    private init(app: AppModel, engine: any EngineAPI, disk: DiskInfo, onboarding: AppModel) {
        self.app = app
        self.engine = engine
        self.disk = disk
        self.onboarding = onboarding
        launching = AppModel(launchArgs: LaunchArgs([:], release: false), engine: nil, probe: NoAccess(),
                             settings: app.settings)
        sidebar = SidebarModel(app: app)
    }

    // MARK: - the views

    /// The view `state` shows. The map screen's states drive the real
    /// `MapArea` once it is up (`prepare`).
    func view(for state: AuditState) -> AnyView {
        let width = state.width
        switch state.surface {
        case .mapRoot, .inside, .below, .hovered, .listRoot, .listFolder, .gallery, .galleryCards, .search, .undoToast,
             .infoToast,
             .partialAccess:
            return AnyView(AuditWindow(sidebar: sidebar) { MapArea(model: self.app, windowWidth: width) })
        case .confirm:
            let ask = TrashConfirmation(bytes: 10_400_000_000,
                                        names: ["Screen recordings", "Downloaded video", "Docker", "Images"])
            return AnyView(AuditWindow(sidebar: sidebar) {
                MapArea(model: self.app, windowWidth: width)
                    .overlay { ConfirmSheet(confirmation: ask) { _ in } }
            })
        case .inspector:
            return AnyView(AuditInspectorPanel(scene: self, width: width))
        case .filterPopover:
            let filters = FilterModel()
            filters.minBytes = 1_000_000_000
            return AnyView(FilterPopover(model: filters, present: [.videos, .photos, .projects, .archives, .other])
                .frame(width: 360, height: 420, alignment: .top)
                .background(Tokens.pop))
        case let .history(entries):
            if entries {
                let model = Self.historyModel()
                return AnyView(AuditWindow(sidebar: sidebar) {
                    HStack(spacing: 0) {
                        HistoryPage(model: model, putBack: { _ in })
                        InspectorPanel(placement: InspectorPlacement(windowWidth: width)) {
                            HistoryInspector(model: model)
                        }
                    }
                })
            }
            return AnyView(AuditWindow(sidebar: sidebar) { HistoryScreen(app: self.app, windowWidth: width) })
        case let .settings(tab):
            let settings = app.settings
            let page: AnyView = switch tab {
            case .general: AnyView(GeneralSettings(settings: settings))
            case .scanning: AnyView(ScanningSettings(settings: settings, toasts: app.toasts))
            case .appearance: AnyView(AppearanceSettings(settings: settings))
            case .cleanup: AnyView(CleanupSettings(model: AuditReclaim.cleanup(app)))
            case .categories: AnyView(CategoriesSettings(model: AuditReclaim.categories(app)))
            }
            return AnyView(page.frame(width: 520, height: 380, alignment: .top).background(Tokens.sheet))
        case .onboarding:
            return AnyView(AuditWindow(sidebar: SidebarModel(app: onboarding)) {
                OnboardingView(model: self.onboarding)
            })
        case let .suggestions(kind):
            let reclaim = ReclaimModel(app: app)
            AuditReclaim.seed(reclaim, kind)
            let model = SuggestionsModel(reclaim: reclaim)
            model.aboutStartsOpen = kind == .smart
            model.howStartsOpen = kind == .spotlightOff
            AuditReclaim.seedCommand(model, kind)
            let relevance = AuditReclaim.relevance(app, reclaim, kind)
            return AnyView(AuditWindow(sidebar: sidebar) {
                SuggestionsScreen(reclaim: reclaim, relevance: relevance, windowWidth: width, model: model)
                    .overlay {
                        if kind == .confirm || kind == .trashStopping {
                            ConfirmSheet(confirmation: AuditReclaim.confirmation(),
                                         progress: AuditReclaim.progress(kind)) { _ in }
                        }
                    }
            })
        case let .junk(kind):
            let reclaim = ReclaimModel(app: app)
            AuditReclaim.seedJunk(reclaim, kind)
            let model = JunkModel(reclaim: reclaim)
            AuditReclaim.prepareJunk(model, kind)
            return AnyView(AuditWindow(sidebar: sidebar) {
                JunkScreen(reclaim: reclaim, windowWidth: width, model: model)
            })
        case let .duplicates(kind):
            let reclaim = ReclaimModel(app: app)
            if kind == .tallHeader {
                // Purgeable space and the Trash pill: every header line.
                reclaim.auditSeed(page: AuditReclaim.page(empty: false), safe: nil, detail: nil)
            }
            let model = DuplicatesModel(app: app, reclaim: reclaim)
            model.auditSeed(AuditReclaim.duplicatesPage(kind))
            return AnyView(AuditWindow(sidebar: sidebar) {
                DuplicatesScreen(model: model, windowWidth: width)
            })
        case let .launching(kind):
            let sidebar = SidebarModel(app: launching)
            sidebar.selection = kind.item
            return AnyView(AuditWindow(sidebar: sidebar) {
                switch DetailContent.of(phase: self.launching.phase, screen: sidebar.screen) {
                case let .loading(screen):
                    LaunchPlaceholder(screen: screen, windowWidth: width)
                case .screen(.suggestions):
                    SuggestionsScreen(reclaim: sidebar.reclaim, windowWidth: width)
                case .screen(.junk):
                    JunkScreen(reclaim: sidebar.reclaim, windowWidth: width)
                default:
                    EmptyView()
                }
            })
        case let .health(kind):
            let health = kind.model(app)
            let sidebar = SidebarModel(app: app, health: health)
            sidebar.selection = .health
            sidebar.liveStateOverride = kind.live
            return AnyView(AuditWindow(sidebar: sidebar) { HealthScreen(app: self.app, model: health, windowWidth: width) })
        case let .growth(kind):
            let growth = kind.model(app)
            let sidebar = SidebarModel(app: app, growth: growth)
            sidebar.selection = .growth
            return AnyView(AuditWindow(sidebar: sidebar) {
                GrowthScreen(app: self.app, model: growth, health: sidebar.health, windowWidth: width)
            })
        case let .activity(kind):
            let activity = kind.model(app)
            let sidebar = SidebarModel(app: app, activity: activity)
            sidebar.selection = .liveActivity
            return AnyView(AuditWindow(sidebar: sidebar) {
                ActivityScreen(app: self.app, model: activity, windowWidth: width, refreshes: false)
            })
        case let .menuBar(kind):
            return AnyView(AuditMenuBar.view(kind.model(app)))
        case let .yourMac(kind):
            let reclaim = ReclaimModel(app: app)
            if kind != .systemDataLoading { AuditReclaim.seedYourMac(reclaim) }
            return AnyView(AuditWindow(sidebar: sidebar) {
                switch kind {
                case .systemData, .systemDataLoading: SystemDataScreen(reclaim: reclaim, windowWidth: width)
                case .macOS: MacOSScreen(reclaim: reclaim, windowWidth: width)
                }
            })
        }
    }

    /// The inspector panel's content for an inspector state.
    @ViewBuilder fileprivate func inspectorContent() -> some View {
        if let scan {
            ScanInspectorView(scan: scan)
                .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
        } else if let synthetic {
            ScrollView {
                DetailView(layout: synthetic)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(EdgeInsets(top: 26, leading: 26, bottom: 30, trailing: 26))
            }
        } else if let history {
            HistoryInspector(model: history)
        } else if let activityInspector {
            ActivityInspector(model: activityInspector, binary: false)
        } else if let growthInspector {
            GrowthInspector(model: growthInspector, forecast: nil, binary: false)
        } else if let healthInspector {
            HealthInspector(model: healthInspector, disk: disk)
        } else if let inspector {
            InspectorView(inspector: inspector, scan: nil)
        }
    }

    /// The inspector model of the state shown, if it has one.
    var shownInspector: InspectorModel? { inspector ?? AuditHooks.shared.inspector }

    // MARK: - driving a state

    /// Before the view is made: the models an inspector state shows.
    func setUp(_ state: AuditState) async throws {
        inspector = nil
        scan = nil
        synthetic = nil
        history = nil
        healthInspector = nil
        growthInspector = nil
        activityInspector = nil
        AuditHooks.shared.reset()
        if case let .inspector(kind) = state.surface { try await makeInspector(kind) }
    }

    /// Once the view is up: bring the state about through the real models
    /// (zoom, hover, a lens, the search palette, a toast). `settle` lets
    /// SwiftUI catch up.
    func prepare(_ state: AuditState, settle: () async -> Void) async throws {
        switch state.surface {
        case .mapRoot, .inside, .below, .hovered, .listRoot, .listFolder, .gallery, .galleryCards, .search, .undoToast,
             .infoToast,
             .partialAccess, .confirm:
            let map = try await mapReady(settle)
            try await drive(state.surface, map: map, settle: settle)
            // Every move played out (a level's reveal, a crossfade): the
            // audit looks at the screen at rest.
            for _ in 0..<100 where map.animator.isAnimating { await settle() }
        case .history(entries: false):
            sidebar.selection = .history
        case .suggestions:
            sidebar.selection = .suggestions
        case .junk:
            sidebar.selection = .junk
        case .duplicates:
            sidebar.selection = .duplicates
        case .yourMac(.systemData), .yourMac(.systemDataLoading):
            sidebar.selection = .systemData
        case .yourMac(.macOS):
            sidebar.selection = .macOS
        case .health, .growth, .activity:
            // Its own sidebar (the count and the forecast card follow its model).
            break
        default:
            break
        }
        await settle()
    }

    /// Undo what `prepare` changed in the shared app.
    func tearDown(_ state: AuditState) {
        AuditHooks.shared.map?.filters.clear()
        app.toasts.dismiss()
        sidebar.selection = .disk
        if case .partialAccess = state.surface { app.auditSetSkipped(0) }
        AuditHooks.shared.reset()
    }

    /// Wait for the map screen's map to be laid out.
    private func mapReady(_ settle: () async -> Void) async throws -> MapViewModel {
        struct NoMap: Error {}
        for _ in 0..<200 {
            if let map = AuditHooks.shared.map, map.hasLayout, map.canvasSize != .zero,
               AuditHooks.shared.inspector != nil {
                return map
            }
            await settle()
        }
        throw NoMap()
    }

    private func drive(_ surface: AuditSurface, map: MapViewModel, settle: () async -> Void) async throws {
        struct Missing: Error, CustomStringConvertible {
            let description: String
        }
        func root(_ n: Int) throws -> MapBlock {
            let opens = map.blocks.filter(\.kind.opens)
            guard n < opens.count else { throw Missing(description: "root block \(n) of \(opens.count)") }
            return opens[n]
        }
        // Fewer blocks open at this width than `rootBlocks` (small ones fold
        // into "N more" when labels don't fit): that state doesn't exist
        // here, so it is skipped rather than ending the whole sweep.
        switch surface {
        case let .inside(n), let .below(n), let .hovered(n):
            let count = map.blocks.filter(\.kind.opens).count
            if n >= count {
                FileHandle.standardError.write(Data("audit: skipped root block \(n) of \(count)\n".utf8))
                return
            }
        default:
            break
        }
        switch surface {
        case let .mapRoot(lens, mode):
            await map.setLens(lens)
            map.setColorMode(mode)
        case let .inside(n):
            await map.zoom(into: try root(n))
        case let .below(n):
            await map.zoom(into: try root(n))
            await settle()
            if let child = map.blocks.first(where: { $0.kind.opens && $0.view != 0 }) {
                await map.zoom(into: child)
            }
        case let .hovered(n):
            let b = try root(n)
            let r = map.canvasRect(b)
            map.hover(at: CGPoint(x: r.midX, y: r.midY))
            AuditHooks.shared.inspector?.hover(b)
            await AuditHooks.shared.inspector?.idle()
        case .listRoot:
            app.commands.perform(.list)
        case .listFolder:
            await map.zoom(into: try root(0))
            app.commands.perform(.list)
        case .gallery:
            // Down the largest blocks that open to a level of files.
            for _ in 0..<6 where map.levelKind != .files {
                guard let next = map.blocks.first(where: { $0.kind.opens && $0.view != 0 }) else { break }
                await map.zoom(into: next)
                await settle()
            }
            if map.levelKind != .files { throw Missing(description: "a level of files") }
        case .galleryCards:
            // The Photos category, then its screenshots of 2025 (the
            // fixture's gallery folder), as the gallery.
            guard let photos = map.blocks.first(where: { $0.category == GrainCategory.photos.rawValue && $0.kind.opens })
            else { throw Missing(description: "the Photos block") }
            await map.zoom(into: photos)
            await settle()
            // The fixture's photos outside the library, then its folders
            // down to Screenshots › 2025.
            let way = ["2025", "Screenshots", "Photos", "Other photos"]
            for _ in 0..<6 where map.levelKind != .files {
                let next = way.lazy.compactMap { name in map.blocks.first { $0.name == name && $0.kind.opens } }.first
                guard let next else { throw Missing(description: "the way to Screenshots in \(map.blocks.map(\.name))") }
                await map.zoom(into: next)
                await settle()
            }
            if map.levelKind != .files { throw Missing(description: "the screenshots' level of files") }
            if AuditHooks.shared.gallery == nil { app.commands.perform(.mapOrGrid) }
            await settle()
            for _ in 0..<100 where AuditHooks.shared.gallery?.rows.isEmpty != false { await settle() }
            if AuditHooks.shared.gallery?.rows.isEmpty != false { throw Missing(description: "the gallery's cards") }
        case let .search(query):
            guard let search = AuditHooks.shared.search else { throw Missing(description: "the search model") }
            search.open()
            search.query = query
            await search.pending?.value
        case .undoToast:
            app.toasts.show(Toast(TrashService.movedText(52_000_000_000), kind: .trash, undo: {}))
            app.toasts.pause()
        case .infoToast:
            app.toasts.info("Path copied", kind: .copy)
            app.toasts.pause()
        case .partialAccess:
            app.auditSetSkipped(3)
        default:
            break
        }
    }

    // MARK: - inspector states

    private func makeInspector(_ kind: AuditInspectorKind) async throws {
        struct Missing: Error, CustomStringConvertible {
            let description: String
        }
        let model = InspectorModel(engine: engine)
        model.disk = disk
        // A map off screen, to walk the levels with.
        let map = MapViewModel(engine: engine, reduceMotion: true)
        map.disk = disk
        await map.setCanvasSize(CGSize(width: 1000, height: 700))
        func show(_ block: MapBlock?) async throws {
            guard let block else { throw Missing(description: "a block for \(kind)") }
            model.setLevel(path: map.path, lens: map.lens)
            model.hover(block)
            await model.idle()
        }
        func zoomFirst(where test: (MapBlock) -> Bool) async throws {
            guard let b = map.blocks.first(where: test) else { throw Missing(description: "a level for \(kind)") }
            await map.zoom(into: b)
        }
        switch kind {
        case .scanning:
            let scan = ScanAnimationModel(expected: disk.categoryBytes, capacity: disk.capacity, engine: engine,
                                          reduceMotion: true)
            let read = disk.categoryBytes.map { $0 * 3 / 10 }
            scan.apply(ScanProgressInfo(files: disk.files * 3 / 10, bytes: read.reduce(0, +),
                                        current: "~/Library/Developer/Xcode/DerivedData/Storefront-abc/Build",
                                        categoryBytes: read, topLevelDone: 3, topLevelTotal: 9, elapsedMs: 900))
            self.scan = scan
            return
        case .diskSummary:
            model.setLevel(path: [], lens: .type)
        case .category:
            try await show(map.blocks.first(where: \.kind.opens))
        case .group:
            await map.setLens(.app)
            try await show(map.blocks.first(where: \.kind.opens))
        case .owner:
            await map.setLens(.app)
            try await zoomFirst { $0.kind.opens && $0.view != 0 }
            try await show(map.blocks.first(where: \.kind.opens))
        case .ageBucket:
            await map.setLens(.age)
            try await show(map.blocks.first(where: \.kind.opens))
        case .folder:
            try await zoomFirst { $0.category == GrainCategory.projects.rawValue }
            try await show(map.blocks.first { $0.view != 0 && $0.node != nil })
        case .file:
            try await zoomFirst { $0.category == GrainCategory.archives.rawValue }
            try await show(map.blocks.first { $0.view == 0 && $0.node != nil })
        case .protectedFile, .managed, .more, .macOSVolume, .unattributed, .vmLeaf:
            // Not in the fixture (its categories come from extensions
            // only): a real file's detail made over into the kind.
            try await zoomFirst { $0.category == GrainCategory.archives.rawValue }
            guard let file = map.blocks.first(where: { $0.view == 0 && $0.node != nil }), let node = file.node else {
                throw Missing(description: "a file")
            }
            let detail = try await engine.inspectNode(node: node)
            synthetic = Self.synthetic(kind, from: file, detail: detail, capacity: disk.capacity)
            return
        case .longNames:
            synthetic = Self.realDiskDetail()
            return
        case .health:
            healthInspector = AuditHealth.unusual.model(app)
            return
        case .growth:
            growthInspector = AuditGrowth.month.model(app)
            return
        case .activity:
            activityInspector = AuditActivity.busy.model(app)
            return
        case .history, .historyItem:
            let h = Self.historyModel()
            if kind == .historyItem { h.hovered = h.entries.first }
            history = h
            return
        }
        inspector = model
    }

    /// `detail` of a real file, made over into a kind the fixture lacks,
    /// with the engine's own wording for it.
    static func synthetic(_ kind: AuditInspectorKind, from block: MapBlock, detail: Detail,
                          capacity: UInt64) -> DetailLayout {
        var b = block, d = detail
        var path = "Archives"
        switch kind {
        case .protectedFile:
            b.name = "Photos Library.photoslibrary"
            b.safety = GrainSafety.protected.rawValue
            b.locked = true
            d.safetyLine = "Grain never touches this"
            d.trashBlock = "Protected"
            d.canTrash = false
            path = "Photos"
        case .managed:
            b.name = "Sleep image"
            b.safety = GrainSafety.managed.rawValue
            b.locked = true
            d.safetyLine = "Frees itself when needed"
            d.trashBlock = "Managed by macOS"
            d.canTrash = false
            path = "System internals"
        case .more:
            b.kind = .more(count: 12)
            b.name = "12 more"
            b.view = 9_999
            d.biggest = []
            path = "Archives"
        case .macOSVolume:
            b.name = "Preboot"
            b.hasChildren = false
            b.category = GrainCategory.macOS.rawValue
            b.safety = GrainSafety.managed.rawValue
            b.locked = true
            d.safetyLine = "Frees itself when needed"
            d.trashBlock = "Managed by macOS"
            d.canTrash = false
            d.showAge = false
            path = "macOS"
        case .unattributed:
            b.name = "Unattributed"
            b.hasChildren = false
            b.category = GrainCategory.unattributed.rawValue
            b.safety = 0
            d.safetyLine = DetailHeader.unattributedLine
            d.canTrash = false
            d.showAge = false
            d.inside = []
            d.biggest = []
            path = DetailHeader.unattributedPath
        case .vmLeaf:
            b.name = "Swap"
            b.hasChildren = false
            b.category = GrainCategory.systemInternals.rawValue
            b.safety = GrainSafety.managed.rawValue
            b.locked = true
            d.safetyLine = "Frees itself when needed"
            d.trashBlock = "Managed by macOS"
            d.canTrash = false
            d.showAge = false
            path = "System internals"
        default:
            break
        }
        d.title = b.name
        d.category = b.category
        d.safety = b.safety
        d.path = path
        return DetailLayout(header: DetailHeader(block: b, capacity: capacity, path: path), detail: d)
    }

    /// A real disk's app detail (UI polish): long part names ("MATLAB_R2026b",
    /// "Antigravity IDE") and biggest items with deep paths, which the
    /// fixture (short names only) never shows.
    static func realDiskDetail() -> DetailLayout {
        let parts: [(String, Double)] = [
            ("MATLAB_R2026b", 18), ("Antigravity IDE", 14), ("Visual Studio Code", 9), ("DaVinci Resolve", 6),
            ("Caches and temp", 3), ("Docker", 2),
        ]
        let biggest: [(String, String)] = [
            ("toolbox_cache_R2026b_maci64_full_index.db",
             "~/Library/Application Support/MathWorks/MATLAB/R2026b/toolbox_cache/maci64"),
            ("DaVinci Resolve Project Library.resolve.db",
             "~/Movies/DaVinci Resolve/Resolve Project Library/Resolve Projects/Users/guest/Projects"),
            ("Code Helper (Renderer) cache.bin", "~/Library/Caches/com.microsoft.VSCode.ShipIt/update.1.96.2"),
            ("x.mov", "~"),
        ]
        let detail = Detail(view: 50, node: nil, title: "Visual Studio Code", path: "App", bytes: 52_000_000_000,
                            reclaimable: 52_000_000_000, percentOfDisk: 10.5, items: 48_120,
                            category: GrainCategory.apps.rawValue, safety: GrainSafety.review.rawValue,
                            safetyLine: "Look before removing",
                            inside: parts.enumerated().map { i, p in
                                Part(view: UInt64(200 + i), node: nil, name: p.0, context: nil,
                                     bytes: UInt64(p.1 * 1e9), category: GrainCategory.apps.rawValue,
                                     tone: UInt8(i % 3))
                            },
                            biggest: biggest.enumerated().map { i, b in
                                Part(view: 0, node: NodeRef(generation: 1, id: UInt32(i)), name: b.0, context: b.1,
                                     bytes: UInt64(4 - i) * 1_100_000_000, category: GrainCategory.apps.rawValue,
                                     tone: UInt8(i % 3))
                            },
                            ageHistogram: [4, 9, 12, 20, 7].map { UInt64($0) * 1_000_000_000 }, showAge: true,
                            canTrash: true, trashBlock: nil, protectsOnlyItself: false)
        let block = MapBlock(key: 50, view: 50, node: nil, kind: .item, x: 0, y: 0, w: 100, h: 100,
                             bytes: 52_000_000_000, name: "Visual Studio Code", context: nil,
                             category: GrainCategory.apps.rawValue, tone: 0, ageBucket: 0,
                             safety: GrainSafety.review.rawValue, matches: true, locked: false, opensFiles: false,
                             hasChildren: true, fixedPath: nil)
        return DetailLayout(header: DetailHeader(block: block, capacity: 494_000_000_000, path: "App"), detail: detail)
    }

    /// Cleanup history with a few trashes: still in the Trash, put back,
    /// emptied, from each source; and two command runs, one stopped.
    static func historyModel() -> HistoryModel {
        let now = Date()
        func entry(_ id: String, hoursAgo: Double, bytes: UInt64, source: String, name: String,
                   putBack: Bool = false) -> HistoryEntry {
            let t = Int64(now.timeIntervalSince1970 - hoursAgo * 3_600)
            return HistoryEntry(kind: .trash, id: id, time: t, source: source, originalPath: "/Users/me/Movies/\(name)",
                                trashPath: "/Users/me/.Trash/\(name)", bytes: bytes, reclaimable: bytes, dev: 1,
                                inode: 7, putBackAt: putBack ? t + 60 : nil, command: [], exit: nil,
                                stopped: false)
        }
        func command(_ id: String, hoursAgo: Double, bytes: UInt64, stopped: Bool) -> HistoryEntry {
            let t = Int64(now.timeIntervalSince1970 - hoursAgo * 3_600)
            return HistoryEntry(kind: .command, id: id, time: t, source: "docker.unused_images", originalPath: "",
                                trashPath: "", bytes: bytes, reclaimable: bytes, dev: 0, inode: 0, putBackAt: nil,
                                command: ["docker", "image", "rm", "--force", "postgres:15", "node:18-bullseye"],
                                exit: stopped ? 15 : 0, stopped: stopped)
        }
        let entries = [
            entry("a", hoursAgo: 1, bytes: 4_200_000_000, source: "Disk map",
                  name: "Screen Recording 2024-03-02 at 10.41.22.mov"),
            entry("b", hoursAgo: 3, bytes: 812_000_000, source: "Gallery", name: "IMG_2041.heic", putBack: true),
            entry("c", hoursAgo: 20, bytes: 21_000_000_000, source: "List", name: "Old projects"),
            entry("d", hoursAgo: 16 * 24, bytes: 2_000_000_000, source: "Disk map", name: "Wedding edit.fcpbundle"),
            command("e", hoursAgo: 2, bytes: 1_400_000_000, stopped: true),
            command("f", hoursAgo: 26, bytes: 3_000_000_000, stopped: false),
        ].sorted { $0.time > $1.time }
        return HistoryModel(entries: entries, inTrash: ["a", "d"])
    }
}

/// An inspector state: the panel alone, as wide as it docks (or overlays)
/// at the state's window width.
private struct AuditInspectorPanel: View {
    let scene: AuditScene
    let width: CGFloat

    var body: some View {
        InspectorPanel(placement: InspectorPlacement(windowWidth: width)) {
            scene.inspectorContent()
        }
    }
}

/// Onboarding's probe: Full Disk Access not granted.
private struct NoAccess: AccessProbe {
    func hasFullDiskAccess() -> Bool { false }
}
#endif
