import Foundation
import Observation
@preconcurrency import GrainFFI

/// What the map's blocks are coloured by (the Arrange menu, design §29).
enum ColorMode: Sendable, CaseIterable, Hashable {
    case type, age, safety

    var title: String {
        switch self {
        case .type: "Type"
        case .age: "Age"
        case .safety: "Safety"
        }
    }

    var subtitle: String {
        switch self {
        case .type: "What the files are"
        case .age: "Darker means untouched longer"
        case .safety: "Safe, review, managed or protected"
        }
    }
}

/// A block's paint for a colour mode.
enum MapPaint {
    /// Free and Unscanned are hatched; the Age lens's root always shows
    /// age colours; otherwise Type uses the category tone, Age the age
    /// bucket and Safety the safety level.
    static func paint(for b: MapBlock, mode: ColorMode, ageRoot: Bool) -> BlockPaint {
        guard b.kind.opens else { return .hatched }
        if ageRoot { return .age(Int(b.ageBucket)) }
        switch mode {
        case .type: return .category(GrainCategory(rawValue: b.category), tone: Int(b.tone))
        case .age: return .age(Int(b.ageBucket))
        case .safety: return .safety(GrainSafety(rawValue: b.safety))
        }
    }
}

/// A level the map zoomed into: one breadcrumb.
struct Crumb: Equatable, Sendable {
    var view: UInt64
    /// The block's key in its parent level (to find it again on the way out).
    var key: UInt64
    var name: String
    /// Rust's context for the block ("~/Library/Developer"), if it has one.
    var context: String?
    /// The block's canvas rect in its parent level, where zooming out ends.
    var rect: CGRect
    /// The block itself (the inspector's header for the level).
    var block: MapBlock?
}

/// A layout the map model keeps: one level at one canvas size and filter.
struct LayoutKey: Hashable, Sendable {
    var view: UInt64
    var width: Int
    var height: Int
    var showFree: Bool
    var filter: FilterSpec
}

/// The map's keys (Task 36 routes the real key events here).
enum MapKey: Sendable {
    /// The arrows: → and ↓ go to the next block in reading order, ← and ↑
    /// to the previous one.
    case left, right, up, down
    /// Return: zoom into the focused block.
    case open
    /// Esc or ⌘[: up a level.
    case back
}

/// The map: its level, layout, hover and focus, and the moves between
/// levels (design §5, §9). Every engine call goes through `EngineClient`,
/// off the main thread; hover is synchronous.
@MainActor
@Observable
final class MapViewModel {
    let engine: any EngineAPI
    let animator = MapAnimator()

    private(set) var path: [Crumb] = []
    private(set) var lens: Lens = .type
    private(set) var colorMode: ColorMode = .type
    /// The current level's blocks, in Rust's order (layout coordinates).
    private(set) var blocks: [MapBlock] = []
    /// Index into `blocks` of the block under the pointer.
    private(set) var hovered: Int?
    /// Index into `blocks` of the keyboard focus.
    private(set) var focused: Int?
    /// Layouts by level and canvas size; cleared when the index changes.
    @ObservationIgnored var layoutCache: [LayoutKey: [MapBlock]] = [:]
    /// Layouts being fetched: a second ask for the same level and size (a
    /// zoom and a resize both laying the new level out) waits for the
    /// first instead of calling the engine again.
    @ObservationIgnored private var inFlight: [LayoutKey: Task<[MapBlock], any Error>] = [:]
    /// Bumped when the index changes: a fetch begun before then neither
    /// fills the cache nor is shared.
    @ObservationIgnored private var layoutEpoch = 0

    /// Every spatial move becomes a 150 ms crossfade.
    var reduceMotion: Bool
    /// GiB instead of GB.
    var binary = false {
        didSet { animator.restyle() }
    }
    /// Settings › Appearance › Show free space in map.
    private(set) var showFree = true
    /// The disk, for Free's purgeable line.
    var disk: DiskInfo? {
        didSet { animator.restyle() }
    }
    /// The filter popover's choices, remembered per level kind; the map
    /// dims what doesn't match (`MapBlock.matches`), in place.
    let filters: FilterModel
    /// The current level's filter.
    var filter: FilterSpec { filters.spec }
    /// The whole canvas, margins included.
    private(set) var canvasSize: CGSize = .zero
    /// Why the last move failed, for the inspector (design §10: inline).
    private(set) var error: String?

