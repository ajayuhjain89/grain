import Foundation
import Observation
@preconcurrency import GrainFFI

/// The live scan, "settling grains" (design §9.1, §27): how far each
/// category is, its count-up and settle, the live map's layout and the scan
/// inspector's ring and rows.
///
/// A timer ticks every 150 ms (`start()`): each tick lays the map out again
/// for the bytes read so far (`Engine.liveLayout`), animates to it with
/// `move`, and starts each number counting up to its latest value.
@MainActor
@Observable
final class ScanAnimationModel {
    /// How often the live map is laid out again and the numbers retarget.
    static let tickInterval: Duration = .milliseconds(150)
    /// The info toast for a click on the first scan's map (blocks aren't
    /// zoomable until the index exists; zooming into a partial index is
    /// milestone 4).
    static let notYetOpenable = "Grain can open this when the scan finishes"

    /// The last snapshot's bytes per category (17 entries), or `nil` on the
    /// first scan.
    let expected: [UInt64]?
    /// The disk's capacity: the ring's whole and the live map's.
    let capacity: UInt64
    @ObservationIgnored let engine: (any EngineAPI)?
    /// The settle, the count-ups and the scan line are off; numbers jump.
    @ObservationIgnored var reduceMotion: Bool
    /// Shows an info toast.
    @ObservationIgnored var onInfo: ((String) -> Void)?
    /// Moves the live map between layouts.
    let animator = MapAnimator()

    /// The latest progress.
    private(set) var latest: ScanProgressInfo?
    /// The scan has finished: every fraction is 1.
    private(set) var finished = false
    /// Categories that have settled (each once).
    private(set) var settled: Set<GrainCategory> = []
    /// When each category settled.
    @ObservationIgnored private(set) var settledAt: [GrainCategory: TimeInterval] = [:]
    /// The live map's blocks, in Rust's order (layout coordinates).
    private(set) var blocks: [MapBlock] = []
    /// The whole canvas, margins included.
    private(set) var canvasSize: CGSize = .zero
    /// The block under the pointer.
    private(set) var hoveredKey: UInt64?

    /// The final totals, from the finished scan's disk.
    private var finalBytes: [UInt64]?
    @ObservationIgnored private var countUps = [CountUp](repeating: CountUp(), count: GrainCategory.allCases.count)
    @ObservationIgnored private var hitGrid = HitGrid(rects: [])
    @ObservationIgnored private var rects: [CGRect] = []
    @ObservationIgnored private var grown = false
    @ObservationIgnored private var laying = false
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private let sleeper: any Sleeper
    /// Where the live layout's timings go (`-GrainPerfReport`).
    @ObservationIgnored private let signposts: Signposts

    /// A number moving linearly from `from` to `to` over one tick.
    private struct CountUp {
        var from: Double = 0
        var to: Double = 0
        var start: TimeInterval = 0
    }

    init(expected: [UInt64]?, capacity: UInt64, engine: (any EngineAPI)? = nil, reduceMotion: Bool = false,
         sleeper: any Sleeper = TaskSleeper(), signposts: Signposts = .shared) {
        self.expected = expected
        self.sleeper = sleeper
        self.signposts = signposts
        self.capacity = capacity
        self.engine = engine
        self.reduceMotion = reduceMotion
        animator.decorate = { [weak self] b in
            self?.decorate(b) ?? RenderBlock(b, paint: .hatched, total: 0, parent: nil, purgeable: nil,
                                             binary: false)
        }
    }

    /// The first scan: the map is the live layout (a rescan shows the last
    /// index meanwhile).
    var showsLiveMap: Bool { expected == nil }

    // MARK: - progress

    /// The scan read more: keep it, and settle the categories that reached
    /// 0.99 for the first time.
    func apply(_ p: ScanProgressInfo, at now: TimeInterval = MapAnimator.now()) {
        latest = p
        for c in GrainCategory.allCases where isPresent(c) && fraction(of: c) >= 0.99 {
            settle(c, at: now)
        }
    }

    /// The scan finished: everything is read (`final`: the finished disk's
    /// category bytes). Settles every category that hasn't yet and stops
    /// the timer.
    func finish(final: [UInt64]? = nil, at now: TimeInterval = MapAnimator.now()) {
        guard !finished else { return }
        stop()
        if let final, final.count >= GrainCategory.allCases.count { finalBytes = final }
        finished = true
        for c in GrainCategory.allCases where isPresent(c) {
            settle(c, at: now)
        }
        retarget(at: now)
    }

