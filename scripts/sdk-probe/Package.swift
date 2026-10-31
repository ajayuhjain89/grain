// swift-tools-version: 6.0
// A tiny SwiftUI app that `make doctor` builds to find an SDK whose SwiftUI
// macro plugins work (`@State`), and tests to check that Swift Testing runs.
import PackageDescription

let package = Package(
    name: "Probe",
    platforms: [.macOS(.v15)],
    targets: [
        .executableTarget(name: "Probe", path: "Sources/Probe"),
        .testTarget(name: "ProbeTests", dependencies: ["Probe"], path: "Tests/ProbeTests"),
    ]
)
