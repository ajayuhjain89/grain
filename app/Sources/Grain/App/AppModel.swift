import AppKit
import Foundation
import Observation

/// The app's state shared by its windows.
@MainActor
@Observable
final class AppModel {
    let launchArgs: LaunchArgs
    /// Grain's folder: snapshots and the action log.
    let dataDir: URL
    private var smokeDone = false

    init(launchArgs: LaunchArgs = .current) {
        self.launchArgs = launchArgs
        dataDir = launchArgs.dataDir ?? URL.applicationSupportDirectory.appending(
            path: "Grain", directoryHint: .isDirectory)
    }

    /// The first window appeared: under `-GrainSmoke YES`, write the smoke
    /// marker and quit.
    func windowAppeared() {
        guard launchArgs.smoke, !smokeDone else { return }
        smokeDone = true
        do {
            try FileManager.default.createDirectory(at: dataDir, withIntermediateDirectories: true)
            try Data("smoke-ok\n".utf8).write(to: dataDir.appending(path: "smoke-ok"))
        } catch {
            FileHandle.standardError.write(Data("Grain: couldn't write the smoke marker: \(error)\n".utf8))
        }
        NSApplication.shared.terminate(nil)
    }
}
