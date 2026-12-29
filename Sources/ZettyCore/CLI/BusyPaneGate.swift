import Foundation

/// Whether a destructive request that arrived over the control socket may go
/// ahead. The GUI asks the user in a dialog; the socket never can, because
/// `NSAlert.runModal` on the main thread stops every other zetty command until
/// someone clicks — which is how a ritual's `scratch-clear`, issued while its
/// own agent was still busy, froze the whole CLI.
public enum BusyPaneGate {

    public struct BusyPane: Equatable, Sendable {
        /// The pane's 8-hex short id, as `status` shows it.
        public var pane: String
        /// What is running in front of its shell.
        public var command: String

        public init(pane: String, command: String) {
            self.pane = pane
            self.command = command
        }
    }

    /// What ran in front of each preserved session when a request arrived,
    /// read for that request alone.
    ///
    /// The app's own map of foreground processes is refreshed by a poll that
    /// skips every tick while Zetty is not the active app, so it freezes
    /// exactly when agents and scripts call the CLI: a `sleep` started in a
    /// pane after Zetty lost focus read as a bare shell, and an unforced
    /// `hibernate` killed it. A gated request is therefore answered from
    /// this, taken off-main as it arrives.
    public enum Reading: Equatable, Sendable {
        /// Session name → foreground tool, "" for a bare shell. A session
        /// missing from it (a pane without a preserved session) falls back to
        /// the cached map, which is all there is for it. `detached` names the
        /// sessions whose foreground program still runs work of its own
        /// (`ForegroundProcess.detachedWork`).
        case taken([String: String], detached: Set<String> = [])
        /// `ps` failed or timed out. Busy cannot be known, so nothing that
        /// ends a session goes ahead unforced.
        case failed
    }

    /// One half of a request's reading: the zmx panes' or the server panes'.
    public enum ReadingPart: Equatable, Sendable {
        /// No pane of this kind to read.
        case nothing
        /// Session name → foreground tool, "" for a bare shell.
        case read([String: String])
        /// It had panes and could not read them.
        case unreadable
    }

    /// The two halves as one reading: either one unreadable fails it all,
    /// so no busy pane is ended for want of an answer; nil when neither had
    /// a pane to read.
    public static func reading(zmx: ReadingPart, server: ReadingPart,
                               detached: Set<String> = []) -> Reading? {
        if zmx == .unreadable || server == .unreadable { return .failed }
        var commands: [String: String] = [:]
        var any = false
        for case .read(let part) in [zmx, server] {
            any = true
            commands.merge(part) { _, new in new }
        }
        return any ? .taken(commands, detached: detached) : nil
    }

    /// What runs in front of the pane whose session is `session`: this
    /// request's reading when it has one, else the cached map's `cached`.
    public static func command(session: String, reading: Reading?, cached: String?) -> String? {
        if case .taken(let commands, _) = reading, let fresh = commands[session] { return fresh }
        return cached
    }

    /// Whether the program in front of `session` still runs work of its own,
    /// per this request's reading; nil when the reading does not cover it.
    public static func hasDetachedWork(session: String, reading: Reading?) -> Bool? {
        guard case .taken(let commands, let detached) = reading, commands[session] != nil else { return nil }
        return detached.contains(session)
    }

    /// The answer when the reading failed and nothing was forced.
    public static let unreadable =
        "could not read what is running in the panes — pass --force to close them anyway"

    /// nil to proceed; otherwise the error to answer the CLI with.
    public static func refusal(busy: [BusyPane], force: Bool) -> String? {
        guard !busy.isEmpty, !force else { return nil }
        let one = busy.count == 1
        let list = busy.map { "\($0.pane) (\($0.command))" }.joined(separator: ", ")
        return "\(busy.count) busy \(one ? "pane" : "panes"): \(list)"
            + " — pass --force to close \(one ? "it" : "them") anyway"
    }

    /// The answer when a restart would interrupt an agent mid-turn.
    /// Whether a hibernate somebody asked for may end this pane without
    /// asking: a Claude its hooks PROVE at rest, with nothing of its own still
    /// running, whose conversation is handed off rather than lost (Glen,
    /// 2026-10-18: "Idle claude should not be busy"). Codex is not, because
    /// its one hook cannot tell working from idle. The box is not read here:
    /// the handoff reads it before typing anything. The core's
    /// `busy::hands_off_quietly` is the same rule; this copy answers on main
    /// (the hibernate dialog, the zmx move's policy).
    public static func handsOffQuietly(foreground: String?, agentStatus: AgentStatus?,
                                       hasBackgroundWork: Bool) -> Bool {
        foreground == AgentKind.claude.rawValue
            && (agentStatus == .idle || agentStatus == .needsAttention) && !hasBackgroundWork
    }

