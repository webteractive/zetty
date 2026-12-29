import AppKit
import ZettyCore
import ZettyServer

/// Projects with a move under way, so a second `zetty move` of one waits
/// its turn rather than briefing the same agents twice.
private let movesUnderWay = LockedValue<Set<UUID>>([])

/// `zetty move` (spec 2026-12-28-move-work-between-macs-design.md; the rules
/// are in `.hydra/rules/project-move.md`). The steps are `MoveFlow`'s; this
/// carries each out and tells the flow how it went. It runs on the control
/// socket's move runner, off main: workspace state is read and changed on
/// main, zettyd and the other Mac are asked off it.
extension AppDelegate {
    func runMoveRequest(_ request: ControlRequest, reply: @escaping (ControlResponse) -> Void) {
        switch request {
        case .moveProject(let project, let to, let dryRun, let force, let brief, let asker):
            runMove(MoveFlow.Ask(project: project, to: to, dryRun: dryRun, force: force, brief: brief,
                                 asker: asker.map(Self.shortPane)),
                    reply: { reply(.move($0)) })
        case .moveResume(let project):
            reply(resumeMove(project))
        case .moveIn(let id, let check, let path):
            reply(check ? checkMoveIn(path: path ?? "") : moveIn(id: id))
        default:
            reply(.error("not a move"))
        }
    }

    // MARK: - The sidebar

    /// "Move to ▸ <Mac>": the CLI's request, without `--force` until a busy
    /// agent's interrupt is confirmed. The row says it is moving meanwhile.
    func moveFromUI(_ project: ProjectRuntime, to machine: String, force: Bool = false) {
        guard let tvc = terminalViewController else { return }
        tvc.projectsMoving[project.id] = machine
        tvc.refreshSidebar()
        let ask = MoveFlow.Ask(project: project.name, to: machine, force: force)
        DispatchQueue.global(qos: .userInitiated).async {
            self.runMove(ask) { outcome in
                DispatchQueue.main.async { self.movedFromUI(project, outcome: outcome, force: force) }
            }
        }
    }

    private func movedFromUI(_ project: ProjectRuntime, outcome: MoveOutcome, force: Bool) {
        guard let tvc = terminalViewController else { return }
        tvc.projectsMoving[project.id] = nil
        tvc.refreshSidebar()
        guard outcome.outcome != "moved", let window = tvc.view.window else { return }
        let alert = NSAlert()
        let busy = !force && outcome.outcome == "refused" && outcome.next?.hasSuffix("--force") == true
        if busy {
            alert.messageText = "An agent in \(project.name) is mid-turn"
            alert.informativeText = "Moving interrupts it: it writes its brief now, and the turn is left unfinished."
            alert.addButton(withTitle: "Interrupt and Move")
            alert.addButton(withTitle: "Cancel")
        } else {
            alert.messageText = outcome.outcome == "uncertain"
                ? "\(project.name) may have moved to \(outcome.to)" : "\(project.name) did not move"
            let details = ControlCLI.moveLines(outcome).dropFirst().joined(separator: "\n")
            alert.informativeText = details.isEmpty ? (outcome.reason ?? "") : details
            alert.addButton(withTitle: "OK")
        }
        alert.beginSheetModal(for: window) { [weak self] response in
            guard busy, response == .alertFirstButtonReturn else { return }
            self?.moveFromUI(project, to: outcome.to, force: true)
        }
    }

    /// "Resume Here" on a failed or uncertain move.
    func resumeFromUI(_ project: ProjectRuntime) {
        guard case .error(let message) = resumeMove(project.name),
              let window = terminalViewController?.view.window else { return }
        let alert = NSAlert()
        alert.messageText = "\(project.name) could not be resumed here"
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.beginSheetModal(for: window)
    }

    // MARK: - The source

