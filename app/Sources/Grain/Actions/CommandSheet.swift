import SwiftUI
@preconcurrency import GrainFFI

/// A command rule's run, asked from a detail view or a Junk files row
/// (spec §5.5): the plan (the exact command), the confirmation, the live
/// output, then what it freed or how it failed.
@MainActor
@Observable
final class CommandSheetModel: Identifiable {
    enum Phase: Equatable {
        /// `plan_command` is running.
        case planning
        /// Couldn't plan it (nothing to run any more, the tool is gone).
        case unplanned(String)
        /// Shows the exact command; Cancel or Run.
        case ready(CommandPlan)
        case running(CommandPlan)
        case done(CommandPlan, CommandResult)
    }

    let request: CommandRequest
    private(set) var phase: Phase = .planning
    @ObservationIgnored let runner: CommandRunner?
    @ObservationIgnored private let engine: (any EngineAPI)?
    @ObservationIgnored private var planned = false

    nonisolated var id: UUID { request.id }

    init(request: CommandRequest, app: AppModel, launcher: any ProcessLauncher = SystemProcessLauncher(),
         timeout: Duration = CommandRunner.timeout) {
        self.request = request
        engine = app.engine
        runner = app.engine.map { engine in
            CommandRunner(engine: engine, launcher: launcher, timeout: timeout) { [weak app] folder in
                await app?.commandRan(folder: folder)
            }
        }
    }

    /// Ask the engine for the exact command (once).
    func plan() async {
        guard !planned else { return }
        planned = true
        guard let engine else {
            phase = .unplanned("Grain has no index yet.")
            return
        }
        do {
            phase = .ready(try await engine.planCommand(ruleId: request.ruleId, items: request.items))
        } catch FfiError.Invalid(let message) where message == "nothing ticked" {
            phase = .unplanned("Nothing is ticked.")
        } catch {
            phase = .unplanned("There's nothing to run any more, or \(request.tool) isn't installed.")
        }
    }

    /// Run the planned command. Only from `.ready`.
    func run() async {
        guard case let .ready(plan) = phase, let runner else { return }
        phase = .running(plan)
        let result = await runner.run(plan)
        phase = .done(plan, result)
    }

    /// Stop the tool (D7): SIGTERM, SIGKILL after 5 s; the run then
    /// measures what it freed and Cleanup history records it as stopped.
    func stop() {
        runner?.stop()
    }

    /// Stop was pressed and the tool hasn't exited yet.
    var stopping: Bool { runner?.stopping == true }

    /// The sheet can close (Cancel, Done, Esc): not while the tool runs.
    var canClose: Bool {
        if case .running = phase { return false }
        return true
    }

    // MARK: - what the sheet says

    /// The tool's name: the plan's tool, else the request's.
    var tool: String {
        switch phase {
        case let .ready(p), let .running(p), let .done(p, _): URL(filePath: p.toolPath).lastPathComponent
        default: request.tool
        }
    }

    var title: String {
        switch phase {
        case .planning, .unplanned, .ready: "Run this command?"
        case .running: "Running \(tool)…"
        case let .done(_, result): Self.resultTitle(result, tool: tool)
        }
    }

    /// "Freed 3.0 GB", "Stopped · freed 1.2 GB", or "docker failed (exit 1)".
    static func resultTitle(_ result: CommandResult, tool: String, binary: Bool = false) -> String {
        if result.stopped {
            guard result.measured else { return "Stopped" }
            return "Stopped · freed \(ByteFormat.string(result.freed, binary: binary))"
        }
        guard result.succeeded else { return "\(tool) failed (exit \(result.exit))" }
        guard result.measured else { return "\(tool) finished" }
        return "Freed \(ByteFormat.string(result.freed, binary: binary))"
    }

    /// Under a result's title.
    func resultNote(_ result: CommandResult) -> [String] {
        var out: [String] = []
        if result.stopped {
            out.append("You stopped \(tool). What it removed before it stopped is gone.")
        } else if result.exit == SystemProcessLauncher.timedOut {
            out.append("It ran for more than 10 minutes, so Grain stopped it.")
        }
        if result.succeeded, !result.measured {
            out.append("Grain couldn't measure what it freed.")
        }
        if result.succeeded, request.ruleId.hasPrefix("docker.") {
            out.append(Self.dockerNote)
        }
        return out
    }

