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
    }
}

/// The main window: the sidebar and the detail (filled by later tasks).
struct MainWindow: View {
    let model: AppModel
    @State private var sidebar: SidebarModel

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
                MapArea(model: model)
            }
        }
        .frame(minWidth: 960, minHeight: 620)
        .onAppear { model.windowAppeared() }
        .task { await model.launch() }
    }
}