    @ObservationIgnored private var rootViews: [Lens: UInt64] = [:]
    @ObservationIgnored private var hitGrid = HitGrid(rects: [])
    @ObservationIgnored private var rects: [CGRect] = []
    /// The pointer on the canvas, while it is there (the gutter's menu).
    @ObservationIgnored private var pointer: CGPoint?
    @ObservationIgnored private var zooming = false
    /// Called with each level's blocks as they are shown (the inspector
    /// follows the level and fetches ahead).
    @ObservationIgnored var onShow: (([MapBlock]) -> Void)?
    /// Called when the keyboard focus moves to a block (the inspector
    /// follows it).
    @ObservationIgnored var onFocus: ((MapBlock) -> Void)?
    /// How the next layout arrives instead of the usual (`seed`).
    @ObservationIgnored private var pendingTransition: MapAnimator.Transition?
    /// The level's bytes: the percentages' base.
    @ObservationIgnored private var levelTotal: UInt64 = 0

    /// Levels the engine has laid out since the index last changed: a
    /// layout of one of them is a re-layout (another size or filter, the
    /// level's entries already listed), any other the level's first load.
    @ObservationIgnored private var laidOut: Set<UInt64> = []
    /// Where the layout timings go (`-GrainPerfReport`).
    @ObservationIgnored let signposts: Signposts

    /// How many layouts the cache holds before it starts again.
    static let cachedLayouts = 128

    init(engine: any EngineAPI, reduceMotion: Bool, filters: FilterModel = FilterModel(),
         signposts: Signposts = .shared) {
        self.engine = engine
        self.reduceMotion = reduceMotion
        self.filters = filters
        self.signposts = signposts
        animator.decorate = { [weak self] b in
            self?.decorate(b) ?? RenderBlock(b, paint: .hatched, total: 0, parent: nil, purgeable: nil, binary: false)
        }
    }

    // MARK: - state

    var canGoBack: Bool { !path.isEmpty }
    /// A level has been laid out (the map has something to show).
    var hasLayout: Bool { !blocks.isEmpty }
    var isAtRoot: Bool { path.isEmpty }
    var hoveredBlock: MapBlock? { hovered.map { blocks[$0] } }
    var focusedBlock: MapBlock? { focused.map { blocks[$0] } }

    /// The block a right-click opens the menu for: the hovered one, or in a
    /// gutter between blocks the nearest one with a menu (Free and
    /// Unscanned have none), as the inspector keeps showing the last block
    /// there. `nil` only off the canvas or with no such block.
    var menuBlock: MapBlock? {
        if let hoveredBlock { return hoveredBlock }
        guard let p = pointer else { return nil }
        return nearestBlock(to: p)
    }

    /// The block whose rect is nearest `p` (ties: the first in Rust's
    /// order, the larger), leaving out Free and Unscanned.
    func nearestBlock(to p: CGPoint) -> MapBlock? {
        var best: (index: Int, distance: CGFloat)?
        for (i, r) in rects.enumerated() {
            switch blocks[i].kind {
            case .free, .unscanned: continue
            case .item, .more: break
            }
            let dx = max(r.minX - p.x, 0, p.x - r.maxX), dy = max(r.minY - p.y, 0, p.y - r.maxY)
            let d = dx * dx + dy * dy
            if best == nil || d < best!.distance { best = (i, d) }
        }
        return best.map { blocks[$0.index] }
    }

    /// The level shown: the last crumb, or the lens root.
    var currentView: UInt64? { path.last?.view ?? rootViews[lens] }

    /// The key a level's layout is cached under at the current size, with
    /// `filter` (the current level's by default).
    func layoutKey(view: UInt64, root: Bool, filter: FilterSpec? = nil) -> LayoutKey {
        let size = MapGeometry.layoutSize(canvas: canvasSize)
        return LayoutKey(view: view, width: Int(size.width.rounded()), height: Int(size.height.rounded()),
                         showFree: root && showFree, filter: filter ?? self.filter)
    }

