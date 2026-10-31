import CoreGraphics

/// Which block is under a point, in constant time: a uniform grid of
/// `cell`-point squares, each listing the blocks that overlap it. Later
/// blocks are drawn on top, so the last one containing the point wins.
struct HitGrid {
    private let rects: [CGRect]
    private let cell: CGFloat
    private let origin: CGPoint
    private let cols: Int
    private let rows: Int
    private let cells: [[Int32]]

    init(blocks: [RenderBlock], cell: CGFloat = 64) {
        self.init(rects: blocks.map(\.rect), cell: cell)
    }

    init(rects: [CGRect], cell: CGFloat = 64) {
        self.rects = rects
        self.cell = max(cell, 1)
        let usable = rects.filter { !$0.isNull && !$0.isEmpty && $0.minX.isFinite && $0.maxY.isFinite }
        let bounds = usable.reduce(CGRect.null) { $0.union($1) }
        guard !bounds.isNull else {
            (origin, cols, rows, cells) = (.zero, 0, 0, [])
            return
        }
        let side = self.cell
        let o = bounds.origin
        let nc = max(1, Int((bounds.width / side).rounded(.up)))
        let nr = max(1, Int((bounds.height / side).rounded(.up)))
        func index(_ v: CGFloat, _ from: CGFloat, _ count: Int) -> Int {
            min(max(Int(((v - from) / side).rounded(.down)), 0), count - 1)
        }
        var cells = [[Int32]](repeating: [], count: nc * nr)
        for (i, r) in rects.enumerated() where !r.isNull && !r.isEmpty && r.minX.isFinite && r.maxY.isFinite {
            for y in index(r.minY, o.y, nr)...index(r.maxY, o.y, nr) {
                for x in index(r.minX, o.x, nc)...index(r.maxX, o.x, nc) { cells[y * nc + x].append(Int32(i)) }
            }
        }
        (origin, cols, rows, self.cells) = (o, nc, nr, cells)
    }

    /// The topmost block containing `p`, or `nil`.
    func block(at p: CGPoint) -> Int? {
        guard cols > 0, p.x.isFinite, p.y.isFinite else { return nil }
        let x = Int(((p.x - origin.x) / cell).rounded(.down)), y = Int(((p.y - origin.y) / cell).rounded(.down))
        guard x >= 0, x < cols, y >= 0, y < rows else { return nil }
        for i in cells[y * cols + x].reversed() where rects[Int(i)].contains(p) {
            return Int(i)
        }
        return nil
    }
}
