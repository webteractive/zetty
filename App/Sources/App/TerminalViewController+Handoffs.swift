import AppKit
import ZettyCore
import ZettyServer

/// Hibernation handoffs, as the app asks for them: the agent core captures
/// each agent's record, has it compact, saves the records and plans each
/// woken pane's line (`zetty-agent-core`); this file hands it the panes,
/// shows what it says, and puts the project away or wakes it. A core call
/// never runs on main. The rules are in `.hydra/rules/hibernation-handoffs.md`.
typealias HandoffRecord = AgentCore.HandoffRecord

extension AgentCore.HandoffRecord {
    /// The app's pane id, or zettyd's (a Server Project's records).
    var surfaceID: UUID? { UUID(uuidString: surface) ?? UUID(serverID: surface) }
    var kind: AgentKind? { AgentKind(rawValue: agent) }

    /// "Claude · Fix the importer": whose it is and what it was called.
    ///
    /// A title taken off a pane starts with whatever the harness was
    /// drawing in front of it (`✳ Release notes`, a spinner frame), and one
    /// taken off the transcript does not. Listed together they looked like
    /// two kinds of thing, so the lead-in goes.
    var label: String {
        let display = kind?.displayName ?? agent
        let name = (title ?? "").drop { !$0.isLetter && !$0.isNumber }
        return name.isEmpty ? display : "\(display) · \(name)"
    }

    /// Waiting to be picked in the project `key`, whose panes are `panes`:
    /// its own, or one of its panes' from before records named their
    /// project, and not already on its way back.
    func isWaiting(in key: String, panes: Set<String>) -> Bool {
        guard wake == nil else { return false }
        return project.map { $0 == key } ?? panes.contains(surface)
    }
}

extension TerminalViewController {

    /// Why a hibernation is happening, which decides who gets a handoff.
    enum HandoffRequest {
        /// `--no-handoff`.
        case none
        /// Somebody asked: every agent pane gets one.
        case manual
        /// `hibernate-after`: an agent quiet for over a week gets none. The
        /// pass hands over what it just read — each pane's last transcript
        /// write and what is in its foreground — so nothing is read twice.
        case automatic(lastActivity: [UUID: Date], foreground: [UUID: String])
    }

    /// The foreground command of each pane, read now: "" is an idle shell,
    /// and a pane with no session is left out. nil when zmx or `ps` gave no
    /// answer. Blocking (one `zmx list`, one `ps`), each bounded.
    ///
    /// The poll behind `foregroundBySurface` stops while Zetty is in the
    /// background, which is when projects go idle and when a script calls
    /// `zetty hibernate`. A pane was still reported as running Codex long
    /// after Codex had quit.
    nonisolated static func probeForeground(_ surfaceIDs: [UUID], zmxPath: String?) -> [UUID: String]? {
        probePanes(surfaceIDs, zmxPath: zmxPath)?.foreground
    }

    /// What the same `ps` sweep says about each pane.
    struct PaneProbe {
        /// Each pane's foreground command, "" for a shell at its prompt.
        var foreground: [UUID: String]
        /// Panes whose foreground program has a command of its own running.
        var backgroundWork: Set<UUID>
        /// Shells at their prompt with jobs on their terminal.
        var shellJobs: Set<UUID>
        /// Panes whose foreground could not be read, which `foreground`
        /// still gives as "" (its callers' long-standing reading).
        var unreadable: Set<UUID>
    }

    /// `probeForeground`, plus the panes whose foreground program has a
    /// command of its own still running, from the same `ps` sweep. Server
    /// panes are read from their holders, so a `zmxPath` of nil (no zmx)
    /// still reads them.
    nonisolated static func probePanes(_ surfaceIDs: [UUID], zmxPath: String?) -> PaneProbe? {
        let timeout = ZmxRunner.teardownCallTimeout
        let pids = ZmxRunner.sessionPIDs(zmxPath: zmxPath, timeout: timeout)
        guard !pids.isEmpty, let ps = ZmxRunner.psSnapshot(timeout: timeout) else { return nil }
        var probe = PaneProbe(foreground: [:], backgroundWork: [], shellJobs: [], unreadable: [])
        for id in surfaceIDs {
            guard let pid = pids[SessionPersistence.sessionName(for: id)] else { continue }
            probe.foreground[id] = ForegroundProcess.command(forSessionPID: pid, psOutput: ps) ?? ""
            if ForegroundProcess.foreground(forSessionPID: pid, psOutput: ps) == .unknown { probe.unreadable.insert(id) }
            if ForegroundProcess.hasDetachedWork(forSessionPID: pid, psOutput: ps) { probe.backgroundWork.insert(id) }
            if ForegroundProcess.shellHasJobs(forSessionPID: pid, psOutput: ps) { probe.shellJobs.insert(id) }
        }
        return probe
    }

