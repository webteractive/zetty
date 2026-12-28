import Foundation

/// What the app does with a window verb the server sends it over the app
/// link (`AppCall`, 7k): run its own `zetty <verb> <argv…>` from the
/// caller's folder, so the verb behaves as today's command does against
/// this app; or refuse it. No window verb reads the caller's pane
/// (`ZETTY_SURFACE` is read only by `run`, which is not one), so a verb
/// with no target acts on the focused pane, as today.
public enum ServerAppCalls {
    public enum Plan: Equatable, Sendable {
        case run(arguments: [String], cwd: String?)
        case refuse(String)
    }

    /// The verbs `zetty-rs` sends to the app (`AppRequest`).
    public static let verbs: Set<String> = [
        "view", "focus", "tiles", "edit", "reload", "config", "quit", "new-space", "rename-space",
        "remove-space", "move-to-space", "scratch", "scratch-clear", "handoff", "migrate",
    ]

    /// `pane` is the caller's (`$ZETTY_PANE`, else `$ZETTY_SURFACE`): only
    /// `migrate` reads it, as `--asker`, so it never moves the pane it runs
    /// in (the app runs the verb with its own environment).
    public static func plan(verb: String, argv: [String], cwd: String?, pane: String? = nil,
                            origin: String) -> Plan {
        // Other Macs keep their own path, with `RemoteRunPolicy` and the
        // serving opt-in, until Tailscale moves into the server.
        guard origin == "local" else {
            return .refuse("window verbs from another machine reach this Mac through Other Macs, not its server")
        }
        guard verbs.contains(verb) else {
            return .refuse("\(verb) is not one of the app's verbs")
        }
        if verb == "migrate", let pane, !pane.isEmpty {
            return .run(arguments: [verb] + argv + ["--asker", pane], cwd: cwd)
        }
        return .run(arguments: [verb] + argv, cwd: cwd)
    }

    /// What a failed verb printed, as the caller's error: trimmed, without
    /// the command's own "Zetty: " (`zetty-rs` names itself); nil if empty.
    public static func errorText(stderr: String) -> String? {
        var text = stderr.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.hasPrefix("Zetty: ") { text.removeFirst("Zetty: ".count) }
        return text.isEmpty ? nil : text
    }
}
