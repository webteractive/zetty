import Foundation
internal import ZettyClientC

// The agent core (zetty-agent-core, in the client library behind zcore_*),
// run by the app for its zmx panes. Every message mirrors
// `Server/crates/zetty-agent-core/src/bridge.rs`: JSON tagged by "type",
// snake_case keys, a field that is absent left out. One sample of each is
// in `Server/crates/zetty-agent-core/samples/`, which the tests decode.

/// Any JSON value: an agent report travels as the hook wrote it.
public enum JSONValue: Codable, Sendable, Equatable {
    /// A value `JSONSerialization` would write (strings, numbers, bools,
    /// arrays, dictionaries, `NSNull`); anything else is null.
    public init(any value: Any?) {
        switch value {
        case nil, is NSNull: self = .null
        // A Swift Bool bridges to CFBoolean, every other number does not.
        case let n as NSNumber where CFGetTypeID(n) == CFBooleanGetTypeID(): self = .bool(n.boolValue)
        case let n as NSNumber: self = .number(n.doubleValue)
        case let s as String: self = .string(s)
        case let a as [Any]: self = .array(a.map { JSONValue(any: $0) })
        case let o as [String: Any]: self = .object(o.mapValues { JSONValue(any: $0) })
        default: self = .null
        }
    }

    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    public init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let b = try? c.decode(Bool.self) { self = .bool(b) }
        else if let n = try? c.decode(Double.self) { self = .number(n) }
        else if let s = try? c.decode(String.self) { self = .string(s) }
        else if let a = try? c.decode([JSONValue].self) { self = .array(a) }
        else { self = .object(try c.decode([String: JSONValue].self)) }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let b): try c.encode(b)
        case .number(let n): try c.encode(n)
        case .string(let s): try c.encode(s)
        case .array(let a): try c.encode(a)
        case .object(let o): try c.encode(o)
        }
    }
}

extension AgentCore {
    /// Where the core keeps and reads its files.
    public struct Config: Codable, Sendable, Equatable {
        public var home: String
        public var handoffsDir: String
        public var transfersDir: String
        public var appAccounts: String
        public var serverAccounts: String
        /// The user's config file; nil for the usual place
        /// (`ZETTY_CONFIG_FILE`, else `~/.config/zetty/config`).
        public var configFile: String?
        /// The app's support folder (project settings, layouts, trust); nil
        /// for the usual place.
        public var appSupport: String?
        public init(home: String, handoffsDir: String, transfersDir: String,
                    appAccounts: String, serverAccounts: String,
                    configFile: String? = nil, appSupport: String? = nil) {
            self.home = home; self.handoffsDir = handoffsDir; self.transfersDir = transfersDir
            self.appAccounts = appAccounts; self.serverAccounts = serverAccounts
            self.configFile = configFile; self.appSupport = appSupport
        }
        enum CodingKeys: String, CodingKey {
            case home, handoffsDir = "handoffs_dir", transfersDir = "transfers_dir"
            case appAccounts = "app_accounts", serverAccounts = "server_accounts"
            case configFile = "config_file", appSupport = "app_support"
        }
    }

    public enum State: String, Codable, Sendable {
        case running, idle, needsAttention = "needs_attention", ended
    }

    public enum HibernateKind: String, Codable, Sendable { case manual, automatic }
    public enum WakeChoice: String, Codable, Sendable { case resume, fresh, shell }
    public enum HandoffMode: String, Codable, Sendable { case relaunch, briefOnly = "brief_only" }

    public struct SessionRef: Codable, Sendable, Equatable {
        public var id: String
        public var cwd: String?
        public init(id: String, cwd: String? = nil) { self.id = id; self.cwd = cwd }
    }

    /// What the app knows about a pane when a job is asked for.
    public struct PaneFacts: Codable, Sendable, Equatable {
        public var pane: String
        public var harness: String?
        public var status: State?
        public var session: SessionRef?
        public var spawnedAccount: String?
        public var runningAccount: String?
        public var cwd: String?
        public init(pane: String, harness: String? = nil, status: State? = nil, session: SessionRef? = nil,
                    spawnedAccount: String? = nil, runningAccount: String? = nil, cwd: String? = nil) {
            self.pane = pane; self.harness = harness; self.status = status; self.session = session
            self.spawnedAccount = spawnedAccount; self.runningAccount = runningAccount; self.cwd = cwd
        }
        enum CodingKeys: String, CodingKey {
            case pane, harness, status, session, cwd
            case spawnedAccount = "spawned_account", runningAccount = "running_account"
        }
    }

    public struct Reading: Codable, Sendable, Equatable {
        public var pane: String
        public var sessionPid: Int32?
        public init(pane: String, sessionPid: Int32?) { self.pane = pane; self.sessionPid = sessionPid }
        enum CodingKeys: String, CodingKey { case pane, sessionPid = "session_pid" }
    }

    public struct BusyAsk: Codable, Sendable, Equatable {
        public var pane: String
        public var sessionPid: Int32
        public init(pane: String, sessionPid: Int32) { self.pane = pane; self.sessionPid = sessionPid }
        enum CodingKeys: String, CodingKey { case pane, sessionPid = "session_pid" }
    }

    public struct HandoffAsk: Codable, Sendable, Equatable {
        public var to: String?
        public var asking: Bool
        public var force: Bool
        public var mode: HandoffMode
        public init(to: String? = nil, asking: Bool = false, force: Bool = false, mode: HandoffMode) {
            self.to = to; self.asking = asking; self.force = force; self.mode = mode
        }
    }

    public struct HibernateAsk: Codable, Sendable, Equatable {
        public var facts: PaneFacts
        public var session: String
        public var title: String?
        public var lastActivity: Double?
        public init(facts: PaneFacts, session: String, title: String? = nil, lastActivity: Double? = nil) {
            self.facts = facts; self.session = session; self.title = title; self.lastActivity = lastActivity
        }
        enum CodingKeys: String, CodingKey { case facts, session, title, lastActivity = "last_activity" }
    }