    /// The panes a hibernate somebody asked for may end without asking: each
    /// Claude at rest whose conversation it will hand off
    /// (`BusyPaneGate.handsOffQuietly`). None when no handoff will be
    /// written, since then the conversation is what the question protects.
    ///
    /// `reading` is a CLI request's own. A click has none, so the panes the
    /// cache shows as a resting Claude are probed here: only `ps` shows a dev
    /// server one left running. A probe that fails spares nothing.
    func panesHandingOffQuietly(_ surfaceIDs: [UUID], of project: ProjectRuntime,
                                handoffs: HandoffRequest,
                                reading: BusyPaneGate.Reading?) -> Set<UUID> {
        guard case .manual = handoffs, handoffsEnabled?(project) == true else { return [] }
        func quiet(_ id: UUID, foreground: String?, work: Bool) -> Bool {
            BusyPaneGate.handsOffQuietly(foreground: foreground, agentStatus: agentState(for: id).status,
                                         hasBackgroundWork: work)
        }
        if let reading {
            return Set(surfaceIDs.filter { id in
                let session = SessionPersistence.sessionName(for: id)
                guard let work = BusyPaneGate.hasDetachedWork(session: session, reading: reading) else { return false }
                return quiet(id, foreground: BusyPaneGate.command(session: session, reading: reading, cached: nil),
                             work: work)
            })
        }
        let resting = surfaceIDs.filter { quiet($0, foreground: foregroundBySurface[$0], work: false) }
        guard !resting.isEmpty, let probed = Self.probePanes(resting, zmxPath: ZmxRunner.locate()) else { return [] }
        return Set(resting.filter {
            quiet($0, foreground: probed.foreground[$0], work: probed.backgroundWork.contains($0))
        })
    }

    /// What is in each pane's foreground, for a hibernation about to happen:
    /// the reading `hibernate-after` just took, or a fresh one when Zetty's
    /// window is hidden and the probe's own is stale. nil is "use the
    /// probe's". The core is told each pane's harness from it, so a scripted
    /// hibernate does not miss an agent.
    func foregroundForHibernation(_ surfaceIDs: [UUID], request: HandoffRequest) -> [UUID: String]? {
        if case .automatic(_, let read) = request { return read }
        guard !NSApp.isActive else { return nil }
        return Self.probeForeground(surfaceIDs, zmxPath: ZmxRunner.locate())
    }
}

// MARK: - Putting a project away

/// A project whose agents are compacting before it is put away. Still
/// awake; the core's run is what decides (`HibernationRun`).
struct HibernationInProgress {
    /// The core's name for the project: its settings key, which the records
    /// it saves carry.
    let key: String
    let panes: Set<UUID>
    let isAutomatic: Bool
    let startedAt: Date
    /// The panes still compacting, as the core last said.
    var writing: Set<UUID> = []
    /// How many agents the banner counts.
    var agentPanes: Int
    /// zettyd runs it (a Server Project): its feed says how it goes, and
    /// `key` is zettyd's project id.
    var onServer = false
    /// How the feed says zettyd's run is going (`ServerHibernationRun`).
    var serverRun = ServerHibernationRun()
}

/// Why a project was left awake: the pane that could not hand off (when the
/// core named one), and what stopped it, phrased to follow "Pane x: ".
struct HandoffFailure: Equatable {
    let pane: UUID?
    let reason: String
}

/// A hibernation the core, or zettyd for a Server Project, has to be asked
/// to run: built on main by `prepareHibernation`, asked off it, and answered
/// to `hibernationAnswered`.
struct HibernationTicket: Sendable {
    enum Target: Sendable {
        case core(AgentCore, CoreRequest)
        /// zettyd's ids; `own` is the asking pane's.
        case server(socket: String, project: String, handoff: Bool, own: String?)
    }

    let target: Target
    let projectID: UUID

    /// Blocking: off main only. zettyd's answer reads as the core's.
    func ask() -> CoreReply {
        switch target {
        case .core(let core, let request):
            do { return try core.call(request) } catch { return .error(message: "\(error)") }
        case .server(let socket, let project, let handoff, let own):
            do {
                // Cheap and idempotent: a zettyd restarted since the last
                // handover would otherwise take the app's flag again.
                try ServerHibernation.ownHibernation(socket: socket, timeout: TerminalViewController.serverRequestTimeout)
                let answer = try ServerHibernation.hibernate(
                    socket: socket, project: project, handoff: handoff, own: own,
                    timeout: TerminalViewController.serverRequestTimeout)
                return .hibernating(compactSelf: answer.own == SelfCompaction.compact.rawValue)
            } catch let error as ServerError {
                return .error(message: error.message)
            } catch {
                return .error(message: "\(error)")
            }
        }
    }
}

extension TerminalViewController {