    fileprivate func runMove(_ ask: MoveFlow.Ask, reply: @escaping (MoveOutcome) -> Void) {
        let id = UUID().uuidString.lowercased()
        var flow = MoveFlow(ask: ask)
        var project: ProjectRuntime?
        var plannedPath: String?
        // What zettyd dials: the other Zetty's address, not its name.
        var serverPeer = ask.to
        var answered = false
        func refuse(_ reason: String) {
            reply(MoveOutcome(outcome: "refused", project: ask.project, from: moveHello.value?.machine ?? "",
                              to: ask.to, reason: reason))
        }
        switch onMain({ self.moveProject(named: ask.project, asker: ask.asker) }) {
        case .failure(let refusal): return refuse(refusal.message)
        case .success(let found): project = found
        }
        guard let project else { return }
        guard movesUnderWay.mutate({ $0.insert(project.id).inserted }) else {
            return refuse("\(project.name) is already being moved")
        }
        // "Moving to …" while it runs, from the CLI too: the uncertain mark
        // written before the send shows only if the move stops partway.
        onMain {
            self.terminalViewController?.projectsMoving[project.id] = ask.to
            self.terminalViewController?.setNeedsChromeRefresh(sidebar: true)
        }
        defer {
            movesUnderWay.mutate { $0.remove(project.id) }
            onMain {
                self.terminalViewController?.projectsMoving[project.id] = nil
                self.terminalViewController?.setNeedsChromeRefresh(sidebar: true)
            }
        }

        var step = flow.next(after: .started)
        while true {
            let event: MoveFlow.Event
            switch step {
            case .check:
                let facts = moveFacts(project, asker: ask.asker)
                let peer = onMain {
                    ProjectMove.serverPeer(for: ask.to, in: self.terminalViewController?.remoteMachines ?? [],
                                           now: Date())
                }
                let plan: (answer: MoveFlow.PlanAnswer, path: String?)
                switch peer {
                case .success(let address):
                    serverPeer = address
                    plan = movePlan(project.rootPath, to: address, named: ask.to)
                case .failure(let refusal):
                    plan = (.refused(refusal.message), nil)
                }
                if case .plan = plan.answer { plannedPath = plan.path }
                var target = MoveFlow.TargetAnswer.ready
                if case .plan = plan.answer, MoveFlow.refusal(ask: ask, facts: facts, plan: plan.answer,
                                                              target: .ready) == nil {
                    target = targetCheck(ask.to, id: id, path: plan.path ?? "")
                }
                event = .checked(facts, plan.answer, target)
            case .wake:
                event = wakeForMove(project)
            case .briefs(let panes):
                event = writeBriefs(panes, force: ask.force)
            case .send:
                event = sendMove(project, id: id, ask: ask, peer: serverPeer, briefs: flow.briefs,
                                 asker: flow.askerAgent)
            case .moveIn:
                event = moveInOnTarget(ask.to, id: id)
            case .resumeHere(let briefs):
                event = .resumedHere(failures: onMain { self.restartFromBriefs(briefs, in: project) })
            case .mark(let state):
                onMain { self.markMove(project, state: state, to: ask.to, id: id, briefs: flow.briefs) }
                event = .marked
            case .clearMark:
                onMain {
                    project.moved = nil
                    self.terminalViewController?.onWorkspaceDidChange?()
                    self.terminalViewController?.setNeedsChromeRefresh(sidebar: true)
                }
                event = .cleared
            case .answer(var outcome):
                if outcome.outcome == "planned", outcome.path == nil { outcome.path = plannedPath }
                if !answered { reply(outcome) }
                answered = true
                event = .answered
            case .park(let state):
                let kept = flow.briefs + askerBrief(ask, agent: flow.askerAgent, id: id)
                let failure = onMain { () -> String? in
                    self.markMove(project, state: state, to: ask.to, id: id, briefs: kept)
                    return self.terminalViewController?.parkMoved(project)
                }
                if let failure { ZettyLog.lifecycle.log("move: parking \(project.name) failed: \(failure)") }
                event = failure.map { .parkFailed($0) } ?? .parked
            case .finished:
                if !answered {
                    reply(MoveOutcome(outcome: "failed", project: project.name, from: "", to: ask.to,
                                      reason: "the move ended without an answer"))
                }
                return
            }
            step = flow.next(after: event)
        }
    }