    /// A pane a `hibernate-after` pass reads (`readRests`).
    public struct RestAsk: Codable, Sendable, Equatable {
        public var facts: PaneFacts
        public var session: String
        public init(facts: PaneFacts, session: String) { self.facts = facts; self.session = session }
    }

    /// A session being ended (`teardown`), with its pane's hook state.
    public struct TeardownAsk: Codable, Sendable, Equatable {
        public var session: String
        public var status: State?
        public init(session: String, status: State? = nil) { self.session = session; self.status = status }
    }

    public struct WakeAsk: Codable, Sendable, Equatable {
        public var pane: String
        public var spawnedAccount: String?
        public init(pane: String, spawnedAccount: String? = nil) {
            self.pane = pane; self.spawnedAccount = spawnedAccount
        }
        enum CodingKeys: String, CodingKey { case pane, spawnedAccount = "spawned_account" }
    }

    /// What has a pane's terminal.
    public enum Foreground: Codable, Sendable, Equatable {
        case shell
        case tool(name: String, pid: Int32)
        case unknown
        enum CodingKeys: String, CodingKey { case kind, name, pid }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            switch try c.decode(String.self, forKey: .kind) {
            case "shell": self = .shell
            case "tool": self = .tool(name: try c.decode(String.self, forKey: .name),
                                      pid: try c.decode(Int32.self, forKey: .pid))
            default: self = .unknown
            }
        }
        public func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            switch self {
            case .shell: try c.encode("shell", forKey: .kind)
            case .tool(let name, let pid):
                try c.encode("tool", forKey: .kind); try c.encode(name, forKey: .name); try c.encode(pid, forKey: .pid)
            case .unknown: try c.encode("unknown", forKey: .kind)
            }
        }
    }

    /// A project, as a hibernate-after pass sees it.
    public struct ProjectUse: Codable, Sendable, Equatable {
        public var id: String
        public var isHome: Bool
        public var active: Bool
        public var hibernated: Bool
        public var autoDisabled: Bool
        public var keptAwake: Bool
        public var onScreen: Bool
        public var lastUsedAt: Double?
        public var preparing: Bool
        public init(id: String, isHome: Bool = false, active: Bool = false, hibernated: Bool = false,
                    autoDisabled: Bool = false, keptAwake: Bool = false, onScreen: Bool = false,
                    lastUsedAt: Double? = nil, preparing: Bool = false) {
            self.id = id; self.isHome = isHome; self.active = active; self.hibernated = hibernated
            self.autoDisabled = autoDisabled; self.keptAwake = keptAwake; self.onScreen = onScreen
            self.lastUsedAt = lastUsedAt; self.preparing = preparing
        }
        enum CodingKeys: String, CodingKey {
            case id, active, hibernated, preparing
            case isHome = "is_home", autoDisabled = "auto_disabled", keptAwake = "kept_awake"
            case onScreen = "on_screen", lastUsedAt = "last_used_at"
        }
    }

    /// One pane, as a hibernate-after pass read it.
    public struct PaneRest: Codable, Sendable, Equatable {
        public var front: Foreground
        public var status: State?
        public var backgroundWork: Bool
        public var promptBoxEmpty: Bool?
        public var transcriptAt: Double?
        public init(front: Foreground, status: State? = nil, backgroundWork: Bool = false,
                    promptBoxEmpty: Bool? = nil, transcriptAt: Double? = nil) {
            self.front = front; self.status = status; self.backgroundWork = backgroundWork
            self.promptBoxEmpty = promptBoxEmpty; self.transcriptAt = transcriptAt
        }
        enum CodingKeys: String, CodingKey {
            case front, status
            case backgroundWork = "background_work", promptBoxEmpty = "prompt_box_empty"
            case transcriptAt = "transcript_at"
        }
    }

    /// A pane's agent as the board shows it (zetty-model's `PaneAgent`).
    public struct PaneAgent: Codable, Sendable, Equatable {
        public var harness: String
        public var state: State
        public var session: String?
        public var cwd: String?
        public var config: String?
        /// When it was last reported or confirmed, seconds since 1970.
        public var updated: Double
        public init(harness: String, state: State, session: String? = nil, cwd: String? = nil,
                    config: String? = nil, updated: Double = 0) {
            self.harness = harness; self.state = state; self.session = session
            self.cwd = cwd; self.config = config; self.updated = updated
        }
    }

    public struct StatusMove: Codable, Sendable, Equatable {
        public var pane: String
        public var accepted: Bool
        public var previous: State?
        public var state: State?
        public var raisedAttention: Bool
        public var finished: Bool
        /// The pane's agent after the move; nil once it is gone.
        public var agent: PaneAgent?
        enum CodingKeys: String, CodingKey {
            case pane, accepted, previous, state, finished, agent
            case raisedAttention = "raised_attention"
        }
    }

    public struct BusyPane: Codable, Sendable, Equatable {
        public var pane: String
        public var command: String
    }

    public struct Target: Codable, Sendable, Equatable {
        public var harness: String
        public var accountId: String
        enum CodingKeys: String, CodingKey { case harness, accountId = "account_id" }
    }

    /// One entry of the handoff menu.
    public struct TargetEntry: Codable, Sendable, Equatable {
        public var name: String
        public var title: String
        public var target: Target
    }

    public struct Failure: Codable, Sendable, Equatable {
        public var pane: String
        public var reason: String
    }

    /// What a woken pane's shell is given.
    public enum WakeLine: Codable, Sendable, Equatable {
        case agent(line: String, resuming: Bool)
        case shell
        enum CodingKeys: String, CodingKey { case kind, line, resuming }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            if try c.decode(String.self, forKey: .kind) == "agent" {
                self = .agent(line: try c.decode(String.self, forKey: .line),
                              resuming: try c.decode(Bool.self, forKey: .resuming))
            } else {
                self = .shell
            }
        }
        public func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            switch self {
            case .agent(let line, let resuming):
                try c.encode("agent", forKey: .kind); try c.encode(line, forKey: .line)
                try c.encode(resuming, forKey: .resuming)
            case .shell: try c.encode("shell", forKey: .kind)
            }
        }
    }

    public struct PlannedLine: Codable, Sendable, Equatable {
        public var pane: String
        public var harness: String
        public var line: WakeLine
    }

    /// A wake as one pane.
    public struct OnePaneWake: Codable, Sendable, Equatable {
        public var keepPane: String
        /// Records to file under a new id: `[old, new]` each.
        public var rekey: [[String]]
        public var line: WakeLine
        public var removeRecord: String?
        enum CodingKeys: String, CodingKey {
            case rekey, line
            case keepPane = "keep_pane", removeRecord = "remove_record"
        }
    }

    /// A handoff record, in the app's own file format.
    public struct HandoffRecord: Codable, Sendable, Equatable {
        public var surface: String
        public var agent: String
        public var sessionID: String
        public var cwd: String
        public var accountID: String?
        public var config: String?
        public var project: String?
        public var title: String?
        /// Seconds since 2001 (Foundation's reference date).
        public var requestedAt: Double
        public var wake: WakeChoice?
    }
}

