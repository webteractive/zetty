import AppKit
import ZettyCore
import ZettyServer

/// A Server Project's hibernation, run by zettyd once the app has handed it
/// over (`serverOwnsHibernation`): its handoffs, put-away, wake and
/// `hibernate-after` go on with the app quit, and the app only asks and
/// follows. What zettyd's feed says is mirrored here (`applyServerWorkspace`):
/// a project it put away is put away here with its sessions already ended,
/// and one it woke is woken here with no line to type. The rules are in
/// `.hydra/rules/hibernation-handoffs.md` and `zetty-server.md`.
extension TerminalViewController {

    /// How long one request to zettyd may take.
    /// How long after its handoffs stop writing a run is read again
    /// before it counts as called off.
    static let serverRunSettleDelay: TimeInterval = 3
    nonisolated static let serverRequestTimeout: TimeInterval = 5
    /// Keystrokes report use at most this often; the minute's pass always does.
    static let serverUseReportInterval: TimeInterval = 5

    /// zettyd's socket when it runs this project's hibernation, else nil
    /// (the app's own core runs it).
    func hibernationServer(for project: ProjectRuntime) -> String? {
        guard project.serverOwned, serverOwnsHibernation, let socket = serverAgentSocket else { return nil }
        return socket
    }

    /// `prepareHibernation` for a Server Project: zettyd decides who hands
    /// off; the run is followed on its feed.
    func prepareServerHibernation(of project: ProjectRuntime, panes: [UUID], request: HandoffRequest,
                                  compactingItself asker: UUID?, socket: String) -> HibernationTicket {
        let handoff: Bool
        if case .none = request { handoff = false } else { handoff = handoffsEnabled?(project) == true }
        let agents = panes.filter { agentStates.kind($0).map(Self.handsOff) == true }.count
        var run = HibernationInProgress(key: project.id.serverID, panes: Set(panes), isAutomatic: false,
                                        startedAt: Date(), agentPanes: agents)
        run.onServer = true
        hibernationsInProgress[project.id] = run
        ZettyLog.lifecycle.log("hibernate: \(project.name) asks the server to hand off")
        hibernationChromeChanged(for: project.id)
        return HibernationTicket(
            target: .server(socket: socket, project: project.id.serverID, handoff: handoff,
                            own: asker?.serverID),
            projectID: project.id)
    }

    // MARK: - The feed

    /// zettyd's projects as its feed last showed them: each pane's handoff
    /// state for the sidebar, the banner and `zetty status`, and each Server
    /// Project's hibernation mirrored here.
    func applyServerWorkspace(_ states: [ServerProjectState]) {
        var handoffs: [UUID: String] = [:]
        for state in states {
            for (pane, word) in state.handoffs {
                if let id = UUID(serverID: pane) { handoffs[id] = word }
            }
        }
        var changed = handoffs != serverHandoffStates
        serverHandoffStates = handoffs
        guard serverOwnsHibernation else {
            if changed { setNeedsChromeRefresh(tabBar: false, sidebar: true) }
            return
        }
        for state in states {
            guard let id = UUID(serverID: state.id),
                  let project = workspace.projects.first(where: { $0.id == id }), project.serverOwned
            else { continue }
            lastServerStates[id] = state
            if followServerRun(of: project, state) { continue }
            let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
            if state.hibernated, !project.isHibernated {
                ZettyLog.lifecycle.log("hibernate: \(project.name) put away by the server")
                putAway(project, surfaceIDs: panes, sessionsEnded: true)
                refreshServerHandoffs(for: project)
                changed = true
            } else if !state.hibernated, project.isHibernated, !serverWakesInFlight.contains(id) {
                ZettyLog.lifecycle.log("handoff: \(project.name) woken by the server")
                serverWoken.insert(id)
                wakeProject(project, movesView: false, keeps: false)
                refreshServerHandoffs(for: project)
                changed = true
            } else if state.hibernated, serverHandoffRecords[id] == nil {
                refreshServerHandoffs(for: project)
            }
        }
        guard changed else { return }
        setNeedsChromeRefresh(tabBar: false, sidebar: true)
        if !tileMode, workspace.activeProject.isHibernated { rebuildSurfaceNodeView() }
    }

