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

    var body: some View {
        NavigationSplitView {
            List {}
                .navigationSplitViewColumnWidth(228)
        } detail: {
            Color.clear
        }
        .frame(minWidth: 960, minHeight: 620)
        .onAppear { model.windowAppeared() }
    }
}
