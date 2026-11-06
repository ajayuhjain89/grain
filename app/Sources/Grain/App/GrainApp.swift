import SwiftUI

@main
struct GrainApp: App {
    @State private var model = AppModel()

    var body: some Scene {
        WindowGroup {
            MainWindow(model: model)
        }
        .defaultSize(width: 1280, height: 800)
        .windowStyle(.hiddenTitleBar)
        .commands { AppCommands(router: model.commands) }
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
        _sidebar = State(initialValue: SidebarModel(app: model))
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
                if sidebar.selection == .history {
                    HistoryScreen(app: model, windowWidth: width)
                } else {
                    MapArea(model: model, windowWidth: width)
                }
            }
        }
        .frame(minWidth: 960, minHeight: 620)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .onAppear { model.windowAppeared() }
        .task { await model.launch() }
    }
}
