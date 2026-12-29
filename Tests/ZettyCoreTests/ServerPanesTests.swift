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

private let res = "/A/ghostty"
private func launch(_ shell: String, app extra: [String: String] = [:], surface more: [String: String] = [:],
                    integration: Bool = true, features: String = "cursor:blink,path,title",
                    isDarwin: Bool = true, exists: @escaping (String) -> Bool = { _ in true })
    -> (command: [String], env: [String: String]) {
    var app = ["GHOSTTY_RESOURCES_DIR": res, "TERMINFO_DIRS": "/A/ghostty/terminfo:"]
    app.merge(extra) { _, new in new }
    var surface = ["ZETTY_SURFACE": "x"]
    surface.merge(more) { _, new in new }
    return ServerPanes.launch(surface: surface, app: app, shell: shell,
                              integration: integration, features: features, isDarwin: isDarwin,
                              exists: exists)
}

/// The pane's own variables (a project's env) are what its shell starts
/// with, so the user's ZDOTDIR, ENV, XDG_DATA_DIRS and HOME are read there
/// first, the app's only when the pane sets none.
@Test func thePanesOwnStartupVariablesWin() {
    let zsh = launch("/bin/zsh", app: ["ZDOTDIR": "/Users/me/.zsh"], surface: ["ZDOTDIR": "/Users/me/proj/.zsh"]).env
    #expect(zsh["GHOSTTY_ZSH_ZDOTDIR"] == "/Users/me/proj/.zsh")
    let bash = launch("/opt/homebrew/bin/bash", app: ["ENV": "/a", "HOME": "/Users/me"],
                      surface: ["ENV": "/b", "HOME": "/Users/other"]).env
    #expect(bash["GHOSTTY_BASH_ENV"] == "/b")
    #expect(bash["HISTFILE"] == "/Users/other/.bash_history")
    let fish = launch("/opt/homebrew/bin/fish", app: ["XDG_DATA_DIRS": "/a"], surface: ["XDG_DATA_DIRS": "/p"]).env
    #expect(fish["XDG_DATA_DIRS"] == res + "/shell-integration:/p")
}

/// Elvish reads its integration from the data dirs, as fish does; nushell
/// too, and is told to use the module, as Ghostty starts it.
@Test func elvishAndNushellGetTheirIntegration() {
    let (elvish, eenv) = launch("/opt/homebrew/bin/elvish")
    #expect(elvish == ["/opt/homebrew/bin/elvish", "-l"])
    #expect(eenv["XDG_DATA_DIRS"] == res + "/shell-integration:/usr/local/share:/usr/share")
    #expect(eenv["GHOSTTY_SHELL_INTEGRATION_XDG_DIR"] == res + "/shell-integration")
    let (nu, nenv) = launch("/opt/homebrew/bin/nu")
    #expect(nu == ["/opt/homebrew/bin/nu", "--execute", "use ghostty *", "-l"])
    #expect(nenv["XDG_DATA_DIRS"] == res + "/shell-integration:/usr/local/share:/usr/share")
}

/// As in Ghostty, an integration whose files are missing is skipped: the
/// shell starts as is rather than pointed at nothing (a zsh with a ZDOTDIR
/// that does not exist reads none of the user's startup files).
@Test func aMissingIntegrationIsSkipped() {
    for shell in ["/bin/zsh", "/opt/homebrew/bin/bash", "/opt/homebrew/bin/fish", "/opt/homebrew/bin/nu"] {
        let (command, env) = launch(shell, exists: { _ in false })
        #expect(command == [shell, "-l"], "\(shell)")
        for key in ["ZDOTDIR", "ENV", "GHOSTTY_BASH_INJECT", "XDG_DATA_DIRS"] {
            #expect(env[key] == nil, "\(shell) \(key)")
        }
    }
    var asked: [String] = []
    _ = launch("/bin/zsh", exists: { asked.append($0); return true })
    _ = launch("/opt/homebrew/bin/bash", exists: { asked.append($0); return true })
    _ = launch("/opt/homebrew/bin/fish", exists: { asked.append($0); return true })
    #expect(asked == [res + "/shell-integration/zsh", res + "/shell-integration/bash/ghostty.bash",
                      res + "/shell-integration"])
}