    /// Follows a run this app asked zettyd for. True while it is still going
    /// (nothing to mirror yet) or once it ended without being put away.
    /// Nothing writing is read again a moment later: the handoffs turn ready
    /// just before the hibernated flag lands.
    @discardableResult
    private func followServerRun(of project: ProjectRuntime, _ state: ServerProjectState,
                                 recheck: Bool = false) -> Bool {
        guard var run = hibernationsInProgress[project.id], run.onServer else { return false }
        switch run.serverRun.step(hibernated: state.hibernated, handoffs: state.handoffs, recheck: recheck) {
        case .putAway:
            hibernationsInProgress.removeValue(forKey: project.id)
            return false                                  // put away by the caller
        case .failed(let pane):
            hibernationsInProgress.removeValue(forKey: project.id)
            leaveAwake(project.id, .init(pane: UUID(serverID: pane), reason: "it could not hand off"))
        case .calledOff:
            hibernationsInProgress.removeValue(forKey: project.id)
            ZettyLog.lifecycle.log("hibernate: \(project.name) called off on the server")
            hibernationChromeChanged(for: project.id)
        case .settling:
            run.writing = []
            hibernationsInProgress[project.id] = run
            guard !recheck else { return true }
            let id = project.id
            DispatchQueue.main.asyncAfter(deadline: .now() + Self.serverRunSettleDelay) { [weak self] in
                guard let self, let project = self.workspace.projects.first(where: { $0.id == id }),
                      let latest = self.lastServerStates[id] else { return }
                self.followServerRun(of: project, latest, recheck: true)
            }
        case .waiting:
            let writing = Set(state.handoffs.filter { $0.value == "writing" }.compactMap { UUID(serverID: $0.key) })
            if run.writing != writing { run.writing = writing }
            hibernationsInProgress[project.id] = run
        }
        return true
    }

    // MARK: - Waking

