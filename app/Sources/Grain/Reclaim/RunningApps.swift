import AppKit

/// Which apps are running, for the running-app guard (spec §5.2): an item
/// that belongs to an open app isn't trashed until the app quits.
protocol RunningApps: Sendable {
    /// The bundle ids of the running apps.
    func running() -> Set<String>
    /// Yields whenever an app launches or quits. One stream per call.
    func changes() -> AsyncStream<Void>
}

/// `NSWorkspace`'s running apps and its launch / quit notifications.
struct SystemRunningApps: RunningApps {
    func running() -> Set<String> {
        Set(NSWorkspace.shared.runningApplications.compactMap(\.bundleIdentifier))
    }

    func changes() -> AsyncStream<Void> {
        AsyncStream { continuation in
            let center = NSWorkspace.shared.notificationCenter
            let names = [NSWorkspace.didLaunchApplicationNotification, NSWorkspace.didTerminateApplicationNotification]
            let tokens = names.map { name in
                center.addObserver(forName: name, object: nil, queue: nil) { _ in continuation.yield() }
            }
            nonisolated(unsafe) let held = tokens
            continuation.onTermination = { _ in
                for token in held { center.removeObserver(token) }
            }
        }
    }
}
