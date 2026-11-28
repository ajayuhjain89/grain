import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import GrainFFI
@testable import Grain

/// Product screenshots of the demo disk (`DemoDisk`), drawn offscreen like
/// `WindowRenderTests`, light and dark, each framed as a macOS window
/// (rounded corners, traffic lights, a soft shadow on transparency) or, for
/// the menu bar, as its popover.
///
/// Off unless `GRAIN_SCREENSHOTS` names the folder to write to:
///
///     GRAIN_SCREENSHOTS=$PWD/docs/images scripts/swift-test.sh --package-path app --filter ScreenshotTests
///
/// The demo engine has its own temp data dir; nothing here reads the real
/// disk or history.
@Suite(.serialized, .enabled(if: ScreenshotOut.dir != nil))
struct ScreenshotTests {

    static let window = CGSize(width: 1280, height: 800)

    enum Shot: String, CaseIterable {
        case diskMap = "disk-map", inspector, suggestions, junk = "junk-files", duplicates
        case systemData = "system-data", health = "storage-health", growth, activity = "live-activity"
        case menuBar = "menu-bar"
    }

    @Test @MainActor func writeProductScreenshots() async throws {
        let out = try #require(ScreenshotOut.dir)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let only = ProcessInfo.processInfo.environment["GRAIN_SCREENSHOTS_ONLY"]
        let data = TestDirs.temp()
        defer { TestDirs.remove(data) }
        let app = AppModel(launchArgs: DemoDisk.launchArgs(dataDir: data), settings: .scratch())
        await app.launch()
        #expect(app.phase == .ready)
        let disk = try #require(app.disk)
        // The demo disk, as the engine built it.
        #expect(disk.capacity / 1_000_000_000 == 494)
        #expect((70...75).contains(disk.free / 1_000_000_000))
        // No one-time notification offer over the screens.
        app.settings.notificationCardShown = true
        let sidebar = SidebarModel(app: app)
        await DemoDisk.seed(sidebar)
        let menu = MenuBarModel(app: app, sidebar: sidebar)
        DemoDisk.seed(menu: menu, disk: disk)
        // Every screen's numbers agree.
        #expect(sidebar.value(for: .systemData) == ByteFormat.string(disk.systemData, binary: false))
        #expect(sidebar.value(for: .macOS) == ByteFormat.string(disk.macos, binary: false))

        for shot in Shot.allCases where only.map({ shot.rawValue.contains($0) }) ?? true {
            for theme in [ThemeID.light, .dark] {
                let rep = try await render(shot, app: app, sidebar: sidebar, menu: menu, theme: theme)
                let framed = shot == .menuBar ? Frame.popover(rep, theme: theme) : Frame.window(rep, theme: theme)
                let url = out.appending(path: "\(shot.rawValue)-\(theme == .light ? "light" : "dark").png")
                try framed.write(to: url)
            }
        }
    }

    // MARK: - the screens

