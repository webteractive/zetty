import Foundation

/// Whether a pane whose session runs an old zmx may be moved onto the bundled
/// one now (spec `2026-12-09-zmx-auto-migration-design.md`, section 2), or a
/// pane in zmx onto Zetty's server (`zetty migrate`, target `.server`).
///
/// Moving a pane starts a new session in its slot and ends the old one, so
/// whatever runs in it ends. Only a pane at rest moves on its own: an idle
/// shell with no jobs (the screen is replayed), or a Claude its hooks prove
/// at rest with an empty prompt box, which is resumed on the same
/// conversation. Everything else waits for the user to finish, or for
/// `zetty zmx migrate --force`.
public enum ZmxMigrationPolicy {
    /// How long the focused pane must have had no key before it may move.
    public static let typingQuietPeriod: TimeInterval = 30
    /// How long a pane whose move failed is left alone by the automatic pass.
    public static let backoff: TimeInterval = 300
    /// The slow pass that catches a missed idle event, while any stale pane
    /// is left.
    public static let fallbackInterval: TimeInterval = 60

    /// What is known about one pane.
    public struct Pane: Equatable, Sendable {
        /// The zmx version its session runs; nil when unknown (new since
        /// launch, so on the bundled copy).
        public var sessionVersion: String?
        public var bundledVersion: String?
        /// The foreground probe: nil not read, "" an idle shell.
        public var foreground: String?
        /// The hook status, never the displayed one.
        public var agentStatus: AgentStatus?
        /// The foreground program has a command of its own still running
        /// (`ForegroundProcess.hasDetachedWork`).
        public var hasBackgroundWork: Bool
        /// A shell at its prompt has jobs on its terminal, running in the
        /// background or stopped (`ForegroundProcess.shellHasJobs`).
        public var shellHasJobs: Bool
        /// An agent's prompt box reads empty (`PromptBox.boxIsEmpty`): no
        /// draft, and no question's menu in its place. nil when not read.
        public var promptBoxEmpty: Bool?
        /// An agent pane has a conversation it can be resumed on.
        public var resumable: Bool
        /// It is the pane keys go to.
        public var isFocused: Bool
        /// Seconds since a key last reached it, nil when none has.
        public var sinceKeyInput: TimeInterval?
        /// Another Mac shows it (`RemoteServer`).
        public var remoteViewer: Bool
        public var projectHibernated: Bool
        public var scratch: Bool
        /// No zmx here can reach its session.
        public var unreachable: Bool
        /// A restart, handoff, wake or earlier move is working on it.
        public var jobInFlight: Bool
        /// Its last move failed a short while ago.
        public var backingOff: Bool

        public init(sessionVersion: String?, bundledVersion: String?, foreground: String?,
                    agentStatus: AgentStatus? = nil, hasBackgroundWork: Bool = false,
                    shellHasJobs: Bool = false, promptBoxEmpty: Bool? = nil,
                    resumable: Bool = false, isFocused: Bool = false, sinceKeyInput: TimeInterval? = nil,
                    remoteViewer: Bool = false, projectHibernated: Bool = false, scratch: Bool = false,
                    unreachable: Bool = false, jobInFlight: Bool = false, backingOff: Bool = false) {
            self.sessionVersion = sessionVersion
            self.bundledVersion = bundledVersion
            self.foreground = foreground
            self.agentStatus = agentStatus
            self.hasBackgroundWork = hasBackgroundWork
            self.shellHasJobs = shellHasJobs
            self.promptBoxEmpty = promptBoxEmpty
            self.resumable = resumable
            self.isFocused = isFocused
            self.sinceKeyInput = sinceKeyInput
            self.remoteViewer = remoteViewer
            self.projectHibernated = projectHibernated
            self.scratch = scratch
            self.unreachable = unreachable
            self.jobInFlight = jobInFlight
            self.backingOff = backingOff
        }
    }

