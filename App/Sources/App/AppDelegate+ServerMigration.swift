import AppKit
import ZettyCore
import ZettyServer

/// `zetty migrate`: turns the server on, switches the projects and moves
/// their zmx panes onto it (spec 2026-12-28-zetty-migrate-design.md; the
/// rules are in `.hydra/rules/zetty-server.md`, "Server panes"). The plan is
/// `ServerMigration`'s; the moves are the zmx move pipeline with target
/// `.server`. Main thread; the server is only ever waited for off it.
extension AppDelegate {
    func requestServerMigration(pane: String?, project: String?, force: Bool, dryRun: Bool, asker: String?,
                                completion: @escaping (Result<ServerMigrationReport, ControlError>) -> Void) {
        guard let tvc = terminalViewController else {
            return completion(.failure(.protocolError("Zetty is still starting up")))
        }
        let workspace = tvc.workspace
        let facts = workspace.projects.map { project in
            ServerMigration.ProjectFacts(
                id: project.id, name: project.name, isHome: project.isHome, isScratch: project.isScratch,
                isHibernated: project.isHibernated, preserves: resolvedSettings(for: project).preserveSessions,
                serverOwned: project.serverOwned, newPanesOnServer: project.newPanesOnServer,
                panes: project.tabList.trees.flatMap {
                    $0.layout.surfaces.map { ServerMigration.PaneFacts(id: $0.id, onServer: $0.onServer) }
                })
        }
        let scope: ServerMigration.Scope = pane.map { .pane($0) } ?? project.map { .project($0) } ?? .all
        let plan: ServerMigration.Plan
        // `--asker` from zetty-rs may be a short id; the full one from the env.
        let askerID = asker.flatMap { asker in
            UUID(uuidString: asker) ?? facts.flatMap(\.panes).map(\.id)
                .first { SessionPersistence.shortID(for: $0) == asker.lowercased().prefix(8) }
        }
        switch ServerMigration.plan(facts, scope: scope, asker: askerID,
                                    matchProject: { workspace.project(matching: $0).map(\.id) }) {
        case .failure(let error): return completion(.failure(error))
        case .success(let planned): plan = planned
        }
        let names = { (ids: [UUID]) in ids.compactMap { id in workspace.projects.first { $0.id == id }?.name } }
        let report = ServerMigrationReport(
            dryRun: dryRun, serverTurnedOn: !appConfig.serverEnabled,
            switched: names(plan.switchOn), serverPanes: names(plan.serverPanesOn), left: plan.left)
        if dryRun {
            return tvc.requestServerMoves(Array(plan.panes.keys), force: force, dryRun: true) { moving, left in
                var report = report
                report.moving = moving
                report.left += left
                completion(.success(report))
            }
        }
        let proceed = { [weak self] in
            guard let self else { return }
            self.switchAndMove(plan, report: report, force: force, completion: completion)
        }
        let turnedOn = !appConfig.serverEnabled
        if turnedOn, case .error(let message) = handleConfigCommand(
            ConfigCommand(action: .set, key: "zetty-server", value: "true")) {
            // The same path as `zetty config set zetty-server true`.
            return completion(.failure(.protocolError("couldn't turn on zetty-server: \(message)")))
        }
        // Asked every time, the setting on or not: a pane moved onto a
        // server that doesn't answer loses its session for a dead one.
        let socket = serverSocket
        DispatchQueue.global(qos: .userInitiated).async {
            let deadline = Date().addingTimeInterval(ServerMigration.serverStartWait)
            var answered = false
            while !answered, Date() < deadline {
                answered = (try? ServerInfo.version(socket: socket, timeout: 1)) != nil
                if !answered { Thread.sleep(forTimeInterval: 1) }
            }
            DispatchQueue.main.async {
                guard answered else {
                    let wait = Int(ServerMigration.serverStartWait)
                    return completion(.failure(.protocolError(turnedOn
                        ? "Zetty's server didn't answer within \(wait) s of being turned on; nothing was switched"
                        : "Zetty's server isn't answering (waited \(wait) s); nothing was switched")))
                }
                proceed()
            }
        }
    }

    /// Home's Server Panes, then each switch in turn, then the moves of the
    /// panes whose project is on the server.
    private func switchAndMove(_ plan: ServerMigration.Plan, report: ServerMigrationReport, force: Bool,
                               completion: @escaping (Result<ServerMigrationReport, ControlError>) -> Void) {
        guard let tvc = terminalViewController else {
            return completion(.failure(.protocolError("Zetty is still starting up")))
        }
        var report = report
        report.switched = []
        let panesOn = tvc.workspace.projects.filter { plan.serverPanesOn.contains($0.id) }
        for runtime in panesOn { runtime.newPanesOnServer = true }
        if !panesOn.isEmpty { scheduleSave() }
        var refused: Set<UUID> = []
        var pending = plan.switchOn
        func next() {
            guard !pending.isEmpty else {
                let panes = ServerMigration.panesToMove(plan, refused: refused)
                tvc.requestServerMoves(panes, force: force, dryRun: false) { moving, left in
                    report.moving = moving
                    report.left += left
                    completion(.success(report))
                }
                return
            }
            let id = pending.removeFirst()
            guard let project = tvc.workspace.projects.first(where: { $0.id == id }) else {
                refused.insert(id)
                return next()
            }
            setServerOwned(true, project, reportFailure: .toCaller) { [weak self] error in
                if let error {
                    refused.insert(id)
                    report.refused.append(.init(project: project.name,
                                                reason: (error as? LocalizedError)?.errorDescription ?? "\(error)"))
                } else {
                    report.switched.append(project.name)
                    if project.isHibernated { self?.forgetZmxPanes(of: project) }
                }
                next()
            }
        }
        next()
    }
}