    /// Tick every 150 ms until the scan finishes or `stop()`.
    func start() {
        timer?.cancel()
        let sleeper = sleeper
        timer = Task { [weak self] in
            while !Task.isCancelled {
                guard let self, !self.finished else { return }
                await self.tick()
                try? await sleeper.sleep(for: Self.tickInterval)
            }
        }
    }

    /// The running timer, for tests to wait on after `finish()`/`stop()`.
    var timerTask: Task<Void, Never>? { timer }

    /// Stop ticking (the scan failed or finished).
    func stop() {
        timer?.cancel()
        timer = nil
    }

    /// One tick: the numbers count up from what they show now to the latest
    /// values, and the live map is laid out again and animated to.
    func tick(at now: TimeInterval = MapAnimator.now()) async {
        retarget(at: now)
        await relayout(at: now)
    }

    /// How far category `c` is, 0…0.99 while scanning, 1 once finished:
    /// against the last snapshot when there is one, otherwise the share of
    /// top-level folders read.
    func fraction(of c: GrainCategory) -> Double {
        if finished { return 1 }
        if let expected {
            let e = Self.at(expected, c), live = liveBytes(c)
            guard e > 0 else { return live > 0 ? 0.99 : 0 }
            return min(Double(live) / Double(e), 0.99)
        }
        guard let p = latest, p.topLevelTotal > 0 else { return 0 }
        return min(Double(p.topLevelDone) / Double(p.topLevelTotal), 0.99)
    }

    /// The bytes read of `c` so far (the final total once finished).
    func liveBytes(_ c: GrainCategory) -> UInt64 {
        if let finalBytes { return Self.at(finalBytes, c) }
        return latest.map { Self.at($0.categoryBytes, c) } ?? 0
    }

    /// Whether anything has been read.
    var hasBytes: Bool {
        GrainCategory.allCases.contains { liveBytes($0) > 0 }
    }

    /// `c`'s number as shown at `t`: counting up over each tick toward the
    /// latest value; the latest at once under Reduce Motion.
    func displayedBytes(_ c: GrainCategory, at t: TimeInterval) -> UInt64 {
        if reduceMotion { return liveBytes(c) }
        return UInt64(max(0, shown(c, at: t)).rounded())
    }

    /// Every category's shown bytes at `t`.
    func bytesRead(at t: TimeInterval) -> UInt64 {
        GrainCategory.allCases.reduce(UInt64(0)) { $0 &+ displayedBytes($1, at: t) }
    }

    /// The settle's scale for `c` at `t`: 1, up to 1.02 at 40 % of 0.5 s
    /// after it settled, then back to 1. Always 1 under Reduce Motion.
    func settleScale(_ c: GrainCategory, at t: TimeInterval) -> CGFloat {
        guard !reduceMotion, let start = settledAt[c] else { return 1 }
        let d = Motion.Scan.settleDuration, peak = Motion.Scan.settlePeak * d
        let dt = t - start
        guard dt > 0, dt < d else { return 1 }
        func ease(_ p: Double) -> Double { p * p * (3 - 2 * p) }
        let k = dt <= peak ? ease(dt / peak) : 1 - ease((dt - peak) / (d - peak))
        return 1 + (Motion.Scan.settleScale - 1) * k
    }

    // MARK: - the map

    /// The canvas changed size: lay the live map out again.
    func setCanvasSize(_ size: CGSize) async {
        guard size.width > 0, size.height > 0, size != canvasSize else { return }
        canvasSize = size
        animator.canvas = CGRect(origin: MapGeometry.origin, size: MapGeometry.layoutSize(canvas: size))
        await relayout(at: MapAnimator.now())
    }

    /// What to draw at `t`: the animator's frame with the numbers counting
    /// up, the scan line on blocks still being read, and the settle.
    func renderBlocks(at t: TimeInterval) -> [RenderBlock] {
        var frame = animator.frame(at: t)
        let read = bytesRead(at: t)
        for i in frame.indices {
            let key = frame[i].key
            if key == Self.unscannedKey {
                frame[i].sizeText = ByteFormat.string(capacity.saturatingSubtract(read))
                continue
            }
            guard let c = Self.category(key: key) else { continue }
            frame[i].sizeText = ByteFormat.string(displayedBytes(c, at: t))
            let reading = !settled.contains(c)
            frame[i].scanning = reading
            frame[i].scanLine = reading && !reduceMotion ? fraction(of: c) : nil
            frame[i].scale *= settleScale(c, at: t)
            frame[i].hovered = key == hoveredKey && frame[i].showsLabel
        }
        return frame
    }

