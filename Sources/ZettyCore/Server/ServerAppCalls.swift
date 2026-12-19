import Foundation

/// What the app does with a window verb the server sends it over the app
/// link (`AppCall`, 7k): run its own `zetty <verb> <argv…>` from the
/// caller's folder, in the caller's pane (`ZETTY_SURFACE`), so the verb
/// behaves as today's command does against this app; or refuse it.
public enum ServerAppCalls {
    public enum Plan: Equatable, Sendable {
        /// `answerFirst`: reply before running, as the app is gone after.
        case run(arguments: [String], cwd: String?, surface: String?, answerFirst: Bool)
        case refuse(String)
    }

    /// The verbs `zetty-rs` sends to the app (`AppRequest`).
    public static let verbs: Set<String> = [
        "view", "focus", "tiles", "edit", "reload", "quit", "new-space", "rename-space",
        "remove-space", "move-to-space", "scratch", "scratch-clear", "handoff",
    ]

    public static func plan(verb: String, argv: [String], cwd: String?, pane: String?,
                            origin: String) -> Plan {
        // Other Macs keep their own path, with `RemoteRunPolicy` and the
        // serving opt-in, until Tailscale moves into the server.
        guard origin == "local" else {
            return .refuse("window verbs from another machine reach this Mac through Other Macs, not its server")
        }
        guard verbs.contains(verb) else {
            return .refuse("\(verb) is not one of the app's verbs")
        }
        let asksHelp = argv.prefix { $0 != "--" }.contains { $0 == "--help" || $0 == "-h" }
        return .run(arguments: [verb] + argv, cwd: cwd, surface: surface(fromPane: pane),
                    answerFirst: verb == "quit" && !asksHelp)
    }

    /// What a failed verb printed, as the caller's error: trimmed, without
    /// the command's own "Zetty: " (`zetty-rs` names itself); nil if empty.
    public static func errorText(stderr: String) -> String? {
        var text = stderr.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.hasPrefix("Zetty: ") { text.removeFirst("Zetty: ".count) }
        return text.isEmpty ? nil : text
    }

    /// The caller's `$ZETTY_PANE` (the server's id: 32 hex digits, or a
    /// UUID) as the app's `ZETTY_SURFACE`; nil for anything else.
    public static func surface(fromPane pane: String?) -> String? {
        guard let pane else { return nil }
        if let uuid = UUID(uuidString: pane) { return uuid.uuidString }
        let hex = Array(pane)
        guard hex.count == 32, hex.allSatisfy(\.isHexDigit) else { return nil }
        let parts = [0..<8, 8..<12, 12..<16, 16..<20, 20..<32].map { String(hex[$0]) }
        return UUID(uuidString: parts.joined(separator: "-"))?.uuidString
    }
}
