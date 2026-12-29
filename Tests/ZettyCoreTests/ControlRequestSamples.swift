import Foundation
@testable import ZettyCore

/// One request of every `ControlRequest` case, every optional set and every
/// flag away from its default, so a check over "everything this build can
/// send" really sees every field.
enum ControlRequestSamples {
    static let all: [ControlRequest] = [
        .status,
        .accounts(probe: true),
        .reload,
        .tiles(on: true, profile: "work"),
        .tileNew(name: "grid"),
        .tileRename(name: "grid", newName: "grid2"),
        .tileDelete(name: "grid"),
        .tileDuplicate(name: "grid", newName: "copy"),
        .tileAttach(target: .pane("ab12cd34"), slot: 2, view: "grid"),
        .tileDetach(slot: 1, collapse: true, view: "grid"),
        .tileSplit(slot: 1, vertical: true, view: "grid"),
        .scratch(focus: true),
        .scratchClear(force: true),
        .send(target: .cwd("~/work"), text: "ls", enter: true, keys: ["C-c", "Enter"]),
        .newTab(project: "api", focus: true, account: "work"),
        .addProject(path: "~/Code/api", name: "api", space: "Clients", focus: true),
        .cloneProject(project: "api", name: "api-fix", focus: true),
        .updateClone(name: "api-fix"),
        .mergeClone(name: "api-fix"),
        .pushClone(name: "api-fix"),
        .removeProject(name: "api", fetch: true, discard: false, force: true),
        .newProject(path: "~/Code/new", name: "new", gitInit: true, focus: true),
        .hibernateProject(name: "api", force: true, handoff: false, asker: "ab12cd34"),
        .wakeProject(name: "api", handoffs: .fresh),
        .newSpace(name: "Clients", colorID: "blue", glyph: "star"),
        .renameSpace(name: "Clients", newName: "Work"),
        .removeSpace(name: "Work"),
        .moveToSpace(project: "api", space: "Work"),
        .hibernateSpace(name: "Work", force: true, handoff: false),
        .wakeSpace(name: "Work", handoffs: .shell),
        .close(target: .pane("ab12cd34"), wholeTab: true, force: true),
        .quit(killSessions: true, simulateRestart: true, force: true),
        .split(target: .pane("ab12cd34"), vertical: true, focus: true, account: "work"),
        .breakPane(target: .pane("ab12cd34"), focus: true),
        .focus(target: .pane("ab12cd34")),
        .restartAgent(target: .pane("ab12cd34"), force: true),
        .handoffAgent(target: .pane("ab12cd34"), to: "work", asking: true, force: true, cancel: true),
        .openInEditor(target: .pane("ab12cd34")),
        .capture(target: .pane("ab12cd34"), lines: 40),
        .viewFile(path: "~/notes.md", line: 3, column: 7),
        .accountRunning(surface: "s", account: "work"),
        .remoteList,
        .remoteOpen(machine: "mini", project: "api"),
        .remoteClose,
        .remoteConnect(address: "100.1.2.3"),
        .remoteSignIn,
        .remoteRun(machine: "mini", request: .focus(target: .pane("ab12cd34"))),
        .zmxMigrate(pane: "ab12cd34", force: true),
        .serverMigrate(pane: "ab12cd34", project: "web", force: true, dryRun: true, asker: "C82E9D78-C121-4F71-9C9F-35468E8E08D7"),
        .config(ConfigCommand(action: .set, key: "color", value: "sky", add: true, all: true, project: "web")),
        .moveProject(project: "api", to: "mini", dryRun: true, force: true, brief: "the brief",
                     asker: "C82E9D78-C121-4F71-9C9F-35468E8E08D7"),
        .moveResume(project: "api"),
        .moveIn(id: "m1", check: true, path: "/Users/me/api"),
    ]

    /// Each case's place in `all`. No `default`: a new case stops this
    /// compiling, and `samplesCoverEveryCase` then asks for its sample.
    static func index(of request: ControlRequest) -> Int {
        switch request {
        case .status: 0
        case .accounts: 1
        case .reload: 2
        case .tiles: 3
        case .tileNew: 4
        case .tileRename: 5
        case .tileDelete: 6
        case .tileDuplicate: 7
        case .tileAttach: 8
        case .tileDetach: 9
        case .tileSplit: 10
        case .scratch: 11
        case .scratchClear: 12
        case .send: 13
        case .newTab: 14
        case .addProject: 15
        case .cloneProject: 16
        case .updateClone: 17
        case .mergeClone: 18
        case .pushClone: 19
        case .removeProject: 20
        case .newProject: 21
        case .hibernateProject: 22
        case .wakeProject: 23
        case .newSpace: 24
        case .renameSpace: 25
        case .removeSpace: 26
        case .moveToSpace: 27
        case .hibernateSpace: 28
        case .wakeSpace: 29
        case .close: 30
        case .quit: 31
        case .split: 32
        case .breakPane: 33
        case .focus: 34
        case .restartAgent: 35
        case .handoffAgent: 36
        case .openInEditor: 37
        case .capture: 38
        case .viewFile: 39
        case .accountRunning: 40
        case .remoteList: 41
        case .remoteOpen: 42
        case .remoteClose: 43
        case .remoteConnect: 44
        case .remoteSignIn: 45
        case .remoteRun: 46
        case .zmxMigrate: 47
        case .config: 48
        case .serverMigrate: 49
        case .moveProject: 50
        case .moveResume: 51
        case .moveIn: 52
        }
    }

    static let caseCount = 53
}
