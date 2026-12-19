import Foundation
import Testing
@testable import ZettyCore

@Test func sessionNameIsTheServersOwn() {
    let id = UUID(uuidString: "C82E9D78-C121-4F71-9C9F-35468E8E08D7")!
    #expect(ServerPanes.sessionName(for: id) == "p-c82e9d78c121")
}

@Test func aServerPaneStaysOnTheServer() {
    #expect(ServerPanes.backend(onServer: true, projectWantsServer: false, serverEnabled: false,
                                zmxSessionLive: false, preserve: true) == .server)
}

@Test func aLiveZmxPaneStaysOnZmx() {
    #expect(ServerPanes.backend(onServer: false, projectWantsServer: true, serverEnabled: true,
                                zmxSessionLive: true, preserve: true) == .zmx)
}

@Test func aNewPaneGoesToTheServer() {
    #expect(ServerPanes.backend(onServer: false, projectWantsServer: true, serverEnabled: true,
                                zmxSessionLive: false, preserve: true) == .server)
    #expect(ServerPanes.backend(onServer: false, projectWantsServer: true, serverEnabled: true,
                                zmxSessionLive: false, preserve: false) == .server)
}

@Test func notOptedInIsUnchanged() {
    #expect(ServerPanes.backend(onServer: false, projectWantsServer: false, serverEnabled: true,
                                zmxSessionLive: false, preserve: true) == .zmx)
    #expect(ServerPanes.backend(onServer: false, projectWantsServer: false, serverEnabled: true,
                                zmxSessionLive: false, preserve: false) == .plain)
    #expect(ServerPanes.backend(onServer: false, projectWantsServer: true, serverEnabled: false,
                                zmxSessionLive: false, preserve: true) == .zmx)
}

@Test func socketPathDefaultsToTmp() {
    #expect(ServerPanes.socketPath(serverDir: nil, uid: 501) == "/tmp/zetty-501/zettyd.sock")
    #expect(ServerPanes.socketPath(serverDir: "/tmp/zti/zs", uid: 501) == "/tmp/zti/zs/zettyd.sock")
    #expect(ServerPanes.socketPath(serverDir: "", uid: 7) == "/tmp/zetty-7/zettyd.sock")
}

