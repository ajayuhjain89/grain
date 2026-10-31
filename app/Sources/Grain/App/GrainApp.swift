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

/// Where the map goes (Task 27 onward): for now the partial-access banner
/// and the snapshot's age above an empty canvas.
struct MapArea: View {
    let model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            TimelineView(.periodic(from: .now, by: 60)) { context in
                if let line = model.snapshotAgeLine(now: context.date) {
                    SnapshotAgeLine(text: line) { Task { await model.scanTapped() } }
                }
            }
            if model.showsPartialAccessBanner {
                PartialAccessBanner()
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 30)
        .padding(.top, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Tokens.sheet)
    }
}

/// "Last scanned 2 days ago · Rescan", in the context bar (12 pt `ink3`).
struct SnapshotAgeLine: View {
    let text: String
    let rescan: () -> Void

    var body: some View {
        HStack(spacing: 6) {
            Text(text)
                .foregroundStyle(Tokens.ink3)
            Button("Rescan", action: rescan)
                .buttonStyle(.link)
        }
        .font(.system(size: 12))
    }
}