    static let dockerNote = "Docker may take a while to hand this space back to macOS."
    static let runningLine = "Running… Grain stops it after 10 minutes."
    static let stoppingLine = "Stopping…"
    static let cantUndo = "This can't be undone"

    /// "Affects 3 items"
    static func affects(_ plan: CommandPlan) -> String {
        plan.items.count == 1 ? "Affects 1 item" : "Affects \(plan.items.count) items"
    }

    /// Up to three item names, then "…".
    static func itemsLine(_ plan: CommandPlan) -> String {
        let names = plan.items.map(\.name)
        let shown = names.prefix(3).joined(separator: ", ")
        return names.count > 3 ? "\(shown), …" : shown
    }

    #if DEBUG
    /// The UI audit's sheet, without running anything.
    func auditSeed(_ phase: Phase, lines: [String] = [], stopping: Bool = false) {
        planned = true
        self.phase = phase
        runner?.auditSeed(lines: lines, stopping: stopping)
    }
    #endif
}

/// The command sheet (spec §5.5; the confirmation's card, mockup
/// `.csheet`): the exact command in a mono box, "Affects N items", "This
/// can't be undone", Cancel and Run; then the live output (its last 200
/// lines) and what it freed or how it failed.
struct CommandSheet: View {
    let model: CommandSheetModel
    var binary = false
    let close: () -> Void
    @FocusState private var runFocused: Bool

    var body: some View {
        ZStack(alignment: .top) {
            Color.black.opacity(0.24)
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture { if model.canClose { close() } }
                .accessibilityHidden(true)
            card
                .padding(.top, 110)
        }
        .task { await model.plan() }
    }

    private var card: some View {
        VStack(spacing: 0) {
            // The reclaim pages' tile language (design 2026-11-20): the
            // tile's colour says how it went.
            SymbolTile(symbol: icon, fill: AnyShapeStyle(tint.gradient), size: 52)
                .shadow(color: tint.opacity(0.35), radius: 8, y: 4)
                .padding(.bottom, 14)
            Text(title).auditText()
                .font(.system(size: 17, weight: .semibold))
                .monospacedDigit()
                .foregroundStyle(Tokens.ink)
                .multilineTextAlignment(.center)
            Text(model.request.title).auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .multilineTextAlignment(.center)
                .lineLimit(2)
                .padding(.top, 4)
            content
        }
        .padding(26)
        .frame(width: 480)
        .background(Tokens.pop.opacity(0.94), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(Tokens.line2, lineWidth: 0.5))
        .shadow(color: .black.opacity(0.3), radius: 40, y: 30)
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
    }

    private var icon: String {
        switch model.phase {
        case let .done(_, r): r.succeeded ? "checkmark" : r.stopped ? "stop.fill" : "exclamationmark.triangle.fill"
        default: "terminal.fill"
        }
    }

    /// Accent while asking and running, green when it worked, orange when
    /// stopped or failed.
    private var tint: Color {
        switch model.phase {
        case let .done(_, r): r.succeeded ? Color(nsColor: .systemGreen) : Color(nsColor: .systemOrange)
        default: Tokens.accent
        }
    }

    private var title: String {
        if case let .done(_, r) = model.phase { return CommandSheetModel.resultTitle(r, tool: model.tool, binary: binary) }
        return model.title
    }