    /// The kind of the level `path` ends at, for the remembered filters:
    /// the root, a level just below it, a level of files, or a folder.
    nonisolated static func levelKind(path: [Crumb]) -> LevelKind {
        guard let last = path.last else { return .root }
        if last.block?.opensFiles == true { return .files }
        return path.count == 1 ? .category : .folder
    }

    /// The current level's kind.
    var levelKind: LevelKind { Self.levelKind(path: path) }

    /// The categories the current level's blocks hold, in Rust's order:
    /// the filter popover's Type chips.
    var presentCategories: [GrainCategory] {
        let present = Set(blocks.lazy.filter(\.kind.opens).compactMap { GrainCategory(rawValue: $0.category) })
        return GrainCategory.allCases.filter(present.contains)
    }

    /// What to draw at `t`, with the hover and focus marked.
    func renderBlocks(at t: TimeInterval) -> [RenderBlock] {
        var frame = animator.frame(at: t)
        if let pulse, let phase = pulse.phase(at: t), let i = frame.lastIndex(where: { $0.key == pulse.key }) {
            frame[i].pulse = phase
        }
        let hoverKey = hoveredBlock?.key, focusKey = focusedBlock?.key
        if hoverKey != nil || focusKey != nil {
            for i in frame.indices where frame[i].showsLabel {
                frame[i].hovered = frame[i].key == hoverKey
                frame[i].focused = frame[i].key == focusKey
            }
        }
        return frame
    }

    /// One accessibility element per block of the level, at its rect.
    func accessibilityElements(capacity: UInt64) -> [MapAccessibility.Element] {
        var out: [MapAccessibility.Element] = []
        out.reserveCapacity(blocks.count)
        for (b, r) in zip(blocks, rects) {
            let label = MapAccessibility.label(name: b.name, bytes: b.bytes, kind: b.kind, capacity: capacity,
                                               binary: binary)
            out.append(MapAccessibility.Element(key: b.key, rect: r, label: label, isButton: b.zooms))
        }
        return out
    }

    /// Zoom into the block with `key` (VoiceOver's press).
    func activate(key: UInt64) async {
        guard let b = blocks.first(where: { $0.key == key }) else { return }
        await zoom(into: b)
    }

    // MARK: - loading

    /// The canvas changed size: lay the current level out again (from the
    /// cache when it has been this size before). The first call loads the
    /// lens root.
    func setCanvasSize(_ size: CGSize) async {
        guard size.width > 0, size.height > 0, size != canvasSize else { return }
        canvasSize = size
        animator.canvas = CGRect(origin: MapGeometry.origin, size: MapGeometry.layoutSize(canvas: size))
        let style = pendingTransition ?? (blocks.isEmpty ? .crossfade : .move)
        pendingTransition = nil
        await relayout(style: style)
    }

    /// Start from the first scan's last live frame: the root's first layout
    /// then morphs out of it (`.scanFinish`): the categories spring to
    /// their rects, Unscanned fades and Free draws in last.
    func seed(fromScan live: [MapBlock]) {
        guard !live.isEmpty, blocks.isEmpty else { return }
        animator.target(live, style: .crossfade, at: MapAnimator.now() - 1)
        pendingTransition = .scanFinish
    }

    /// The index changed (a scan finished): forget every layout and view id
    /// and show the current lens's root.
    func reload() async {
        forgetLayouts()
        rootViews.removeAll()
        path.removeAll()
        filters.setLevelKind(.root)
        hovered = nil
        focused = nil
        await relayout(style: .crossfade)
    }

    /// Show or hide the Free block; the root re-lays out with a move.
    func setShowFree(_ on: Bool) async {
        guard on != showFree else { return }
        showFree = on
        if path.isEmpty { await relayout(style: .move) }
    }