    /// Who is asking.
    public enum Mode: Equatable, Sendable {
        /// The pass Zetty runs on its own (`zetty-zmx-auto-migrate`).
        case automatic
        /// `zetty zmx migrate`: the idle rule, without the typing wait or
        /// the backoff.
        case manual
        /// `zetty zmx migrate --force`: busy panes move too, ending what they
        /// run. An agent still needs a conversation to resume.
        case forced
    }

    /// Where the pane moves to.
    public enum Target: Equatable, Sendable {
        /// The bundled zmx: only a pane on another version moves.
        case bundledZmx
        /// Zetty's server (`zetty migrate`): any pane in zmx, whatever its
        /// version; the rest of the rules are the same.
        case server
    }

    public enum Verdict: Equatable, Sendable {
        /// Already on the bundled zmx (or there is none to move to).
        case current
        /// Move it; `resume` types the agent's resume line into the new pane.
        case move(resume: Bool)
        case wait(Reason)
    }

    public enum Reason: Equatable, Sendable, CustomStringConvertible {
        case unreachable
        case scratch
        case hibernated
        case remoteViewer
        case typing
        case busy(String)
        case unprobed
        case noConversation
        case inFlight
        case backingOff
        case draft
        case jobs

        public var description: String {
            switch self {
            case .unreachable: return "its zmx is gone, so nothing can reach the session"
            case .scratch: return "a scratch terminal, which ends at quit anyway"
            case .hibernated: return "its project is hibernated; it wakes on the bundled zmx"
            case .remoteViewer: return "another Mac is showing it"
            case .typing: return "it is being typed in"
            case .busy(let command): return "busy (\(command))"
            case .unprobed: return "what runs in it could not be read"
            case .noConversation: return "its agent has no conversation to resume"
            case .inFlight: return "a restart, handoff or move is already working on it"
            case .backingOff: return "its last move failed; trying again in a few minutes"
            case .draft: return "its agent has a draft or a question waiting"
            case .jobs: return "its shell has jobs running or stopped"
            }
        }
    }

    public static func decide(_ pane: Pane, mode: Mode, target: Target = .bundledZmx) -> Verdict {
        if target == .bundledZmx {
            guard let bundled = pane.bundledVersion, let version = pane.sessionVersion, version != bundled else {
                return .current
            }
        }
        if pane.unreachable { return .wait(.unreachable) }
        if pane.scratch { return .wait(.scratch) }
        if pane.projectHibernated { return .wait(.hibernated) }
        if pane.jobInFlight { return .wait(.inFlight) }
        if pane.remoteViewer { return .wait(.remoteViewer) }
        if mode == .automatic, pane.backingOff { return .wait(.backingOff) }
        // A whole-Mac `zetty migrate` runs while you keep working, so a pane
        // being typed in waits there in every mode (--force is about busy).
        if mode == .automatic || target == .server,
           pane.isFocused, let since = pane.sinceKeyInput, since < typingQuietPeriod {
            return .wait(.typing)
        }
        guard let foreground = pane.foreground else { return .wait(.unprobed) }
        if foreground.isEmpty {
            return pane.shellHasJobs && mode != .forced ? .wait(.jobs) : .move(resume: false)
        }
        if AgentRegistry.match(command: foreground) != nil {
            if mode != .forced {
                // The hibernation rule, not a second one: a Claude its hooks
                // prove at rest, with nothing of its own still running.
                let quiet = HibernationEligibility.handsOffQuietly(.init(
                    foreground: foreground, agentStatus: pane.agentStatus,
                    hasBackgroundWork: pane.hasBackgroundWork))
                guard quiet else { return .wait(.busy(foreground)) }
                guard pane.resumable else { return .wait(.noConversation) }
                // The status alone cannot tell a Claude idle at its prompt
                // from one asking permission; the box can (a question puts a
                // menu in its place). A draft would be lost too.
                guard let empty = pane.promptBoxEmpty else { return .wait(.unprobed) }
                guard empty else { return .wait(.draft) }
            }
            return pane.resumable ? .move(resume: true) : .wait(.noConversation)
        }
        return mode == .forced ? .move(resume: false) : .wait(.busy(foreground))
    }
}