    @ViewBuilder private var content: some View {
        switch model.phase {
        case .planning:
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("Preparing the command…").auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
            }
            .padding(.top, 16)
            closeButton("Cancel")
        case let .unplanned(why):
            Text("Couldn't prepare this command. \(why)").auditText()
                .font(.system(size: 12))
                .foregroundStyle(Tokens.ink2)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 14)
            closeButton("Close")
        case let .ready(plan):
            commandBox(plan)
            facts(plan)
            HStack(spacing: 10) {
                Button { close() } label: {
                    Text("Cancel").auditText().frame(maxWidth: .infinity)
                }
                .controlSize(.large)
                .keyboardShortcut(.cancelAction)
                Button { Task { await model.run() } } label: {
                    Text("Run").auditText().frame(maxWidth: .infinity)
                }
                .controlSize(.large)
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
                .focused($runFocused)
            }
            .padding(.top, 20)
            .onAppear { runFocused = true }
        case let .running(plan):
            commandBox(plan)
            outputBox(model.runner?.lines ?? [])
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(model.stopping ? CommandSheetModel.stoppingLine : CommandSheetModel.runningLine).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                Button { model.stop() } label: {
                    Text("Stop").auditText()
                }
                .controlSize(.large)
                .disabled(model.stopping)
                .help("Stops \(model.tool). What it already removed stays removed.")
            }
            .padding(.top, 16)
        case let .done(plan, result):
            ForEach(model.resultNote(result), id: \.self) { line in
                Text(line).auditText()
                    .font(.system(size: 12))
                    .foregroundStyle(Tokens.ink3)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 6)
            }
            commandBox(plan)
            if !result.output.isEmpty {
                outputBox(result.output.components(separatedBy: "\n"))
            }
            closeButton("Done")
        }
    }

    /// The exact command, selectable, in a mono box.
    private func commandBox(_ plan: CommandPlan) -> some View {
        Text(CommandText.line(tool: plan.toolPath, args: plan.args)).auditText()
            .font(.system(size: 12, design: .monospaced))
            .foregroundStyle(Tokens.ink)
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(10)
            .background(Tokens.hover, in: RoundedRectangle(cornerRadius: 8))
            .padding(.top, 14)
            .accessibilityLabel("Command: \(CommandText.line(tool: plan.toolPath, args: plan.args))")
    }

    /// "Affects N items" (and their names), "Stays: …", "This can't be
    /// undone".
    private func facts(_ plan: CommandPlan) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline) {
                Text(CommandSheetModel.affects(plan)).auditText().foregroundStyle(Tokens.ink2)
                Spacer()
                Text(ByteFormat.string(plan.estimated, binary: binary)).auditText()
                    .fontWeight(.semibold)
                    .monospacedDigit()
                    .foregroundStyle(Tokens.ink)
            }
            Text(CommandSheetModel.itemsLine(plan)).auditText(allowsTruncation: true)
                .foregroundStyle(Tokens.ink3)
                .lineLimit(2)
                .truncationMode(.tail)
            if let stays = model.request.stays {
                Text("Stays: \(stays)").auditText()
                    .foregroundStyle(Tokens.ink2)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 3)
            }
            Text(CommandSheetModel.cantUndo).auditText()
                .fontWeight(.semibold)
                .foregroundStyle(Tokens.ink)
                .padding(.top, 6)
        }
        .font(.system(size: 12))
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, 12)
    }

    /// The tool's output, its last lines, scrolled to the newest.
    private func outputBox(_ lines: [String]) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 1) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { i, line in
                        Text(line.isEmpty ? " " : line)
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(Tokens.ink2)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .id(i)
                    }
                }
                .textSelection(.enabled)
                .padding(8)
            }
            .frame(height: min(140, CGFloat(max(lines.count, 1)) * 15 + 18))
            .background(Tokens.hover.opacity(0.6), in: RoundedRectangle(cornerRadius: 8))
            .padding(.top, 10)
            .onChange(of: lines.count, initial: true) { _, n in
                if n > 0 { proxy.scrollTo(n - 1, anchor: .bottom) }
            }
            .accessibilityLabel("Output")
        }
    }

    private func closeButton(_ title: String) -> some View {
        HStack {
            Spacer()
            Button { close() } label: {
                Text(title).auditText().frame(minWidth: 90)
            }
            .controlSize(.large)
            .buttonStyle(.borderedProminent)
            .keyboardShortcut(.defaultAction)
        }
        .padding(.top, 20)
    }
}