/// GHOSTTY_SHELL_FEATURES as libghostty writes it for a local pane: the
/// enabled features, sorted, from Ghostty's defaults and the config's
/// `shell-integration-features` (`no-` turns one off), cursor with its blink.
@Test func shellFeaturesAreGhosttys() {
    #expect(ServerPanes.shellFeatures(config: nil, cursorBlink: nil) == "cursor:blink,path,title")
    #expect(ServerPanes.shellFeatures(config: "ssh-env,ssh-terminfo", cursorBlink: nil)
        == "cursor:blink,path,ssh-env,ssh-terminfo,title")
    #expect(ServerPanes.shellFeatures(config: "no-cursor, ssh-env", cursorBlink: nil) == "path,ssh-env,title")
    #expect(ServerPanes.shellFeatures(config: "no-title,no-path,sudo", cursorBlink: false) == "cursor:steady,sudo")
    #expect(ServerPanes.shellFeatures(config: "false", cursorBlink: nil) == "")
    #expect(ServerPanes.shellFeatures(config: "true", cursorBlink: nil)
        == "cursor:blink,path,ssh-env,ssh-terminfo,sudo,title")
    // A value Ghostty refuses leaves its defaults.
    #expect(ServerPanes.shellFeatures(config: "ssh-env,bogus", cursorBlink: nil) == "cursor:blink,path,title")
}

@Test func zshGetsItsZdotdir() {
    let (command, env) = launch("/bin/zsh", app: ["ZDOTDIR": "/Users/me/.zsh"],
                                features: "cursor:blink,path,ssh-env,ssh-terminfo,title")
    #expect(command == ["/bin/zsh", "-l"])
    #expect(env["ZETTY_SURFACE"] == "x")
    #expect(env["TERMINFO_DIRS"] == "/A/ghostty/terminfo:")
    #expect(env["GHOSTTY_RESOURCES_DIR"] == res)
    #expect(env["ZDOTDIR"] == res + "/shell-integration/zsh")
    #expect(env["GHOSTTY_ZSH_ZDOTDIR"] == "/Users/me/.zsh")
    #expect(env["GHOSTTY_SHELL_FEATURES"] == "cursor:blink,path,ssh-env,ssh-terminfo,title")
}

/// Ghostty's bash integration: POSIX mode reads `ENV`, which sources the
/// integration script, which then reads the user's own startup files.
@Test func homebrewBashGetsPosixAndEnv() {
    let (command, env) = launch("/opt/homebrew/bin/bash")
    #expect(command == ["/opt/homebrew/bin/bash", "--posix", "-l"])
    #expect(env["ENV"] == res + "/shell-integration/bash/ghostty.bash")
    #expect(env["GHOSTTY_BASH_INJECT"] == "1")
    #expect(env["GHOSTTY_BASH_ENV"] == nil)
    #expect(env["ZDOTDIR"] == nil)
}

@Test func aUsersEnvIsKeptForBash() {
    let (_, env) = launch("/opt/homebrew/bin/bash", app: ["ENV": "/Users/me/.envrc"])
    #expect(env["GHOSTTY_BASH_ENV"] == "/Users/me/.envrc")
    #expect(env["ENV"] == res + "/shell-integration/bash/ghostty.bash")
}

/// Apple's bash 3.2 has the ENV startup path patched out: as in Ghostty,
/// no injection at all.
@Test func appleBashGetsNoInjection() {
    let (command, env) = launch("/bin/bash")
    #expect(command == ["/bin/bash", "-l"])
    #expect(env["ENV"] == nil)
    #expect(env["GHOSTTY_BASH_INJECT"] == nil)
    // Linux's /bin/bash is a real bash.
    #expect(launch("/bin/bash", isDarwin: false).command == ["/bin/bash", "--posix", "-l"])
}

