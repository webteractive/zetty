import AppKit
import ZettyCore
import ZettyServer

/// Shows what the config core asks a window for: today, whether a repo's
/// startup commands may run (`StartupCommandPrompt`). The core is told
/// "shown" at once and gets the person's answer later as `window_answer`,
/// so no core thread waits on the main one. Quitting with the prompt open
/// leaves the core's ask declined (its close does that), so nothing runs.
final class WindowHost: @unchecked Sendable {
    private let core: @MainActor () -> AgentCore?
    private let window: @MainActor () -> NSWindow?

    /// Both are asked on main only.
    init(core: @escaping @MainActor () -> AgentCore?, window: @escaping @MainActor () -> NSWindow?) {
        self.core = core
        self.window = window
    }

    /// Runs on a core thread: never waits on main.
    func answer(_ request: JSONValue, ask: UInt64) -> HostReply {
        guard let data = try? JSONEncoder().encode(request),
              let asked = try? JSONDecoder().decode(WindowRequest.self, from: data)
        else { return .notShown }
        DispatchQueue.main.async { [self] in show(asked, ask: ask) }
        return .shown
    }

    @MainActor private func show(_ request: WindowRequest, ask: UInt64) {
        switch request {
        case .trustCommands(let projectName, let commands):
            StartupCommandPrompt.present(
                projectName: projectName,
                commands: commands.map { TemplateCommand(workingDir: $0.workingDir, command: $0.command) },
                over: window()
            ) { [core] run in
                core()?.config(.windowAnswer(ask: ask, answer: .trust(run: run))) { result in
                    if case .failure(let error) = result {
                        ZettyLog.lifecycle.error("startup commands: answer not delivered: \(error.message)")
                    }
                }
            }
        }
    }
}