    /// The project `name` names, the asking pane picking its own out of
    /// several. Its refusals come before any check.
    private func moveProject(named name: String, asker: String?) -> Result<ProjectRuntime, MoveFlow.Refusal> {
        guard let tvc = terminalViewController else { return .failure(.init("Zetty is still starting up")) }
        let matches = tvc.workspace.projects(named: name, containingPane: asker)
        guard let project = matches.first else { return .failure(.init("no project named \"\(name)\"")) }
        guard matches.count == 1 else {
            return .failure(.init("\(matches.count) projects named \"\(name)\" — rename one first"))
        }
        return .success(project)
    }

    /// The project as the flow sees it, from a foreground reading taken now:
    /// the poll that fills the cached one stops while no window is on screen.
    private func moveFacts(_ project: ProjectRuntime, asker: String?) -> MoveFlow.Facts {
        let panes = onMain { () -> (zmx: [UUID], server: [UUID]) in
            let surfaces = project.tabList.trees.flatMap { $0.layout.surfaces }
            return (surfaces.filter { !$0.onServer }.map(\.id), surfaces.filter(\.onServer).map(\.id))
        }
        let reading = Self.readForegroundForRequest(
            panes: panes, core: agentCore, serverSocket: appConfig.serverEnabled ? serverSocket : nil)
        return onMain {
            let tvc = self.terminalViewController
            var agents: [MoveFlow.AgentPane] = []
            var asking: String?
            for (t, tree) in project.tabList.trees.enumerated() {
                for (leaf, surface) in tree.layout.surfaces.enumerated() {
                    let short = SessionPersistence.shortID(for: surface.id)
                    if let asker, short.hasPrefix(asker) { asking = surface.id.uuidString }
                    let command = BusyPaneGate.command(session: SessionPersistence.sessionName(for: surface.id),
                                                       reading: reading, cached: tvc?.foregroundBySurface[surface.id])
                    guard let kind = tvc?.probedResumableKind(for: surface.id,
                                                              using: [surface.id: command ?? ""]) else { continue }
                    agents.append(MoveFlow.AgentPane(
                        pane: surface.id.uuidString, tab: t, leaf: leaf, harness: kind,
                        account: self.accountHandle(surface.accountID),
                        busy: tvc?.agentState(for: surface.id).status == .running))
                }
            }
            return MoveFlow.Facts(name: project.name, from: self.moveHello.value?.machine ?? "",
                                  rootPath: project.rootPath, isHome: project.isHome, isScratch: project.isScratch,
                                  isClone: project.cloneSource != nil, hibernated: project.isHibernated,
                                  agents: agents, asker: asking, home: NSHomeDirectory())
        }
    }

    /// zettyd's plan, with where the files would land.
    private func movePlan(_ root: String, to peer: String, named name: String) -> (answer: MoveFlow.PlanAnswer, path: String?) {
        guard appConfig.serverEnabled else {
            return (.refused("this Mac's server is off: zetty config set zetty-server true"), nil)
        }
        let plan: [String: Any]
        do {
            plan = try ServerMoves.plan(socket: serverSocket, root: root, peer: peer, timeout: ProjectMove.planWait)
        } catch {
            return (.refused("\(error)"), nil)
        }
        if let refusal = plan["refusal"] as? String { return (.refused(refusal), nil) }
        let mode = plan["mode"] as? String ?? "full"
        let notMoved = ProjectMove.notMoved(mode: mode, skipped: plan["skipped"])
        return (.plan(mode: mode, bytes: Self.number(plan["bytes"]), files: Self.number(plan["files"]),
                      notMoved: notMoved, link: ProjectMove.linkNote(plan["link"], to: name)),
                plan["path"] as? String)
    }

    /// The target app's `move-in --check`: changes nothing either way.
    private func targetCheck(_ to: String, id: String, path: String) -> MoveFlow.TargetAnswer {
        guard let hello = moveHello.value else { return .refused("Other Macs is off in this Zetty") }
        let (outcome, name) = remoteCommandOutcome(machine: to, request: .moveIn(id: id, check: true, path: path),
                                                   hello: hello)
        switch outcome {
        case .answered(.error(let message)): return .refused("\(name): \(message)")
        case .answered: return .ready
        case .notRun(let message), .mayHaveRun(let message): return .refused(message)
        }
    }