    /// Starts a hibernation: with agents to hand off, the core's run (each
    /// compacts where the person can see it; the project is put away when
    /// every one has, or left awake when one cannot), and otherwise the
    /// project is put away now. Nil when there is nothing to ask the core;
    /// otherwise the caller asks the ticket off main and hands the reply to
    /// `hibernationAnswered`.
    ///
    /// `asker` is a pane that asked for this from its own agent and compacts
    /// itself (`--self`); it is waited on, never typed into.
    func prepareHibernation(of project: ProjectRuntime, panes: [UUID], request: HandoffRequest,
                            compactingItself asker: UUID?) -> HibernationTicket? {
        if let socket = hibernationServer(for: project) {
            return prepareServerHibernation(of: project, panes: panes, request: request,
                                            compactingItself: asker, socket: socket)
        }
        let kind: AgentCore.HibernateKind
        var lastActivity: [UUID: Date] = [:]
        switch request {
        case .none: kind = .manual
        case .manual: kind = .manual
        case .automatic(let dates, _): kind = .automatic; lastActivity = dates
        }
        let foreground = foregroundForHibernation(panes, request: request)
        let asks: [AgentCore.HibernateAsk] = panes.compactMap { id in
            guard let facts = corePaneFacts(for: id, using: foreground) else { return nil }
            return .init(facts: facts, session: SessionPersistence.sessionName(for: id),
                         title: displayTitle(for: workspace.surface(with: id)),
                         lastActivity: lastActivity[id]?.timeIntervalSince1970)
        }
        let agents = asks.filter { $0.facts.harness.flatMap(AgentKind.init(rawValue:)).map(Self.handsOff) == true }
        guard case .none = request else {
            if handoffsEnabled?(project) == true, !agents.isEmpty, let core = agentCore {
                hibernationsInProgress[project.id] = HibernationInProgress(
                    key: project.settingsKey, panes: Set(panes), isAutomatic: kind == .automatic,
                    startedAt: Date(), agentPanes: agents.count)
                ZettyLog.lifecycle.log("hibernate: \(project.name) asks the core to hand off \(agents.count) agent(s)")
                hibernationChromeChanged(for: project.id)
                return HibernationTicket(
                    target: .core(core, .hibernate(project: project.settingsKey, kind: kind, panes: asks,
                                                   asker: asker?.uuidString)),
                    projectID: project.id)
            }
            putAwayNow(project, panes: panes, answering: asker != nil)
            return nil
        }
        putAwayNow(project, panes: panes, answering: asker != nil)
        return nil
    }

    /// The harnesses that compact into a handoff.
    nonisolated static func handsOff(_ kind: AgentKind) -> Bool { kind == .claude || kind == .codex }

    /// Puts a project with nothing to hand off away. Answering a pane of its
    /// own, a turn later: that pane's session ends with the project, and its
    /// command is still waiting on the reply.
    private func putAwayNow(_ project: ProjectRuntime, panes: [UUID], answering: Bool) {
        guard answering else { putAway(project, surfaceIDs: panes); return }
        DispatchQueue.main.async { [weak self] in self?.putAway(project, surfaceIDs: panes) }
    }

