import Foundation

/// Whether a pane's agent can be picked up where it left off, and with what.
///
/// One entry point, deliberately: the answer to "does this harness support
/// resume" is `RestartRecovery.resumeCommand` returning non-nil, and nothing
/// else. A separate `supports(_:)` predicate would be a second list to keep in
/// step with the grammar, and the two would disagree the moment a harness was
/// added — offering a button that types a command the builder refuses to make.
public enum AgentResume {

    /// The line that resumes this pane's agent, or nil when it cannot be.
    ///
    /// nil covers every reason at once: no agent detected, a harness with no
    /// verified resume grammar (opencode, aider, gemini, hermes), no session id
    /// yet, or an id that fails validation. Callers show the control exactly
    /// when this is non-nil, so an offered action can never fail to build.
    ///
    /// `login` pins the login the harness comes back under; see
    /// `RestartRecovery.resumeCommand`.
    public static func command(for state: AgentState,
                               login: ResumeLogin = .inherited) -> String? {
        guard let kind = state.kind, let session = state.session else { return nil }
        return RestartRecovery.resumeCommand(agent: kind, sessionID: session.id,
                                             cwd: session.cwd, environment: login.environment,
                                             unsetting: login.unsetting)
    }

    /// How this harness is made to quit cleanly, or nil when it has no known
    /// way.
    ///
    /// A restart ends the agent INSIDE the live pane and waits for it to go,
    /// rather than killing the pane, so the zmx session, and with it the
    /// pane's scrollback, survives. nil is a refusal, never a guess: a wrong
    /// line leaves the agent running with a stray message in its prompt.
    ///
    /// Measured 2026-12-10. Claude on SIGTERM shuts down exactly as on
    /// `/exit` (same "Resume this session with" line, terminal restored), and
    /// a signal does not care what its box holds: a typed `/exit` joined a
    /// draft and was SENT with it, and mid-turn it was queued into the turn as
    /// text. Codex on SIGTERM or SIGINT dies on the spot with its alternate
    /// screen, mouse tracking and kitty keyboard flags still on, so it is
    /// typed out of, into a composer cleared first (the core's `relaunch.rs`).
    public static func quit(for kind: AgentKind) -> AgentQuit? {
        switch kind {
        case .claude: return .terminate
        case .codex:  return .typed("/quit")
        default:      return nil
        }
    }

    /// Whether a restart can be driven end to end: a way out AND a way back.
    public static func canRestart(_ kind: AgentKind) -> Bool {
        quit(for: kind) != nil
            && RestartRecovery.resumeCommand(agent: kind, sessionID: "probe", cwd: "/") != nil
    }
}

/// The way a harness is made to quit (`AgentResume.quit`).
public enum AgentQuit: Equatable, Sendable {
    /// SIGTERM to the agent's own process.
    case terminate
    /// This line, typed into an input box cleared first, then Enter.
    case typed(String)
}