    /// Wakes a hibernated project, its agents resuming their compacted
    /// conversations, and waits until each is back to write its brief.
    private func wakeForMove(_ project: ProjectRuntime) -> MoveFlow.Event {
        let expected = onMain { () -> Set<UUID>? in
            guard let tvc = self.terminalViewController else { return nil }
            let waiting = Set(tvc.waitingHandoffs(for: project).compactMap(\.surfaceID))
            if let failure = tvc.wakeProjectNamed(project.name, handoffs: .resume, movesView: false) {
                ZettyLog.lifecycle.log("move: waking \(project.name) failed: \(failure)")
                return nil
            }
            return waiting
        }
        guard let expected else { return .wakeFailed("it could not be woken") }
        let deadline = Date().addingTimeInterval(ProjectMove.wakeWait)
        while true {
            let agents = moveFacts(project, asker: nil).agents
            let back = Set(agents.compactMap { UUID(uuidString: $0.pane) })
            let awake = onMain { !project.isHibernated }
            if awake, expected.isSubset(of: back), !agents.contains(where: \.busy) { return .woke(agents) }
            guard Date() < deadline else {
                return .wakeFailed("its agents were not back within \(Int(ProjectMove.wakeWait)) s")
            }
            Thread.sleep(forTimeInterval: 2)
        }
    }

    /// Asks each agent for its brief and nothing else; each quits once its
    /// brief is written.
    private func writeBriefs(_ panes: [MoveFlow.AgentPane], force: Bool) -> MoveFlow.Event {
        let results = LockedValue<[String: BriefOnlyResult]>([:])
        let group = DispatchGroup()
        for _ in panes { group.enter() }
        onMain {
            for pane in panes {
                guard let id = UUID(uuidString: pane.pane), let tvc = self.terminalViewController else {
                    results.mutate { $0[pane.pane] = .failed("the pane is gone") }
                    group.leave()
                    continue
                }
                tvc.writeBriefOnly(surfaceID: id, force: force) { result in
                    results.mutate { $0[pane.pane] = result }
                    group.leave()
                }
            }
        }
        let inTime = group.wait(timeout: .now() + ProjectMove.briefWait) == .success
        let got = results.value
        var written: [PaneBrief] = []
        var failures: [String] = []
        for pane in panes {
            let place = "tab \(pane.tab + 1) pane \(pane.leaf + 1)"
            switch got[pane.pane] {
            case .written(let path):
                written.append(PaneBrief(pane: pane.pane, tab: pane.tab, leaf: pane.leaf, harness: pane.harness,
                                         account: pane.account, path: path))
            case .declined: failures.append("the agent in \(place) is mid-turn; --force interrupts it")
            case .failed(let why): failures.append("\(place): \(why)")
            case nil: failures.append("the agent in \(place) wrote no brief within \(Int(ProjectMove.briefWait)) s")
            }
        }
        guard inTime, failures.isEmpty else {
            let declined = panes.contains { got[$0.pane] == .declined }
            return .briefsFailed(failures.joined(separator: "; "), written: written, declined: declined)
        }
        return .briefsWritten(written)
    }

