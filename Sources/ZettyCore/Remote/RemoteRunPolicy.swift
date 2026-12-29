import Foundation

/// Why a command can't run on another Mac, in words the CLI prints.
public struct RemoteRunRefusal: Error, Equatable, Sendable {
    public let message: String

    public init(message: String) {
        self.message = message
    }
}

/// What `zetty remote run` may send to another Mac, checked by the asking CLI
/// before anything is sent and again by the serving Mac before it runs.
///
/// Every verb runs remotely behind `zetty-serve` (`quit` and `--force`
/// included) except the ones that only make sense on this Mac or would hop
/// again. A remote command names its target: nobody here knows what is
/// focused or active over there. Paths are the serving Mac's.
///
/// Both switches below have no `default`, so a new `ControlRequest` case
/// does not compile until it is classified here.
public enum RemoteRunPolicy {
    /// Why `request` can't run on `machine`, or nil when it may.
    public static func refusal(_ request: ControlRequest, machine: String) -> String? {
        switch request {
        case .remoteRun, .remoteList, .remoteOpen, .remoteClose, .remoteConnect, .remoteSignIn:
            return "remote commands go one hop only; run it on \(machine) itself"
        case .accountRunning:
            return "that request is internal to this Mac"
        case .config:
            // Settings, agent commands and env values stay this Mac's (Glen, 2026-12-22).
            return "config stays on each Mac; run it on \(machine) itself"
        case .zmxMigrate:
            // `zmx` runs on this Mac only, as the CLI says before sending.
            return "zmx migrate runs on this Mac only; run it on \(machine) itself"
        case .serverMigrate:
            // It ends sessions on the Mac it runs on.
            return "migrate runs on this Mac only; run it on \(machine) itself"
        case .hibernateProject(_, _, _, let asker):
            return asker == nil ? nil : selfRefusal
        case .moveProject(_, _, _, _, _, let asker):
            // The asking pane is on the asking Mac; on this one it would be
            // another pane (the CLI sends none for `remote run`).
            return asker == nil ? nil : "--asker names a pane on this Mac; it means nothing on \(machine)"
        case .moveResume, .moveIn:
            return nil
        case .handoffAgent(let target, _, let asking, _, _):
            return asking ? selfRefusal : paneRefusal(target, machine: machine)
        case .send(let target, _, _, _), .capture(let target, _), .split(let target, _, _, _),
             .breakPane(let target, _), .focus(let target), .close(let target, _, _),
             .openInEditor(let target), .restartAgent(let target, _):
            return paneRefusal(target, machine: machine)
        case .tileAttach(let target, _, let view):
            return paneRefusal(target, machine: machine) ?? viewRefusal(view, machine: machine)
        case .tileDetach(let slot, _, let view), .tileSplit(let slot, _, let view):
            return viewRefusal(view, machine: machine)
                ?? (slot == nil ? "name the tile on \(machine) with --slot" : nil)
        case .newTab(let project, _, _), .cloneProject(let project, _, _):
            return project == nil ? "name the project on \(machine) with --project" : nil
        case .addProject(let path, _, _, _), .newProject(let path, _, _, _), .viewFile(let path, _, _):
            return isPortable(path) ? nil : relativeRefusal(machine)
        case .status, .accounts, .reload, .tiles, .tileNew, .tileRename, .tileDelete, .tileDuplicate,
             .scratch, .scratchClear, .updateClone, .mergeClone, .pushClone,
             .removeProject, .wakeProject, .newSpace, .renameSpace, .removeSpace, .moveToSpace,
             .hibernateSpace, .wakeSpace, .quit:
            return nil
        }
    }

    /// `request` with every path under `localHome` (this Mac's home) written
    /// as `~/…`: an unquoted `~/Code/api` reaches the CLI already expanded to
    /// this Mac's home, which on the other Mac is another user's folder.
    public static func portable(_ request: ControlRequest, localHome: String) -> ControlRequest {
        let home = localHome.count > 1 && localHome.hasSuffix("/") ? String(localHome.dropLast()) : localHome
        return mapPaths(request) { path in
            if path == home { return "~" }
            if path.hasPrefix(home + "/") { return "~" + path.dropFirst(home.count) }
            return path
        }
    }

    /// What the serving Mac runs: `request` refused, or with every leading
    /// `~` expanded against `home`, its own home.
    public static func prepare(_ request: ControlRequest, home: String,
                               machine: String) -> Result<ControlRequest, RemoteRunRefusal> {
        if let message = refusal(request, machine: machine) {
            return .failure(RemoteRunRefusal(message: message))
        }
        // Tidied as the local CLI tidies its own (`requestPath`), so a
        // project added from another Mac matches one added here.
        return .success(mapPaths(request) { path in
            var expanded = path
            if path == "~" { expanded = home } else if path.hasPrefix("~/") { expanded = home + path.dropFirst(1) }
            return expanded.hasPrefix("/") ? URL(fileURLWithPath: expanded).standardizedFileURL.path : expanded
        })
    }

    /// The request's wire name (`close`, `hibernate`): all the serving Mac
    /// logs of a command, since its arguments can be private.
    public static func verb(of request: ControlRequest) -> String {
        guard let data = try? JSONEncoder().encode(request),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let command = object["command"] as? String else { return "?" }
        return command
    }

    // MARK: - Pieces

    private static let selfRefusal =
        "--self needs the agent asking to be in that pane, on that Mac"

    private static func relativeRefusal(_ machine: String) -> String {
        "a relative path means nothing on \(machine); give an absolute path or ~/…"
    }

    /// A path that means the same thing wherever it is read: absolute, or
    /// under the reader's home. `~other` names another user and is refused.
    static func isPortable(_ path: String) -> Bool {
        path.hasPrefix("/") || path == "~" || path.hasPrefix("~/")
    }