    /// The pointer moved over the live map.
    func hover(at p: CGPoint) {
        let key = hitGrid.block(at: p).map { blocks[$0] }.flatMap { $0.kind.opens ? $0.key : nil }
        if key != hoveredKey { hoveredKey = key }
    }

    func endHover() {
        if hoveredKey != nil { hoveredKey = nil }
    }

    /// A click on the live map: categories can't open yet, so say when
    /// they can (the unread strip says nothing).
    func click(at p: CGPoint) {
        guard let i = hitGrid.block(at: p), blocks[i].kind.opens else { return }
        onInfo?(Self.notYetOpenable)
    }

    /// One accessibility element per live block.
    func accessibilityElements() -> [MapAccessibility.Element] {
        zip(blocks, rects).map { b, r in
            MapAccessibility.Element(key: b.key, rect: r,
                                     label: MapAccessibility.label(name: b.name, bytes: b.bytes, kind: b.kind,
                                                                   capacity: capacity, binary: false),
                                     isButton: b.kind.opens)
        }
    }

    // MARK: - the inspector

    /// The ring: one arc per category, sized by its share of the disk (the
    /// snapshot's bytes on a rescan, filled to the category's fraction; on
    /// the first scan the bytes read, drawn in full since they are what was
    /// read).
    var ringArcs: [ScanRing.Arc] {
        let shares = GrainCategory.allCases.map { ($0, basis($0)) }
        if expected == nil {
            return ScanRing.arcs(shares: shares, capacity: capacity) { _ in 1 }
        }
        return ScanRing.arcs(shares: shares, capacity: capacity) { fraction(of: $0) }
    }

    /// The categories list, largest first (by the snapshot on a rescan).
    /// A settled row shows its final size. Until then a rescan shows each
    /// category's share of its snapshot size, "{pct}%"; the first scan has
    /// no per-category whole (its fraction is the disk's top-level
    /// progress, the same for every row), so it shows the bytes read so
    /// far, counting up.
    func categoryRows(at t: TimeInterval) -> [ScanCategoryRow] {
        presentCategories.map { c in
            let started = finished || liveBytes(c) > 0
            let done = settled.contains(c)
            let value = done || (started && expected == nil) ? ByteFormat.string(displayedBytes(c, at: t))
                : started ? "\(Int((fraction(of: c) * 100).rounded()))%" : "—"
            return ScanCategoryRow(category: c, started: started, settled: done, value: value)
        }
    }

    /// "1,204,332 files · 4 of 12 categories".
    var countsLine: String {
        let rows = presentCategories
        let done = rows.filter { settled.contains($0) }.count
        let files = Int(clamping: latest?.files ?? 0).formatted()
        return "\(files) files · \(done) of \(rows.count) categories"
    }

    /// The folder read last, as Finder shows it.
    var currentPath: String { latest?.current ?? "" }

    /// Files read so far.
    var files: UInt64 { latest?.files ?? 0 }

    // MARK: - private

    /// The live map's Unscanned strip (Rust's `UNSCANNED_VIEW`).
    static let unscannedKey: UInt64 = 2
    /// A Type-root category block's key is 1000 + its discriminant.
    private static let categoryKey: UInt64 = 1000

    static func category(key: UInt64) -> GrainCategory? {
        guard key > categoryKey, key - categoryKey <= UInt64(GrainCategory.allCases.count) else { return nil }
        return GrainCategory(rawValue: UInt8(key - categoryKey))
    }

    private static func at(_ bytes: [UInt64], _ c: GrainCategory) -> UInt64 {
        let i = Int(c.rawValue) - 1
        return i < bytes.count ? bytes[i] : 0
    }

    /// What a category's share is measured by: the snapshot's bytes on a
    /// rescan (plus any category it didn't have), the bytes read otherwise.
    private func basis(_ c: GrainCategory) -> UInt64 {
        if let expected {
            let e = Self.at(expected, c)
            return e > 0 ? e : liveBytes(c)
        }
        return liveBytes(c)
    }

    private func isPresent(_ c: GrainCategory) -> Bool { basis(c) > 0 }

    /// Categories with bytes, largest first.
    private var presentCategories: [GrainCategory] {
        GrainCategory.allCases.filter(isPresent).sorted {
            let a = basis($0), b = basis($1)
            return a != b ? a > b : $0.rawValue < $1.rawValue
        }
    }

    private func settle(_ c: GrainCategory, at now: TimeInterval) {
        guard !settled.contains(c) else { return }
        settled.insert(c)
        settledAt[c] = now
    }

