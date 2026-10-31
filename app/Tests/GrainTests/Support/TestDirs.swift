import Foundation

/// Folders for tests that write real files.
enum TestDirs {
    /// A new, empty folder under the system temp dir (for data dirs).
    static func temp() -> URL {
        FileManager.default.temporaryDirectory.appending(path: "grain-test-\(UUID().uuidString)",
                                                         directoryHint: .isDirectory)
    }

    /// A path for a fixture tree, not yet created, under the repository's
    /// `build.noindex/test-fixtures/`. Not under the system temp dir: the
    /// engine classifies everything below `/private/var/folders` as
    /// "Temporary files", so a fixture there would have no Videos.
    static func fixture() -> URL {
        buildDir.appending(path: "test-fixtures/\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    /// The repository's `build.noindex/`, from this file's own path
    /// (…/app/Tests/GrainTests/Support/TestDirs.swift).
    static var buildDir: URL {
        var repo = URL(filePath: #filePath)
        for _ in 0..<5 { repo.deleteLastPathComponent() }
        return repo.appending(path: "build.noindex", directoryHint: .isDirectory)
    }

    /// Remove a folder a test made (tests only; the app never deletes).
    static func remove(_ url: URL) {
        try? FileManager.default.removeItem(at: url)
    }
}
