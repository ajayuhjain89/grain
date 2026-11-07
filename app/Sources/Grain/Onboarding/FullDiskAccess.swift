import AppKit
import Darwin
import SwiftUI

/// Tells whether Grain can read everything on the disk.
protocol AccessProbe: Sendable {
    func hasFullDiskAccess() -> Bool
}

/// The real probe: macOS lets a process read the system TCC database only
/// with Full Disk Access, so opening it for reading is the test.
struct FullDiskAccess: AccessProbe {
    /// System Settings › Privacy & Security › Full Disk Access.
    static let settingsURL = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")!

    /// Readable only with Full Disk Access.
    static let protectedFile = "/Library/Application Support/com.apple.TCC/TCC.db"

    func hasFullDiskAccess() -> Bool {
        let fd = open(Self.protectedFile, O_RDONLY | O_CLOEXEC)
        guard fd >= 0 else { return false }
        close(fd)
        return true
    }

    /// Open the Full Disk Access pane of System Settings.
    @MainActor
    static func openSettings() {
        NSWorkspace.shared.open(settingsURL)
    }
}

/// The quiet banner above the map after a scan that couldn't read some
/// folders (design §10, spec §4).
struct PartialAccessBanner: View {
    static let message = "Some folders couldn't be read. Grant Full Disk Access"

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "lock.shield")
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(Tokens.ink2)
            Text(Self.message).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
            Spacer(minLength: 12)
            Button("Open Settings") { FullDiskAccess.openSettings() }
                .controlSize(.small)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 8))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Tokens.line, lineWidth: 0.5))
        .accessibilityElement(children: .combine)
    }
}
