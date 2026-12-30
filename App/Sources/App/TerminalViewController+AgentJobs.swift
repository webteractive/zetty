import AppKit
import ZettyCore
import ZettyServer

/// A restart or a handoff the app knows to be under way in a pane.
enum AgentJob: String, Equatable {
    /// The ⟳ restart: the agent is quit and resumed.
    case restart
    /// A handoff: the brief is being written, then a new session starts.
    case handoff

    var failureTitle: String {
        self == .restart ? "Could not restart the agent" : "Could not hand off"
    }
}

/// Where a pane's restart or handoff runs: a zmx pane's in the agent core,
/// a server pane's in zettyd. Both quit and relaunch the agent themselves
/// and tell the app through `jobStarted` / `jobFinished`.
enum AgentJobRoute: Sendable {
    case core(AgentCore, facts: AgentCore.PaneFacts, session: String)
    /// `pane`: the id zettyd reads (`UUID.serverID`).
    case server(socket: String, pane: String)
}

/// Why a pane's job cannot be asked for, worded for the person.
struct AgentJobRefusal: Error {
    let message: String
}

/// How a request for a job was answered.
enum AgentJobAnswer: Equatable, Sendable {
    case started
    /// `--self`: the prompt the asking agent submits itself.
    case asked(prompt: String)
    /// Nothing was sent; the message says why.
    case refused(String)
    /// The agent is mid-turn and the request was not forced.
    case declined
    /// A cancel: whether a handoff was waiting on its brief.
    case cancelled(wasWaiting: Bool)
}

// MARK: - Restarts and handoffs, run by the core or zettyd

extension TerminalViewController {

    /// The longest a relaunch keeps its pane covered: the core's budgets for
    /// the old agent to quit (30 s) and the new one to come up (60 s), with
    /// room to spare. A finish lost on its way (zettyd restarted mid-job, the
    /// feed between two subscriptions) would otherwise leave it covered.
    private static let agentJobCoverLimit: TimeInterval = 150

    private static let agentJobNeedsSessions =
        "Restarting or handing off an agent needs preserve-sessions, so Zetty can drive and watch it."

    /// Where the pane's job would run, with what the app knows about its
    /// agent; why not, when it cannot.
    func agentJobRoute(for surfaceID: UUID) -> Result<AgentJobRoute, AgentJobRefusal> {
        guard let surface = workspace.surface(with: surfaceID) else { return .failure(AgentJobRefusal(message: "The pane is gone.")) }
        // zettyd runs jobs only for the panes its workspace holds; a server
        // pane of a project not switched is the app core's, like a zmx one.
        if ServerProjectScope.zettydHolds(surface, in: workspace.project(containing: surfaceID)) {
            guard let socket = serverAgentSocket else {
                return .failure(AgentJobRefusal(
                    message: "Zetty's server is not running, so this pane's agent cannot be reached."))
            }
            return .success(.server(socket: socket, pane: surfaceID.serverID))
        }
        let session = SessionPersistence.sessionName(for: surfaceID)
        guard let core = agentCore, lastSessionPIDs[session] != nil,
              let facts = corePaneFacts(for: surfaceID) else {
            return .failure(AgentJobRefusal(message: Self.agentJobNeedsSessions))
        }
        return .success(.core(core, facts: facts, session: session))
    }

    /// What the core is told of a pane: the harness the probe sees in it
    /// (`foreground`, a fresher reading, when given), its hook state, the
    /// session the hooks, the mod or the cache name, its logins and its
    /// directory. Nil for a pane that is gone.
    func corePaneFacts(for surfaceID: UUID, using foreground: [UUID: String]? = nil) -> AgentCore.PaneFacts? {
        guard let surface = workspace.surface(with: surfaceID) else { return nil }
        let kind = probedResumableKind(for: surfaceID, using: foreground)
        let known = knownResumableSession(for: surfaceID, using: foreground)
            .flatMap { $0.kind == kind ? $0.session : nil }
        return AgentCore.PaneFacts(
            pane: surfaceID.uuidString, harness: kind?.rawValue,
            status: agentState(for: surfaceID).status.flatMap(AgentCore.State.init(status:)),
            session: known.map { AgentCore.SessionRef(id: $0.id, cwd: $0.cwd) },
            spawnedAccount: surface.accountID, runningAccount: surface.runningAccountID,
            // The shell reports its directory as it changes; the spawn one is the fallback.
            cwd: PaneCwdStore.read(surfaceID) ?? surface.workingDir)
    }

