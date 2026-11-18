#if DEBUG
import Foundation
import os

/// One thing the UI audit found wrong on a screen (Task 40).
struct AuditIssue: Codable, Equatable, Sendable {
    enum Kind: String, Codable, Sendable {
        /// Text cut off: a map label leaving its block, or a SwiftUI `Text`
        /// wrapping past its frame or truncated on one line.
        case clipped
        /// A block label line under 4.5:1 on what it sits on.
        case contrast
        /// The hover arrow meets a label's glyphs.
        case arrowOverlap
        /// The inspector panel shows with nothing in it.
        case emptyInspector
        /// A word broken across two lines ("MATLAB_R2" / "026b"): a
        /// wrapping `Text` with a word wider than its frame, or a map label.
        case brokenWord
        /// A frame drawn in the other theme's colours after a switch.
        case staleColour
        /// Something that must always show (a screen's action) lies outside
        /// the window.
        case offWindow
    }

    var kind: Kind
    var screen: String
    var detail: String
}

/// What the audit saw: how many views it checked and what it found.
struct AuditReport: Codable, Equatable, Sendable {
    var views = 0
    var issues: [AuditIssue] = []
}

/// The UI audit (Task 40): the map's frames, the probed `Text`s, the
/// inspector and the theme report here, per screen, while auditing is on;
/// the offscreen tests and the DEBUG in-app pass (`-GrainUIAudit`) then
/// drain each screen's issues. Every issue is logged too.
@MainActor
final class UIAudit {
    static let shared = UIAudit()

    /// Off, nothing is recorded (and `.auditText()` adds no probes): the
    /// audit costs nothing outside its own runs. Set before the audited
    /// views are made.
    var isEnabled = false
    /// The screen being audited, which frames and probes report under.
    var screen = "app"

    private(set) var report = AuditReport()
    private var pending: [String: [AuditIssue]] = [:]
    /// The probed texts seen per screen, by probe id.
    private var texts: [String: Set<String>] = [:]
    /// The probed texts' strings seen per screen, where they could be read
    /// (render tests check what a view says).
    private var strings: [String: Set<String>] = [:]
    /// Each probed text's last verdict per screen, by probe id (and
    /// instance).
    private var textClipped: [String: [String: (id: String, verdict: TextVerdict)]] = [:]
    private let log = Logger(subsystem: "dev.grain.Grain", category: "audit")

    /// A map frame: every label inside its block; every shown label line
    /// at 4.5:1 on what it sits on (hovered fills included); no hover
    /// arrow over glyphs.
    func record(frame: FrameRecord, screen: String) {
        guard isEnabled else { return }
        for entry in frame.labels where entry.label.tier != .none {
            let name = entry.label.lines.first?.text ?? "?"
            if entry.label.clipped {
                let lines = entry.label.lines.map { "\($0.text)@\(Int($0.frame.minY))+\(Int($0.frame.height))w\(Int($0.frame.width))" }
                add(.clipped, screen, "map label \"\(name)\" (\(entry.label.tier)) leaves its \(Int(entry.rect.width))×\(Int(entry.rect.height)) block: \(lines.joined(separator: " | "))")
            }
            if entry.label.splitWord {
                add(.brokenWord, screen, "map label \"\(name)\" breaks a word across lines")
            }
            if entry.hovered, entry.label.overlapsArrow {
                add(.arrowOverlap, screen, "hover arrow over \"\(name)\"")
            }
            guard !entry.dimmed else { continue }
            for line in entry.label.lines {
                let ink = FrameRecord.ink(of: line, in: entry)
                for bg in frame.backgrounds(of: entry) {
                    let ratio = Contrast.ratio(ink, bg)
                    if ratio < 4.5 {
                        add(.contrast, screen, String(format: "\"%@\" line \"%@\" %.2f:1 in %@", name, line.text,
                                                      ratio, "\(frame.theme)"))
                    }
                }
            }
        }
    }

    /// The themes of the map frames drawn since `clearFrames()`, in order
    /// (the in-app pass watches a theme switch play out).
    private(set) var frames: [ThemeID] = []

    /// A map frame was drawn in `theme`.
    func frameDrawn(_ theme: ThemeID) {
        guard isEnabled else { return }
        frames.append(theme)
    }

    func clearFrames() {
        frames = []
    }