    /// Asks the core for a hibernation, off main, for a caller with no one
    /// waiting on the answer (a click, `hibernate-after`, a Space).
    func runHibernation(_ ticket: HibernationTicket) {
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let reply = ticket.ask()
            DispatchQueue.main.async { self?.hibernationAnswered(ticket.projectID, reply) }
        }
    }

    /// The core's answer to a hibernate. Its run reports how it ended with
    /// `coreHibernationFinished`, which may already have come.
    func hibernationAnswered(_ projectID: UUID, _ reply: CoreReply) {
        guard let run = hibernationsInProgress[projectID] else { return }
        switch reply {
        case .hibernating:
            // zettyd's run is followed on its feed (`applyServerWorkspace`).
            if !run.onServer { pollHibernationStates() }
        case .refused(let message), .error(let message):
            hibernationsInProgress.removeValue(forKey: projectID)
            ZettyLog.lifecycle.error(
                "hibernate: \(run.onServer ? "the server" : "the core") refused \(run.key): \(message)")
            hibernationChromeChanged(for: projectID)
        default:
            break
        }
    }

    /// The core's run for `key` ended: put away, left awake, or cancelled.
    func coreHibernationFinished(_ key: String, outcome: String, pane: String?, reason: String?) {
        guard let (projectID, run) = hibernationsInProgress.first(where: { $0.value.key == key })
            .map({ ($0.key, $0.value) }) else {
            // Called off here first: what that run saved is not wanted.
            if let since = abandonedHibernations.removeValue(forKey: key), outcome == "put_away" {
                discardHandoffs(of: key, since: since)
            }
            return
        }
        hibernationsInProgress.removeValue(forKey: projectID)
        switch outcome {
        case "put_away":
            finishHibernation(of: projectID, run)
        case "left_awake":
            leaveAwake(projectID, .init(pane: pane.flatMap(UUID.init(uuidString:)),
                                        reason: reason ?? "it could not hand off"))
        default:
            ZettyLog.lifecycle.log("hibernate: \(key) cancelled")
            hibernationChromeChanged(for: projectID)
        }
    }

    /// The core saved the records; minutes may have passed. A pane added or
    /// closed since was never examined, and a project `hibernate-after`
    /// picked is not put away from under somebody who has come back to it.
    private func finishHibernation(of projectID: UUID, _ run: HibernationInProgress) {
        func abandon(_ why: String) {
            ZettyLog.lifecycle.log("hibernate: cancelled, \(why)")
            discardHandoffs(of: run.key, since: run.startedAt)
            hibernationChromeChanged(for: projectID)
        }
        guard let project = workspace.projects.first(where: { $0.id == projectID }),
              !project.isHibernated else { return abandon("the project is gone") }
        let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        guard Set(panes) == run.panes else { return abandon("its panes changed") }
        guard !(run.isAutomatic && projectsOnScreen.contains(projectID)) else {
            return abandon("it is on screen again")
        }
        ZettyLog.lifecycle.log("hibernate: \(project.name) put away with its handoffs")
        putAway(project, surfaceIDs: panes)
        refreshHandoffRecords()
    }

    /// Removes the records a run that was not put away saved: those of
    /// `key` written since it started. Its other handoffs, waiting to be
    /// picked, stay.
    private func discardHandoffs(of key: String, since: Date) {
        guard let core = agentCore else { return }
        let from = since.timeIntervalSinceReferenceDate - 1
        DispatchQueue.global(qos: .utility).async { [weak self] in
            if case .records(let saved)? = try? core.call(.records(project: key)) {
                for record in saved where record.requestedAt >= from && record.wake == nil {
                    _ = try? core.call(.deleteRecord(pane: record.surface))
                }
            }
            DispatchQueue.main.async { self?.refreshHandoffRecords() }
        }
    }

    /// A pane could not hand off. The project stays awake, and says so (the
    /// sidebar row and `HandoffBanner`). Kept, so `hibernate-after` does not
    /// try again every minute.
    func leaveAwake(_ projectID: UUID, _ failure: HandoffFailure) {
        handoffFailures[projectID] = failure
        if let project = workspace.projects.first(where: { $0.id == projectID }) {
            project.keptAwake = true
            ZettyLog.lifecycle.log("hibernate: \(project.name) left awake, pane "
                + "\(failure.pane.map(SessionPersistence.shortID(for:)) ?? "?"): \(failure.reason)")
        }
        hibernationChromeChanged(for: projectID)
    }

    /// Calls a hibernation off while its agents are still compacting. The
    /// project was never put away, so there is nothing to bring back; a
    /// conversation that has already compacted stays compacted.
    func cancelHibernation(of projectID: UUID, why: String) {
        guard let run = hibernationsInProgress.removeValue(forKey: projectID) else { return }
        if run.onServer, let socket = serverAgentSocket {
            // zettyd saves nothing until it puts the project away.
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    try ServerHibernation.cancel(socket: socket, project: run.key, timeout: Self.serverRequestTimeout)
                } catch {
                    ZettyLog.lifecycle.error("hibernate: the server did not take the cancel: \(error)")
                }
            }
        } else {
            abandonedHibernations[run.key] = run.startedAt
            agentCore?.callAsync(.cancelHibernate(project: run.key)) { _ in }
        }
        ZettyLog.lifecycle.log("hibernate: cancelled, \(why)")
        hibernationChromeChanged(for: projectID)
    }

    /// Ends every attempt whose project is gone or whose panes changed. From
    /// `reconcileSessions`, the sweep every close path already reaches.
    func cancelOutdatedHibernations() {
        for (projectID, run) in hibernationsInProgress {
            let panes = workspace.projects.first { $0.id == projectID }?
                .tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
            if panes.map(Set.init) != run.panes {
                cancelHibernation(of: projectID, why: "its panes changed")
            }
        }
        handoffFailures = handoffFailures.filter { projectID, _ in
            workspace.projects.contains { $0.id == projectID }
        }
    }

    /// Reads which panes are still compacting, once a second while any
    /// hibernation is under way: the sidebar row and `zetty status`.
    func pollHibernationStates() {
        let keys = hibernationsInProgress.filter { !$0.value.onServer }.mapValues(\.key)
        guard !hibernationStatePolling, !keys.isEmpty, let core = agentCore else { return }
        hibernationStatePolling = true
        DispatchQueue.global(qos: .utility).async { [weak self] in
            var writing: [UUID: Set<UUID>] = [:]
            for (id, key) in keys {
                if case .hibernationState(_, let panes, _)? = try? core.call(.hibernationState(project: key)) {
                    writing[id] = Set(panes.compactMap(UUID.init(uuidString:)))
                }
            }
            DispatchQueue.main.async {
                guard let self else { return }
                self.hibernationStatePolling = false
                var changed = false
                for (id, panes) in writing {
                    guard var run = self.hibernationsInProgress[id], run.writing != panes else { continue }
                    run.writing = panes
                    self.hibernationsInProgress[id] = run
                    changed = true
                }
                if changed { self.setNeedsChromeRefresh(tabBar: false, sidebar: true) }
                guard self.hibernationsInProgress.values.contains(where: { !$0.onServer }) else { return }
                DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.pollHibernationStates() }
            }
        }
    }

    /// The sidebar row always, and the banner when the project is the one on
    /// screen. Coalesced: a compaction finishing is machine-driven.
    func hibernationChromeChanged(for projectID: UUID) {
        setNeedsChromeRefresh(tabBar: false, sidebar: true)
        guard !tileMode, workspace.activeProject.id == projectID else { return }
        rebuildSurfaceNodeView()
        if let focused = focusedTerminalView() { view.window?.makeFirstResponder(focused) }
    }

    /// The banner's Dismiss.
    func dismissHandoffFailure(for projectID: UUID) {
        guard handoffFailures.removeValue(forKey: projectID) != nil else { return }
        hibernationChromeChanged(for: projectID)
    }

    /// The banner for the active project, when it has something to say.
    func makeHandoffBanner() -> HandoffBanner? {
        let project = workspace.activeProject
        let projectID = project.id
        if let run = hibernationsInProgress[projectID] {
            return HandoffBanner(.writing(agentPanes: run.agentPanes), onPrimary: { [weak self] in
                self?.cancelHibernation(of: projectID, why: "cancelled from the banner")
            })
        }
        if let failure = handoffFailures[projectID] {
            return HandoffBanner(
                .failed(pane: failure.pane.map(SessionPersistence.shortID(for:)) ?? "?", reason: failure.reason),
                onPrimary: { [weak self] in
                    guard let self, let project = workspace.projects.first(where: { $0.id == projectID })
                    else { return }
                    hibernateProject(project, handoffs: .none)
                },
                onDismiss: { [weak self] in self?.dismissHandoffFailure(for: projectID) })
        }
        return nil
    }
}