@Test func fishKeepsTheUsersDataDirs() {
    let (command, env) = launch("/opt/homebrew/bin/fish", app: ["XDG_DATA_DIRS": "/a:/b"])
    #expect(command == ["/opt/homebrew/bin/fish", "-l"])
    #expect(env["XDG_DATA_DIRS"] == res + "/shell-integration:/a:/b")
    #expect(env["GHOSTTY_SHELL_INTEGRATION_XDG_DIR"] == res + "/shell-integration")
}

@Test func fishWithoutDataDirsGetsTheDefaults() {
    let (_, env) = launch("/opt/homebrew/bin/fish")
    #expect(env["XDG_DATA_DIRS"] == res + "/shell-integration:/usr/local/share:/usr/share")
}

/// `shell-integration = none`: the shell as is, nothing injected.
@Test func integrationNoneSetsNothing() {
    for shell in ["/bin/zsh", "/opt/homebrew/bin/bash", "/opt/homebrew/bin/fish"] {
        let (command, env) = launch(shell, integration: false)
        #expect(command == [shell, "-l"])
        for key in ["ZDOTDIR", "ENV", "GHOSTTY_BASH_INJECT", "XDG_DATA_DIRS", "GHOSTTY_SHELL_INTEGRATION_XDG_DIR"] {
            #expect(env[key] == nil, "\(shell) \(key)")
        }
        #expect(env["TERMINFO_DIRS"] == "/A/ghostty/terminfo:")
    }
}

/// A hibernated project's session left running is found on either path: a
/// server kill that failed during hibernate is retried like a zmx one.
@Test func leftoversOfAHibernatedProjectIncludeServerSessions() {
    let zmx = UUID(uuidString: "11111111-1111-4111-8111-111111111111")!
    let server = UUID(uuidString: "22222222-2222-4222-8222-222222222222")!
    let gone = UUID(uuidString: "33333333-3333-4333-8333-333333333333")!
    let found = ServerPanes.leftovers(
        panes: [zmx, server, gone],
        zmxListed: [SessionPersistence.sessionName(for: zmx)],
        serverLive: [ServerPanes.sessionName(for: server), "p-999999999999"])
    #expect(found.alive == [zmx, server])
    #expect(found.onServer == [server])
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

/// A pane the zmx migration replaces is still the pane that was there: it
/// stays on zmx, as its migration snapshot expects.
@Test func aReplacementOfAnExistingPaneStaysOffTheServer() {
    let a = UUID(), b = UUID()
    var existing = ServerPanes.ExistingPanes([a])
    existing.replaced(a, by: b)
    #expect(existing.contains(b))
    #expect(existing.contains(a))
}

@Test func aReplacementOfANewPaneIsNew() {
    let a = UUID(), c = UUID(), d = UUID()
    var existing = ServerPanes.ExistingPanes([a])
    existing.replaced(c, by: d)
    #expect(!existing.contains(d))
}

/// `--posix` moves bash's history to ~/.sh_history; Ghostty points it back.
@Test func bashKeepsItsHistory() {
    let (_, env) = launch("/opt/homebrew/bin/bash", app: ["HOME": "/Users/me"])
    #expect(env["HISTFILE"] == "/Users/me/.bash_history")
    #expect(env["GHOSTTY_BASH_UNEXPORT_HISTFILE"] == "1")
    let (_, own) = launch("/opt/homebrew/bin/bash", app: ["HOME": "/Users/me", "HISTFILE": "/Users/me/.hist"])
    #expect(own["HISTFILE"] == nil)
    #expect(own["GHOSTTY_BASH_UNEXPORT_HISTFILE"] == nil)
}

// MARK: - Switching a project (7j)

/// A switched project stays switched across a relaunch; one that is not
/// writes no key, so its saved file is as before.
@Test func serverOwnedSurvivesARoundTrip() throws {
    let model = WorkspaceModel(homeRoot: "/Users/test")
    model.addProject(name: "app", rootPath: "/tmp/app", makeActive: false)
    let app = try #require(model.projects.first { $0.name == "app" })
    var data = try JSONEncoder().encode(SessionSnapshot.workspace(from: model))
    #expect(!String(decoding: data, as: UTF8.self).contains("serverOwned"))

    app.serverOwned = true
    data = try JSONEncoder().encode(SessionSnapshot.workspace(from: model))
    let saved = try JSONDecoder().decode(Workspace.self, from: data)
    let restored = try #require(WorkspaceModel.restored(
        from: SessionSnapshot.projectRuntimes(from: saved), homeRoot: "/Users/test"))
    #expect(restored.projects.first { $0.name == "app" }?.serverOwned == true)
    #expect(restored.projects.first { $0.isHome }?.serverOwned == false)
}

