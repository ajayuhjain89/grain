import Foundation
import Observation

/// What a toast is about: its icon (design §32).
enum ToastKind: Sendable, Equatable {
    case trash, exclude, copy, check, reveal
    /// A note or a failure ("Couldn't find …").
    case info

    var symbol: String {
        switch self {
        case .trash: "trash"
        case .exclude: "eye.slash"
        case .copy: "doc.on.doc"
        case .check: "checkmark"
        case .reveal: "arrow.up.forward.app"
        case .info: "info.circle"
        }
    }
}

/// The window a toast shows in: the main window's content area, or the
/// Settings window's (its excluded folders' Undo).
enum ToastHostID: Sendable, Equatable {
    case main, settings
}

/// One toast: a title, the text after " · " as its detail, and Undo when
/// the action can be undone.
struct Toast: Identifiable, Equatable {
    let id = UUID()
    let kind: ToastKind
    let title: String
    let detail: String?
    var undo: (@MainActor () -> Void)?
    var host: ToastHostID = .main

    /// How long an info toast stays.
    static let infoDuration: TimeInterval = 2.6
    /// How long a toast with Undo stays.
    static let undoDuration: TimeInterval = 5

    /// `text` split at its first " · " into the title and the detail.
    init(_ text: String, kind: ToastKind = .info, undo: (@MainActor () -> Void)? = nil, host: ToastHostID = .main) {
        if let r = text.range(of: " · ") {
            title = String(text[..<r.lowerBound])
            detail = String(text[r.upperBound...])
        } else {
            title = text
            detail = nil
        }
        self.kind = kind
        self.undo = undo
        self.host = host
    }

    /// The whole text, as it was given.
    var text: String { detail.map { "\(title) · \($0)" } ?? title }
    var duration: TimeInterval { undo == nil ? Self.infoDuration : Self.undoDuration }

    static func == (a: Toast, b: Toast) -> Bool { a.id == b.id }
}

/// The app's one toast system (design §32): one toast at a time; a new
/// one replaces the one showing, `enqueue` waits for it. Hovering pauses
/// the countdown; Undo runs the toast's undo and dismisses it.
@MainActor
@Observable
final class ToastCenter {
    private(set) var current: Toast?
    /// The countdown is held (the pointer is on the toast).
    private(set) var paused = false

    /// Seconds on a monotonic clock (tests pass their own).
    @ObservationIgnored let clock: () -> TimeInterval
    @ObservationIgnored private var queue: [Toast] = []
    /// When the countdown last (re)started, and how much ran before.
    @ObservationIgnored private var startedAt: TimeInterval = 0
    @ObservationIgnored private var elapsedBefore: TimeInterval = 0
    @ObservationIgnored private var timer: Task<Void, Never>?

    init(clock: @escaping () -> TimeInterval = { ProcessInfo.processInfo.systemUptime }) {
        self.clock = clock
    }

    /// Show `toast` now, in place of the one showing (and of any waiting).
    func show(_ toast: Toast) {
        queue.removeAll()
        present(toast)
    }

    /// Show `text` with no Undo (2.6 s).
    func info(_ text: String, kind: ToastKind = .info, host: ToastHostID = .main) {
        show(Toast(text, kind: kind, host: host))
    }

    /// Show `toast` after the one showing (now when none is).
    func enqueue(_ toast: Toast) {
        if current == nil { present(toast) } else { queue.append(toast) }
    }

    /// Seconds left before the toast showing goes.
    func remaining(at now: TimeInterval? = nil) -> TimeInterval {
        guard let current else { return 0 }
        let ran = elapsedBefore + (paused ? 0 : (now ?? clock()) - startedAt)
        return max(0, current.duration - ran)
    }

    /// The countdown line's length, 1 → 0.
    func fraction(at now: TimeInterval? = nil) -> Double {
        guard let current, current.duration > 0 else { return 0 }
        return remaining(at: now) / current.duration
    }

    /// The pointer entered the toast: hold the countdown.
    func pause() {
        guard current != nil, !paused else { return }
        elapsedBefore += clock() - startedAt
        paused = true
        timer?.cancel()
    }

    /// The pointer left: run the rest of the countdown.
    func resume() {
        guard current != nil, paused else { return }
        paused = false
        startedAt = clock()
        schedule()
    }

    /// The close button, or the countdown ran out: the next waiting toast.
    func dismiss() {
        timer?.cancel()
        current = nil
        paused = false
        if !queue.isEmpty { present(queue.removeFirst()) }
    }

    /// Undo: dismiss the toast and run its undo.
    func undo() {
        guard let undo = current?.undo else { return }
        dismiss()
        undo()
    }

    /// Dismiss the toast when its time is up (the timer calls it).
    func tick() {
        guard current != nil, !paused else { return }
        // A timer that woke a hair early sleeps the rest.
        if remaining() > 0.01 {
            schedule()
            return
        }
        dismiss()
    }

    private func present(_ toast: Toast) {
        timer?.cancel()
        current = toast
        paused = false
        elapsedBefore = 0
        startedAt = clock()
        schedule()
    }

    private func schedule() {
        timer?.cancel()
        let left = remaining()
        timer = Task { [weak self] in
            try? await Task.sleep(for: .seconds(left))
            guard !Task.isCancelled else { return }
            self?.tick()
        }
    }
}