    public static func agentMidTurn(pane: String) -> String {
        "the agent in pane \(pane) is running a turn — pass --force to restart it anyway"
    }

    /// Whether zettyd's refusal for `pane` is a declined restart or handoff
    /// (the core's two mid-turn wordings): the gutter asks to interrupt
    /// rather than showing an error.
    public static func isMidTurn(_ message: String, pane: String) -> Bool {
        message == agentMidTurn(pane: pane)
            || message == "the agent in pane \(pane) is running a turn — pass --force to interrupt it and hand off"
    }

    /// What a refusal from another Mac offers if forced, read back from the
    /// wording above (`refusal`, `agentMidTurn`, `unreadable`), with or
    /// without the `"<machine>: "` that `RemoteCommandOutcome` puts in front.
    /// Nil for anything else. The wording and this reader change together.
    /// `machineName`, when known, is stripped exactly, so a name that holds
    /// ": " itself still reads.
    public static func forceOffer(in message: String, machineName: String? = nil) -> RemoteForceOffer? {
        if let offer = offer(exactly: message) { return offer }
        if let machineName, message.hasPrefix(machineName + ": ") {
            return offer(exactly: String(message.dropFirst(machineName.count + 2)))
        }
        guard let colon = message.range(of: ": ") else { return nil }
        return offer(exactly: String(message[colon.upperBound...]))
    }

    private static func offer(exactly text: String) -> RemoteForceOffer? {
        if text == unreadable { return .unreadable }
        let midTurn = (prefix: "the agent in pane ", suffix: " is running a turn — pass --force to restart it anyway")
        if text.hasPrefix(midTurn.prefix), text.hasSuffix(midTurn.suffix) {
            let pane = String(text.dropFirst(midTurn.prefix.count).dropLast(midTurn.suffix.count))
            return isShortID(pane) ? .agentMidTurn(pane: pane) : nil
        }
        return busyList(in: text).map(RemoteForceOffer.busy)
    }

    /// `N busy pane[s]: id (command), … — pass --force to close it/them anyway`.
    private static func busyList(in text: String) -> [BusyPane]? {
        guard let head = text.range(of: " busy "), let count = Int(text[..<head.lowerBound]), count > 0 else { return nil }
        let one = count == 1
        let lead = " busy \(one ? "pane" : "panes"): "
        let tail = " — pass --force to close \(one ? "it" : "them") anyway"
        let afterCount = text[head.lowerBound...]
        guard afterCount.hasPrefix(lead), text.hasSuffix(tail) else { return nil }
        let list = String(afterCount.dropFirst(lead.count).dropLast(tail.count))
        // Items are "id (command)" joined by ", "; a command may itself hold
        // ", " or parentheses, so split only where the next item's id begins.
        var items: [String] = []
        var current = ""
        var rest = Substring(list)
        while !rest.isEmpty {
            if rest.hasPrefix(", "), !current.isEmpty, startsItem(rest.dropFirst(2)) {
                items.append(current); current = ""; rest = rest.dropFirst(2); continue
            }
            current.append(rest.removeFirst())
        }
        if !current.isEmpty { items.append(current) }
        let panes = items.compactMap { item -> BusyPane? in
            guard startsItem(Substring(item)), item.hasSuffix(")") else { return nil }
            let id = String(item.prefix(8))
            return BusyPane(pane: id, command: String(item.dropFirst(10).dropLast()))
        }
        return panes.count == items.count && panes.count == count ? panes : nil
    }

    private static func startsItem(_ text: Substring) -> Bool {
        text.count >= 10 && isShortID(String(text.prefix(8))) && text.dropFirst(8).hasPrefix(" (")
    }

    private static func isShortID(_ text: String) -> Bool {
        text.count == 8 && text.allSatisfy { $0.isHexDigit && !$0.isUppercase }
    }
}

/// A refusal that would go ahead if forced, offered back as "do it anyway?".
public enum RemoteForceOffer: Equatable, Sendable {
    /// Busy panes would close: each pane and what runs in it.
    case busy([BusyPaneGate.BusyPane])
    /// A restart would interrupt the agent in that pane mid-turn.
    case agentMidTurn(pane: String)
    /// That Mac couldn't tell what is running.
    case unreadable
}