    @MainActor private func render(_ shot: Shot, app: AppModel, sidebar: SidebarModel, menu: MenuBarModel,
                                   theme: ThemeID) async throws -> NSBitmapImageRep {
        let width = Self.window.width
        AuditHooks.shared.reset()
        let view: AnyView
        switch shot {
        case .diskMap, .inspector:
            sidebar.selection = .disk
            let freeUp = [SidebarItem.suggestions, .junk, .duplicates].map { item in
                FreeUpRow(title: item.title, symbol: item.symbol, value: sidebar.value(for: item)) {}
            }
            view = AnyView(ShotWindow(sidebar: sidebar) { MapArea(model: app, windowWidth: width, freeUp: freeUp) })
        case .suggestions:
            sidebar.selection = .suggestions
            view = AnyView(ShotWindow(sidebar: sidebar) {
                SuggestionsScreen(reclaim: sidebar.reclaim, relevance: sidebar.relevance, windowWidth: width)
            })
        case .junk:
            sidebar.selection = .junk
            view = AnyView(ShotWindow(sidebar: sidebar) { JunkScreen(reclaim: sidebar.reclaim, windowWidth: width) })
        case .duplicates:
            sidebar.selection = .duplicates
            view = AnyView(ShotWindow(sidebar: sidebar) { DuplicatesScreen(model: sidebar.dupes, windowWidth: width) })
        case .systemData:
            sidebar.selection = .systemData
            view = AnyView(ShotWindow(sidebar: sidebar) {
                SystemDataScreen(reclaim: sidebar.reclaim, windowWidth: width)
            })
        case .health:
            sidebar.selection = .health
            view = AnyView(ShotWindow(sidebar: sidebar) {
                HealthScreen(app: app, model: sidebar.health, windowWidth: width)
            })
        case .growth:
            sidebar.selection = .growth
            view = AnyView(ShotWindow(sidebar: sidebar) {
                GrowthScreen(app: app, model: sidebar.growth, health: sidebar.health, windowWidth: width)
            })
        case .activity:
            sidebar.selection = .liveActivity
            view = AnyView(ShotWindow(sidebar: sidebar) {
                ActivityScreen(app: app, model: sidebar.activity, windowWidth: width, refreshes: false)
            })
        case .menuBar:
            let popover = MenuBarContent(model: menu, refreshes: false)
                .frame(width: MenuBarContent.width)
                .fixedSize(horizontal: false, vertical: true)
                .background(Tokens.pop)
            let fit = NSHostingView(rootView: popover).fittingSize
            let host = OffscreenHost(AnyView(popover), size: CGSize(width: MenuBarContent.width, height: fit.height))
            defer { host.close() }
            host.setAppearance(theme)
            await host.settle(.milliseconds(300))
            return snapshot2x(host.host)
        }
        let host = OffscreenHost(view, size: Self.window)
        defer { host.close() }
        host.setAppearance(theme)
        await host.settle(.milliseconds(300))
        if shot == .diskMap || shot == .inspector {
            let map = try await mapReady(host)
            if shot == .inspector {
                // Projects, with the Website folder locked in the inspector.
                let projects = try #require(map.blocks.first { $0.category == GrainCategory.projects.rawValue })
                await map.zoom(into: projects)
                await host.settle()
                for _ in 0..<100 where map.animator.isAnimating { await host.settle() }
                let site = try #require(map.blocks.first { $0.name == "Website" }, "\(map.blocks.map(\.name))")
                AuditHooks.shared.inspector?.lock(site)
                await AuditHooks.shared.inspector?.idle()
            }
            for _ in 0..<100 where map.animator.isAnimating { await host.settle() }
            MapCanvas.lastFrame = nil
        }
        // Theme switches redraw: settle twice so the map's frame is in it.
        await host.settle(.milliseconds(400))
        host.setAppearance(theme)
        await host.settle(.milliseconds(400))
        return snapshot2x(host.host)
    }

    struct NoMap: Error {}

    @MainActor private func mapReady<V: View>(_ host: OffscreenHost<V>) async throws -> MapViewModel {
        for _ in 0..<300 {
            if let map = AuditHooks.shared.map, map.hasLayout, map.canvasSize != .zero,
               AuditHooks.shared.inspector != nil {
                return map
            }
            await host.settle()
        }
        throw NoMap()
    }

    /// The view drawn at 2× whatever the screen's scale.
    @MainActor private func snapshot2x(_ view: NSView) -> NSBitmapImageRep {
        RenderLock.run { () -> NSBitmapImageRep in
            view.layoutSubtreeIfNeeded()
            view.displayIfNeeded()
            let size = view.bounds.size
            let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width * 2),
                                       pixelsHigh: Int(size.height * 2), bitsPerSample: 8, samplesPerPixel: 4,
                                       hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                                       bytesPerRow: 0, bitsPerPixel: 0)!
            rep.size = size
            view.cacheDisplay(in: view.bounds, to: rep)
            return rep
        }
    }
}

/// Where the screenshots go: `GRAIN_SCREENSHOTS`, else nowhere (the suite
/// is off).
enum ScreenshotOut {
    static var dir: URL? {
        ProcessInfo.processInfo.environment["GRAIN_SCREENSHOTS"].flatMap {
            $0.isEmpty ? nil : URL(filePath: $0, directoryHint: .isDirectory)
        }
    }
}

/// The main window as `MainWindow` lays it out, with room for the traffic
/// lights above the sidebar and the sidebar's material tint.
private struct ShotWindow<Detail: View>: View {
    let sidebar: SidebarModel
    @ViewBuilder let detail: () -> Detail
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        HStack(spacing: 0) {
            SidebarView(model: sidebar)
                .frame(width: 228)
                .frame(maxHeight: .infinity)
                .background(scheme == .dark ? Color(red: 0.165, green: 0.161, blue: 0.157)
                    : Color(red: 0.925, green: 0.922, blue: 0.918))
            Rectangle().fill(Tokens.line).frame(width: 0.5)
            detail()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Tokens.sheet)
        }
    }
}

