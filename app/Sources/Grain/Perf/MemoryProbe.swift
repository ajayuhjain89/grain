import Darwin
@preconcurrency import GrainFFI

/// The app's memory (spec §5: the UI under 150 MB beside the engine).
enum MemoryProbe {
    /// The process's physical footprint (`task_info(TASK_VM_INFO)
    /// .phys_footprint`), what Activity Monitor shows as Memory.
    static func footprint() -> UInt64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let kr = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return kr == KERN_SUCCESS ? info.phys_footprint : 0
    }

    /// The engine's heap bytes in `report`: index, search, derived data
    /// and projections.
    static func engineBytes(_ report: MemoryReport) -> UInt64 {
        report.indexBytes &+ report.searchBytes &+ report.derivedBytes &+ report.projectionBytes
    }

    /// The UI's share: the footprint less what the engine holds.
    static func uiBytes(footprint: UInt64 = footprint(), engine report: MemoryReport) -> UInt64 {
        footprint.saturatingSubtract(engineBytes(report))
    }

    /// The same, asking `engine` for its report.
    static func uiBytes(engine: any EngineAPI) async -> UInt64? {
        guard let report = try? await engine.memoryReport() else { return nil }
        return uiBytes(engine: report)
    }
}
