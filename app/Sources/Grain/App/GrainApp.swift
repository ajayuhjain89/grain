import SwiftUI

@main
struct GrainApp: App {
    /// The app's lifecycle and models: they outlive the window (spec §5.7).
    /// It also applies Settings › Appearance › Theme (`NSApp.appearance`).
    @NSApplicationDelegateAdaptor(Lifecycle.self) private var lifecycle

    var body: some Scene {
        let model = lifecycle.app
        // One main window: Open Grain, Clean and Review bring it back (or to
        // the front) after it was closed.
        Window("Grain", id: MainWindow.sceneID) {
            MainWindow(model: model, sidebar: lifecycle.sidebar, lifecycle: lifecycle)
        }
        .defaultSize(width: 1280, height: 800)
        .windowStyle(.hiddenTitleBar)
        // A launch at login (`--login`) starts in the menu bar alone.
        .defaultLaunchBehavior(lifecycle.hidesFirstWindow ? .suppressed : .presented)
        .commands { AppCommands(router: model.commands) }

        Settings {
            SettingsView(settings: model.settings, toasts: model.toasts, app: model)
        }

        MenuBarExtra(isInserted: Bindable(model.settings).showInMenuBar) {
            MenuBarContent(model: lifecycle.menu)
        } label: {
            MenuBarLabel(menu: lifecycle.menu)
        }
        .menuBarExtraStyle(.window)
    }
}

/// The main window: the sidebar and the detail (filled by later tasks).
struct MainWindow: View {
    /// The main window's scene (`openWindow(id:)`).
    static let sceneID = "main"

    let model: AppModel
    @State private var sidebar: SidebarModel
    /// The app's lifecycle (`nil` in tests): it loads the snapshot once and
    /// is told which window is the main one.
    private let lifecycle: Lifecycle?
    /// The window's width: the inspector's breakpoints (design §3).
    @State private var width: CGFloat = 1280

    init(model: AppModel, sidebar: SidebarModel? = nil, lifecycle: Lifecycle? = nil) {
        self.model = model
        self.lifecycle = lifecycle
        _sidebar = State(initialValue: sidebar ?? Self.initialSidebar(model))
    }

    /// The sidebar's models, at Settings › General › Open at's place.
    static func initialSidebar(_ model: AppModel) -> SidebarModel {
        let sidebar = SidebarModel(app: model)
        if model.settings.openAt == .lastPlace, let place = SidebarItem(place: model.settings.lastPlace) {
            sidebar.selection = place
        }
        return sidebar
    }

    /// Start the models that follow the index, live updates, then load the
    /// snapshot (once per app: `Lifecycle.boot`).
    static func boot(_ model: AppModel, _ sidebar: SidebarModel) async {
        #if DEBUG
        // The demo disk: loaded, then every screen seeded to agree with it;
        // nothing follows the index or the disk.
        if model.launchArgs.demo {
            await model.launch()
            await DemoDisk.seed(sidebar)
            return
        }
        #endif
        // Suggestions and the rest follow every index from the first.
        sidebar.reclaim.start()
        sidebar.dupes.start()
        // Storage Health: the sidebar's count and forecast card follow it.
        sidebar.health.start()
        sidebar.growth.start()
        // Smart suggestions' passes, after each snapshot load or scan;
        // never over a fixture, in the UI audit, a smoke or perf launch.
        if RelevanceScheduler.allowed(model.launchArgs) { sidebar.relevance.start() }
        // Live updates from the next loaded index on; same gate.
        if LiveController.allowed(model.launchArgs) {
            await model.enableLive(.system())
            // Reads what the user decided and delivers; never asks.
            model.notifications.start()
        }
        await model.launch()
    }

    var body: some View {
        NavigationSplitView {
            SidebarView(model: sidebar)
                .navigationSplitViewColumnWidth(228)
        } detail: {
            ZStack {
                switch DetailContent.of(phase: model.phase, screen: sidebar.screen) {
                case .onboarding:
                    OnboardingView(model: model)
                case let .loading(screen):
                    // Never the plain sheet while the snapshot loads.
                    LaunchPlaceholder(screen: screen, windowWidth: width)
                        .transition(.opacity)
                case let .screen(screen):
                    detail(screen)
                        .transition(.opacity)
                }
            }
            // The placeholders fade out as the loaded screen fades in.
            .animation(Motion.Launch.animation, value: model.isLoadingSnapshot)
        }
        .frame(minWidth: 960, minHeight: 620)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .onChange(of: sidebar.selection) { _, item in model.settings.lastPlace = item.place }
        .onAppear { model.windowAppeared() }
        // The window closed: when Grain was last open.
        .onDisappear { model.recordLastOpened() }
        .background(HostWindowReader { [lifecycle] window in lifecycle?.attach(window) })
        .task {
            if let lifecycle { await lifecycle.boot() } else { await Self.boot(model, sidebar) }
            #if DEBUG
            if let report = model.launchArgs.uiAudit { await AuditSweep.run(app: model, report: report) }
            #endif
        }
    }

    /// A screen of the detail.
    @ViewBuilder private func detail(_ screen: DetailScreen) -> some View {
        switch screen {
        case .history:
            HistoryScreen(app: model, windowWidth: width)
        case .map:
            MapArea(model: model, windowWidth: width, freeUp: [SidebarItem.suggestions, .junk, .duplicates].map { item in
                FreeUpRow(title: item.title, symbol: item.symbol, value: sidebar.value(for: item)) {
                    sidebar.selection = item
                }
            })
        case .suggestions:
            SuggestionsScreen(reclaim: sidebar.reclaim, relevance: sidebar.relevance, windowWidth: width,
                              openHistory: { sidebar.selection = .history }) { node in
                // Clicking an item's name flies to it in the map.
                model.requestFly(to: node)
                sidebar.selection = .disk
            }
        case .duplicates:
            DuplicatesScreen(model: sidebar.dupes, windowWidth: width)
        case .junk:
            JunkScreen(reclaim: sidebar.reclaim, windowWidth: width)
        case .systemData:
            SystemDataScreen(reclaim: sidebar.reclaim, windowWidth: width, fly: { node in
                // Show in map flies to it.
                model.requestFly(to: node)
                sidebar.selection = .disk
            }, review: {
                // Move to Trash… opened the items' suggestion.
                sidebar.selection = .suggestions
            })
        case .macOS:
            MacOSScreen(reclaim: sidebar.reclaim, windowWidth: width) { sidebar.selection = .systemData }
        case .health:
            HealthScreen(app: model, model: sidebar.health, windowWidth: width)
        case .growth:
            GrowthScreen(app: model, model: sidebar.growth, health: sidebar.health, windowWidth: width)
        case .liveActivity:
            ActivityScreen(app: model, model: sidebar.activity, windowWidth: width)
        }
    }
}

/// The menu bar icon, which is always there: it gives the menu bar model
/// the scene's `openWindow`, so a notification's click can open the main
/// window before the popover has ever been shown.
private struct MenuBarLabel: View {
    let menu: MenuBarModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        MenuBarIcon(fill: menu.fill, amber: menu.amber)
            .onAppear { menu.openMain = { [openWindow] in openWindow(id: MainWindow.sceneID) } }
    }
}
