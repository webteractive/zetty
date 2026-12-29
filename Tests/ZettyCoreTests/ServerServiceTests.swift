import Testing
@testable import ZettyCore

private let bundled = "/Applications/zetty.app/Contents/Helpers"

@Test func installWhenEnabledAndMissing() {
    #expect(ServerService.action(enabled: true, installedBin: nil, bundledBin: bundled) == .install)
}

@Test func reinstallWhenTheAppMoved() {
    #expect(ServerService.action(enabled: true, installedBin: "/Old/zetty.app/Contents/Helpers", bundledBin: bundled) == .install)
}

@Test func nothingWhenCurrent() {
    #expect(ServerService.action(enabled: true, installedBin: bundled, bundledBin: bundled) == .none)
}

@Test func uninstallWhenDisabled() {
    #expect(ServerService.action(enabled: false, installedBin: bundled, bundledBin: bundled) == .uninstall)
}

@Test func nothingWhenDisabledAndAbsent() {
    #expect(ServerService.action(enabled: false, installedBin: nil, bundledBin: bundled) == .none)
}

/// What `zettyd service install --bin-dir <Helpers>` writes (service.rs).
@Test func readsTheInstalledBin() {
    let plist = """
    <?xml version="1.0" encoding="UTF-8"?>
    <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
    <plist version="1.0">
    <dict>
      <key>Label</key>
      <string>co.webteractive.zetty.server</string>
      <key>ProgramArguments</key>
      <array>
        <string>/Applications/zetty.app/Contents/Helpers/zettyd</string>
        <string>serve</string>
        <string>--holder</string>
        <string>/Applications/zetty.app/Contents/Helpers/zetty-holder</string>
      </array>
    </dict>
    </plist>
    """
    #expect(ServerService.installedBin(plist: plist) == bundled)
    #expect(ServerService.installedBin(plist: "not a plist") == nil)
}

/// A unit `zettyd service install` wrote by hand (not from an app) is not
/// the app's to remove while the setting is off.
@Test func leavesAHandInstalledServerAlone() {
    #expect(ServerService.action(enabled: false, installedBin: "/Users/me/.local/bin", bundledBin: bundled) == .none)
    #expect(ServerService.action(enabled: false, installedBin: "/Old/zetty.app/Contents/Helpers", bundledBin: bundled) == .uninstall)
}

@Test func theRealHomeUsesTheRealLabel() {
    let id = ServerService.identity(home: "/Users/me", accountHome: "/Users/me", environment: [:])
    #expect(id.label == "co.webteractive.zetty.server")
    #expect(id.environment.isEmpty)
}

/// The isolated test app (CFFIXED_USER_HOME) must never replace the real
/// server: its own label, and server and state folders inside its home.
@Test func anotherHomeGetsItsOwnLabelAndFolders() {
    let id = ServerService.identity(home: "/tmp/zti", accountHome: "/Users/me", environment: [:])
    #expect(id.label != "co.webteractive.zetty.server")
    #expect(id.label.hasPrefix("co.webteractive.zetty.server."))
    #expect(id.environment["ZETTY_SERVER_DIR"]?.hasPrefix("/tmp/zti/") == true)
    #expect(id.environment["ZETTY_STATE_DIR"]?.hasPrefix("/tmp/zti/") == true)
    #expect(id.environment["ZETTY_SERVICE_LABEL"] == id.label)
    // launchd starts it with the account's HOME: the app files it reads
    // (handoffs, agent-accounts.json) are this copy's.
    #expect(id.environment["ZETTY_APP_HOME"] == "/tmp/zti")
    // Stable, so a relaunch finds what it installed.
    #expect(ServerService.identity(home: "/tmp/zti", accountHome: "/Users/me", environment: [:]).label == id.label)
    #expect(ServerService.identity(home: "/tmp/zti2", accountHome: "/Users/me", environment: [:]).label != id.label)
}

/// zettyd runs with the account's HOME: a moved home pins the config file
/// and support folder it reads, or it would read the real user's.
@Test func aMovedHomePinsItsConfigFile() {
    let id = ServerService.identity(home: "/tmp/zti", accountHome: "/Users/me", environment: [:])
    #expect(id.environment["ZETTY_CONFIG_FILE"] == "/tmp/zti/.config/zetty/config")
    #expect(id.environment["ZETTY_APP_SUPPORT_DIR"] == "/tmp/zti/Library/Application Support/zetty")
    let labelled = ServerService.identity(home: "/tmp/zti", accountHome: "/Users/me",
                                          environment: ["ZETTY_SERVICE_LABEL": "x.test"])
    #expect(labelled.environment["ZETTY_CONFIG_FILE"] == "/tmp/zti/.config/zetty/config")
    #expect(ServerService.identity(home: "/Users/me", accountHome: "/Users/me", environment: [:])
        .environment["ZETTY_CONFIG_FILE"] == nil)
}

