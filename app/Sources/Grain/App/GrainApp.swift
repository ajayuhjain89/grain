import SwiftUI

@main
struct GrainApp: App {
    @State private var model = AppModel()
    /// Applies Settings › Appearance › Theme to the app.
    @State private var appearance = AppearanceStore()

    var body: some Scene {
        WindowGroup {
            MainWindow(model: model)
                // The theme applies at once, everywhere (`NSApp.appearance`);
                // views that resolve colours by theme follow `colorScheme`.
                .onChange(of: model.settings.theme, initial: true) { _, theme in appearance.theme = theme }
                .onChange(of: model.settings.animations, initial: true) { _, a in Motion.preference = a }
        }
        .defaultSize(width: 1280, height: 800)
        .windowStyle(.hiddenTitleBar)
        .commands { AppCommands(router: model.commands) }

        Settings {
            SettingsView(settings: model.settings, toasts: model.toasts, app: model)
        }
    }
}

/// The main window: the sidebar and the detail (filled by later tasks).
struct MainWindow: View {
    let model: AppModel
    @State private var sidebar: SidebarModel
    /// The window's width: the inspector's breakpoints (design §3).
    @State private var width: CGFloat = 1280

    init(model: AppModel) {
        self.model = model
        let sidebar = SidebarModel(app: model)
        if model.settings.openAt == .lastPlace, let place = SidebarItem(place: model.settings.lastPlace) {
            sidebar.selection = place
        }
        _sidebar = State(initialValue: sidebar)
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
        .task {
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
            if LiveController.allowed(model.launchArgs) { await model.enableLive(.system()) }
            await model.launch()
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