/// What the server is told of each pane when a project switches over: a
/// server pane is its own (no mark), a live zmx pane of a preserving project
/// stays in zmx, and anything else is the app's.
@Test func elsewhereMarksEachPanesPlace() {
    let zmx = UUID(), server = UUID(), deadZmx = UUID()
    var onServer = Surface(id: server, workingDir: "/tmp")
    onServer.onServer = true
    let tree = SurfaceNode.split(direction: .vertical, ratio: 0.5,
        first: .leaf(Surface(id: zmx, workingDir: "/tmp")),
        second: .split(direction: .horizontal, ratio: 0.5,
            first: .leaf(onServer), second: .leaf(Surface(id: deadZmx, workingDir: "/tmp"))))
    var project = Project(name: "p", rootPath: "/tmp", preserveSessions: true,
                          sessions: [Session(title: "p", tabs: [Tab(title: "", layout: Layout(root: tree))])])
    let marks = ServerPanes.elsewhere(of: project, zmx: { $0 == zmx ? "/A/zmx" : nil })
    #expect(marks == [
        zmx.uuidString: ["kind": "zmx", "session": SessionPersistence.sessionName(for: zmx), "binary": "/A/zmx"],
        deadZmx.uuidString: ["kind": "app"],
    ])

    project.preserveSessions = false
    let unpreserved = ServerPanes.elsewhere(of: project, zmx: { _ in "/A/zmx" })
    #expect(unpreserved[zmx.uuidString] == ["kind": "app"])
    #expect(unpreserved[server.uuidString] == nil)
}

/// A switched project that hibernates comes back on the server: its panes
/// are no longer the ones that were there at launch.
@Test func forgottenPanesAreNoLongerExisting() {
    let a = UUID(), b = UUID()
    var existing = ServerPanes.ExistingPanes([a, b])
    existing.forget([a])
    #expect(!existing.contains(a))
    #expect(existing.contains(b))
}

/// After a reboot the server rebuilds a switched project's panes, zmx ones
/// included (their zmx sessions died with the Mac): the app attaches to
/// those instead of starting a zmx session beside them.
@Test func aRebuiltPaneIsAdoptedFromTheServer() {
    let rebuilt = UUID(), zmxAlive = UUID(), neither = UUID(), server = UUID()
    var onServer = Surface(id: server, workingDir: "/tmp")
    onServer.onServer = true
    let surfaces = [Surface(id: rebuilt, workingDir: "/tmp"), Surface(id: zmxAlive, workingDir: "/tmp"),
                    Surface(id: neither, workingDir: "/tmp"), onServer]
    let serverLive: Set<String> = Set([rebuilt, zmxAlive, server].map(ServerPanes.sessionName(for:)))
    let zmxLive: Set<String> = [SessionPersistence.sessionName(for: zmxAlive)]
    #expect(ServerPanes.adoptedAfterRestart(surfaces, zmxLive: zmxLive, serverLive: serverLive) == [rebuilt])
    // No launch scan, no knowing which zmx sessions are gone: adopt nothing.
    #expect(ServerPanes.adoptedAfterRestart(surfaces, zmxLive: nil, serverLive: serverLive).isEmpty)
}