/// Window and popover frames drawn around a 2× snapshot with CoreGraphics.
private enum Frame {
    struct NoContext: Error {}

    /// A window: 12 pt corners, the three traffic lights, a hairline edge
    /// and a soft shadow on a transparent margin.
    static func window(_ rep: NSBitmapImageRep, theme: ThemeID) -> PNG {
        draw(rep, theme: theme, radius: 12, margin: CGSize(width: 56, height: 56), shadowY: 18, blur: 44,
             alpha: theme == .dark ? 0.55 : 0.32) { ctx, rect in
            // Traffic lights: 12 pt, centres 20 pt apart, 20 pt in.
            let colours: [(fill: NSColor, edge: NSColor)] = [
                (NSColor(red: 1.00, green: 0.373, blue: 0.341, alpha: 1), NSColor(red: 0.886, green: 0.271, blue: 0.239, alpha: 1)),
                (NSColor(red: 0.996, green: 0.737, blue: 0.180, alpha: 1), NSColor(red: 0.875, green: 0.616, blue: 0.094, alpha: 1)),
                (NSColor(red: 0.157, green: 0.784, blue: 0.251, alpha: 1), NSColor(red: 0.114, green: 0.659, blue: 0.180, alpha: 1)),
            ]
            for (i, c) in colours.enumerated() {
                let centre = CGPoint(x: rect.minX + 20 + CGFloat(i) * 20, y: rect.maxY - 20)
                let dot = CGRect(x: centre.x - 6, y: centre.y - 6, width: 12, height: 12)
                ctx.setFillColor(c.fill.cgColor)
                ctx.fillEllipse(in: dot)
                ctx.setStrokeColor(c.edge.withAlphaComponent(0.6).cgColor)
                ctx.setLineWidth(0.5)
                ctx.strokeEllipse(in: dot.insetBy(dx: 0.25, dy: 0.25))
            }
        }
    }

    /// The menu bar popover: 10 pt corners and a lighter shadow.
    static func popover(_ rep: NSBitmapImageRep, theme: ThemeID) -> PNG {
        draw(rep, theme: theme, radius: 10, margin: CGSize(width: 36, height: 36), shadowY: 10, blur: 28,
             alpha: theme == .dark ? 0.5 : 0.26) { _, _ in }
    }

    private static func draw(_ rep: NSBitmapImageRep, theme: ThemeID, radius: CGFloat, margin: CGSize,
                             shadowY: CGFloat, blur: CGFloat, alpha: CGFloat,
                             extra: (CGContext, CGRect) -> Void) -> PNG {
        let scale: CGFloat = 2
        let content = rep.size
        let size = CGSize(width: content.width + margin.width * 2, height: content.height + margin.height * 2)
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        let ctx = CGContext(data: nil, width: Int(size.width * scale), height: Int(size.height * scale),
                            bitsPerComponent: 8, bytesPerRow: 0, space: space,
                            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        ctx.scaleBy(x: scale, y: scale)
        // Shadow sits a little below the window, as macOS draws it.
        let rect = CGRect(x: margin.width, y: margin.height + shadowY / 3, width: content.width,
                          height: content.height)
        let path = CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -shadowY), blur: blur,
                      color: NSColor.black.withAlphaComponent(alpha).cgColor)
        ctx.addPath(path)
        ctx.setFillColor(NSColor.black.cgColor)
        ctx.fillPath()
        ctx.restoreGState()
        ctx.saveGState()
        ctx.addPath(path)
        ctx.clip()
        if let image = rep.cgImage { ctx.draw(image, in: rect) }
        extra(ctx, rect)
        ctx.restoreGState()
        // The hairline edge: dark on light, light on dark.
        ctx.addPath(CGPath(roundedRect: rect.insetBy(dx: 0.25, dy: 0.25), cornerWidth: radius, cornerHeight: radius,
                           transform: nil))
        ctx.setStrokeColor((theme == .dark ? NSColor.white.withAlphaComponent(0.16)
            : NSColor.black.withAlphaComponent(0.14)).cgColor)
        ctx.setLineWidth(0.5)
        ctx.strokePath()
        return PNG(image: ctx.makeImage()!)
    }

    struct PNG {
        let image: CGImage

        func write(to url: URL) throws {
            let rep = NSBitmapImageRep(cgImage: image)
            guard let data = rep.representation(using: .png, properties: [:]) else { throw NoContext() }
            try data.write(to: url)
        }
    }
}
