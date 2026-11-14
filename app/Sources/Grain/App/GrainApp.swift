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
            switch model.phase {
            case .launching:
                Tokens.sheet
            case .onboarding:
                OnboardingView(model: model)
            case .scanning, .ready:
                switch sidebar.screen {
                case .history:
                    HistoryScreen(app: model, windowWidth: width)
                case .map:
                    MapArea(model: model, windowWidth: width)
                case .suggestions:
                    SuggestionsScreen(reclaim: sidebar.reclaim, relevance: sidebar.relevance, windowWidth: width) { node in
                        // Clicking an item's name flies to it in the map.
                        model.requestFly(to: node)
                        sidebar.selection = .disk
                    }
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
                }
            }
        }
        .frame(minWidth: 960, minHeight: 620)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .onChange(of: sidebar.selection) { _, item in model.settings.lastPlace = item.place }
        .onAppear { model.windowAppeared() }
        .task {
            // Suggestions and the rest follow every index from the first.
            sidebar.reclaim.start()
            // Smart suggestions' passes, after each snapshot load or scan;
            // never over a fixture, in the UI audit, a smoke or perf launch.
            if RelevanceScheduler.allowed(model.launchArgs) { sidebar.relevance.start() }
            await model.launch()
            #if DEBUG
            if let report = model.launchArgs.uiAudit { await AuditSweep.run(app: model, report: report) }
            #endif
        }
    }
}