    /// The index changed in place (a trash, a Put back): the same level
    /// laid out again, its blocks moving to their new places. When the
    /// level itself is gone, back up to the nearest level that is left.
    func indexChanged() async {
        forgetLayouts()
        guard canvasSize != .zero else { return }
        while true {
            let level = levelStamp
            do {
                let view = try await currentViewID()
                let fetched = try await layout(view: view, root: path.isEmpty)
                // The user moved on meanwhile: that level's own load shows.
                guard levelStamp == level else { return }
                show(fetched, style: .move)
                await refreshCrumbSizes()
                return
            } catch {
                guard levelStamp == level else { return }
                guard !path.isEmpty else {
                    fail("couldn't lay out the map", error)
                    return
                }
                path.removeLast()
                filters.setLevelKind(levelKind)
            }
        }
    }

    /// The path's levels after an in-place change: each crumb's block takes
    /// its level's new size from the engine (the gallery header and the
    /// inspector's level header read it). A crumb whose level can't be
    /// inspected keeps what it had.
    private func refreshCrumbSizes() async {
        let level = levelStamp
        var sizes: [Int: UInt64] = [:]
        for (i, crumb) in path.enumerated() where crumb.block != nil {
            if let detail = try? await engine.inspect(view: crumb.view) { sizes[i] = detail.bytes }
        }
        guard levelStamp == level else { return }
        for (i, bytes) in sizes { path[i].block?.bytes = bytes }
    }

    /// The level showing: the lens and the path's views. A layout fetched
    /// for one level is dropped when another shows by the time it arrives
    /// (a resize during a zoom must not draw the parent's blocks under the
    /// child's breadcrumb).
    private struct LevelStamp: Equatable {
        var lens: Lens
        var views: [UInt64]
    }

    private var levelStamp: LevelStamp { LevelStamp(lens: lens, views: path.map(\.view)) }

    private func relayout(style: MapAnimator.Transition) async {
        guard canvasSize != .zero else { return }
        let level = levelStamp
        do {
            let view = try await currentViewID()
            let fetched = try await layout(view: view, root: path.isEmpty)
            // Another level shows now: lay that one out instead (at this
            // size), never this one's blocks under its breadcrumb.
            guard levelStamp == level else {
                await relayout(style: .move)
                return
            }
            show(fetched, style: style)
        } catch {
            fail("couldn't lay out the map", error)
        }
    }

    /// The canvas was resized while a level's layout was being fetched (a
    /// resize's own relayout can finish first when its size is cached):
    /// what arrived is laid out for the old size, so lay the level out
    /// again at this one. Quietly (no drawing) for a quiet zoom.
    private func relayoutIfResized(since size: CGSize, quiet: Bool = false) async {
        guard canvasSize != size, canvasSize != .zero else { return }
        guard quiet else {
            await relayout(style: .move)
            return
        }
        let level = levelStamp
        guard let view = try? await currentViewID(),
              let fetched = try? await layout(view: view, root: path.isEmpty),
              levelStamp == level else { return }
        show(fetched, style: nil)
    }

    private func currentViewID() async throws -> UInt64 {
        if let last = path.last { return last.view }
        return try await rootView(lens)
    }

    private func rootView(_ lens: Lens) async throws -> UInt64 {
        if let id = rootViews[lens] { return id }
        let id = try await engine.rootView(lens: lens)
        rootViews[lens] = id
        return id
    }

    /// The index changed: no cached or in-flight layout stands.
    private func forgetLayouts() {
        layoutCache.removeAll()
        laidOut.removeAll()
        inFlight.removeAll()
        layoutEpoch += 1
    }

    /// The layout of `view` with `filter` (the current level's by
    /// default), cached or from the engine.
    private func layout(view: UInt64, root: Bool, filter: FilterSpec? = nil) async throws -> [MapBlock] {
        let key = layoutKey(view: view, root: root, filter: filter)
        if let hit = layoutCache[key] { return hit }
        if let pending = inFlight[key] { return try await pending.value }
        let req = LayoutRequest(view: view, w: Float(key.width), h: Float(key.height), showFree: key.showFree,
                                filter: key.filter)
        // Timed apart (spec §5): a re-layout of a level the engine has
        // listed (the 4 ms budget), or a level's first load, which lists its
        // entries (cold, much longer on a real disk; inside a zoom's lift or
        // the launch).
        let token = signposts.begin(laidOut.contains(view) ? .relayout : .levelLoad)
        let engine = engine
        let fetch = Task { try await engine.layout(req: req) }
        let epoch = layoutEpoch
        inFlight[key] = fetch
        defer { if layoutEpoch == epoch { inFlight[key] = nil } }
        let blocks = try await fetch.value
        signposts.end(token)
        guard layoutEpoch == epoch else { return blocks }
        laidOut.insert(view)
        // Every window size leaves an entry: keep the cache bounded.
        if layoutCache.count >= Self.cachedLayouts { layoutCache.removeAll(keepingCapacity: true) }
        layoutCache[key] = blocks
        return blocks
    }

