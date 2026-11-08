import AppKit
import SwiftUI
@preconcurrency import GrainFFI

/// What a right-click menu entry does.
enum ContextAction: Hashable, Sendable {
    /// Zoom into a level; open a file in its app.
    case open
    /// Zoom into a level and show it as a list.
    case showAsList
    /// Pin the inspector on a block that zooms (a click locks only blocks
    /// that don't zoom; Task 30).
    case lockInspector
    case reveal
    case copyPath
    case exclude
    case trash
}

/// One line of the right-click menu.
enum ContextItem: Equatable, Sendable {
    /// "{name} · {size}", greyed.
    case header(String)
    case action(ContextAction, title: String, enabled: Bool)
    case divider
}

/// The right-click menu on a block or a row (design §27): Open, Show as
/// list, then Reveal in Finder, Copy path and Exclude from scans, then
/// Move to Trash, which for protected and managed items is the greyed
/// "Protected" or "Managed by macOS". Virtual levels (categories, groups,
/// owners, "N more") have nothing on disk: no Reveal, Copy path, Exclude
/// or Trash.
enum ContextMenu {
    /// What the menu needs to know about a block or a row.
    struct Subject: Equatable, Sendable {
        var name: String
        var bytes: UInt64
        /// The level it opens; 0 for a file.
        var view: UInt64
        /// `nil` for a virtual level.
        var node: NodeRef?
        var safety: GrainSafety?
        /// Free and Unscanned get no menu.
        var hasMenu = true
        /// Opening it shows something (not an empty folder, Unattributed).
        var hasChildren = true

        var zooms: Bool { view != 0 && hasChildren }
        var isVirtual: Bool { node == nil }
        var isFolder: Bool { node != nil && view != 0 }
    }

    static func items(for block: MapBlock, binary: Bool = false) -> [ContextItem] {
        items(for: subject(block), binary: binary)
    }

    static func items(for row: ChildRow, binary: Bool = false) -> [ContextItem] {
        items(for: subject(row), binary: binary)
    }

    static func subject(_ b: MapBlock) -> Subject {
        Subject(name: b.name, bytes: b.bytes, view: b.view, node: b.node, safety: GrainSafety(rawValue: b.safety),
                hasMenu: b.kind.opens, hasChildren: b.hasChildren)
    }

    static func subject(_ r: ChildRow) -> Subject {
        Subject(name: r.name, bytes: r.bytes, view: r.view, node: r.node, safety: GrainSafety(rawValue: r.safety),
                hasChildren: r.hasChildren)
    }

    static func items(for s: Subject, binary: Bool = false) -> [ContextItem] {
        guard s.hasMenu else { return [] }
        var out: [ContextItem] = [.header("\(s.name) · \(ByteFormat.string(s.bytes, binary: binary))")]
        if s.zooms || !s.isVirtual { out.append(.action(.open, title: "Open", enabled: true)) }
        if s.zooms {
            out.append(.action(.showAsList, title: "Show as list", enabled: true))
            out.append(.action(.lockInspector, title: "Lock Inspector", enabled: true))
        }
        guard !s.isVirtual else { return out }
        out.append(.divider)
        out.append(.action(.reveal, title: "Reveal in Finder", enabled: true))
        out.append(.action(.copyPath, title: "Copy path", enabled: true))
        if s.isFolder { out.append(.action(.exclude, title: "Exclude from scans", enabled: true)) }
        out.append(.divider)
        switch s.safety {
        case .protected: out.append(.action(.trash, title: "Protected", enabled: false))
        case .managed: out.append(.action(.trash, title: "Managed by macOS", enabled: false))
        default: out.append(.action(.trash, title: "Move to Trash", enabled: true))
        }
        return out
    }
}

/// The menu's SwiftUI content.
struct ContextMenuContent: View {
    let items: [ContextItem]
    let perform: (ContextAction) -> Void

    var body: some View {
        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
            switch item {
            case let .header(text):
                Text(text)
            case .divider:
                Divider()
            case let .action(action, title, enabled):
                Button(title) { perform(action) }
                    .disabled(!enabled)
            }
        }
    }
}

// MARK: - the actions that need the app

extension AppModel {
    /// The real path of `node` from the index; `nil` (and a toast) when it
    /// is stale or gone.
    func existingPath(_ node: NodeRef, name: String) async -> String? {
        guard let engine else { return nil }
        let path = try? await engine.nodePath(node: node)
        guard let path, FileManager.default.fileExists(atPath: path) else {
            showInfo("Couldn't find \(name). It may have changed since the scan.")
            return nil
        }
        return path
    }

    /// `path` as Finder shows it: without the Data volume's
    /// `/System/Volumes/Data` in front (a whole-disk scan's real paths
    /// have it; the firmlinks make both name the same item).
    static func shownPath(_ path: String) -> String {
        let data = "/System/Volumes/Data"
        if path == data { return "/" }
        return path.hasPrefix(data + "/") ? String(path.dropFirst(data.count)) : path
    }

    /// Copy path: `node`'s path as Finder shows it on the pasteboard, then
    /// "Path copied".
    func copyPath(_ node: NodeRef, name: String, pasteboard: NSPasteboard = .general) async {
        guard let path = await existingPath(node, name: name) else { return }
        pasteboard.clearContents()
        pasteboard.setString(Self.shownPath(path), forType: .string)
        showInfo("Path copied", kind: .copy)
    }

    /// Exclude from scans: add `node`'s folder to the excluded folders,
    /// with Undo in the toast.
    func exclude(_ node: NodeRef, name: String) async {
        guard let engine, let real = try? await engine.nodePath(node: node) else {
            showInfo("Couldn't find \(name). It may have changed since the scan.")
            return
        }
        // Settings lists it as Finder shows it; a scan matches both forms.
        let path = Self.shownPath(real)
        let settings = settings
        var undo: (@MainActor () -> Void)?
        if settings.exclude(path) {
            undo = { settings.include(path) }
        }
        showInfo("\(name) won't be scanned again", kind: .exclude, undo: undo)
    }

    /// Open a file in its app.
    func openFile(_ node: NodeRef, name: String, open: (URL) -> Void = { NSWorkspace.shared.open($0) }) async {
        guard let path = await existingPath(node, name: name) else { return }
        open(URL(filePath: path))
    }
}