public enum CoreRequest: Codable, Sendable, Equatable {
    case applyReport(report: JSONValue, replay: Bool)
    case observeForeground(readings: [AgentCore.Reading], at: Double)
    case busy(panes: [AgentCore.BusyAsk], hibernating: Bool)
    case restart(facts: AgentCore.PaneFacts, session: String, force: Bool, keepingInput: Bool)
    case handoff(facts: AgentCore.PaneFacts, session: String, request: AgentCore.HandoffAsk)
    case cancelHandoff(pane: String)
    case observeHook(pane: String, harness: String, state: AgentCore.State, session: String?)
    case targets
    case sweepBriefs
    case hibernate(project: String, kind: AgentCore.HibernateKind, panes: [AgentCore.HibernateAsk], asker: String?)
    case cancelHibernate(project: String)
    case hibernationState(project: String)
    case planWake(project: String, choice: AgentCore.WakeChoice?, panes: [AgentCore.WakeAsk])
    case planPaneWake(project: String, panes: [AgentCore.WakeAsk], start: String, keepPane: String)
    case consumeOnEvent(pane: String, replay: Bool)
    case autoCandidates(after: Double, projects: [AgentCore.ProjectUse])
    case shouldHibernate(project: AgentCore.ProjectUse, panes: [AgentCore.PaneRest], after: Double)
    case noteInput(project: AgentCore.ProjectUse)
    case records(project: String?)
    case deleteRecord(pane: String)
    /// These panes' wake lines were never typed: their handoffs wait again.
    case unmarkWake(panes: [String])
    /// The board forgets every pane but these.
    case prune(keeping: [String])
    /// A finish seen outside the reports; answered with `finishNoted`.
    case noteFinished(pane: String, at: Double)
    /// Whether `harness`'s prompt box in the session is empty.
    case boxEmpty(session: String, harness: String)
    /// Each pane as a `hibernate-after` pass needs it, read now. Blocking.
    case readRests(panes: [AgentCore.RestAsk])
    /// Stops each Codex's terminals and, with `exits`, types `exit` into each
    /// shell at rest; answered with what to wait for and kill. Blocking.
    case teardown(panes: [AgentCore.TeardownAsk], exits: Bool, together: Bool)