    /// Make `new` the level's blocks and animate to them; with no style,
    /// without drawing or telling the inspector (`showLevel` does both).
    private func show(_ new: [MapBlock], style: MapAnimator.Transition?) {
        blocks = new
        levelTotal = new.reduce(UInt64(0)) { $0 &+ $1.bytes }
        rects = new.map(canvasRect)
        hitGrid = HitGrid(rects: rects)
        hovered = nil
        focused = nil
        error = nil
        guard let style else { return }
        animator.target(new, style: reduceMotion ? .crossfade : style)
        onShow?(new)
    }

    /// Draw the current level with `style` and tell the inspector (after
    /// quiet zooms).
    func showLevel(style: MapAnimator.Transition) {
        animator.target(blocks, style: reduceMotion ? .crossfade : style)
        onShow?(blocks)
    }

    // MARK: - the fly-to's pulse

    /// The highlight ring a fly-to ends with: on block `key` (for a file at
    /// a level of files, the gallery or list scrolls to `node` and pulses its
    /// card instead).
    struct Pulse: Equatable {
        var key: UInt64
        var node: NodeRef?
        var start: TimeInterval
        let id = UUID()

        static var duration: TimeInterval { Double(Motion.Pulse.count) * Motion.Pulse.duration }

        /// How far through its rings at `t`; `nil` outside them.
        func phase(at t: TimeInterval) -> Double? {
            let p = (t - start) / Motion.Pulse.duration
            return p >= 0 && p < Double(Motion.Pulse.count) ? p : nil
        }
    }

    /// The pulse playing, if any.
    private(set) var pulse: Pulse?

    /// Whether a pulse is playing (the map keeps drawing meanwhile).
    var isPulsing: Bool { pulse != nil }

