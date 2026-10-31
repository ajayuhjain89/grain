// Built by `make doctor`, never run: it compiles only when the SDK's SwiftUI
// macro plugins (`@State`) and the Observation macros (`@Observable`) work.
import Observation
import SwiftUI

@Observable
final class ProbeModel {
    var count = 0
}

struct ProbeView: View {
    @State private var model = ProbeModel()

    var body: some View {
        Button("Count \(model.count)") { model.count += 1 }
    }
}

struct ProbeApp: App {
    var body: some Scene {
        WindowGroup { ProbeView() }
    }
}

ProbeApp.main()