    enum K: String, CodingKey {
        case type, report, replay, readings, at, panes, hibernating, facts, session, force
        case keepingInput = "keeping_input", request, pane, harness, state, project, kind, asker
        case choice, start, keepPane = "keep_pane", after, projects, keeping, exits, together
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        func flag(_ k: K) throws -> Bool { try c.decodeIfPresent(Bool.self, forKey: k) ?? false }
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "apply_report": self = .applyReport(report: try c.decode(JSONValue.self, forKey: .report), replay: try flag(.replay))
        case "observe_foreground":
            self = .observeForeground(readings: try c.decode([AgentCore.Reading].self, forKey: .readings),
                                      at: try c.decode(Double.self, forKey: .at))
        case "busy": self = .busy(panes: try c.decode([AgentCore.BusyAsk].self, forKey: .panes), hibernating: try flag(.hibernating))
        case "restart":
            self = .restart(facts: try c.decode(AgentCore.PaneFacts.self, forKey: .facts),
                            session: try c.decode(String.self, forKey: .session),
                            force: try flag(.force), keepingInput: try flag(.keepingInput))
        case "handoff":
            self = .handoff(facts: try c.decode(AgentCore.PaneFacts.self, forKey: .facts),
                            session: try c.decode(String.self, forKey: .session),
                            request: try c.decode(AgentCore.HandoffAsk.self, forKey: .request))
        case "cancel_handoff": self = .cancelHandoff(pane: try c.decode(String.self, forKey: .pane))
        case "observe_hook":
            self = .observeHook(pane: try c.decode(String.self, forKey: .pane),
                                harness: try c.decode(String.self, forKey: .harness),
                                state: try c.decode(AgentCore.State.self, forKey: .state),
                                session: try c.decodeIfPresent(String.self, forKey: .session))
        case "targets": self = .targets
        case "sweep_briefs": self = .sweepBriefs
        case "hibernate":
            self = .hibernate(project: try c.decode(String.self, forKey: .project),
                              kind: try c.decode(AgentCore.HibernateKind.self, forKey: .kind),
                              panes: try c.decode([AgentCore.HibernateAsk].self, forKey: .panes),
                              asker: try c.decodeIfPresent(String.self, forKey: .asker))
        case "cancel_hibernate": self = .cancelHibernate(project: try c.decode(String.self, forKey: .project))
        case "hibernation_state": self = .hibernationState(project: try c.decode(String.self, forKey: .project))
        case "plan_wake":
            self = .planWake(project: try c.decode(String.self, forKey: .project),
                             choice: try c.decodeIfPresent(AgentCore.WakeChoice.self, forKey: .choice),
                             panes: try c.decode([AgentCore.WakeAsk].self, forKey: .panes))
        case "plan_pane_wake":
            self = .planPaneWake(project: try c.decode(String.self, forKey: .project),
                                 panes: try c.decode([AgentCore.WakeAsk].self, forKey: .panes),
                                 start: try c.decode(String.self, forKey: .start),
                                 keepPane: try c.decode(String.self, forKey: .keepPane))
        case "consume_on_event": self = .consumeOnEvent(pane: try c.decode(String.self, forKey: .pane), replay: try flag(.replay))
        case "auto_candidates":
            self = .autoCandidates(after: try c.decode(Double.self, forKey: .after),
                                   projects: try c.decode([AgentCore.ProjectUse].self, forKey: .projects))
        case "should_hibernate":
            self = .shouldHibernate(project: try c.decode(AgentCore.ProjectUse.self, forKey: .project),
                                    panes: try c.decode([AgentCore.PaneRest].self, forKey: .panes),
                                    after: try c.decode(Double.self, forKey: .after))
        case "note_input": self = .noteInput(project: try c.decode(AgentCore.ProjectUse.self, forKey: .project))
        case "records": self = .records(project: try c.decodeIfPresent(String.self, forKey: .project))
        case "delete_record": self = .deleteRecord(pane: try c.decode(String.self, forKey: .pane))
        case "unmark_wake": self = .unmarkWake(panes: try c.decode([String].self, forKey: .panes))
        case "prune": self = .prune(keeping: try c.decode([String].self, forKey: .keeping))
        case "note_finished":
            self = .noteFinished(pane: try c.decode(String.self, forKey: .pane), at: try c.decode(Double.self, forKey: .at))
        case "read_rests": self = .readRests(panes: try c.decode([AgentCore.RestAsk].self, forKey: .panes))
        case "teardown":
            self = .teardown(panes: try c.decode([AgentCore.TeardownAsk].self, forKey: .panes),
                             exits: try flag(.exits), together: try flag(.together))
        case "box_empty":
            self = .boxEmpty(session: try c.decode(String.self, forKey: .session),
                             harness: try c.decode(String.self, forKey: .harness))
        default:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no core request \(type)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .applyReport(let report, let replay):
            try c.encode("apply_report", forKey: .type); try c.encode(report, forKey: .report); try c.encode(replay, forKey: .replay)
        case .observeForeground(let readings, let at):
            try c.encode("observe_foreground", forKey: .type); try c.encode(readings, forKey: .readings); try c.encode(at, forKey: .at)
        case .busy(let panes, let hibernating):
            try c.encode("busy", forKey: .type); try c.encode(panes, forKey: .panes); try c.encode(hibernating, forKey: .hibernating)
        case .restart(let facts, let session, let force, let keepingInput):
            try c.encode("restart", forKey: .type); try c.encode(facts, forKey: .facts); try c.encode(session, forKey: .session)
            try c.encode(force, forKey: .force); try c.encode(keepingInput, forKey: .keepingInput)
        case .handoff(let facts, let session, let request):
            try c.encode("handoff", forKey: .type); try c.encode(facts, forKey: .facts); try c.encode(session, forKey: .session)
            try c.encode(request, forKey: .request)
        case .cancelHandoff(let pane):
            try c.encode("cancel_handoff", forKey: .type); try c.encode(pane, forKey: .pane)
        case .observeHook(let pane, let harness, let state, let session):
            try c.encode("observe_hook", forKey: .type); try c.encode(pane, forKey: .pane); try c.encode(harness, forKey: .harness)
            try c.encode(state, forKey: .state); try c.encodeIfPresent(session, forKey: .session)
        case .targets: try c.encode("targets", forKey: .type)
        case .sweepBriefs: try c.encode("sweep_briefs", forKey: .type)
        case .hibernate(let project, let kind, let panes, let asker):
            try c.encode("hibernate", forKey: .type); try c.encode(project, forKey: .project); try c.encode(kind, forKey: .kind)
            try c.encode(panes, forKey: .panes); try c.encodeIfPresent(asker, forKey: .asker)
        case .cancelHibernate(let project):
            try c.encode("cancel_hibernate", forKey: .type); try c.encode(project, forKey: .project)
        case .hibernationState(let project):
            try c.encode("hibernation_state", forKey: .type); try c.encode(project, forKey: .project)
        case .planWake(let project, let choice, let panes):
            try c.encode("plan_wake", forKey: .type); try c.encode(project, forKey: .project)
            try c.encodeIfPresent(choice, forKey: .choice); try c.encode(panes, forKey: .panes)
        case .planPaneWake(let project, let panes, let start, let keepPane):
            try c.encode("plan_pane_wake", forKey: .type); try c.encode(project, forKey: .project); try c.encode(panes, forKey: .panes)
            try c.encode(start, forKey: .start); try c.encode(keepPane, forKey: .keepPane)
        case .consumeOnEvent(let pane, let replay):
            try c.encode("consume_on_event", forKey: .type); try c.encode(pane, forKey: .pane); try c.encode(replay, forKey: .replay)
        case .autoCandidates(let after, let projects):
            try c.encode("auto_candidates", forKey: .type); try c.encode(after, forKey: .after); try c.encode(projects, forKey: .projects)
        case .shouldHibernate(let project, let panes, let after):
            try c.encode("should_hibernate", forKey: .type); try c.encode(project, forKey: .project)
            try c.encode(panes, forKey: .panes); try c.encode(after, forKey: .after)
        case .noteInput(let project):
            try c.encode("note_input", forKey: .type); try c.encode(project, forKey: .project)
        case .records(let project):
            try c.encode("records", forKey: .type); try c.encodeIfPresent(project, forKey: .project)
        case .deleteRecord(let pane):
            try c.encode("delete_record", forKey: .type); try c.encode(pane, forKey: .pane)
        case .unmarkWake(let panes):
            try c.encode("unmark_wake", forKey: .type); try c.encode(panes, forKey: .panes)
        case .prune(let keeping):
            try c.encode("prune", forKey: .type); try c.encode(keeping, forKey: .keeping)
        case .noteFinished(let pane, let at):
            try c.encode("note_finished", forKey: .type); try c.encode(pane, forKey: .pane); try c.encode(at, forKey: .at)
        case .readRests(let panes):
            try c.encode("read_rests", forKey: .type); try c.encode(panes, forKey: .panes)
        case .teardown(let panes, let exits, let together):
            try c.encode("teardown", forKey: .type); try c.encode(panes, forKey: .panes)
            try c.encode(exits, forKey: .exits); try c.encode(together, forKey: .together)
        case .boxEmpty(let session, let harness):
            try c.encode("box_empty", forKey: .type); try c.encode(session, forKey: .session)
            try c.encode(harness, forKey: .harness)
        }
    }
}