    /// A Server Project woken by asking zettyd, which types each agent's
    /// line into its own panes; here it only comes back on screen, once
    /// zettyd says it is awake. From `wakeProject`.
    func requestServerWake(_ project: ProjectRuntime, socket: String, movesView: Bool, keeps: Bool,
                           then: (() -> Void)?) {
        let panes = project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id) }
        // Every pane comes back the same way on zettyd; the pick is for this
        // wake only.
        let mode = panes.compactMap { handoffWakeChoices.removeValue(forKey: $0) }.first ?? .resume
        guard serverWakesInFlight.insert(project.id).inserted else { then?(); return }
        let id = project.id
        let serverID = id.serverID
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let failure = Self.askServer(socket: socket) {
                try ServerHibernation.wake(socket: socket, project: serverID, mode: mode.rawValue,
                                           timeout: Self.serverRequestTimeout)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                self.serverWakesInFlight.remove(id)
                if let failure {
                    ZettyLog.lifecycle.error("handoff: the server did not wake \(project.name): \(failure)")
                    then?()
                    return
                }
                self.serverWoken.insert(id)
                self.wakeProject(project, movesView: movesView, keeps: keeps, then: then)
                self.refreshServerHandoffs(for: project)
            }
        }
    }

    /// `wakeProject(_:startingWith:)` for a Server Project: the layout is
    /// collapsed here to the pane that comes back, and zettyd starts it.
    func wakeServerProject(_ project: ProjectRuntime, startingWith start: HandoffStart, socket: String) {
        guard serverWakesInFlight.insert(project.id).inserted else { return }
        var picked: HandoffRecord?
        if case .handoff(let record) = start { picked = record }
        let pane = project.tabList.collapse(toSurface: picked?.surfaceID)
        let id = project.id
        let (serverID, keep, how) = (id.serverID, pane.serverID, start.coreStart)
        ZettyLog.lifecycle.log("handoff: \(project.name) wakes as one pane on the server")
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let failure = Self.askServer(socket: socket) {
                try ServerHibernation.wakePane(socket: socket, project: serverID, pane: keep, start: how,
                                               timeout: Self.serverRequestTimeout)
            }
            DispatchQueue.main.async {
                guard let self else { return }
                self.serverWakesInFlight.remove(id)
                if let failure {
                    ZettyLog.lifecycle.error("handoff: the server did not wake \(project.name): \(failure)")
                    return
                }
                self.serverWoken.insert(id)
                self.wakeProject(project)
                self.refreshServerHandoffs(for: project)
            }
        }
    }

    /// Runs `request` after handing hibernation over again (cheap, and a
    /// restarted zettyd needs it): nil, or what went wrong. A wake of a
    /// project zettyd has already woken is not a failure. Off main.
    nonisolated static func askServer(socket: String, _ request: () throws -> Void) -> String? {
        do {
            try ServerHibernation.ownHibernation(socket: socket, timeout: serverRequestTimeout)
            try request()
            return nil
        } catch let error as ServerError where error.code == "unsupported" && error.message.hasSuffix("is not hibernated") {
            return nil
        } catch let error as ServerError {
            return error.message
        } catch {
            return "\(error)"
        }
    }

    // MARK: - Records

    /// Reads a Server Project's records from zettyd, off main, and redraws
    /// what lists them: the hibernated screen, and the new-pane chooser of
    /// an awake one (a wake re-files the handoffs it did not pick).
    func refreshServerHandoffs(for project: ProjectRuntime) {
        guard let socket = hibernationServer(for: project) else { return }
        let id = project.id
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let records = try? ServerHibernation.handoffs(socket: socket, project: id.serverID,
                                                          timeout: Self.serverRequestTimeout)
            DispatchQueue.main.async {
                guard let self, let records, records != self.serverHandoffRecords[id] else { return }
                self.serverHandoffRecords[id] = records
                self.setNeedsChromeRefresh(tabBar: false, sidebar: true)
                if !self.tileMode, self.workspace.activeProject.id == id { self.rebuildSurfaceNodeView() }
            }
        }
    }

    /// A Server Project's handoffs waiting to be picked, newest first,
    /// hibernated or awake: an awake one's are offered in its new-pane
    /// chooser and taken through zettyd (`takeServerHandoff`). Ruling 177,
    /// which offered none while awake, reversed (Glen: "decide for me",
    /// 2026-12-29).
    func serverWaitingHandoffs(for project: ProjectRuntime) -> [HandoffRecord] {
        let panes = Set(project.tabList.trees.flatMap { $0.layout.surfaces.map(\.id.serverID) })
        return (serverHandoffRecords[project.id] ?? [])
            .filter { $0.isWaiting(in: project.id.serverID, panes: panes) }
            .sorted { ($0.requestedAt, $0.surface) > ($1.requestedAt, $1.surface) }
    }

    /// `startWaitingHandoff` for a record of a Server Project's: zettyd
    /// plans the line on the new pane's login and spends the record. False
    /// when it is not one.
    func takeServerHandoff(_ record: HandoffRecord, account: String?,
                           done: @escaping (String?, Bool) -> Void) -> Bool {
        guard let project = workspace.projects.first(where: { $0.id.serverID == record.project }),
              let socket = hibernationServer(for: project) else { return false }
        serverHandoffRecords[project.id]?.removeAll { $0.surface == record.surface }
        let pane = record.surface
        DispatchQueue.global(qos: .userInitiated).async {
            var taken: (line: String?, resuming: Bool) = (nil, false)
            do {
                taken = try ServerHibernation.takeHandoff(socket: socket, pane: pane, account: account,
                                                          timeout: Self.serverRequestTimeout)
            } catch {
                ZettyLog.lifecycle.error("handoff: the server did not start \(pane.prefix(8)): \(error)")
            }
            DispatchQueue.main.async { [weak self] in
                self?.setNeedsChromeRefresh(tabBar: false, sidebar: true)
                done(taken.line, taken.resuming)
            }
        }
        return true
    }

    /// `deleteHandoff` for a record of a Server Project's: false when it is
    /// not one.
    func deleteServerHandoff(_ record: HandoffRecord) -> Bool {
        guard let project = workspace.projects.first(where: { $0.id.serverID == record.project }),
              let socket = hibernationServer(for: project) else { return false }
        serverHandoffRecords[project.id]?.removeAll { $0.surface == record.surface }
        let pane = record.surface
        DispatchQueue.global(qos: .userInitiated).async {
            do {
                try ServerHibernation.deleteHandoff(socket: socket, pane: pane, timeout: Self.serverRequestTimeout)
            } catch {
                ZettyLog.lifecycle.error("handoff: the server did not delete \(pane.prefix(8)): \(error)")
            }
        }
        ZettyLog.lifecycle.log("handoff: \(pane.prefix(8)) deleted on the server")
        setNeedsChromeRefresh(tabBar: false, sidebar: true)
        if !tileMode, workspace.activeProject.isHibernated { rebuildSurfaceNodeView() }
        return true
    }

    // MARK: - Use

    /// Tells zettyd which Server Projects are on screen and which were used
    /// since the last report (`AppUse`): `hibernate-after` leaves them awake.
    /// A keystroke's report is `throttled`; the minute's pass is `periodic`
    /// (the handover is sent again with it).
    func reportServerUse(throttled: Bool, periodic: Bool = false) {
        guard let report = onServerUse else { return }
        let now = Date()
        if throttled, let last = lastServerUseReport,
           now.timeIntervalSince(last) < Self.serverUseReportInterval { return }
        lastServerUseReport = now
        let onScreen = projectsOnScreen
        let shown = workspace.projects.filter { $0.serverOwned && onScreen.contains($0.id) }.map(\.id.serverID)
        let used = serverUsedSinceReport.map(\.serverID)
        serverUsedSinceReport.removeAll()
        report(shown, used, periodic)
    }
}