/// A switched project's pane not on the server is in zmx when it was there
/// at launch, and also, with Server Panes off, when it is new or woken
/// since (it then starts in zmx): its mark says zmx, not the app.
@Test func aNewPaneWithServerPanesOffIsMarkedZmx() {
    let old = UUID(), new = UUID()
    let existing = ServerPanes.ExistingPanes([old])
    #expect(ServerPanes.inZmx(old, existing: existing, newPanesOnServer: true))
    #expect(!ServerPanes.inZmx(new, existing: existing, newPanesOnServer: true))
    #expect(ServerPanes.inZmx(new, existing: existing, newPanesOnServer: false))
}

/// A pane the app started in zmx since launch stays marked zmx once Server
/// Panes is on: switching a project over turns it on, and the save after the
/// switch must not re-mark that pane the app's.
@Test func aPaneStartedInZmxStaysMarkedZmxOnceServerPanesIsOn() {
    let started = UUID(), unopened = UUID()
    let existing = ServerPanes.ExistingPanes([])
    #expect(ServerPanes.inZmx(started, existing: existing, startedOffServer: [started],
                              newPanesOnServer: true))
    #expect(!ServerPanes.inZmx(unopened, existing: existing, startedOffServer: [started],
                               newPanesOnServer: true))
}

/// A server pane the app has not opened yet has no holder: marked the
/// app's, so switching over starts nothing for it (it would start the
/// server's shell, without the app's command and environment); the app
/// opens it on the server as always.
@Test func aServerPaneWithNoHolderYetIsNotStartedBySwitching() {
    let held = UUID(), unopened = UUID()
    var a = Surface(id: held, workingDir: "/tmp"), b = Surface(id: unopened, workingDir: "/tmp")
    a.onServer = true
    b.onServer = true
    let tree = SurfaceNode.split(direction: .vertical, ratio: 0.5, first: .leaf(a), second: .leaf(b))
    let project = Project(name: "p", rootPath: "/tmp", preserveSessions: true,
                          sessions: [Session(title: "p", tabs: [Tab(title: "", layout: Layout(root: tree))])])
    let marks = ServerPanes.elsewhere(of: project, zmx: { _ in nil }, held: { $0 == held })
    #expect(marks == [unopened.uuidString: ["kind": "app"]])
}

/// A hibernated Server Project whose hibernation zettyd runs: its server
/// panes have no holders because zettyd put them away, and zettyd's wake
/// starts them and types each agent back in. Marked the app's, zettyd's
/// wake would skip them and the app would open bare shells.
@Test func aHibernatedServerRunProjectKeepsItsServerPanesOnTheServer() {
    var pane = Surface(id: UUID(), workingDir: "/tmp")
    pane.onServer = true
    let project = Project(name: "p", rootPath: "/tmp", preserveSessions: true,
                          sessions: [Session(title: "p", tabs: [Tab(title: "", layout: Layout(root: .leaf(pane)))])])
    let marks = ServerPanes.elsewhere(of: project, zmx: { _ in nil }, held: { _ in false },
                                      wokenByServer: true)
    #expect(marks.isEmpty)
}

// A served session's name says which path opened it: the server's
// `p-<12 hex>`, or zmx's `zetty-<8 hex>` (remote-machines.md).
@Test func aServerSessionNameIsToldFromAZmxOne() {
    let id = UUID()
    #expect(ServerPanes.isSessionName(ServerPanes.sessionName(for: id)))
    #expect(!ServerPanes.isSessionName(SessionPersistence.sessionName(for: id)))
    #expect(!ServerPanes.isSessionName("p-12345"))
    #expect(!ServerPanes.isSessionName("p-ABCDEF123456"))
    #expect(!ServerPanes.isSessionName("p-abcdef1234567"))
}