@Test func anExplicitLabelWins() {
    let env = ["ZETTY_SERVICE_LABEL": "x.test", "ZETTY_SERVER_DIR": "/tmp/s"]
    let id = ServerService.identity(home: "/tmp/zti", accountHome: "/Users/me", environment: env)
    #expect(id.label == "x.test")
    #expect(id.environment["ZETTY_SERVER_DIR"] == "/tmp/s")
    #expect(id.environment["ZETTY_APP_HOME"] == "/tmp/zti")
}

@Test func anExplicitLabelUnderTheRealHomeReadsTheRealApp() {
    let env = ["ZETTY_SERVICE_LABEL": "x.test"]
    let id = ServerService.identity(home: "/Users/me", accountHome: "/Users/me", environment: env)
    #expect(id.environment["ZETTY_APP_HOME"] == nil)
}

private let installed = "installed at /Users/me/Library/LaunchAgents/x.plist, running"
private let build = "0.1.0 (aaaaaaa, 2026-12-19)"

@Test func anUnreachableServerIsLeftAlone() {
    #expect(ServerService.upkeep(status: installed, running: .unreachable, bundled: build) == .none)
}

@Test func aServerTooOldToSayIsRestarted() {
    #expect(ServerService.upkeep(status: installed, running: .tooOld, bundled: build) == .restart)
}

@Test func theSameBuildIsLeftAlone() {
    #expect(ServerService.upkeep(status: installed, running: .build(build), bundled: build) == .none)
    #expect(ServerService.upkeep(status: installed, running: .build("0.1.0 (bbbbbbb, 2026-12-19)"),
                                 bundled: build) == .restart)
    #expect(ServerService.upkeep(status: installed, running: .build(build), bundled: nil) == .none)
}

/// A plist left on disk with its job booted out: load it again.
@Test func anUnloadedServiceIsInstalledAgain() {
    let unloaded = "installed at /Users/me/Library/LaunchAgents/x.plist, not loaded"
    #expect(ServerService.upkeep(status: unloaded, running: .unreachable, bundled: build) == .install)
}

@Test func bundledVersionDropsTheName() {
    #expect(ServerService.bundledVersion(fromVersionOutput: "zettyd \(build)\n") == build)
    #expect(ServerService.bundledVersion(fromVersionOutput: "") == nil)
}

/// Only a server that does not know `GetVersion` is too old; any other
/// error it answers with (a newer server's, a holder's) leaves it alone,
/// or the server would restart at every launch.
@Test func onlyAnUnsupportedAnswerIsTooOld() {
    #expect(RunningServerVersion(errorCode: "unsupported") == .tooOld)
    #expect(RunningServerVersion(errorCode: "internal") == .failed)
    #expect(RunningServerVersion(errorCode: nil) == .failed)
    #expect(ServerService.upkeep(status: installed, running: .failed, bundled: build) == .none)
}

/// Only the service's own server is restarted: a newer or older build on
/// the socket while the LaunchAgent's job is not the one running (a zettyd
/// run by hand) would be kickstarted at every launch for nothing.
@Test func onlyARunningServiceIsRestarted() {
    let stopped = "installed at /Users/me/Library/LaunchAgents/x.plist, loaded, not running"
    #expect(ServerService.upkeep(status: stopped, running: .build("0.1.0 (bbbbbbb, 2026-12-19)"),
                                 bundled: build) == .none)
    #expect(ServerService.upkeep(status: stopped, running: .tooOld, bundled: build) == .none)
    #expect(ServerService.upkeep(status: "error: launchctl failed", running: .tooOld, bundled: build) == .none)
}

/// What this Mac serves its tailnet peers, as `zettyd serving` takes it:
/// written before the service starts, and both off before it is removed.
@Test func servingIsWrittenAsZettydTakesIt() {
    #expect(ServerService.servingArguments(server: true, app: false)
        == ["serving", "--server", "on", "--app", "off"])
    #expect(ServerService.servingArguments(server: false, app: true)
        == ["serving", "--server", "off", "--app", "on"])
}

/// The agents in the panes zettyd starts itself report back through
/// `zettyd setup` (hooks, Codex's notify, the mod): on while server panes
/// are, taken out once they are off; nothing at all for a Mac that never
/// ran the server.
@Test func setupFollowsServerPanes() {
    #expect(ServerService.setupArguments(serverPanes: true, serviceTouched: true) == ["setup"])
    #expect(ServerService.setupArguments(serverPanes: false, serviceTouched: true) == ["setup", "--off"])
    #expect(ServerService.setupArguments(serverPanes: false, serviceTouched: false) == nil)
}