    /// Packs and sends the files with the manifest (layout, briefs, the
    /// project's look), through this Mac's zettyd to the other's.
    private func sendMove(_ project: ProjectRuntime, id: String, ask: MoveFlow.Ask, peer: String, briefs: [PaneBrief],
                          asker: MoveFlow.AgentPane?) -> MoveFlow.Event {
        var agents: [MoveAgent] = []
        for brief in briefs {
            guard let text = Self.readBriefText(brief.path) else {
                return .sendFailed("the brief at \(brief.path) could not be read")
            }
            agents.append(MoveAgent(tab: brief.tab, leaf: brief.leaf, harness: brief.harness,
                                    account: brief.account, brief: text))
        }
        if let asker, let text = ask.brief {
            agents.append(MoveAgent(tab: asker.tab, leaf: asker.leaf, harness: asker.harness,
                                    account: asker.account, brief: text))
        }
        let manifest = onMain { () -> MoveManifest in
            let settings = self.resolvedSettings(for: project)
            let workspace = self.terminalViewController?.workspace
            let space = workspace?.effectiveSpaceID(of: project).flatMap { spaceID in
                workspace?.spaces.first { $0.id == spaceID }?.name
            }
            return ProjectMove.manifest(id: id, name: project.name, color: settings.colorID, icon: settings.icon,
                                        space: space,
                                        layout: LayoutTemplate.capture(from: project.tabList,
                                                                       rootPath: project.rootPath),
                                        agents: agents)
        }
        guard let data = try? JSONEncoder().encode(manifest),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return .sendFailed("the move's manifest could not be written")
        }
        do {
            let (path, summary) = try ServerMoves.send(
                socket: serverSocket, id: id, root: project.rootPath, peer: peer, manifest: json
            ) { sent, total, files in
                ZettyLog.lifecycle.log("move: \(project.name) \(sent)/\(total) bytes, \(files) files")
            }
            return .sent(path: path, MoveOutcome.Sent(mode: summary["mode"] as? String ?? "",
                                                      bytes: Self.number(summary["bytes"]),
                                                      files: Self.number(summary["files"]),
                                                      there: ProjectMove.landingNotes(summary),
                                                      seconds: (summary["seconds"] as? NSNumber)?.doubleValue,
                                                      wireBytes: summary["wire_bytes"] == nil
                                                          ? nil : Self.number(summary["wire_bytes"]),
                                                      link: ProjectMove.linkNote(summary["link"], to: ask.to)))
        } catch let dropped as MoveDropped {
            return .sendDropped(dropped.message)
        } catch {
            return MoveFlow.sendFailure("\(error)")
        }
    }

    /// The target app opens what landed. No answer means it may have.
    private func moveInOnTarget(_ to: String, id: String) -> MoveFlow.Event {
        guard let hello = moveHello.value else { return .moveInRefused("Other Macs is off in this Zetty") }
        let (outcome, name) = remoteCommandOutcome(machine: to, request: .moveIn(id: id), hello: hello)
        switch outcome {
        case .answered(.move(let opened)): return .movedIn(opened.panes)
        case .answered(.error(let message)): return .moveInRefused("\(name): \(message)")
        case .answered: return .movedIn([])
        case .notRun(let message): return .moveInRefused(message)
        case .mayHaveRun(let message): return .moveInUnanswered(message)
        }
    }

    /// Starts a fresh agent on each brief in its pane, which the brief left
    /// at its shell; a hibernated project's are typed as it wakes, which is
    /// the caller's to do. Returns the panes that could not be restarted.
    private func restartFromBriefs(_ briefs: [PaneBrief], in project: ProjectRuntime) -> [String] {
        guard let tvc = terminalViewController else { return briefs.map { "\($0.pane): Zetty is quitting" } }
        var failures: [String] = []
        var onStart: [UUID: String] = [:]
        for brief in briefs {
            let place = "tab \(brief.tab + 1) pane \(brief.leaf + 1)"
            guard let id = UUID(uuidString: brief.pane),
                  project.tabList.trees.contains(where: { $0.layout.surfaces.contains { $0.id == id } }) else {
                failures.append("\(place): the pane is gone; its brief is at \(brief.path)")
                continue
            }
            guard let line = ProjectMove.launchLine(harness: brief.harness, account: brief.account,
                                                    briefPath: brief.path, accounts: agentAccounts.accounts,
                                                    home: NSHomeDirectory()) else {
                failures.append("\(place): \(brief.harness.rawValue) can't be started on a brief")
                continue
            }
            if project.isHibernated {
                onStart[id] = line
            } else if let refusal = tvc.sendInput(target: .pane(SessionPersistence.shortID(for: id)), text: line,
                                                  enter: true, keys: []) {
                failures.append("\(place): \(refusal)")
            }
        }
        if !onStart.isEmpty { tvc.typeOnStart(onStart) }
        return failures
    }

    private func markMove(_ project: ProjectRuntime, state: ProjectMoveMark.State, to: String, id: String,
                          briefs: [PaneBrief]) {
        project.moved = ProjectMoveMark(state: state, machine: to, machineID: "", at: Date(), id: id,
                                        briefs: state == .moved ? [] : briefs)
        terminalViewController?.onWorkspaceDidChange?()
        terminalViewController?.setNeedsChromeRefresh(sidebar: true)
    }

    /// The asking agent's own brief, kept with an uncertain move: parking
    /// ends its pane too, and `--resume` restarts it from this.
    private func askerBrief(_ ask: MoveFlow.Ask, agent: MoveFlow.AgentPane?, id: String) -> [PaneBrief] {
        guard let agent, let text = ask.brief else { return [] }
        let path: String
        do {
            path = try ProjectMove.keepBrief(text, id: id, home: NSHomeDirectory())
        } catch {
            ZettyLog.lifecycle.log("move: keeping the asking agent's brief failed: \(error.localizedDescription)")
            return []
        }
        return [PaneBrief(pane: agent.pane, tab: agent.tab, leaf: agent.leaf, harness: agent.harness,
                          account: agent.account, path: path)]
    }

    // MARK: - Resume here

    /// `zetty move --resume`: a failed or uncertain move's project back in
    /// use here, its agents restarted from the kept briefs.
    private func resumeMove(_ name: String) -> ControlResponse {
        onMain {
            let project: ProjectRuntime
            switch self.moveProject(named: name, asker: nil) {
            case .failure(let refusal): return .error(refusal.message)
            case .success(let found): project = found
            }
            let briefs: [PaneBrief]
            switch MoveFlow.resume(project: project.name, mark: project.moved) {
            case .failure(let refusal): return .error(refusal.message)
            case .success(let kept): briefs = kept
            }
            let failures = self.restartFromBriefs(briefs, in: project)
            if project.isHibernated { self.terminalViewController?.wakeProject(project, movesView: false) }
            project.moved = nil
            self.terminalViewController?.onWorkspaceDidChange?()
            self.terminalViewController?.setNeedsChromeRefresh(sidebar: true)
            let panes = briefs.map { brief in
                MoveOutcome.PaneResult(tab: brief.tab, leaf: brief.leaf, kind: brief.harness.rawValue,
                                       result: failures.contains { $0.hasPrefix("tab \(brief.tab + 1) pane \(brief.leaf + 1)") }
                                           ? "not restarted" : "restarted")
            }
            let me = self.moveHello.value?.machine ?? ""
            return .move(MoveOutcome(outcome: "resumed", project: project.name, from: me, to: me, panes: panes,
                                     reason: failures.isEmpty ? nil : failures.joined(separator: "; ")))
        }
    }

    // MARK: - The target

    /// Could a move land at `path` and open here? Refused while this Mac's
    /// project there is awake with something other than a shell in front.
    private func checkMoveIn(path: String) -> ControlResponse {
        guard appConfig.serverEnabled else {
            return .error("its server is off: zetty config set zetty-server true there")
        }
        let root = (path as NSString).standardizingPath
        guard let project = onMain({ self.terminalViewController?.workspace.projects.first {
            ($0.rootPath as NSString).standardizingPath == root
        } }), !project.isHibernated else { return .ok }
        let panes = onMain { () -> (zmx: [UUID], server: [UUID]) in
            let surfaces = project.tabList.trees.flatMap { $0.layout.surfaces }
            return (surfaces.filter { !$0.onServer }.map(\.id), surfaces.filter(\.onServer).map(\.id))
        }
        let reading = Self.readForegroundForRequest(panes: panes, core: agentCore, serverSocket: serverSocket)
        if reading == .failed { return .error("its panes could not be read; try again") }
        let busy = onMain { () -> [String] in
            var found: [String] = []
            for (t, tree) in project.tabList.trees.enumerated() {
                for (leaf, surface) in tree.layout.surfaces.enumerated() {
                    let command = BusyPaneGate.command(
                        session: SessionPersistence.sessionName(for: surface.id), reading: reading,
                        cached: self.terminalViewController?.foregroundBySurface[surface.id]) ?? ""
                    if !command.isEmpty { found.append("tab \(t + 1) pane \(leaf + 1) runs \(command)") }
                }
            }
            return found
        }
        guard busy.isEmpty else {
            return .error("its \(project.name) is in use (\(busy.joined(separator: ", "))): "
                + "hibernate it there, or end those, and move again")
        }
        return .ok
    }

    /// Opens (or reuses) the project move `id` landed, with its layout and
    /// each agent started on its brief.
    private func moveIn(id: String) -> ControlResponse {
        let landed: (path: String, manifest: Data)
        do {
            landed = try ServerMoves.landed(socket: serverSocket, id: id, timeout: ProjectMove.planWait)
        } catch {
            return .error("\(error)")
        }
        // The check may be minutes old by now: opening replaces the
        // project's panes, so whatever started there since is refused.
        let check = checkMoveIn(path: landed.path)
        if case .error = check { return check }
        let manifest: MoveManifest
        do {
            manifest = try JSONDecoder().decode(MoveManifest.self, from: landed.manifest)
        } catch {
            return .error("the move's manifest could not be read: \(error.localizedDescription)")
        }
        return onMain { () -> ControlResponse in
            guard let tvc = self.terminalViewController else { return .error("Zetty is still starting up") }
            let root = (landed.path as NSString).standardizingPath
            var project = tvc.workspace.projects.first { ($0.rootPath as NSString).standardizingPath == root }
            let isNew = project == nil
            if isNew {
                let space = manifest.space.flatMap { name in
                    tvc.workspace.spaces.contains { $0.name == name } ? name : nil
                }
                if case .failure(let error) = tvc.addProject(path: root, name: manifest.name, space: space) {
                    return .error(error.localizedDescription)
                }
                project = tvc.workspace.projects.first { ($0.rootPath as NSString).standardizingPath == root }
            }
            guard let project else { return .error("the project at \(root) did not open") }
            var briefPaths: [Int: [Int: String]] = [:]
            for agent in manifest.agents {
                if let path = agent.briefPath { briefPaths[agent.tab, default: [:]][agent.leaf] = path }
            }
            let layout = ProjectMove.targetLayout(manifest, briefPaths: briefPaths,
                                                  accounts: self.agentAccounts.accounts, home: NSHomeDirectory())
            guard tvc.openMoved(project, with: layout) != nil else {
                return .error("the move brought no tabs")
            }
            if isNew {
                for (key, value) in [("color", manifest.color), ("icon", manifest.icon)] {
                    guard let value else { continue }
                    _ = self.handleConfigCommand(ConfigCommand(action: .set, key: key, value: value,
                                                               project: project.id.uuidString))
                }
            }
            var panes: [MoveOutcome.PaneResult] = []
            for agent in manifest.agents {
                let started = briefPaths[agent.tab]?[agent.leaf].flatMap {
                    ProjectMove.launchLine(harness: agent.harness, account: agent.account, briefPath: $0,
                                           accounts: self.agentAccounts.accounts, home: NSHomeDirectory())
                } != nil
                panes.append(MoveOutcome.PaneResult(tab: agent.tab, leaf: agent.leaf, kind: agent.harness.rawValue,
                                                    result: started ? "resumed" : "brief only: start it by hand"))
            }
            for moved in ProjectMove.relocatedPanes(manifest.layout) {
                panes.append(MoveOutcome.PaneResult(tab: moved.tab, leaf: moved.leaf, kind: "shell",
                                                    result: "opened at the project's root (was \(moved.workingDir))"))
            }
            let me = self.moveHello.value?.machine ?? ""
            return .move(MoveOutcome(outcome: "moved", project: project.name, from: "", to: me,
                                     path: root, panes: panes))
        }
    }

    // MARK: - Pieces

    private func onMain<T>(_ work: () -> T) -> T {
        Thread.isMainThread ? work() : DispatchQueue.main.sync(execute: work)
    }

    private func accountHandle(_ accountID: String?) -> String? {
        guard let accountID else { return nil }
        return agentAccounts.accounts.first { $0.id == accountID }?.name
    }

    /// A pane named by the CLI, as the short id panes are matched by.
    private static func shortPane(_ pane: String) -> String {
        UUID(uuidString: pane).map(SessionPersistence.shortID(for:)) ?? pane.lowercased()
    }

    private static func readBriefText(_ path: String) -> String? {
        guard let handle = FileHandle(forReadingAtPath: path) else { return nil }
        defer { try? handle.close() }
        guard let data = try? handle.read(upToCount: ProjectMove.briefLimit + 1),
              data.count <= ProjectMove.briefLimit else { return nil }
        return String(data: data, encoding: .utf8)
    }

    private static func number(_ value: Any?) -> UInt64 {
        (value as? NSNumber)?.uint64Value ?? 0
    }
}