/// A workspace.json written before (or by a build without) server panes
/// decodes, and one with no server pane is written without the new keys.
@Test func oldWorkspaceJSONDecodes() throws {
    let surface = try JSONDecoder().decode(Surface.self, from: Data(#"{"workingDir":"/tmp"}"#.utf8))
    #expect(!surface.onServer)
    let plain = String(decoding: try JSONEncoder().encode(Surface(workingDir: "/tmp")), as: UTF8.self)
    #expect(!plain.contains("onServer"))
    var on = Surface(workingDir: "/tmp")
    on.onServer = true
    let back = try JSONDecoder().decode(Surface.self, from: JSONEncoder().encode(on))
    #expect(back.onServer)

    let project = try JSONDecoder().decode(Project.self, from: Data(#"{"name":"a","rootPath":"/tmp"}"#.utf8))
    #expect(!project.newPanesOnServer)
    #expect(!String(decoding: try JSONEncoder().encode(project), as: UTF8.self).contains("newPanesOnServer"))
    var opted = project
    opted.newPanesOnServer = true
    #expect(try JSONDecoder().decode(Project.self, from: JSONEncoder().encode(opted)).newPanesOnServer)
}

@Test func zshGetsShellIntegration() {
    let app = ["GHOSTTY_RESOURCES_DIR": "/A/ghostty", "TERMINFO_DIRS": "/A/ghostty/terminfo:", "ZDOTDIR": "/Users/me/.zsh"]
    let env = ServerPanes.environment(surface: ["ZETTY_SURFACE": "x"], app: app, shell: "/bin/zsh",
                                      features: ["ssh-env", "ssh-terminfo"])
    #expect(env["ZETTY_SURFACE"] == "x")
    #expect(env["TERMINFO_DIRS"] == "/A/ghostty/terminfo:")
    #expect(env["GHOSTTY_RESOURCES_DIR"] == "/A/ghostty")
    #expect(env["ZDOTDIR"] == "/A/ghostty/shell-integration/zsh")
    #expect(env["GHOSTTY_ZSH_ZDOTDIR"] == "/Users/me/.zsh")
    #expect(env["GHOSTTY_SHELL_FEATURES"] == "cursor,title,ssh-env,ssh-terminfo")
}

@Test func bashGetsNoZdotdir() {
    let env = ServerPanes.environment(surface: [:], app: ["GHOSTTY_RESOURCES_DIR": "/A/ghostty"],
                                      shell: "/bin/bash", features: [])
    #expect(env["ZDOTDIR"] == nil)
    #expect(env["GHOSTTY_ZSH_ZDOTDIR"] == nil)
    #expect(env["GHOSTTY_SHELL_FEATURES"] == "cursor,title")
}

@Test func orphansSkipTheServersWorkspaceAndLivePanes() {
    let live = UUID(uuidString: "C82E9D78-C121-4F71-9C9F-35468E8E08D7")!
    let orphans = ServerPanes.orphans(
        serverSessions: ["p-c82e9d78c121", "p-aaaaaaaaaaaa", "p-bbbbbbbbbbbb", "mine"],
        workspaceSessions: ["p-bbbbbbbbbbbb"], appSurfaces: [live])
    #expect(orphans == ["p-aaaaaaaaaaaa"])
}

/// The opt-in and a pane's place on the server survive a save and a relaunch.
@Test func serverPanesSurviveARoundTrip() throws {
    let model = WorkspaceModel(homeRoot: "/Users/test")
    model.addProject(name: "app", rootPath: "/tmp/app", makeActive: false)
    let app = try #require(model.projects.first { $0.name == "app" })
    app.newPanesOnServer = true
    let pane = try #require(app.tabList.trees.first?.layout.surfaces.first)
    #expect(app.tabList.updateSurface(pane.id) { $0.onServer = true })

    let data = try JSONEncoder().encode(SessionSnapshot.workspace(from: model))
    let saved = try JSONDecoder().decode(Workspace.self, from: data)
    let restored = try #require(WorkspaceModel.restored(
        from: SessionSnapshot.projectRuntimes(from: saved), homeRoot: "/Users/test"))
    let back = try #require(restored.projects.first { $0.name == "app" })
    #expect(back.newPanesOnServer)
    #expect(back.tabList.trees.first?.layout.surfaces.first?.onServer == true)
    #expect(restored.projects.first { $0.isHome }?.newPanesOnServer == false)
}

// MARK: - Final review fixes (7f)

/// A session is live when its holder's file names a running holder and its
/// socket is there, as zettyd's own registry decides (`registry.rs`).
@Test func liveSessionsAreReadFromTheHolderFiles() throws {
    let root = FileManager.default.temporaryDirectory.appendingPathComponent("sp-\(UUID().uuidString.prefix(8))")
    let holders = root.appendingPathComponent("holders")
    try FileManager.default.createDirectory(at: holders, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: root) }
    func holder(_ name: String, pid: Int32, socket: Bool) throws {
        try Data(#"{"name":"\#(name)","holder_pid":\#(pid),"child_pid":1}"#.utf8)
            .write(to: holders.appendingPathComponent("\(name).json"))
        if socket { try Data().write(to: holders.appendingPathComponent("\(name).sock")) }
    }
    try holder("p-aaaaaaaaaaaa", pid: getpid(), socket: true)
    try holder("p-bbbbbbbbbbbb", pid: 999_999, socket: true)
    try holder("p-cccccccccccc", pid: getpid(), socket: false)
    try Data("not json".utf8).write(to: holders.appendingPathComponent("p-dddddddddddd.json"))

    let live = ServerPanes.liveSessions(socket: root.appendingPathComponent("zettyd.sock").path)
    #expect(live == ["p-aaaaaaaaaaaa"])
    #expect(ServerPanes.liveSessions(socket: "/nonexistent/zettyd.sock").isEmpty)
}

/// Recovery must never type `claude --resume` into an agent that is still
/// running: a server pane whose session outlived the app keeps its agent.
@Test func aServerPaneWithALiveSessionGetsNoResume() {
    let zmxPane = UUID(), liveServer = UUID(), goneServer = UUID()
    let resumes = [zmxPane: "claude --resume a", liveServer: "claude --resume b", goneServer: "claude --resume c"]
    let kept = ServerPanes.resumes(resumes, serverPanes: [liveServer, goneServer],
                                   live: [ServerPanes.sessionName(for: liveServer)])
    #expect(kept == [zmxPane: "claude --resume a", goneServer: "claude --resume c"])
}

/// Hibernation hands over zmx-shaped names; every server pane among them is
/// ended, built in this run or not.
@Test func serverPanesAreFoundByTheirZmxNames() {
    let a = UUID(), b = UUID(), local = UUID()
    let named = ServerPanes.panes(named: [a, b, local].map(SessionPersistence.sessionName(for:)), among: [a, b])
    #expect(Set(named) == [a, b])
}
