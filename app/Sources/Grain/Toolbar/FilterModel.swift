import Foundation
import Observation
@preconcurrency import GrainFFI

/// The kinds of level a filter is remembered for (design §15: "the choices
/// are saved for each kind of level").
enum LevelKind: String, Sendable, CaseIterable, Codable {
    /// A lens root (the whole disk).
    case root
    /// A level just below a lens root: a category, an owner, an age bucket.
    case category
    /// Any deeper level that holds folders.
    case folder
    /// A level that holds only files (the gallery's levels).
    case files
}

extension FilterSpec {
    /// No filter: everything matches.
    static let unfiltered = FilterSpec(minBytes: 0, notModifiedMonths: 0, safetyMask: 0, categoryMask: 0,
                                 hideProtected: false)
}

/// One removable chip under the toolbar.
struct FilterChip: Identifiable, Hashable, Sendable {
    enum ID: Hashable, Sendable {
        case size, age, hideProtected
        case category(GrainCategory)
        case safety(GrainSafety)
    }

    var id: ID
    var text: String
}

/// The filter popover's choices for the current level kind (design §15,
/// Task 31): what the map dims and the list and gallery hide. Each kind's
/// choices are remembered in `store` (UserDefaults); `store` nil keeps them
/// in memory only (tests, and a map made without the app).
@Observable
final class FilterModel {
    /// "Size at least".
    static let sizeOptions: [(bytes: UInt64, title: String)] = [
        (0, "Any"), (100_000_000, "100 MB"), (1_000_000_000, "1 GB"), (10_000_000_000, "10 GB"),
    ]
    /// "Not modified in".
    static let ageOptions: [(months: UInt32, title: String)] = [
        (0, "Any"), (3, "3 months"), (12, "1 year"), (24, "2 years"),
    ]
    /// The safety choices; Protected includes Managed (design §23).
    static let safetyOptions: [GrainSafety] = [.safe, .review, .protected]

    var minBytes: UInt64 = 0 { didSet { save() } }
    var notModifiedMonths: UInt32 = 0 { didSet { save() } }
    var safety: Set<GrainSafety> = [] { didSet { save() } }
    var categories: Set<GrainCategory> = [] { didSet { save() } }
    var hideProtected = false { didSet { save() } }

    /// The kind of level the choices above belong to.
    private(set) var levelKind: LevelKind = .root

    @ObservationIgnored private let store: UserDefaults?
    /// The other kinds' choices, when there is no store.
    @ObservationIgnored private var memory: [LevelKind: Choices] = [:]
    /// Set while loading a kind's choices: no saves.
    @ObservationIgnored private var loading = false

    init(store: UserDefaults? = nil) {
        self.store = store
        load(.root)
    }

    /// The UserDefaults key of a kind's choices.
    static func key(_ kind: LevelKind) -> String { "filter.\(kind.rawValue)" }

    // MARK: - what the choices mean

    /// The choices as Rust's filter.
    var spec: FilterSpec { current.spec }

    /// The filter remembered for `kind` (the current choices for the
    /// current kind): what the map lays out a level of that kind with.
    func spec(for kind: LevelKind) -> FilterSpec {
        kind == levelKind ? spec : stored(kind).spec
    }

    /// Whether anything is filtered.
    var isActive: Bool { count > 0 }

    /// The toolbar badge: one per chip.
    var count: Int { chips.count }

    /// The chips under the toolbar, in the popover's order.
    var chips: [FilterChip] {
        var out: [FilterChip] = []
        if minBytes > 0 { out.append(FilterChip(id: .size, text: "Size ≥ \(Self.sizeTitle(minBytes))")) }
        if notModifiedMonths > 0 {
            out.append(FilterChip(id: .age, text: "Not modified in \(Self.ageShort(notModifiedMonths))"))
        }
        if hideProtected { out.append(FilterChip(id: .hideProtected, text: "Hiding system items")) }
        for c in GrainCategory.allCases where categories.contains(c) {
            out.append(FilterChip(id: .category(c), text: c.label))
        }
        for s in Self.safetyOptions where safety.contains(s) {
            out.append(FilterChip(id: .safety(s), text: Self.safetyTitle(s)))
        }
        return out
    }

