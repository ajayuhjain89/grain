import Foundation
@preconcurrency import GrainFFI

/// Search's fly-to (design §9.4, Task 35): from the Type root, zoom
/// through each level down to the one that lists the item, 0.22 s a level
/// (the `zoom` spring shortened to `flyStep`), and end on it with the
/// two-ring pulse. A level hidden inside an "N more" block is reached
/// through that block. Under Reduce Motion: one crossfade straight to the
/// last level, then the pulse.
@MainActor
enum FlyTo {
    /// What a fly-to did, in order (tests follow it).
    enum Step: Equatable {
        /// Zoomed into the block that opens `view`.
        case zoom(view: UInt64)
        /// Ended on block `key` (`node`, for a card of a gallery or list).
        case pulse(key: UInt64, node: NodeRef?)
    }

    /// Fly to `node` (a search hit's file or folder).
    static func run(to node: NodeRef, on map: MapViewModel, step: Duration = .seconds(Motion.flyStep),
                    trace: ((Step) -> Void)? = nil) async {
        guard let chain = try? await map.engine.pathTo(node: node), !chain.isEmpty else { return }
        let engine = map.engine
        await fly(levels: Array(chain.dropFirst()), on: map, step: step, trace: trace, target: { blocks in
            blocks.first { $0.node == node }
        }, inMore: { more in
            (try? await engine.moreContainsNode(more: more, node: node)) == true
        }, end: { block in
            (block?.key, node)
        })
    }

    /// Fly to the level a category hit opens: its block at the Type root.
    static func run(toCategoryView view: UInt64, on map: MapViewModel, step: Duration = .seconds(Motion.flyStep),
                    trace: ((Step) -> Void)? = nil) async {
        await fly(levels: [], on: map, step: step, trace: trace, target: { blocks in
            blocks.first { $0.view == view }
        }, inMore: { _ in false }, end: { block in
            (block?.key, nil)
        })
    }

    /// Get to the Type root (or stay, when the map is already part of the
    /// way down `levels`), zoom down the rest, then pulse what `target`
    /// finds in the last level. When that level folded the item into an
    /// "N more" block (`inMore` says which), zoom through it first, so the
    /// fly-to always ends on the item.
    private static func fly(levels: [UInt64], on map: MapViewModel, step: Duration, trace: ((Step) -> Void)?,
                            target: ([MapBlock]) -> MapBlock?,
                            inMore: (UInt64) async -> Bool,
                            end: (MapBlock?) -> (UInt64?, NodeRef?)) async {
        let reduced = map.reduceMotion
        // Stay where the map is when that is part of the way down.
        let shown = map.path.map(\.view)
        let onTheWay = map.lens == .type && shown.count <= levels.count && Array(levels.prefix(shown.count)) == shown
        if !onTheWay {
            if !map.path.isEmpty { await map.go(toCrumb: 0) }
            await map.setLens(.type)
        }
        guard map.lens == .type, map.path.map(\.view) == Array(levels.prefix(map.path.count)) else { return }
        let start = map.path.count
        map.animator.pace = MapAnimator.flyPace
        defer { map.animator.pace = 1 }
        var zoomed = false
        for next in levels.dropFirst(start) {
            guard let block = await reach(next, on: map, quiet: reduced, step: step, zoomed: &zoomed, trace: trace)
            else { break }
            if zoomed && !reduced { try? await Task.sleep(for: step) }
            guard await map.zoom(into: block, quiet: reduced) else { break }
            zoomed = true
            trace?(.zoom(view: next))
        }
        // The last level may hold the item inside its "N more" block (or
        // one inside that).
        while target(map.blocks) == nil {
            var through: MapBlock?
            for b in map.blocks {
                guard case .more = b.kind, b.view != 0 else { continue }
                if await inMore(b.view) {
                    through = b
                    break
                }
            }
            guard let through else { break }
            if zoomed && !reduced { try? await Task.sleep(for: step) }
            guard await map.zoom(into: through, quiet: reduced) else { break }
            zoomed = true
            trace?(.zoom(view: through.view))
        }
        if reduced && zoomed { map.showLevel(style: .crossfade) }
        if zoomed && !reduced { try? await Task.sleep(for: step) }
        let found = target(map.blocks)
        let (key, node) = end(found)
        if map.levelKind == .files, let node {
            // A card of the gallery or list: the view scrolls to it.
            map.pulse(key: found?.key ?? 0, node: node)
            trace?(.pulse(key: found?.key ?? 0, node: node))
        } else if let key {
            map.pulse(key: key)
            trace?(.pulse(key: key, node: nil))
        }
    }

    /// The block of the current level that opens `view`, zooming into the
    /// "N more" blocks that hold it on the way.
    private static func reach(_ view: UInt64, on map: MapViewModel, quiet: Bool, step: Duration, zoomed: inout Bool,
                              trace: ((Step) -> Void)?) async -> MapBlock? {
        while true {
            if let b = map.blocks.first(where: { $0.view == view && $0.kind.opens }) { return b }
            var through: MapBlock?
            for b in map.blocks {
                guard case .more = b.kind, b.view != 0 else { continue }
                if (try? await map.engine.moreContains(more: b.view, view: view)) == true {
                    through = b
                    break
                }
            }
            guard let through else { return nil }
            if zoomed && !quiet { try? await Task.sleep(for: step) }
            guard await map.zoom(into: through, quiet: quiet) else { return nil }
            zoomed = true
            trace?(.zoom(view: through.view))
        }
    }
}
