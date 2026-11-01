import CoreGraphics
import Foundation
import Observation
@preconcurrency import GrainFFI

/// The files selected at a level of files (design §7, Task 33): a click or
/// ⌘-click toggles a card, ⇧-click selects the range from the anchor, and a
/// drag on the background selects the cards it crosses. Protected cards
/// can't be selected; a click on one shows why instead. The selection bar
/// shows what trashing the selection would free (`plan_trash`).
@Observable
final class SelectionModel {
    enum Modifier: Sendable {
        case none, command, shift
    }

    /// The cards in the order shown: the ⇧-click range follows it.
    private(set) var order: [NodeRef] = []
    /// Cards that can't be selected, with the reason a click shows.
    private(set) var locked: [NodeRef: String] = [:]
    private(set) var selected: Set<NodeRef> = []
    /// Where a ⇧-click range starts: the last card clicked without ⇧.
    private(set) var anchor: NodeRef?
    /// The reason under the header after a click on a protected card.
    private(set) var reason: String?
    /// What trashing the selection would do, once fetched for it.
    private(set) var plan: TrashPlan?
    @ObservationIgnored private var planFor: Set<NodeRef> = []
    @ObservationIgnored private var planRequests = 0
    /// The selection when a drag started (a ⌘ or ⇧ drag adds to it).
    @ObservationIgnored private var bandBase: Set<NodeRef>?

    var count: Int { selected.count }
    var isEmpty: Bool { selected.isEmpty }

    func isSelected(_ id: NodeRef) -> Bool { selected.contains(id) }

    /// Whether `id` is a card here that can be selected.
    func canSelect(_ id: NodeRef) -> Bool { locked[id] == nil && orderSet.contains(id) }

    // MARK: - the cards

    /// The cards shown now (a new level, sort or filter). The selection
    /// keeps only cards still shown and selectable.
    func setItems(_ order: [NodeRef], locked: [NodeRef: String]) {
        self.order = order
        self.locked = locked
        orderSet = Set(order)
        let kept = selected.filter { orderSet.contains($0) && locked[$0] == nil }
        if kept != selected { selected = kept }
        if let a = anchor, !orderSet.contains(a) { anchor = nil }
    }

    @ObservationIgnored private var orderSet: Set<NodeRef> = []

    /// The cards that can't be selected and why: protected and managed
    /// files (Rust's reason, or a plain one when it gave none).
    static func lockedReasons(_ rows: [ChildRow]) -> [NodeRef: String] {
        var out: [NodeRef: String] = [:]
        for row in rows {
            guard let node = row.node else { continue }
            switch GrainSafety(rawValue: row.safety) {
            case .protected: out[node] = row.lockReason ?? "Protected by macOS. Grain never touches it."
            case .managed: out[node] = row.lockReason ?? "macOS manages this. Grain never removes it."
            default: break
            }
        }
        return out
    }

    // MARK: - clicks

    /// A click on card `id`.
    func click(_ id: NodeRef, modifier: Modifier = .none) {
        if let why = locked[id] {
            reason = why
            return
        }
        reason = nil
        switch modifier {
        case .none, .command:
            toggle(id)
            anchor = id
        case .shift:
            guard let a = anchor, let from = order.firstIndex(of: a), let to = order.firstIndex(of: id) else {
                toggle(id)
                anchor = id
                return
            }
            let range = order[min(from, to)...max(from, to)].filter { locked[$0] == nil }
            selected.formUnion(range)
        }
    }

    /// Add `id` to the selection or take it out (also the inspector's "Add
    /// to selection").
    func toggle(_ id: NodeRef) {
        guard canSelect(id) else { return }
        if selected.contains(id) { selected.remove(id) } else { selected.insert(id) }
    }

    func clear() {
        if !selected.isEmpty { selected.removeAll() }
        reason = nil
        anchor = nil
    }

    // MARK: - the selection rectangle

    /// A drag on the background started; with `extending` (⌘ or ⇧ held)
    /// it adds to the selection, otherwise it replaces it.
    func beginBand(extending: Bool) {
        bandBase = extending ? selected : []
        reason = nil
    }

    /// The drag's rectangle now: the cards whose frames it crosses, plus
    /// the selection it started from.
    func updateBand(_ rect: CGRect, frames: [NodeRef: CGRect]) {
        let base = bandBase ?? []
        let hit = frames.compactMap { id, frame in
            frame.intersects(rect) && locked[id] == nil && orderSet.contains(id) ? id : nil
        }
        let next = base.union(hit)
        if next != selected { selected = next }
    }

    func endBand() {
        bandBase = nil
    }

    /// A whole drag at once.
    func rubberBand(_ rect: CGRect, frames: [NodeRef: CGRect], extending: Bool = false) {
        beginBand(extending: extending)
        updateBand(rect, frames: frames)
        endBand()
    }

    // MARK: - the selection bar

    /// The plan, when it was made for the current selection.
    var currentPlan: TrashPlan? { planFor == selected ? plan : nil }

    /// "{n} selected · frees {reclaimable}" (the reclaimable from
    /// `plan_trash`, clone- and hard-link-aware); "{n} selected" until the
    /// plan arrives; `nil` without a selection: the bar never shows empty.
    func capsuleText(binary: Bool = false) -> String? {
        guard !selected.isEmpty else { return nil }
        let n = "\(selected.count) selected"
        guard let plan = currentPlan else { return n }
        return "\(n) · frees \(ByteFormat.string(plan.reclaimable, binary: binary))"
    }

    /// Ask the engine what trashing the selection would free. Only the
    /// answer for the selection still current is kept.
    @MainActor func refreshPlan(engine: any EngineAPI) async {
        let wanted = selected
        planRequests += 1
        let token = planRequests
        guard !wanted.isEmpty else {
            plan = nil
            planFor = []
            return
        }
        // A fresh array of plain values (UniFFI records carry no Sendable).
        nonisolated(unsafe) let nodes = order.filter(wanted.contains)
        do {
            let fresh = try await engine.planTrash(nodes: nodes)
            guard token == planRequests, wanted == selected else { return }
            planFor = wanted
            plan = fresh
        } catch {
            guard token == planRequests else { return }
            plan = nil
            planFor = []
        }
    }
}