    private func shown(_ c: GrainCategory, at t: TimeInterval) -> Double {
        let u = countUps[Int(c.rawValue) - 1]
        let d = Motion.Scan.tick
        if t >= u.start + d { return u.to }
        if t <= u.start { return u.from }
        return u.from + (u.to - u.from) * (t - u.start) / d
    }

    /// Every number starts counting from what it shows at `now` to its
    /// latest value.
    private func retarget(at now: TimeInterval) {
        for c in GrainCategory.allCases {
            countUps[Int(c.rawValue) - 1] = CountUp(from: shown(c, at: now), to: Double(liveBytes(c)), start: now)
        }
    }

    /// Lay the live map out for the bytes read so far. Nothing before the
    /// first bytes (the view shows the empty outline); the first layout
    /// grows out of the outline, the next ones move.
    private func relayout(at now: TimeInterval) async {
        guard hasBytes, canvasSize != .zero, let engine, !laying else { return }
        laying = true
        defer { laying = false }
        let size = MapGeometry.layoutSize(canvas: canvasSize)
        let bytes = GrainCategory.allCases.map(liveBytes)
        do {
            // The scan's re-layout (spec §5's "re-layout during scan").
            let token = signposts.begin(.relayout)
            let new = try await engine.liveLayout(categoryBytes: bytes, capacity: capacity,
                                                  w: Float(size.width.rounded()), h: Float(size.height.rounded()))
            signposts.end(token)
            blocks = new
            rects = new.map { b in
                CGRect(x: MapGeometry.origin.x + CGFloat(b.x), y: MapGeometry.origin.y + CGFloat(b.y),
                       width: CGFloat(b.w), height: CGFloat(b.h))
            }
            hitGrid = HitGrid(rects: rects)
            if let key = hoveredKey, !new.contains(where: { $0.key == key }) { hoveredKey = nil }
            let style: MapAnimator.Transition = reduceMotion ? (grown ? .cut : .crossfade)
                : grown ? .move : .grow(from: animator.canvas)
            grown = true
            animator.target(new, style: style, at: now)
        } catch {
            FileHandle.standardError.write(Data("Grain: couldn't lay out the live map: \(error)\n".utf8))
        }
    }

    /// A live block's look: its category's tone, Unscanned hatched.
    private func decorate(_ b: MapBlock) -> RenderBlock {
        let paint: BlockPaint = b.kind.opens ? .category(GrainCategory(rawValue: b.category), tone: Int(b.tone))
            : .hatched
        return RenderBlock(b, paint: paint, total: max(capacity, 1), parent: nil, purgeable: nil, binary: false)
    }
}

/// One row of the scan inspector's "Categories" list.
struct ScanCategoryRow: Equatable, Identifiable {
    var category: GrainCategory
    /// Something of it has been read (rows not started show at 45 %).
    var started: Bool
    var settled: Bool
    /// The final size once settled, else "{pct}%", or "—" before it starts.
    var value: String

    var id: GrainCategory { category }
}

/// The scan inspector's ring (mockup `scanInsp`): 200 pt, radius 82,
/// stroke 10, one arc per category starting at the top, 1.5 pt apart.
enum ScanRing {
    static let size: CGFloat = 200
    static let radius: CGFloat = 82
    static let lineWidth: CGFloat = 10
    /// The gap after each arc, in points along the circle.
    static let gap: CGFloat = 1.5
    static var circumference: Double { 2 * .pi * Double(radius) }

    /// One arc, in fractions of the circle measured clockwise from the top.
    struct Arc: Equatable, Identifiable {
        var category: GrainCategory
        var start: Double
        /// Its share of the disk, less the gap.
        var length: Double
        /// How much of `length` is filled.
        var filled: Double

        var id: GrainCategory { category }
    }

    /// Arcs for `shares` of `capacity`, largest first, each filled to
    /// `fraction` of it; empty categories are left out.
    static func arcs(shares: [(GrainCategory, UInt64)], capacity: UInt64,
                     fraction: (GrainCategory) -> Double) -> [Arc] {
        guard capacity > 0 else { return [] }
        let gap = Double(Self.gap) / circumference
        var start = 0.0
        var out: [Arc] = []
        for (c, bytes) in shares.filter({ $0.1 > 0 }).sorted(by: { a, b in
            a.1 != b.1 ? a.1 > b.1 : a.0.rawValue < b.0.rawValue
        }) {
            let share = Double(bytes) / Double(capacity)
            let length = max(0, share - gap)
            out.append(Arc(category: c, start: start, length: length,
                           filled: length * min(max(fraction(c), 0), 1)))
            start += share
        }
        return out
    }
}