    /// Ring `key`'s block twice (or `node`'s card).
    func pulse(key: UInt64, node: NodeRef? = nil, at now: TimeInterval = MapAnimator.now()) {
        let p = Pulse(key: key, node: node, start: now)
        pulse = p
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(Pulse.duration))
            if self?.pulse?.id == p.id { self?.pulse = nil }
        }
    }

    // MARK: - pointer

    /// The pointer moved over the canvas: highlight the block under it.
    func hover(at p: CGPoint) {
        pointer = p
        let hit = hitGrid.block(at: p)
        if hit != hovered { hovered = hit }
    }

    /// The block at canvas point `p`, if any.
    func block(at p: CGPoint) -> MapBlock? {
        hitGrid.block(at: p).map { blocks[$0] }
    }

    /// The pointer left the canvas.
    func endHover() {
        pointer = nil
        if hovered != nil { hovered = nil }
    }

    /// A click on the canvas: zoom into the block under it.
    func click(at p: CGPoint) async {
        guard let i = hitGrid.block(at: p) else { return }
        await zoom(into: blocks[i])
    }

    /// Zoom into `block`. The lift starts at once; the layout comes from
    /// the cache for this canvas size, or from the engine while the lift
    /// runs.
    /// With `quiet`, the level changes without drawing (the Reduce Motion
    /// fly-to's in-between levels; `showLevel` draws the last). Returns
    /// whether it zoomed.
    @discardableResult
    func zoom(into block: MapBlock, quiet: Bool = false) async -> Bool {
        guard block.zooms, !zooming, canvasSize != .zero else { return false }
        let started = Signposts.shared.begin(.zoomStart)
        zooming = true
        defer { zooming = false }
        let from = canvasRect(block)
        let crumb = Crumb(view: block.view, key: block.key, name: block.name, context: block.context, rect: from,
                          block: block)
        if !reduceMotion && !quiet { animator.lift(key: block.key) }
        // The level's own remembered filter.
        let kind = Self.levelKind(path: path + [crumb])
        let levelFilter = filters.spec(for: kind)
        let size = canvasSize
        let key = layoutKey(view: block.view, root: false, filter: levelFilter)
        let children: [MapBlock]
        if let hit = layoutCache[key] {
            children = hit
        } else {
            do {
                children = try await layout(view: block.view, root: false, filter: levelFilter)
            } catch {
                fail("couldn't open \(block.name)", error)
                // Settle the lift back.
                if !quiet { animator.target(blocks, style: .move) }
                return false
            }
        }
        path.append(crumb)
        filters.setLevelKind(kind)
        show(children, style: quiet ? nil : .zoomIn(from: from))
        await relayoutIfResized(since: size, quiet: quiet)
        Signposts.shared.end(started)
        return true
    }

    /// The block of the current level a list row stands for, or one made
    /// from the row (the inspector and Open take blocks).
    func block(for row: ChildRow) -> MapBlock {
        blocks.first { b in row.view != 0 ? b.view == row.view : (row.node != nil && b.node == row.node) }
            ?? MapBlock(row: row)
    }

    /// Open a list row's level (the list's Return, double-click and "Show
    /// all"): the map follows with a crossfade, as there is no block to
    /// grow. A row nested under an expanded folder opens under `parent`:
    /// both levels go on the path, so the breadcrumbs and ⌘[ pass through
    /// the parent. Whether a level holds only files (the gallery) comes from
    /// one row of it.
    func open(row: ChildRow, under parent: ChildRow? = nil) async {
        guard row.view != 0, row.hasChildren, !zooming else { return }
        zooming = true
        defer { zooming = false }
        let size = canvasSize
        do {
            var crumbs: [Crumb] = []
            for r in [parent, row].compactMap({ $0 }) {
                let probe = try await engine.children(req: ChildrenRequest(view: r.view, sort: .size, descending: true,
                                                                           filter: .unfiltered, offset: 0, limit: 1))
                // The Type root's category blocks are keyed 1000 + category.
                let atRoot = path.isEmpty && crumbs.isEmpty
                let key = atRoot && lens == .type && r.node == nil ? 1000 + UInt64(r.category) : r.view
                let block = MapBlock(row: r, key: key, opensFiles: probe.opensFiles)
                crumbs.append(Crumb(view: r.view, key: key, name: r.name, context: r.context, rect: .zero,
                                    block: block))
            }
            let kind = Self.levelKind(path: path + crumbs)
            let children = try await layout(view: row.view, root: false, filter: filters.spec(for: kind))
            path += crumbs
            filters.setLevelKind(kind)
            show(children, style: .crossfade)
            await relayoutIfResized(since: size)
        } catch {
            fail("couldn't open \(row.name)", error)
        }
    }

    /// Up one level.
    func back() async {
        guard !path.isEmpty else { return }
        await go(toCrumb: path.count - 1)
    }

    /// Back to breadcrumb `index`: 0 is the disk, n the n-th level.
    func go(toCrumb index: Int) async {
        guard index >= 0, index < path.count, !zooming else { return }
        zooming = true
        defer { zooming = false }
        let leaving = path[index]
        let kept = Array(path.prefix(index))
        let size = canvasSize
        do {
            let view: UInt64
            if let last = kept.last {
                view = last.view
            } else {
                view = try await rootView(lens)
            }
            let kind = Self.levelKind(path: kept)
            let parent = try await layout(view: view, root: kept.isEmpty, filter: filters.spec(for: kind))
            path = kept
            filters.setLevelKind(kind)
            let to = parent.first { $0.key == leaving.key }.map(canvasRect) ?? leaving.rect
            // A level opened from the list has no rect to shrink back into.
            show(parent, style: to.isEmpty ? .crossfade : .zoomOut(to: to))
            await relayoutIfResized(since: size)
        } catch {
            fail("couldn't go back", error)
        }
    }

    /// Group the disk by another lens (only at the root). Shared blocks
    /// morph; the colour mode goes back to Type.
    func setLens(_ new: Lens) async {
        guard path.isEmpty, new != lens else { return }
        let size = canvasSize
        do {
            let view = try await rootView(new)
            let root = try await layout(view: view, root: true, filter: filters.spec(for: .root))
            lens = new
            colorMode = .type
            show(root, style: .move)
            await relayoutIfResized(since: size)
        } catch {
            fail("couldn't switch the lens", error)
        }
    }

    /// The filter changed: lay the level out again with it. The rects stay
    /// (Rust lays out every entry whatever the filter); only `matches`
    /// changes, so blocks that no longer match dim in place (design §9.5).
    /// Hover and focus stay on their blocks.
    func applyFilters() async {
        guard canvasSize != .zero, !zooming else { return }
        do {
            let view = try await currentViewID()
            let fetched = try await layout(view: view, root: path.isEmpty)
            // Moving to another level kind already laid out with its filter.
            guard fetched != blocks else { return }
            let hoverKey = hoveredBlock?.key, focusKey = focusedBlock?.key
            let sameRects = fetched.count == blocks.count && zip(fetched, blocks).allSatisfy { $0.key == $1.key }
            guard sameRects else {
                show(fetched, style: .move)
                return
            }
            blocks = fetched
            hovered = hoverKey.flatMap { k in fetched.firstIndex { $0.key == k } }
            focused = focusKey.flatMap { k in fetched.firstIndex { $0.key == k } }
            animator.target(fetched, style: .move)
        } catch {
            fail("couldn't apply the filter", error)
        }
    }

    /// Colour the blocks by `mode`, in place.
    func setColorMode(_ mode: ColorMode) {
        guard mode != colorMode else { return }
        colorMode = mode
        animator.restyle()
    }

    /// Indices into `blocks` of the blocks that open (Free and Unscanned
    /// left out), in reading order: by top edge, then left edge.
    var readingOrder: [Int] {
        blocks.indices.filter { blocks[$0].kind.opens }.sorted {
            let a = rects[$0], b = rects[$1]
            return a.minY != b.minY ? a.minY < b.minY : a.minX < b.minX
        }
    }

    /// The level's file blocks in reading order (Quick Look's files when
    /// the level isn't a gallery).
    var fileBlocksInReadingOrder: [MapBlock] {
        readingOrder.map { blocks[$0] }.filter { $0.view == 0 && $0.node != nil }
    }

    /// The map's keys: arrows move the focus in reading order (Free is
    /// skipped), Return zooms, Esc goes back.
    func handleKey(_ key: MapKey) async {
        switch key {
        case .left, .up, .right, .down:
            let order = readingOrder
            guard !order.isEmpty else { return }
            let forward = key == .right || key == .down
            if let f = focused, let at = order.firstIndex(of: f) {
                focused = order[forward ? min(at + 1, order.count - 1) : max(at - 1, 0)]
            } else {
                focused = order[0]
            }
            if let b = focusedBlock { onFocus?(b) }
        case .open:
            if let f = focusedBlock { await zoom(into: f) }
        case .back:
            await back()
        }
    }

    // MARK: - helpers

    /// `b`'s rect on the canvas (the margins included).
    func canvasRect(_ b: MapBlock) -> CGRect {
        CGRect(x: MapGeometry.origin.x + CGFloat(b.x), y: MapGeometry.origin.y + CGFloat(b.y), width: CGFloat(b.w),
               height: CGFloat(b.h))
    }

    /// How a block of the current level looks.
    private func decorate(_ b: MapBlock) -> RenderBlock {
        let paint = MapPaint.paint(for: b, mode: colorMode, ageRoot: lens == .age && path.isEmpty)
        return RenderBlock(b, paint: paint, total: levelTotal, parent: path.last?.name, purgeable: disk?.purgeable,
                           binary: binary)
    }

    private func fail(_ what: String, _ error: any Error) {
        self.error = "Grain \(what)."
        FileHandle.standardError.write(Data("Grain: \(what): \(error)\n".utf8))
    }
}