    /// Asks for a restart. Blocking: call off main.
    nonisolated static func requestRestart(_ route: AgentJobRoute, force: Bool,
                                           keepingInput: Bool) -> AgentJobAnswer {
        switch route {
        case .core(let core, let facts, let session):
            return answer(core: { try core.call(.restart(facts: facts, session: session, force: force,
                                                         keepingInput: keepingInput)) })
        case .server(let socket, let pane):
            return answer(server: socket, pane: pane,
                          ["type": "restart_agent", "pane": pane, "force": force, "keep_input": keepingInput])
        }
    }

    /// Asks for a handoff, or (`cancel`) calls off one still waiting on its
    /// brief. Blocking — the core types the request into the pane before it
    /// answers: call off main.
    /// `briefOnly`: the agent writes its brief and quits, and nothing starts
    /// on it (a move carries the brief to another Mac).
    nonisolated static func requestHandoff(_ route: AgentJobRoute, to name: String?, asking: Bool,
                                           force: Bool, cancel: Bool = false,
                                           briefOnly: Bool = false) -> AgentJobAnswer {
        switch route {
        case .core(let core, let facts, let session):
            if cancel {
                return answer(core: { try core.call(.cancelHandoff(pane: facts.pane)) })
            }
            let ask = AgentCore.HandoffAsk(to: name, asking: asking, force: force,
                                           mode: briefOnly ? .briefOnly : .relaunch)
            return answer(core: { try core.call(.handoff(facts: facts, session: session, request: ask)) })
        case .server(let socket, let pane):
            if briefOnly, !cancel {
                return answer(server: socket, pane: pane, ServerMoves.briefOnlyRequest(pane: pane, force: force))
            }
            var msg: [String: Any] = ["type": "handoff", "pane": pane, "asking": asking, "force": force,
                                      "cancel": cancel]
            if let name { msg["to"] = name }
            return answer(server: socket, pane: pane, msg)
        }
    }

    private nonisolated static func answer(core call: () throws -> CoreReply) -> AgentJobAnswer {
        switch Result(catching: call) {
        case .success(.started): return .started
        case .success(.asked(let prompt)): return .asked(prompt: prompt)
        case .success(.refused(let message)): return .refused(message)
        case .success(.declined): return .declined
        case .success(.cancelled(let wasRunning)): return .cancelled(wasWaiting: wasRunning)
        case .success(.error(let message)): return .refused(message)
        case .success(let other): return .refused("the agent core answered \(other)")
        case .failure(let error): return .refused(error.localizedDescription)
        }
    }

    /// zettyd's answer. A refusal whose message is a mid-turn one (restart
    /// or handoff) is the core's `Declined`, as zettyd words it
    /// (`BusyPaneGate.isMidTurn`).
    private nonisolated static func answer(server socket: String, pane: String,
                                           _ msg: [String: Any]) -> AgentJobAnswer {
        let reply: [String: Any]
        do {
            // A handoff types its request before zettyd answers.
            reply = try ServerConnection(socket: socket, client: "zetty-app", timeout: 30).request(msg)
        } catch {
            return .refused("Zetty's server did not answer: \(error.localizedDescription)")
        }
        switch reply["type"] as? String {
        case "restarted", "handoff_started": return .started
        case "handoff_asked": return .asked(prompt: reply["prompt"] as? String ?? "")
        case "handoff_cancelled": return .cancelled(wasWaiting: true)
        case "error":
            let message = reply["message"] as? String ?? "the server refused"
            if reply["code"] as? String == "not_found", msg["cancel"] as? Bool == true {
                return .cancelled(wasWaiting: false)
            }
            if BusyPaneGate.isMidTurn(message, pane: String(pane.prefix(8))) { return .declined }
            return .refused(message)
        default:
            return .refused("Zetty's server answered with something unexpected.")
        }
    }

    // MARK: Chrome