// MARK: - The records

extension TerminalViewController {

    /// Reads every handoff record from the core into `handoffRecords`, off
    /// main, and redraws what lists them.
    func refreshHandoffRecords(then: (() -> Void)? = nil) {
        guard let core = agentCore else { then?(); return }
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let read: [HandoffRecord]? = {
                if case .records(let all)? = try? core.call(.records(project: nil)) { return all }
                return nil
            }()
            DispatchQueue.main.async {
                guard let self else { return }
                if let read, read != self.handoffRecords {
                    self.handoffRecords = read
                    self.setNeedsChromeRefresh(tabBar: false, sidebar: true)
                    // The hibernated screen lists them.
                    if !self.tileMode, self.workspace.activeProject.isHibernated { self.rebuildSurfaceNodeView() }
                }
                then?()
            }
        }
    }

    /// Removes the records no project owns any more: a record names its
    /// project, or (from before records did) its pane. Blocking — off main.
    nonisolated static func sweepHandoffs(core: AgentCore, keeping panes: Set<UUID>, projects: Set<String>) {
        guard case .records(let all)? = try? core.call(.records(project: nil)) else { return }
        for record in all {
            let owned = record.project.map(projects.contains) ?? record.surfaceID.map(panes.contains) ?? false
            if !owned { _ = try? core.call(.deleteRecord(pane: record.surface)) }
        }
    }

    /// What `zetty status` says about a pane's handoff: `writing` while its
    /// project waits on it to be put away, `failed` on the pane that left
    /// its project awake, `ready` on a hibernated pane that will wake by
    /// resuming its compacted conversation.
    func handoffState(for surfaceID: UUID, in project: ProjectRuntime) -> String? {
        if hibernationServer(for: project) != nil { return serverHandoffStates[surfaceID] }
        if let run = hibernationsInProgress[project.id] {
            return run.writing.contains(surfaceID) ? "writing" : nil
        }
        if let failure = handoffFailures[project.id], failure.pane == surfaceID { return "failed" }
        guard project.isHibernated else { return nil }
        return handoffRecords.contains { $0.surface == surfaceID.uuidString } ? "ready" : nil
    }

    /// The handoffs waiting to be picked in a project, newest first: every
    /// one of a hibernated project's, and whatever an awake one has not
    /// started yet.
    func waitingHandoffs(for project: ProjectRuntime) -> [HandoffRecord] {
        if hibernationServer(for: project) != nil { return serverWaitingHandoffs(for: project) }
        let panes = Set(project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id.uuidString) })
        return handoffRecords
            .filter { $0.isWaiting(in: project.settingsKey, panes: panes) }
            .sorted { ($0.requestedAt, $0.surface) > ($1.requestedAt, $1.surface) }
    }

    /// Throws a waiting handoff away: from the hibernated project's screen,
    /// or from the chooser a new tab or split shows. Only the record goes.
    /// The compacted conversation is the harness's and stays in its history,
    /// so this is not asked about first.
    func deleteHandoff(_ record: HandoffRecord) {
        if deleteServerHandoff(record) { return }
        handoffRecords.removeAll { $0.surface == record.surface }
        agentCore?.callAsync(.deleteRecord(pane: record.surface)) { _ in }
        ZettyLog.lifecycle.log("handoff: \(record.surfaceID.map(SessionPersistence.shortID(for:)) ?? "?") deleted")
        setNeedsChromeRefresh(tabBar: false, sidebar: true)
        // The hibernated screen lists them, and may now have none to list.
        guard !tileMode, workspace.activeProject.isHibernated else { return }
        rebuildSurfaceNodeView()
    }
}

// MARK: - Waking

extension TerminalViewController {

    /// Queues each pane's way back, before a woken project's panes spawn.
    /// Delivered lazily like every startup command, so a tab nobody opens
    /// spends no turn.
    ///
    /// This is the wake that puts the whole layout back, each agent pane
    /// resuming its own handoff: `zetty wake`, a CLI verb or a tile waking a
    /// project for a pane it is about to drive. A wake picked on the
    /// hibernated screen has already decided what its one pane starts with.
    func queueHandoffWakes(for project: ProjectRuntime) {
        let alreadyDecided = singlePaneWakes.remove(project.id) != nil
        let surfaces = project.tabList.trees.flatMap { $0.layout.surfaces }
        var choices: [UUID: HandoffWakeChoice] = [:]
        // A pick is for this wake only, handoff or not: left behind, it
        // would decide a wake months from now.
        for surface in surfaces {
            if let choice = handoffWakeChoices.removeValue(forKey: surface.id) { choices[surface.id] = choice }
        }
        // zettyd types a Server Project's lines itself.
        guard !alreadyDecided, hibernationServer(for: project) == nil else { return }
        // Every pane is asked about: the core plans only those with a record,
        // and `handoffRecords` may not have caught up with a put-away yet.
        planHandoffWakes(surfaces, project: project.settingsKey, choices: choices)
    }