    /// A probed `Text` (`.auditText()`) was laid out. A text is judged by
    /// its last layout when the screen is drained: a frame on its way to
    /// its final size (a label that just changed) doesn't count.
    /// `instance` tells the texts of one `ForEach` apart.
    func recordText(id: String, verdict: TextVerdict, screen: String, instance: ObjectIdentifier? = nil,
                    string: String? = nil) {
        guard isEnabled else { return }
        texts[screen, default: []].insert(id)
        if let string { strings[screen, default: []].insert(string) }
        let key = instance.map { "\(id)#\($0.hashValue)" } ?? id
        textClipped[screen, default: [:]][key] = (id, verdict)
    }

    /// A probed `Text`, cut off or not (the tests).
    func recordText(id: String, clipped: Bool, screen: String, instance: ObjectIdentifier? = nil) {
        recordText(id: id, verdict: clipped ? .clipped : .fine, screen: screen, instance: instance)
    }

    /// The inspector on a screen: `empty` is an issue (§29: the panel never
    /// shows empty; with nothing to show it and its toggle hide).
    func recordInspector(empty: Bool, screen: String) {
        guard isEnabled, empty else { return }
        add(.emptyInspector, screen, "the inspector shows with nothing in it")
    }

    /// A frame after a theme switch was drawn in `drawn`, the app in
    /// `expected`.
    func recordTheme(expected: ThemeID, drawn: ThemeID, screen: String) {
        guard isEnabled, expected != drawn else { return }
        add(.staleColour, screen, "a \(drawn) frame drawn while the app is \(expected)")
    }

    /// `what` must lie inside a window of `size` (its content view, top-left
    /// origin); `frame` is `nil` when it never showed.
    func recordInWindow(_ what: String, frame: CGRect?, size: CGSize, screen: String) {
        guard isEnabled else { return }
        guard let frame else {
            add(.offWindow, screen, "\(what) never showed")
            return
        }
        let window = CGRect(origin: .zero, size: size).insetBy(dx: -0.5, dy: -0.5)
        if !window.contains(frame) {
            add(.offWindow, screen, "\(what) at \(frame) leaves the \(Int(size.width))×\(Int(size.height)) window")
        }
    }

    /// Record a colour sampled off screen against the one wanted.
    func recordPixel(_ what: String, got: RGBA, want: RGBA, screen: String) {
        guard isEnabled else { return }
        let off = max(abs(got.r - want.r), abs(got.g - want.g), abs(got.b - want.b)) * 255
        if off > 3 { add(.staleColour, screen, String(format: "%@ is %.0f/255 off its colour", what, off)) }
    }

    /// The ids of the probed texts laid out on `screen` so far.
    func textIDs(screen: String) -> Set<String> {
        texts[screen] ?? []
    }

    /// The strings of the probed texts laid out on `screen` so far.
    func shownStrings(screen: String) -> Set<String> {
        strings[screen] ?? []
    }

    /// `screen`'s issues since its last drain; counts one audited view.
    /// The probed texts stay (a theme switch moves no frame, so they
    /// don't report again) until `clear`.
    func drain(screen: String) -> [AuditIssue] {
        report.views += 1
        for (id, verdict) in (textClipped[screen] ?? [:]).values {
            switch verdict {
            case .clipped: add(.clipped, screen, "text at \(id) is cut off")
            case .brokenWord: add(.brokenWord, screen, "text at \(id) breaks a word across lines")
            case .fine: break
            }
        }
        return pending.removeValue(forKey: screen) ?? []
    }

    /// Forget `screen`'s issues so far without counting a view (before a
    /// state is shown).
    func clear(screen: String) {
        pending[screen] = nil
        texts[screen] = nil
        strings[screen] = nil
        textClipped[screen] = nil
    }

    /// Start over (the tests, between runs).
    func reset() {
        report = AuditReport()
        pending = [:]
        texts = [:]
        strings = [:]
        textClipped = [:]
    }

    private func add(_ kind: AuditIssue.Kind, _ screen: String, _ detail: String) {
        let issue = AuditIssue(kind: kind, screen: screen, detail: detail)
        // A probe or a frame reports again on every layout: once is enough.
        guard pending[screen]?.contains(issue) != true else { return }
        pending[screen, default: []].append(issue)
        report.issues.append(issue)
        log.error("\(screen, privacy: .public): \(kind.rawValue, privacy: .public): \(detail, privacy: .public)")
    }
}
#endif