public enum CoreReply: Codable, Sendable, Equatable {
    case done
    case applied(accepted: Bool, previous: AgentCore.State?, state: AgentCore.State?, raisedAttention: Bool, finished: Bool,
                 agent: AgentCore.PaneAgent?)
    case observed(changes: [AgentCore.StatusMove])
    case busyPanes(busy: [AgentCore.BusyPane])
    case started
    case asked(prompt: String)
    case refused(message: String)
    case declined
    case cancelled(wasRunning: Bool)
    case targets([AgentCore.TargetEntry])
    case hibernating(compactSelf: Bool)
    case hibernationState(running: Bool, writing: [String], failure: AgentCore.Failure?)
    case wakeLines([AgentCore.PlannedLine])
    case paneWake(AgentCore.OnePaneWake)
    case consumed(spent: Bool)
    case candidates(projects: [String])
    case decision(hibernate: Bool)
    case noted(project: AgentCore.ProjectUse, cancelled: Bool)
    case records([AgentCore.HandoffRecord])
    /// Post the finished banner, or one was posted for this finish already.
    case finishNoted(post: Bool)
    /// The prompt box is empty (or could not be read).
    /// `unread`: the screen could not be read (`empty` is then true).
    case box(empty: Bool, unread: Bool = false)
    case rests([AgentCore.PaneRest])
    /// The sessions typed `exit`, and every session asked about.
    case teardown(exit: [String], all: [String])
    case error(message: String)

    enum K: String, CodingKey {
        case type, accepted, previous, state, raisedAttention = "raised_attention", finished, changes, busy
        case prompt, message, wasRunning = "was_running", targets, compactSelf = "compact_self"
        case running, writing, failure, lines, wake, spent, projects, hibernate, project, cancelled, records
        case agent, post, empty, unread, rests, exit, all
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "done": self = .done
        case "applied":
            self = .applied(accepted: try c.decode(Bool.self, forKey: .accepted),
                            previous: try c.decodeIfPresent(AgentCore.State.self, forKey: .previous),
                            state: try c.decodeIfPresent(AgentCore.State.self, forKey: .state),
                            raisedAttention: try c.decode(Bool.self, forKey: .raisedAttention),
                            finished: try c.decode(Bool.self, forKey: .finished),
                            agent: try c.decodeIfPresent(AgentCore.PaneAgent.self, forKey: .agent))
        case "observed": self = .observed(changes: try c.decode([AgentCore.StatusMove].self, forKey: .changes))
        case "busy_panes": self = .busyPanes(busy: try c.decode([AgentCore.BusyPane].self, forKey: .busy))
        case "started": self = .started
        case "asked": self = .asked(prompt: try c.decode(String.self, forKey: .prompt))
        case "refused": self = .refused(message: try c.decode(String.self, forKey: .message))
        case "declined": self = .declined
        case "cancelled": self = .cancelled(wasRunning: try c.decode(Bool.self, forKey: .wasRunning))
        case "targets": self = .targets(try c.decode([AgentCore.TargetEntry].self, forKey: .targets))
        case "hibernating": self = .hibernating(compactSelf: try c.decode(Bool.self, forKey: .compactSelf))
        case "hibernation_state":
            self = .hibernationState(running: try c.decode(Bool.self, forKey: .running),
                                     writing: try c.decode([String].self, forKey: .writing),
                                     failure: try c.decodeIfPresent(AgentCore.Failure.self, forKey: .failure))
        case "wake_lines": self = .wakeLines(try c.decode([AgentCore.PlannedLine].self, forKey: .lines))
        case "pane_wake": self = .paneWake(try c.decode(AgentCore.OnePaneWake.self, forKey: .wake))
        case "consumed": self = .consumed(spent: try c.decode(Bool.self, forKey: .spent))
        case "candidates": self = .candidates(projects: try c.decode([String].self, forKey: .projects))
        case "decision": self = .decision(hibernate: try c.decode(Bool.self, forKey: .hibernate))
        case "noted":
            self = .noted(project: try c.decode(AgentCore.ProjectUse.self, forKey: .project),
                          cancelled: try c.decode(Bool.self, forKey: .cancelled))
        case "records": self = .records(try c.decode([AgentCore.HandoffRecord].self, forKey: .records))
        case "finish_noted": self = .finishNoted(post: try c.decode(Bool.self, forKey: .post))
        case "box": self = .box(empty: try c.decode(Bool.self, forKey: .empty),
                                unread: try c.decodeIfPresent(Bool.self, forKey: .unread) ?? false)
        case "rests": self = .rests(try c.decode([AgentCore.PaneRest].self, forKey: .rests))
        case "teardown":
            self = .teardown(exit: try c.decode([String].self, forKey: .exit),
                             all: try c.decode([String].self, forKey: .all))
        case "error": self = .error(message: try c.decode(String.self, forKey: .message))
        default:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no core reply \(type)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .done: try c.encode("done", forKey: .type)
        case .applied(let accepted, let previous, let state, let raised, let finished, let agent):
            try c.encode("applied", forKey: .type); try c.encode(accepted, forKey: .accepted)
            try c.encodeIfPresent(previous, forKey: .previous); try c.encodeIfPresent(state, forKey: .state)
            try c.encode(raised, forKey: .raisedAttention); try c.encode(finished, forKey: .finished)
            try c.encodeIfPresent(agent, forKey: .agent)
        case .observed(let changes): try c.encode("observed", forKey: .type); try c.encode(changes, forKey: .changes)
        case .busyPanes(let busy): try c.encode("busy_panes", forKey: .type); try c.encode(busy, forKey: .busy)
        case .started: try c.encode("started", forKey: .type)
        case .asked(let prompt): try c.encode("asked", forKey: .type); try c.encode(prompt, forKey: .prompt)
        case .refused(let message): try c.encode("refused", forKey: .type); try c.encode(message, forKey: .message)
        case .declined: try c.encode("declined", forKey: .type)
        case .cancelled(let was): try c.encode("cancelled", forKey: .type); try c.encode(was, forKey: .wasRunning)
        case .targets(let t): try c.encode("targets", forKey: .type); try c.encode(t, forKey: .targets)
        case .hibernating(let compact): try c.encode("hibernating", forKey: .type); try c.encode(compact, forKey: .compactSelf)
        case .hibernationState(let running, let writing, let failure):
            try c.encode("hibernation_state", forKey: .type); try c.encode(running, forKey: .running)
            try c.encode(writing, forKey: .writing); try c.encodeIfPresent(failure, forKey: .failure)
        case .wakeLines(let lines): try c.encode("wake_lines", forKey: .type); try c.encode(lines, forKey: .lines)
        case .paneWake(let wake): try c.encode("pane_wake", forKey: .type); try c.encode(wake, forKey: .wake)
        case .consumed(let spent): try c.encode("consumed", forKey: .type); try c.encode(spent, forKey: .spent)
        case .candidates(let projects): try c.encode("candidates", forKey: .type); try c.encode(projects, forKey: .projects)
        case .decision(let h): try c.encode("decision", forKey: .type); try c.encode(h, forKey: .hibernate)
        case .noted(let project, let cancelled):
            try c.encode("noted", forKey: .type); try c.encode(project, forKey: .project); try c.encode(cancelled, forKey: .cancelled)
        case .records(let r): try c.encode("records", forKey: .type); try c.encode(r, forKey: .records)
        case .finishNoted(let post): try c.encode("finish_noted", forKey: .type); try c.encode(post, forKey: .post)
        case .box(let empty, let unread):
            try c.encode("box", forKey: .type); try c.encode(empty, forKey: .empty)
            if unread { try c.encode(unread, forKey: .unread) }
        case .rests(let rests): try c.encode("rests", forKey: .type); try c.encode(rests, forKey: .rests)
        case .teardown(let exit, let all):
            try c.encode("teardown", forKey: .type); try c.encode(exit, forKey: .exit); try c.encode(all, forKey: .all)
        case .error(let message): try c.encode("error", forKey: .type); try c.encode(message, forKey: .message)
        }
    }
}

