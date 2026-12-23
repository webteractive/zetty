import Foundation
import Testing
@testable import ZettyCore

private func state(_ settings: ProjectSettings = ProjectSettings(), server: Bool = false,
                   global: AppConfig = AppConfig()) -> ProjectConfigState {
    ProjectConfigState(projectName: "web", settings: settings, layout: "None",
                       serverPanes: server ? false : nil, serverProject: server ? false : nil, global: global)
}

private func set(_ key: String, _ value: String, _ s: ProjectConfigState = state()) throws(SettingRefusal)
    -> (settings: ProjectSettings, action: ProjectAction?, message: String) {
    try ProjectConfigEditor.apply(ConfigCommand(action: .set, key: key, value: value, project: "web"),
                                  to: s, context: .test)
}

private func refusal(_ key: String, _ value: String, _ s: ProjectConfigState = state()) -> String? {
    do { _ = try set(key, value, s); return nil } catch { return error.message }
}

private let ref = ConfigReport.ProjectRef(id: "1a2b3c4d", name: "web")

private func entry(_ s: ProjectConfigState, _ key: String) throws(SettingRefusal) -> ConfigReport.Entry {
    try ProjectConfigEditor.report(s, project: ref, all: false, key: key).settings[0]
}

@Test func followClearsAnOverride() throws {
    let dark = try set("appearance", "dark").settings
    #expect(dark.appearanceOverride == "dark")
    #expect(try set("appearance", "follow", state(dark)).settings.appearanceOverride == nil)
}

@Test func followReportsTheGlobalAsEffective() throws {
    var global = AppConfig()
    global.appearance = .light
    let e = try entry(state(global: global), "appearance")
    #expect(e.value == .null)
    #expect(e.effective == .string("light"))
    #expect(e.default == .null)
}

@Test func colorMustBeAPaletteId() {
    #expect(refusal("color", "purple")?.contains("sky, rose") == true)
}

@Test func iconMustExist() throws {
    #expect(refusal("icon", "nope") != nil)
    #expect(try set("icon", "star").settings.icon == "star")
}

@Test func accountTakesIdOrName() throws {
    #expect(try set("account", "work").settings.accountID == "a1")
    #expect(try set("account", "a1").settings.accountID == "a1")
    #expect(refusal("account", "ghost") != nil)
}

@Test func envNameIsChecked() throws {
    #expect(refusal("env.9X", "1") != nil)
    #expect(try set("env.API_KEY", "s3cret").settings.env == ["API_KEY": "s3cret"])
}

@Test func listMasksEnvValues() throws {
    let s = state(ProjectSettings(env: ["API_KEY": "s3cret"]))
    let e = try ProjectConfigEditor.report(s, project: ref, all: false, key: nil).settings
        .first { $0.key == "env.API_KEY" }
    #expect(e?.value == .string("••••"))
    #expect(e?.effective == .string("••••"))
}

@Test func getPrintsOneEnvValue() throws {
    let s = state(ProjectSettings(env: ["API_KEY": "s3cret"]))
    #expect(try entry(s, "env.API_KEY").value == .string("s3cret"))
}

@Test func unsetEnvRemovesIt() throws {
    let s = state(ProjectSettings(env: ["API_KEY": "s3cret"]))
    let r = try ProjectConfigEditor.apply(ConfigCommand(action: .unset, key: "env.API_KEY", project: "web"),
                                          to: s, context: .test)
    #expect(r.settings.env == nil)
}

@Test func agentIdMustBeInTheCatalog() throws {
    #expect(refusal("agent.nope", "x") != nil)
    let agents = try set("agent.claude", "claude --resume").settings.agents
    #expect(agents == [ProjectAgent(id: "claude", command: "claude --resume")])
}

@Test func layoutIsAnAction() throws {
    let r = try set("layout", "capture")
    #expect(r.action == .captureLayout)
    #expect(r.settings == ProjectSettings())
    #expect(refusal("layout", "edit")?.contains("capture, clear") == true)
}

@Test func serverKeysNeedTheServer() {
    #expect(refusal("server-project", "true")
        == "server-project needs zetty-server on (and not Home or a scratch project)")
}

