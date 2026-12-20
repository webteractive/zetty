import Foundation

/// An edit made in the window to another Mac's shown project (phase 4).
/// Panes are named by their full 8-hex id from that Mac's snapshot.
public enum RemoteViewAction: Equatable, Sendable {
    case closePane(pane: String)
    /// The whole tab holding that pane (any of its panes).
    case closeTab(pane: String)
    case newTab
    case split(pane: String, vertical: Bool)
    case breakPane(pane: String)
    case restartAgent(pane: String)
    case hibernate
    case wake
}

/// Which Mac and project an edit was made on, captured when it was made, so
/// a forced resend after a "do it anyway?" sheet goes there and nowhere else.
public struct RemoteEditTarget: Equatable, Sendable {
    public let machineID: String
    public let machineName: String
    /// The project's id there, or its name when the snapshot has no id.
    public let projectKey: String
    public let projectName: String

    public init(machineID: String, machineName: String, projectKey: String, projectName: String) {
        self.machineID = machineID
        self.machineName = machineName
        self.projectKey = projectKey
        self.projectName = projectName
    }

    /// The key the window keeps that project's view state and pending edits by.
    public var trackerKey: String { "\(machineID)/\(projectKey)" }
}

/// What the window sends for a `RemoteViewAction`: the request `zetty remote
/// run` would send, always with `focus: false`, so the other Mac's window
/// never moves. The viewer moves only its own view.
public enum RemoteViewEdit {
    /// `project` is the project's name: that Mac finds projects for new tab,
    /// hibernate and wake by name only.
    public static func request(_ action: RemoteViewAction, project: String, force: Bool) -> ControlRequest {
        switch action {
        case .closePane(let pane): return .close(target: .pane(pane), wholeTab: false, force: force)
        case .closeTab(let pane): return .close(target: .pane(pane), wholeTab: true, force: force)
        case .newTab: return .newTab(project: project, focus: false, account: nil)
        case .split(let pane, let vertical):
            return .split(target: .pane(pane), vertical: vertical, focus: false, account: nil)
        case .breakPane(let pane): return .breakPane(target: .pane(pane), focus: false)
        case .restartAgent(let pane): return .restartAgent(target: .pane(pane), force: force)
        case .hibernate: return .hibernateProject(name: project, force: force, handoff: true)
        // Woken without selecting it there: that Mac's screen never moves.
        case .wake: return .wakeProject(name: project, background: true)
        }
    }

    /// The actions that name the project rather than a pane.
    public static func needsProject(_ action: RemoteViewAction) -> Bool {
        switch action {
        case .newTab, .hibernate, .wake: return true
        case .closePane, .closeTab, .split, .breakPane, .restartAgent: return false
        }
    }

    /// Two of that Mac's projects share the name, ignoring case: hibernate
    /// and wake would refuse, and new tab would pick the first silently.
    public static func isAmbiguous(projectName: String, in snapshot: StatusSnapshot) -> Bool {
        let name = projectName.lowercased()
        return snapshot.projects.filter { $0.name.lowercased() == name }.count > 1
    }

    /// Nil when the action may be offered; otherwise the hint that says why not.
    public static func unavailableReason(_ action: RemoteViewAction, machine: RemoteMachine,
                                         project: String) -> String? {
        guard machine.state == .online else { return "\(machine.name) isn't online" }
        // A Zetty server's row is see-and-type only for now: no update helps.
        if ServerPeerMachines.peer(of: machine) != nil {
            return "\(machine.name) is a Zetty server: its projects can't be changed from here yet"
        }
        guard machine.takesCommands else { return "update \(machine.name) to change its projects from here" }
        if needsProject(action), let snapshot = machine.workspace,
           isAmbiguous(projectName: project, in: snapshot) {
            return "two projects on \(machine.name) are named \(project)"
        }
        return nil
    }

    /// The target's Mac and project as `machines` has them now. A resend goes
    /// to exactly these, whatever the window shows; gone means refused.
    public static func current(_ target: RemoteEditTarget,
                               in machines: [RemoteMachine]) -> Result<(RemoteMachine, StatusSnapshot.Project), RemoteRunRefusal> {
        guard let machine = machines.first(where: { $0.stableID == target.machineID }) else {
            return .failure(RemoteRunRefusal(message: "\(target.machineName) isn't listed any more"))
        }
        guard let project = machine.workspace?.projects.first(where: { ($0.id ?? $0.name) == target.projectKey }) else {
            return .failure(RemoteRunRefusal(message: "\(target.projectName) isn't on \(machine.name) any more"))
        }
        return .success((machine, project))
    }
}