    /// Asks the core for each pane's wake line, off main, holding the panes'
    /// startup until it answers (`wakePlanHolds`).
    private func planHandoffWakes(_ surfaces: [Surface], project key: String,
                                  choices: [UUID: HandoffWakeChoice]) {
        guard let core = agentCore, !surfaces.isEmpty else { return }
        let ids = surfaces.map(\.id)
        wakePlanHolds.formUnion(ids)
        var groups: [HandoffWakeChoice?: [AgentCore.WakeAsk]] = [:]
        for surface in surfaces {
            groups[choices[surface.id], default: []]
                .append(.init(pane: surface.id.uuidString, spawnedAccount: surface.accountID))
        }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var lines: [AgentCore.PlannedLine] = []
            for (choice, asks) in groups {
                let picked = choice.flatMap { AgentCore.WakeChoice(rawValue: $0.rawValue) }
                if case .wakeLines(let planned)? = try? core.call(.planWake(project: key, choice: picked, panes: asks)) {
                    lines += planned
                }
            }
            DispatchQueue.main.async { self?.handoffWakesPlanned(lines, held: ids) }
        }
    }

    private func handoffWakesPlanned(_ lines: [AgentCore.PlannedLine], held: [UUID]) {
        for planned in lines {
            guard let id = UUID(uuidString: planned.pane), let surface = workspace.surface(with: id) else { continue }
            guard case .agent(let line, let resuming) = planned.line else {
                ZettyLog.lifecycle.log("handoff: \(SessionPersistence.shortID(for: id)) wakes as a plain shell")
                continue
            }
            ZettyLog.lifecycle.log("handoff: \(SessionPersistence.shortID(for: id)) wakes "
                + (resuming ? "resuming" : "fresh"))
            // Guarded like a recovery resume: never typed into a live agent.
            queueStartupCommands([id: line], asAgentResume: true)
            handoffWakeSurfaces.insert(id)
            handoffBootSurfaces[id] = resuming ? Self.resumingHandoffMessage : Self.startingAgentMessage
            holdAccountForWake(surface, harness: planned.harness,
                               account: handoffRecords.first { $0.surface == planned.pane }?.accountID)
        }
        releaseWakePlanHold(held)
        refreshHandoffRecords()
    }

    /// The chip must name the login the agent comes back under, and the
    /// probe must not clear it while the pane sits at a bare shell.
    private func holdAccountForWake(_ surface: Surface, harness: String, account: String?) {
        guard let account else { return }
        let login = AgentAccountResolver.resumeLogin(
            agentID: harness, runningAccountID: account, spawnedAccountID: surface.accountID,
            accounts: accountsProvider?() ?? [], home: NSHomeDirectory())
        if login != .inherited { holdRunningAccountForResume(surfaceID: surface.id, accountID: account) }
    }

    /// The woken pane's agent is back: its record is spent.
    func consumeHandoff(_ surfaceID: UUID) {
        guard handoffWakeSurfaces.remove(surfaceID) != nil, let core = agentCore else { return }
        core.callAsync(.consumeOnEvent(pane: surfaceID.uuidString, replay: false)) { [weak self] result in
            guard case .success(.consumed(true)) = result else { return }
            DispatchQueue.main.async {
                ZettyLog.lifecycle.log("handoff: \(SessionPersistence.shortID(for: surfaceID)) consumed")
                self?.refreshHandoffRecords()
            }
        }
    }

    /// How long after its wake line is queued a record is consumed on the
    /// probe's word alone. Hooks are optional, and by then the harness has
    /// long since started.
    static let handoffConsumeDelay: TimeInterval = 60

    /// The backstop for a pane whose harness never reports through a hook.
    /// It takes its own reading: the poll behind `foregroundBySurface` stops
    /// while no Zetty window is on screen, and a record left unconsumed has
    /// its wake line typed into the pane again at the next launch.
    func scheduleHandoffConsume(_ surfaceID: UUID) {
        guard handoffWakeSurfaces.contains(surfaceID) else { return }
        let zmx = ZmxRunner.locate()
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + Self.handoffConsumeDelay) {
            let running = Self.probeForeground([surfaceID], zmxPath: zmx)?[surfaceID]
            guard let running, AgentKind(rawValue: running).map(Self.handsOff) == true else { return }
            DispatchQueue.main.async { [weak self] in self?.consumeHandoff(surfaceID) }
        }
    }

    /// A quit loses queued wake lines; the records say which are still due.
    /// Called once at launch, after accounts and settings are loaded.
    ///
    /// Only a record marked as on its way back (`wake`) is acted on. One
    /// without is a handoff waiting to be picked, in a hibernated project or
    /// in an awake one that has not started it yet.
    func restoreHandoffState() {
        guard let core = agentCore else { return }
        refreshHandoffRecords { [weak self] in
            guard let self else { return }
            var due: [Surface] = []
            for record in handoffRecords where record.wake != nil {
                // A pane that is gone is the sweep's.
                guard let id = record.surfaceID, let project = workspace.project(containing: id),
                      let surface = workspace.surface(with: id), !project.isHibernated else { continue }
                // A restart-recovery resume for the same pane describes
                // something later and wins; guarded delivery skips a pane
                // whose agent is in fact already running.
                guard !hasPendingStartupCommand(for: id) else {
                    core.callAsync(.deleteRecord(pane: record.surface)) { _ in }
                    continue
                }
                due.append(surface)
            }
            let byProject = Dictionary(grouping: due) { self.workspace.project(containing: $0.id)?.settingsKey ?? "" }
            for (key, surfaces) in byProject { planHandoffWakes(surfaces, project: key, choices: [:]) }
        }
    }
}

// MARK: - Waking as one pane