@Test func serverProjectIsAnAction() throws {
    let r = try set("server-project", "true", state(server: true))
    #expect(r.action == .serverProject(true))
    #expect(r.message == "switching web to Zetty's server")
}

@Test func appKeyWithProjectIsRefused() {
    #expect(refusal("zetty-server", "true") == "zetty-server is an app setting: drop --project")
}

@Test func projectKeyWithoutProjectIsRefused() {
    do {
        _ = try AppConfigEditor.apply(ConfigCommand(action: .set, key: "color", value: "sky"),
                                      to: AppConfig(), context: .test)
        Issue.record("color was taken as an app setting")
    } catch {
        #expect(error.message == "color is a project setting: add --project <name>")
    }
}

@Test func ambiguousNameListsIds() {
    let model = WorkspaceModel(homeRoot: "/Users/me")
    let a = model.addProject(name: "web", rootPath: "/Users/me/a")
    let b = model.addProject(name: "Web", rootPath: "/Users/me/b")
    guard case .failure(let refusal) = model.project(matching: "web") else {
        Issue.record("an ambiguous name picked a project"); return
    }
    #expect(refusal.message.contains(String(a.id.uuidString.lowercased().prefix(8))))
    #expect(refusal.message.contains(String(b.id.uuidString.lowercased().prefix(8))))
}

@Test func idPrefixPicksOne() throws {
    let model = WorkspaceModel(homeRoot: "/Users/me")
    _ = model.addProject(name: "web", rootPath: "/Users/me/a")
    let b = model.addProject(name: "web", rootPath: "/Users/me/b")
    let prefix = String(b.id.uuidString.lowercased().prefix(8))
    #expect(try model.project(matching: prefix).get() === b)
}

@Test func followSaysWhatItFollows() throws {
    var global = AppConfig()
    global.appearance = .light
    let s = state(ProjectSettings(appearanceOverride: "dark"), global: global)
    let r = try ProjectConfigEditor.apply(ConfigCommand(action: .set, key: "appearance", value: "follow", project: "web"),
                                          to: s, context: .test)
    #expect(r.message == "web: appearance follows the app's setting (light)")
}

@Test func followingAlreadyReadsPlainly() throws {
    let r = try ProjectConfigEditor.apply(ConfigCommand(action: .unset, key: "appearance", project: "web"),
                                          to: state(), context: .test)
    #expect(r.message == "web: appearance already follows the app's setting (system)")
}

// MARK: - Final review

@Test func aLineBreakInAProjectValueIsRefused() {
    #expect(refusal("name", "web\napi") == "name: a value is one line")
    #expect(refusal("env.TOKEN", "a\r\nb") == "env.TOKEN: a value is one line")
}

/// The switch is asynchronous: while it runs, `get` says so and another
/// `set` is refused rather than answered from the old value.
@Test func aRunningServerSwitchShowsAndRefuses() throws {
    var s = state(server: true)
    s.serverSwitching = true
    #expect(refusal("server-project", "false", s)
        == "web is switching to or from Zetty's server: wait for it (zetty config get --project web server-project)")
    let entry = try ProjectConfigEditor.report(s, project: .init(id: "a1b2c3d4", name: "web"),
                                               all: false, key: "server-project").settings.first
    #expect(entry?.value == .string("switching"))
}

/// Only a layout in the repo file can be cleared; the global default is
/// Settings' to change.
@Test func clearingALayoutThatIsNotThereSaysSo() throws {
    #expect(refusal("layout", "clear") == "web has no layout in .zetty/project.json to clear")
    var s = state()
    s.layout = "Repo file — 2 tabs"
    let r = try set("layout", "clear", s)
    #expect(r.action == .clearLayout)
    #expect(r.message == "web: layout cleared from .zetty/project.json")
}

/// An agent reading `--json` sees the palette `color` takes.
@Test func colorListsThePaletteItTakes() throws {
    let entry = try ProjectConfigEditor.report(state(), project: .init(id: "a1b2c3d4", name: "web"),
                                               all: false, key: "color", palette: ["sky", "rose"]).settings.first
    #expect(entry?.choices == ["sky", "rose"])
}