public enum CoreEvent: Codable, Sendable, Equatable {
    /// A job took a pane over: `job` is `restart` or `handoff`.
    case jobStarted(pane: String, job: String)
    /// How it ended (`back`, `did_not_quit`, …); `message` says why when it
    /// did not go well.
    case jobFinished(pane: String, job: String, finish: String, message: String?)
    case agentStatus(pane: String, previous: AgentCore.State?, state: AgentCore.State?, raisedAttention: Bool, finished: Bool,
                     agent: AgentCore.PaneAgent?)
    /// `put_away`, `left_awake` or `cancelled`.
    case hibernationFinished(project: String, outcome: String, pane: String?, reason: String?)

    enum K: String, CodingKey {
        case type, pane, job, finish, message, previous, state, raisedAttention = "raised_attention", finished
        case project, outcome, reason, agent
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "job_started": self = .jobStarted(pane: try c.decode(String.self, forKey: .pane), job: try c.decode(String.self, forKey: .job))
        case "job_finished":
            self = .jobFinished(pane: try c.decode(String.self, forKey: .pane), job: try c.decode(String.self, forKey: .job),
                                finish: try c.decode(String.self, forKey: .finish),
                                message: try c.decodeIfPresent(String.self, forKey: .message))
        case "agent_status":
            self = .agentStatus(pane: try c.decode(String.self, forKey: .pane),
                                previous: try c.decodeIfPresent(AgentCore.State.self, forKey: .previous),
                                state: try c.decodeIfPresent(AgentCore.State.self, forKey: .state),
                                raisedAttention: try c.decodeIfPresent(Bool.self, forKey: .raisedAttention) ?? false,
                                finished: try c.decodeIfPresent(Bool.self, forKey: .finished) ?? false,
                                agent: try c.decodeIfPresent(AgentCore.PaneAgent.self, forKey: .agent))
        case "hibernation_finished":
            self = .hibernationFinished(project: try c.decode(String.self, forKey: .project),
                                        outcome: try c.decode(String.self, forKey: .outcome),
                                        pane: try c.decodeIfPresent(String.self, forKey: .pane),
                                        reason: try c.decodeIfPresent(String.self, forKey: .reason))
        default:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no core event \(type)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .jobStarted(let pane, let job):
            try c.encode("job_started", forKey: .type); try c.encode(pane, forKey: .pane); try c.encode(job, forKey: .job)
        case .jobFinished(let pane, let job, let finish, let message):
            try c.encode("job_finished", forKey: .type); try c.encode(pane, forKey: .pane); try c.encode(job, forKey: .job)
            try c.encode(finish, forKey: .finish); try c.encodeIfPresent(message, forKey: .message)
        case .agentStatus(let pane, let previous, let state, let raised, let finished, let agent):
            try c.encode("agent_status", forKey: .type); try c.encode(pane, forKey: .pane)
            try c.encodeIfPresent(previous, forKey: .previous); try c.encodeIfPresent(state, forKey: .state)
            try c.encode(raised, forKey: .raisedAttention); try c.encode(finished, forKey: .finished)
            try c.encodeIfPresent(agent, forKey: .agent)
        case .hibernationFinished(let project, let outcome, let pane, let reason):
            try c.encode("hibernation_finished", forKey: .type); try c.encode(project, forKey: .project)
            try c.encode(outcome, forKey: .outcome); try c.encodeIfPresent(pane, forKey: .pane)
            try c.encodeIfPresent(reason, forKey: .reason)
        }
    }
}