    private static func viewRefusal(_ view: String?, machine: String) -> String? {
        view == nil ? "name the tile view on \(machine) with --view" : nil
    }

    private static func paneRefusal(_ target: PaneSelector, machine: String) -> String? {
        switch target {
        case .focused:
            return "name the pane on \(machine): --pane <8-character id> or --cwd <path> "
                + "(from zetty remote run \(machine) status)"
        case .pane(let id):
            let full = id.count == 8 && id.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) }
            return full ? nil : "give the full 8-character pane id; \"\(id)\" could match another pane on \(machine)"
        case .cwd(let path):
            return isPortable(path) ? nil : relativeRefusal(machine)
        }
    }

    private static func mapPaths(_ request: ControlRequest, _ map: (String) -> String) -> ControlRequest {
        func target(_ selector: PaneSelector) -> PaneSelector {
            if case .cwd(let path) = selector { return .cwd(map(path)) }
            return selector
        }
        switch request {
        case .addProject(let path, let name, let space, let focus):
            return .addProject(path: map(path), name: name, space: space, focus: focus)
        case .newProject(let path, let name, let gitInit, let focus):
            return .newProject(path: map(path), name: name, gitInit: gitInit, focus: focus)
        case .viewFile(let path, let line, let column):
            return .viewFile(path: map(path), line: line, column: column)
        case .send(let t, let text, let enter, let keys):
            return .send(target: target(t), text: text, enter: enter, keys: keys)
        case .capture(let t, let lines):
            return .capture(target: target(t), lines: lines)
        case .split(let t, let vertical, let focus, let account):
            return .split(target: target(t), vertical: vertical, focus: focus, account: account)
        case .breakPane(let t, let focus):
            return .breakPane(target: target(t), focus: focus)
        case .focus(let t):
            return .focus(target: target(t))
        case .close(let t, let wholeTab, let force):
            return .close(target: target(t), wholeTab: wholeTab, force: force)
        case .openInEditor(let t):
            return .openInEditor(target: target(t))
        case .restartAgent(let t, let force):
            return .restartAgent(target: target(t), force: force)
        case .handoffAgent(let t, let to, let asking, let force, let cancel):
            return .handoffAgent(target: target(t), to: to, asking: asking, force: force, cancel: cancel)
        case .tileAttach(let t, let slot, let view):
            return .tileAttach(target: target(t), slot: slot, view: view)
        case .status, .accounts, .reload, .tiles, .tileNew, .tileRename, .tileDelete, .tileDuplicate,
             .tileDetach, .tileSplit, .scratch, .scratchClear, .newTab, .cloneProject, .updateClone,
             .mergeClone, .pushClone, .removeProject, .hibernateProject, .wakeProject, .newSpace,
             .renameSpace, .removeSpace, .moveToSpace, .hibernateSpace, .wakeSpace, .quit,
             .accountRunning, .config, .remoteList, .remoteOpen, .remoteClose, .remoteConnect, .remoteSignIn,
             .remoteRun, .zmxMigrate, .serverMigrate, .moveProject, .moveResume, .moveIn:
            return request
        }
    }
}

/// The Mac a `remote run` command is dialled to: online, at the address its
/// live feed is connected to, as relays require.
public struct RemoteRunTarget: Equatable, Sendable {
    public let name: String
    public let address: String

    public init(name: String, address: String) {
        self.name = name
        self.address = address
    }
}

extension RemoteRunPolicy {
    /// What to say when `remote run` names a machine shown by its Zetty
    /// server (one of `servers`, the server rows' names, or `ssh:<host>`):
    /// those are reached with `--server` (`zetty` is zetty-rs while the
    /// server is on), not Other Macs. Nil for any other name.
    public static func serverHint(for query: String, servers: [String]) -> String? {
        let listed = servers.contains { $0.caseInsensitiveCompare(query) == .orderedSame }
        guard listed || query.hasPrefix("ssh:") else { return nil }
        return "'\(query)' is a Zetty server, not another Mac's app: run `zetty --server \(query) <verb> …`"
    }

    /// `query` among `machines`, by stable id, then by name ignoring case
    /// (as `remote open` matches), refused unless it is online now, and
    /// refused when that name is more than one Mac's; a name among
    /// `servers` that matches no Mac is pointed at `--server`.
    public static func target(matching query: String, in machines: [RemoteMachine], servers: [String] = [],
                              now: Date) -> Result<RemoteRunTarget, RemoteRunRefusal> {
        let named = machines.filter { $0.name.caseInsensitiveCompare(query) == .orderedSame }
        if !machines.contains(where: { $0.stableID == query }), named.count > 1 {
            // Two Macs of one user often share a default name: never pick one.
            let ids = named.map(\.stableID).sorted().joined(separator: ", ")
            return .failure(RemoteRunRefusal(
                message: "\(named.count == 2 ? "two" : "\(named.count)") other Macs are named '\(query)'; "
                    + "name one by its id: \(ids)"))
        }
        guard let machine = machines.first(where: { $0.stableID == query }) ?? named.first else {
            if let hint = serverHint(for: query, servers: servers) { return .failure(RemoteRunRefusal(message: hint)) }
            let known = machines.map(\.name).sorted().joined(separator: ", ")
            return .failure(RemoteRunRefusal(
                message: "no other Mac named '\(query)'" + (known.isEmpty ? "" : " — known: \(known)")))
        }
        guard machine.state == .online, let address = machine.address else {
            return .failure(RemoteRunRefusal(
                message: "\(machine.name) isn't online (\(RemoteMachineSummary.text(for: machine, now: now)))"))
        }
        return .success(RemoteRunTarget(name: machine.name, address: address))
    }
}