extension TerminalViewController {
    /// What a pane's cover says while its agent starts; see
    /// `coverPaneWhileAgentBoots`.
    static let resumingHandoffMessage = "Resuming handoff…"
    static let startingAgentMessage = "Starting agent…"
}

/// What the one pane of a waking project starts with.
enum HandoffStart {
    case handoff(HandoffRecord)
    /// A new conversation in this harness.
    case fresh(AgentKind)
    case shell

    /// As the core's `PlanPaneWake` takes it.
    var coreStart: String {
        switch self {
        case .handoff(let record): return "handoff:\(record.surface)"
        case .fresh(let kind): return "fresh:\(kind.rawValue)"
        case .shell: return "shell"
        }
    }
}

extension TerminalViewController {

    /// Wakes a hibernated project as ONE pane, started as picked on its
    /// screen. Its handoffs are not put back as a layout (Glen, 2026-10-08):
    /// the one picked starts here and the rest wait, offered again by the
    /// agent chooser whenever a tab or split is added. The core plans the
    /// line and files the handoffs not picked so they are not overwritten.
    func wakeProject(_ project: ProjectRuntime, startingWith start: HandoffStart) {
        guard project.isHibernated else { return }
        if let socket = hibernationServer(for: project) {
            return wakeServerProject(project, startingWith: start, socket: socket)
        }
        var picked: HandoffRecord?
        if case .handoff(let record) = start { picked = record }
        // The picked handoff's own pane when the layout still has it, so its
        // title and directory carry over.
        let pane = project.tabList.collapse(toSurface: picked?.surfaceID)
        if let core = agentCore {
            let asks = project.tabList.trees.flatMap { $0.layout.surfaces }
                .map { AgentCore.WakeAsk(pane: $0.id.uuidString, spawnedAccount: $0.accountID) }
            let request = CoreRequest.planPaneWake(project: project.settingsKey, panes: asks,
                                                   start: start.coreStart, keepPane: pane.uuidString)
            wakePlanHolds.insert(pane)
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let reply = try? core.call(request)
                DispatchQueue.main.async { self?.paneWakePlanned(reply, pane: pane, start: start) }
            }
        }
        ZettyLog.lifecycle.log("handoff: \(project.name) wakes as one pane")
        singlePaneWakes.insert(project.id)
        wakeProject(project)
    }

    private func paneWakePlanned(_ reply: CoreReply?, pane: UUID, start: HandoffStart) {
        defer {
            releaseWakePlanHold([pane])
            refreshHandoffRecords()
        }
        guard case .paneWake(let wake)? = reply else {
            ZettyLog.lifecycle.error("handoff: no wake line for \(SessionPersistence.shortID(for: pane))")
            return
        }
        guard case .agent(let line, let resuming) = wake.line else { return }
        var fromHandoff = false
        if case .handoff(let record) = start {
            fromHandoff = true
            if let surface = workspace.surface(with: pane) {
                holdAccountForWake(surface, harness: record.agent, account: record.accountID)
            }
        }
        queueStartupCommands([pane: line], asAgentResume: fromHandoff)
        handoffBootSurfaces[pane] = resuming ? Self.resumingHandoffMessage : Self.startingAgentMessage
    }

    /// The line that starts a waiting handoff in a new tab or split, which
    /// spawns on the handoff's own login: off main, then `done` on main with
    /// the line (nil when none) and whether it resumes. The record is spent.
    func startWaitingHandoff(_ record: HandoffRecord, done: @escaping (String?, Bool) -> Void) {
        // The new pane is spawned on the handoff's own login (`onProceed`).
        if takeServerHandoff(record, account: record.accountID, done: done) { return }
        guard let core = agentCore else { done(nil, false); return }
        let ask = AgentCore.WakeAsk(pane: record.surface, spawnedAccount: record.accountID)
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var line: String?
            var resuming = false
            if case .wakeLines(let planned)? = try? core.call(.planWake(project: record.project ?? "",
                                                                         choice: .resume, panes: [ask])),
               case .agent(let planned, let resumes)? = planned.first?.line {
                line = planned
                resuming = resumes
            }
            _ = try? core.call(.deleteRecord(pane: record.surface))
            DispatchQueue.main.async {
                self?.refreshHandoffRecords()
                done(line, resuming)
            }
        }
    }
}

// MARK: - hibernate-after

extension TerminalViewController {

    /// A key reached a pane: its project is in use, and no longer merely
    /// kept awake because somebody woke it, and its pane is being typed in
    /// (no zmx move while it is, `ZmxMigrationPolicy`). A few assignments
    /// per keystroke; nothing is saved or refreshed by it.
    func noteUserInput() {
        guard let project = keyboardProject else { return }
        let now = Date()
        project.lastUsedAt = now
        project.keptAwake = false
        if let surface = keyboardSurfaceID { zmxMigration.lastKeyInput[surface] = now }
        if project.serverOwned {
            serverUsedSinceReport.insert(project.id)
            reportServerUse(throttled: true)
        }
        // Typing into a project that is on its way out is a change of mind.
        // After this key is delivered: the cancel rebuilds the pane area.
        guard hibernationsInProgress[project.id] != nil else { return }
        let projectID = project.id
        DispatchQueue.main.async { [weak self] in
            self?.cancelHibernation(of: projectID, why: "it was typed into")
        }
    }