    /// Remove one chip's condition.
    func remove(_ id: FilterChip.ID) {
        switch id {
        case .size: minBytes = 0
        case .age: notModifiedMonths = 0
        case .hideProtected: hideProtected = false
        case let .category(c): categories.remove(c)
        case let .safety(s): safety.remove(s)
        }
    }

    /// Clear every condition of the current kind (⌥⌘F, "Clear all").
    func clear() {
        apply(Choices())
        save()
    }

    /// Move to a level of `kind`: the current choices stay remembered for
    /// their kind, and `kind`'s come back.
    func setLevelKind(_ kind: LevelKind) {
        guard kind != levelKind else { return }
        save()
        load(kind)
    }

    // MARK: - texts

    static func sizeTitle(_ bytes: UInt64) -> String {
        sizeOptions.first { $0.bytes == bytes }?.title ?? ByteFormat.string(bytes)
    }

    /// "3 mo", "1 yr", "2 yr".
    static func ageShort(_ months: UInt32) -> String {
        months >= 12 && months % 12 == 0 ? "\(months / 12) yr" : "\(months) mo"
    }

    static func safetyTitle(_ s: GrainSafety) -> String {
        switch s {
        case .safe: "Safe"
        case .review: "Review"
        case .managed: "Managed"
        case .protected: "Protected"
        }
    }

    // MARK: - storage

    /// One kind's choices, as stored.
    struct Choices: Codable, Equatable {
        var minBytes: UInt64 = 0
        var notModifiedMonths: UInt32 = 0
        var safety: [UInt8] = []
        var categories: [UInt8] = []
        var hideProtected = false

        var spec: FilterSpec {
            var safetyMask: UInt8 = 0
            for raw in safety {
                guard let s = GrainSafety(rawValue: raw) else { continue }
                safetyMask |= 1 << s.rawValue
                // Protected includes Managed: what Grain never removes.
                if s == .protected { safetyMask |= 1 << GrainSafety.managed.rawValue }
            }
            // Rust's category bit is `Category::index`, the discriminant − 1.
            let categoryMask = categories.reduce(UInt32(0)) { mask, raw in
                (1...17).contains(raw) ? mask | 1 << UInt32(raw - 1) : mask
            }
            return FilterSpec(minBytes: minBytes, notModifiedMonths: notModifiedMonths, safetyMask: safetyMask,
                              categoryMask: categoryMask, hideProtected: hideProtected)
        }
    }

    private var current: Choices {
        Choices(minBytes: minBytes, notModifiedMonths: notModifiedMonths,
                safety: safety.map(\.rawValue).sorted(), categories: categories.map(\.rawValue).sorted(),
                hideProtected: hideProtected)
    }

    private func stored(_ kind: LevelKind) -> Choices {
        guard let store else { return memory[kind] ?? Choices() }
        guard let data = store.data(forKey: Self.key(kind)),
              let choices = try? JSONDecoder().decode(Choices.self, from: data) else { return Choices() }
        return choices
    }

    private func load(_ kind: LevelKind) {
        levelKind = kind
        apply(stored(kind))
    }

    private func apply(_ c: Choices) {
        loading = true
        defer { loading = false }
        if minBytes != c.minBytes { minBytes = c.minBytes }
        if notModifiedMonths != c.notModifiedMonths { notModifiedMonths = c.notModifiedMonths }
        let s = Set(c.safety.compactMap(GrainSafety.init(rawValue:)))
        if safety != s { safety = s }
        let cats = Set(c.categories.compactMap(GrainCategory.init(rawValue:)))
        if categories != cats { categories = cats }
        if hideProtected != c.hideProtected { hideProtected = c.hideProtected }
    }

    private func save() {
        guard !loading else { return }
        let choices = current
        guard let store else {
            memory[levelKind] = choices
            return
        }
        if choices == Choices() {
            store.removeObject(forKey: Self.key(levelKind))
        } else if let data = try? JSONEncoder().encode(choices) {
            store.set(data, forKey: Self.key(levelKind))
        }
    }
}