/// What the core asks of the app about its zmx panes.
public enum HostRequest: Codable, Sendable, Equatable {
    /// `ps -axo` with the app's `ProcessTable.psFormat`.
    case processTable
    case sessionPid(session: String)
    case screen(session: String)
    case send(session: String, text: String)
    /// SIGTERM to a process.
    case kill(pid: Int32)
    /// Show the config core's window request (its JSON: a `WindowRequest`
    /// in ZettyCore); the person's answer is sent later as `window_answer`
    /// with this `ask`.
    case window(ask: UInt64, request: JSONValue)

    enum K: String, CodingKey { case type, session, text, pid, ask, request }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "process_table": self = .processTable
        case "session_pid": self = .sessionPid(session: try c.decode(String.self, forKey: .session))
        case "screen": self = .screen(session: try c.decode(String.self, forKey: .session))
        case "send": self = .send(session: try c.decode(String.self, forKey: .session), text: try c.decode(String.self, forKey: .text))
        case "kill": self = .kill(pid: try c.decode(Int32.self, forKey: .pid))
        case "window":
            self = .window(ask: try c.decode(UInt64.self, forKey: .ask), request: try c.decode(JSONValue.self, forKey: .request))
        default:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no host request \(type)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .processTable: try c.encode("process_table", forKey: .type)
        case .sessionPid(let s): try c.encode("session_pid", forKey: .type); try c.encode(s, forKey: .session)
        case .screen(let s): try c.encode("screen", forKey: .type); try c.encode(s, forKey: .session)
        case .send(let s, let text):
            try c.encode("send", forKey: .type); try c.encode(s, forKey: .session); try c.encode(text, forKey: .text)
        case .kill(let pid): try c.encode("kill", forKey: .type); try c.encode(pid, forKey: .pid)
        case .window(let ask, let request):
            try c.encode("window", forKey: .type); try c.encode(ask, forKey: .ask); try c.encode(request, forKey: .request)
        }
    }
}

public enum HostReply: Codable, Sendable, Equatable {
    case ps(output: String)
    case pid(Int32?)
    case screen(vt: String?)
    case sent(ok: Bool)
    case killed(ok: Bool)
    /// A window request is on screen; its answer follows.
    case shown
    /// A window request could not be shown: the core declines it.
    case notShown

    enum K: String, CodingKey { case type, output, pid, vt, ok }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        let type = try c.decode(String.self, forKey: .type)
        switch type {
        case "ps": self = .ps(output: try c.decode(String.self, forKey: .output))
        case "pid": self = .pid(try c.decodeIfPresent(Int32.self, forKey: .pid))
        case "screen": self = .screen(vt: try c.decodeIfPresent(String.self, forKey: .vt))
        case "sent": self = .sent(ok: try c.decode(Bool.self, forKey: .ok))
        case "killed": self = .killed(ok: try c.decode(Bool.self, forKey: .ok))
        case "shown": self = .shown
        case "not_shown": self = .notShown
        default:
            throw DecodingError.dataCorruptedError(forKey: .type, in: c, debugDescription: "no host reply \(type)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: K.self)
        switch self {
        case .ps(let output): try c.encode("ps", forKey: .type); try c.encode(output, forKey: .output)
        case .pid(let pid): try c.encode("pid", forKey: .type); try c.encodeIfPresent(pid, forKey: .pid)
        case .screen(let vt): try c.encode("screen", forKey: .type); try c.encodeIfPresent(vt, forKey: .vt)
        case .sent(let ok): try c.encode("sent", forKey: .type); try c.encode(ok, forKey: .ok)
        case .killed(let ok): try c.encode("killed", forKey: .type); try c.encode(ok, forKey: .ok)
        case .shown: try c.encode("shown", forKey: .type)
        case .notShown: try c.encode("not_shown", forKey: .type)
        }
    }
}

/// The Swift side of the core's callbacks, kept alive until `zcore_close`
/// has promised never to call them again.
private final class CoreSink {
    let host: @Sendable (HostRequest) -> HostReply
    let onEvent: @Sendable (CoreEvent) -> Void
    let onConfigEvent: (@Sendable (Data) -> Void)?
    init(host: @escaping @Sendable (HostRequest) -> HostReply, onEvent: @escaping @Sendable (CoreEvent) -> Void,
         onConfigEvent: (@Sendable (Data) -> Void)?) {
        self.host = host
        self.onEvent = onEvent
        self.onConfigEvent = onConfigEvent
    }
}

/// One `zcore_call_async` answer's callback, released once it has run.
private final class ReplySink {
    let done: @Sendable (Result<CoreReply, ServerError>) -> Void
    init(_ done: @escaping @Sendable (Result<CoreReply, ServerError>) -> Void) { self.done = done }
}

private let answerHost: zcore_host_call = { ctx, request in
    guard let ctx, let request else { return nil }
    let sink = Unmanaged<CoreSink>.fromOpaque(ctx).takeUnretainedValue()
    guard let asked = try? JSONDecoder().decode(HostRequest.self, from: Data(String(cString: request).utf8)),
          let reply = try? JSONEncoder().encode(sink.host(asked))
    else { return nil }
    // The library frees it with free().
    return strdup(String(decoding: reply, as: UTF8.self))
}

private let deliverEvent: zcore_on_event = { ctx, event in
    guard let ctx, let event else { return }
    let sink = Unmanaged<CoreSink>.fromOpaque(ctx).takeUnretainedValue()
    let data = Data(String(cString: event).utf8)
    // The config core's events go to the app as they came; its types live
    // beside the app's config, not here.
    if let type = jsonType(data), AgentCore.configEventTypes.contains(type) {
        sink.onConfigEvent?(data)
        return
    }
    guard let e = try? JSONDecoder().decode(CoreEvent.self, from: data) else { return }
    sink.onEvent(e)
}

private let deliverReply: zcore_on_reply = { ctx, reply, error in
    guard let ctx else { return }
    // Retained for this one answer: released here, once.
    let sink = Unmanaged<ReplySink>.fromOpaque(ctx).takeRetainedValue()
    if let reply, let r = try? JSONDecoder().decode(CoreReply.self, from: Data(String(cString: reply).utf8)) {
        sink.done(.success(r))
    } else {
        sink.done(.failure(ServerError(message: error.map { String(cString: $0) } ?? "the core's reply could not be read")))
    }
}

/// The agent core, open for the app's zmx panes. `host` answers what only
/// the app can read or do; `onEvent` hears jobs, statuses and hibernations.
/// Both run on core threads, and must never wait on a thread that is
/// inside `call` or `close`. `call` blocks while the core asks the host:
/// never on the main thread. After `close()` returns no callback runs.
public final class AgentCore: @unchecked Sendable {
    /// Guards `core`, `closing` and `inFlight`, and signals when the last
    /// call in flight returns.
    private let state = NSCondition()
    private var core: OpaquePointer?
    private var closing = false
    private var inFlight = 0
    private let sink: Unmanaged<CoreSink>

