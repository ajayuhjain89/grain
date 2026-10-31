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

/// The map screen: the toolbar, the context line (the snapshot's age, the
/// partial-access banner) and the map. During the very first scan there is
/// no index to show yet (the scan animation is Task 29).
struct MapArea: View {
    let model: AppModel
    @State private var map: MapViewModel?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let map {
                ToolbarView(map: map, diskName: model.disk?.name ?? "Macintosh HD", progress: model.scanFraction)
            }
            VStack(alignment: .leading, spacing: 10) {
                TimelineView(.periodic(from: .now, by: 60)) { context in
                    if let line = model.snapshotAgeLine(now: context.date) {
                        SnapshotAgeLine(text: line) { Task { await model.scanTapped() } }
                    }
                }
                if model.showsPartialAccessBanner {
                    PartialAccessBanner()
                }
            }
            .padding(.horizontal, 30)
            if let map {
                MapView(map: map, capacity: model.disk?.capacity ?? 0)
            } else {
                Spacer(minLength: 0)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(Tokens.sheet)
        .task(id: model.indexVersion) { await loadMap() }
    }

    /// Make the map once an index is loaded, and start it over on every
    /// new one.
    private func loadMap() async {
        guard model.hasIndex, let engine = model.engine else { return }
        if let map {
            map.disk = model.disk
            await map.reload()
        } else {
            let made = MapViewModel(engine: engine, reduceMotion: Motion.reduceMotion)
            made.disk = model.disk
            map = made
        }
    }
}

/// The interactive map: drawn every frame while the animator moves, idle
/// otherwise; hover, click and VoiceOver go to the model.
struct MapView: View {
    let map: MapViewModel
    let capacity: UInt64

    var body: some View {
        GeometryReader { geo in
            TimelineView(.animation(paused: !map.animator.isAnimating)) { context in
                MapCanvas(blocks: map.renderBlocks(at: context.date.timeIntervalSinceReferenceDate))
            }
            .contentShape(Rectangle())
            .onContinuousHover(coordinateSpace: .local) { phase in
                switch phase {
                case let .active(p): map.hover(at: p)
                case .ended: map.endHover()
                }
            }
            .gesture(SpatialTapGesture().onEnded { tap in Task { await map.click(at: tap.location) } })
            .mapAccessibility(map.accessibilityElements(capacity: capacity)) { key in
                Task { await map.activate(key: key) }
            }
            .task(id: geo.size) {
                // Live resize sends every size: lay out once it pauses.
                if map.canvasSize != .zero { try? await Task.sleep(for: .milliseconds(80)) }
                guard !Task.isCancelled else { return }
                await map.setCanvasSize(geo.size)
            }
        }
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