    /// How long a pass may stay out before it is given up on. Its reads are
    /// bounded individually; this covers a `zmx list` or `ps` that hangs.
    private static let autoHibernationPassTimeout: TimeInterval = 300

    /// A project as a `hibernate-after` pass tells the core of it.
    private func projectUse(_ project: ProjectRuntime, onScreen: Bool) -> AgentCore.ProjectUse {
        AgentCore.ProjectUse(
            id: project.id.uuidString, isHome: project.isHome, active: false,
            hibernated: project.isHibernated, autoDisabled: autoHibernateDisabled?(project) ?? false,
            keptAwake: project.keptAwake, onScreen: onScreen,
            lastUsedAt: project.lastUsedAt?.timeIntervalSince1970,
            preparing: hibernationsInProgress[project.id] != nil)
    }

    /// One `hibernate-after` pass, every minute. The idle clock and the hook
    /// states are here on main; the core decides which projects are idle on
    /// that clock alone, then reads each candidate's panes off main (what is
    /// really in front, a draft in an agent's box, when it last wrote its
    /// transcript) and says whether it goes.
    func evaluateAutoHibernation() {
        // zettyd times Server Projects: it hears what is on screen and used
        // every pass, whether or not the app times anything itself.
        reportServerUse(throttled: false, periodic: true)
        let after = autoHibernateAfter?() ?? 0
        guard after > 0, workspace.projects.count > 1, let core = agentCore else { return }
        let now = Date()
        if let started = autoHibernationPassStartedAt,
           now.timeIntervalSince(started) < Self.autoHibernationPassTimeout { return }

        let onScreen = projectsOnScreen
        // Every project is shown to the core for its count; only these may
        // be candidates (never a Server Project zettyd times).
        let timed = Set((serverOwnsHibernation ? ServerProjectScope.appTimed(workspace.projects)
                                               : workspace.projects).map(\.id))
        var uses: [AgentCore.ProjectUse] = []
        var rests: [String: [(UUID, AgentCore.RestAsk)]] = [:]
        // Every project, so the core counts them (one alone is never put
        // away); those on screen or never seen used are stamped now.
        for project in workspace.projects {
            let isOnScreen = onScreen.contains(project.id)
            if isOnScreen || project.lastUsedAt == nil { project.lastUsedAt = now }
            let use = projectUse(project, onScreen: isOnScreen)
            uses.append(use)
            guard !isOnScreen, !use.preparing, !use.hibernated, timed.contains(project.id) else { continue }
            rests[use.id] = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }.compactMap { id in
                corePaneFacts(for: id).map {
                    (id, AgentCore.RestAsk(facts: $0, session: SessionPersistence.sessionName(for: id)))
                }
            }
        }
        guard !rests.isEmpty else { return }
        autoHibernationPassStartedAt = now
        DispatchQueue.global(qos: .utility).async { [weak self] in
            var decided: [(UUID, [UUID: AgentCore.PaneRest])] = []
            if case .candidates(let ids)? = try? core.call(.autoCandidates(after: after, projects: uses)) {
                for id in ids {
                    guard let use = uses.first(where: { $0.id == id }), let asks = rests[id],
                          case .rests(let read)? = try? core.call(.readRests(panes: asks.map(\.1))),
                          read.count == asks.count,
                          case .decision(true)? = try? core.call(.shouldHibernate(project: use, panes: read, after: after)),
                          let projectID = UUID(uuidString: id)
                    else { continue }
                    decided.append((projectID, Dictionary(uniqueKeysWithValues: zip(asks.map(\.0), read))))
                }
            }
            let asked = rests.mapValues { Dictionary(uniqueKeysWithValues: $0.map { ($0.0, $0.1.facts.status) }) }
            DispatchQueue.main.async {
                guard let self else { return }
                self.autoHibernationPassStartedAt = nil
                for (projectID, read) in decided {
                    self.finishAutoHibernation(projectID, rests: read, statuses: asked[projectID.uuidString] ?? [:])
                }
            }
        }
    }

    /// Back on main with the core's yes. Re-checked: a minute's worth of
    /// world happened meanwhile, and a hook that has spoken since makes this
    /// pass's reading stale (the next one decides).
    private func finishAutoHibernation(_ projectID: UUID, rests: [UUID: AgentCore.PaneRest],
                                       statuses: [UUID: AgentCore.State?]) {
        guard let project = workspace.projects.first(where: { $0.id == projectID }),
              !project.isHibernated, hibernationsInProgress[projectID] == nil,
              !projectsOnScreen.contains(projectID) else { return }
        let current = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        guard Set(current) == Set(rests.keys) else { return }
        guard current.allSatisfy({
            agentState(for: $0).status.flatMap(AgentCore.State.init(status:)) == statuses[$0] ?? nil
        }) else { return }
        var lastActivity: [UUID: Date] = [:]
        var foreground: [UUID: String] = [:]
        for (id, rest) in rests {
            if let at = rest.transcriptAt { lastActivity[id] = Date(timeIntervalSince1970: at) }
            switch rest.front {
            case .shell: foreground[id] = ""
            case .tool(let name, _): foreground[id] = name
            case .unknown: break
            }
        }
        ZettyLog.lifecycle.log("hibernate-after: putting \(project.name) away")
        hibernateProject(project, confirmIfBusy: false,
                         handoffs: .automatic(lastActivity: lastActivity, foreground: foreground))
    }
}