    /// `onConfigEvent` hears the config core's events (a changed config
    /// file) as their JSON.
    public init(config: Config, host: @escaping @Sendable (HostRequest) -> HostReply,
                onEvent: @escaping @Sendable (CoreEvent) -> Void,
                onConfigEvent: (@Sendable (Data) -> Void)? = nil) throws {
        let json = String(decoding: try JSONEncoder().encode(config), as: UTF8.self)
        let sink = Unmanaged.passRetained(CoreSink(host: host, onEvent: onEvent, onConfigEvent: onConfigEvent))
        var error: UnsafeMutablePointer<CChar>?
        guard let core = zcore_open(json, answerHost, deliverEvent, sink.toOpaque(), &error) else {
            // No core was made, so the callbacks never run.
            sink.release()
            throw failure(error, "cannot open the agent core")
        }
        self.core = core
        self.sink = sink
    }

    deinit { close() }

    /// `call`, from any thread: on main it asks from a background queue and
    /// waits for the answer. Only for a path that must finish before main
    /// goes on (quitting stops Codex before its sessions end); the core never
    /// needs main to answer, so the wait cannot deadlock.
    public func callWaiting(_ request: CoreRequest) throws -> CoreReply {
        guard Thread.isMainThread else { return try call(request) }
        let done = DispatchSemaphore(value: 0)
        let answer = LockedAnswer()
        DispatchQueue.global(qos: .userInitiated).async { [self] in
            answer.set(Result { try call(request) })
            done.signal()
        }
        done.wait()
        return try answer.get()
    }

    /// The core's answer. Blocks: never on the main thread, where it throws
    /// rather than ask (a path that must ask from main uses `callWaiting`).
    public func call(_ request: CoreRequest) throws -> CoreReply {
        guard !Thread.isMainThread else {
            throw ServerError(message: "the agent core is never asked on the main thread")
        }
        let json = String(decoding: try JSONEncoder().encode(request), as: UTF8.self)
        guard let core = enter() else { throw ServerError(message: "the agent core is closed") }
        defer { leave() }
        var error: UnsafeMutablePointer<CChar>?
        guard let reply = takeString(zcore_call(core, json, &error)) else {
            throw failure(error, "the agent core did not answer")
        }
        return try JSONDecoder().decode(CoreReply.self, from: Data(reply.utf8))
    }

    /// The core's answer on a core thread, before `close()` returns.
    public func callAsync(_ request: CoreRequest, done: @escaping @Sendable (Result<CoreReply, ServerError>) -> Void) {
        guard let data = try? JSONEncoder().encode(request) else {
            done(.failure(ServerError(message: "the request could not be written")))
            return
        }
        guard let core = enter() else {
            done(.failure(ServerError(message: "the agent core is closed")))
            return
        }
        defer { leave() }
        let reply = Unmanaged.passRetained(ReplySink(done))
        if !zcore_call_async(core, String(decoding: data, as: UTF8.self), deliverReply, reply.toOpaque()) {
            reply.release()
            done(.failure(ServerError(message: "the agent core could not take the request")))
        }
    }

    /// Waits for the calls in flight, stops the core's jobs and frees it.
    /// Safe from any thread and more than once; never from a callback.
    public func close() {
        state.lock()
        guard !closing, let core else {
            state.unlock()
            return
        }
        closing = true
        while inFlight > 0 { state.wait() }
        self.core = nil
        state.unlock()
        zcore_close(core)
        sink.release()
    }

    /// The handle for one call, counted, or nil once closing.
    func enter() -> OpaquePointer? {
        state.lock(); defer { state.unlock() }
        guard !closing, let core else { return nil }
        inFlight += 1
        return core
    }

    func leave() {
        state.lock(); defer { state.unlock() }
        inFlight -= 1
        if inFlight == 0 { state.broadcast() }
    }
}

/// One answer handed from the queue that asked to the thread waiting on it.
private final class LockedAnswer: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<CoreReply, Error> = .failure(ServerError(message: "the agent core did not answer"))
    func set(_ r: Result<CoreReply, Error>) { lock.lock(); result = r; lock.unlock() }
    func get() throws -> CoreReply { lock.lock(); defer { lock.unlock() }; return try result.get() }
}