    /// Covers the pane and spins its ⟳ while the agent is relaunched. Put
    /// up by the app before a request it sends, so the cover is drawn before
    /// anything reaches the pty, and by the job's start otherwise.
    func coverForAgentJob(_ surfaceID: UUID, _ job: AgentJob) {
        agentJobs[surfaceID] = job
        guard relaunchingAgents[surfaceID] == nil else { return }
        let coveredAt = Date()
        relaunchingAgents[surfaceID] = coveredAt
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.agentJobCoverLimit) { [weak self] in
            guard let self, self.relaunchingAgents[surfaceID] == coveredAt else { return }
            ZettyLog.lifecycle.log("restart: no finish heard for \(SessionPersistence.shortID(for: surfaceID))")
            self.endAgentJob(surfaceID, success: false)
        }
        setRefreshSpinning(true, for: surfaceID)
        setPaneReloading(true, for: surfaceID)
        // Let the cover draw before the request goes: adding a view and
        // sending in the same turn races the compositor.
        view.layoutSubtreeIfNeeded()
        ZettyLog.lifecycle.log("restart: covered \(SessionPersistence.shortID(for: surfaceID))")
        setNeedsChromeRefresh(tabBar: false, sidebar: false)
    }

    /// The pane's job is over or never started: uncover it, flashing the ⟳
    /// green or red when it ran (`success`), not at all when it was refused.
    func endAgentJob(_ surfaceID: UUID, success: Bool?) {
        agentJobs.removeValue(forKey: surfaceID)
        guard relaunchingAgents.removeValue(forKey: surfaceID) != nil else {
            return setNeedsChromeRefresh(tabBar: false, sidebar: false)
        }
        setRefreshSpinning(false, for: surfaceID, success: success)
        setPaneReloading(false, for: surfaceID)
        ZettyLog.lifecycle.log(
            "restart: \(success == true ? "back" : "uncovered") \(SessionPersistence.shortID(for: surfaceID))")
        setNeedsChromeRefresh(tabBar: true, sidebar: true)
    }

    /// The core or zettyd started relaunching the pane's agent.
    func agentJobStarted(_ surfaceID: UUID, kind: String) {
        guard let job = AgentJob(rawValue: kind), workspace.surface(with: surfaceID) != nil else { return }
        coverForAgentJob(surfaceID, job)
    }

    /// A job ended: `finish` is the core's (`back`, `did_not_quit`,
    /// `kept_input`, `cancelled`, …) and `message` what to show, if any.
    func agentJobFinished(_ surfaceID: UUID, kind: String, finish: String, message: String?) {
        let job = AgentJob(rawValue: kind) ?? .restart
        let back = finish == "back"
        // A move waiting on this pane's brief says what went wrong itself.
        if job == .handoff, let waiter = briefOnlyWaiters.removeValue(forKey: surfaceID) {
            endAgentJob(surfaceID, success: nil)
            handoffTargets.removeValue(forKey: surfaceID)
            if back { forgetResumeSession(for: surfaceID) }
            waiter.done(back ? .written(waiter.path) : .failed(message ?? "the brief was not written (\(finish))"))
            return
        }
        endAgentJob(surfaceID, success: relaunchingAgents[surfaceID] != nil ? back : nil)
        if job == .handoff, back, workspace.surface(with: surfaceID) != nil {
            // The chip follows the new login now; its hooks confirm it.
            if let target = handoffTargets.removeValue(forKey: surfaceID) {
                updateSurfaceAnywhere(surfaceID) {
                    $0.runningAccountID = AgentAccountResolver.runningOverride(reported: target.accountId,
                                                                               spawned: $0.accountID)
                }
            }
            forgetResumeSession(for: surfaceID)
        } else {
            handoffTargets.removeValue(forKey: surfaceID)
        }
        if let message, finish != "cancelled" { presentAgentRestartFailure(message, title: job.failureTitle) }
    }

    /// A zmx pane's hook, told to the core's handoff watcher: the old agent's
    /// state while it writes its brief, and the new session's turns, which
    /// delete the brief once it has read it. A server pane's goes to zettyd
    /// with its report.
    func observeHandoffHook(_ report: AgentReport, pane: UUID) {
        guard let core = agentCore else { return }
        let request = CoreRequest.observeHook(pane: pane.uuidString, harness: report.agent.rawValue,
                                              state: AgentCore.State(report: report.state),
                                              session: report.session?.id)
        agentCoreQueue.async { _ = try? core.call(request) }
    }
}

extension AgentCore.State {
    init?(status: AgentStatus) {
        switch status {
        case .running: self = .running
        case .idle: self = .idle
        case .needsAttention: self = .needsAttention
        default: return nil
        }
    }

    init(report state: AgentReport.State) {
        switch state {
        case .running: self = .running
        case .idle: self = .idle
        case .needsAttention: self = .needsAttention
        case .ended: self = .ended
        }
    }
}
