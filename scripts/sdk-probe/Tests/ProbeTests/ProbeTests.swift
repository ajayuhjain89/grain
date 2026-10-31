// Run by `make doctor` through scripts/swift-test.sh: passes when the Swift
// Testing macro plugin is found.
import Testing
@testable import Probe

@Test func observableModelCounts() {
    let model = ProbeModel()
    model.count += 1
    #expect(model.count == 1)
}
