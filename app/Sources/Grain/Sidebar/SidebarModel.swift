import Foundation
import Observation
@preconcurrency import GrainFFI

/// The sidebar's rows. Only rows that work in milestone 2 exist; later ones
/// arrive with their milestone (design §30).
enum SidebarItem: CaseIterable, Hashable, Sendable {
    /// Storage › Macintosh HD: the map.
    case disk
    /// Over time › Cleanup history.
    case history

    /// Its name in Settings' "last place".
    var place: String {
        switch self {
        case .disk: "disk"
        case .history: "history"
        }
    }
}

/// What the sidebar shows, derived from the app model, plus its selection.
@MainActor
@Observable
final class SidebarModel {
    var selection: SidebarItem = .disk

    @ObservationIgnored let app: AppModel
    @ObservationIgnored private let now: () -> Date

    init(app: AppModel, now: @escaping () -> Date = Date.init) {
        self.app = app
        self.now = now
    }

    /// The disk card's title.
    var diskName: String {
        app.disk?.name ?? "Macintosh HD"
    }

    /// "Scanning · 42%" during a scan, "103 GB free of 994 GB" after one.
    var diskSubtitle: String {
        if case .scanning = app.phase {
            guard let fraction = app.scanFraction else { return "Scanning…" }
            return "Scanning · \(Int((fraction * 100).rounded()))%"
        }
        guard let disk = app.disk else { return "Not scanned yet" }
        let binary = app.settings.binary
        return "\(ByteFormat.string(disk.free, binary: binary)) free of \(ByteFormat.string(disk.capacity, binary: binary))"
    }

    /// The Rescan button's tooltip: "Rescan · 2.3M files, scanned 2 days ago".
    var rescanHelp: String {
        if case .scanning = app.phase { return "Scanning…" }
        guard let disk = app.disk, let lastScanned = app.lastScanned else { return "Scan" }
        let age = ScanAge.ago(seconds: now().timeIntervalSince(lastScanned))
        return "Rescan · \(Self.fileCount(disk.files)) files, scanned \(age)"
    }

    /// The capacity bar: each category's bytes as a share of capacity,
    /// largest first, empty categories left out. During a scan it fills by
    /// category with the bytes read so far, in the last index's order when
    /// there is one, so segments grow in place instead of trading places.
    var barSegments: [(GrainCategory, Double)] {
        let bytes: [UInt64]
        let capacity: UInt64
        var order: [UInt64]?
        if case .scanning = app.phase {
            guard let progress = app.progress, let estimate = app.scanEstimate else { return [] }
            (bytes, capacity) = (progress.categoryBytes, estimate.capacity)
            order = app.disk?.categoryBytes
        } else {
            guard let disk = app.disk else { return [] }
            (bytes, capacity) = (disk.categoryBytes, disk.capacity)
        }
        guard capacity > 0 else { return [] }
        func rank(_ i: Int, _ b: UInt64) -> UInt64 {
            guard let order, i < order.count, order[i] > 0 else { return b }
            return order[i]
        }
        return bytes.enumerated()
            .compactMap { i, b -> (GrainCategory, UInt64, UInt64)? in
                guard b > 0, let c = GrainCategory(rawValue: UInt8(i + 1)) else { return nil }
                return (c, b, rank(i, b))
            }
            .sorted { $0.2 != $1.2 ? $0.2 > $1.2 : $0.0.rawValue < $1.0.rawValue }
            .map { ($0.0, Double($0.1) / Double(capacity)) }
    }

    /// Whether Rescan can start a scan now.
    var canRescan: Bool {
        if case .scanning = app.phase { return false }
        return app.phase != .launching
    }

    func rescan() {
        Task { await app.scanTapped() }
    }

    /// A file count as the mockup's `fnum`: "999", "48K", "2.3M".
    nonisolated static func fileCount(_ n: UInt64) -> String {
        switch n {
        case 1_000_000...: String(format: "%.1fM", Double(n) / 1e6)
        case 1_000...: "\(Int((Double(n) / 1e3).rounded()))K"
        default: "\(n)"
        }
    }
}
