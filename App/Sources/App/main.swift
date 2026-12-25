import AppKit
import ZettyGhostty
import ZettyTailnet

// CLI mode: the app binary doubles as the `Zetty` CLI when invoked with a
// recognized command (Settings installs a symlink into ~/.local/bin).
let cliArguments = Array(CommandLine.arguments.dropFirst())
// The CLI answers "which build is this?" from the bundle it is running out of.
//
// `Bundle.main` is resolved from the INVOKED path, which in CLI mode is the
// ~/.local/bin/zetty symlink — a plain directory with no Info.plist, so every
// key reads nil and the version would report "dev" for the normal way the CLI
// is used. Resolving the executable's symlinks first lands on the real binary
// inside the bundle; walking up from Contents/MacOS/zetty gives the .app.
ControlCLI.versionInfo = {
    let bundle: Bundle
    if Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") != nil {
        bundle = Bundle.main
    } else if let executable = Bundle.main.executableURL?.resolvingSymlinksInPath(),
              let resolved = Bundle(url: executable
                  .deletingLastPathComponent()      // MacOS
                  .deletingLastPathComponent()      // Contents
                  .deletingLastPathComponent()) {   // zetty.app
        bundle = resolved
    } else {
        bundle = Bundle.main
    }
    return (
        version: bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "dev",
        commit: bundle.object(forInfoDictionaryKey: "ZettyBuildCommit") as? String
    )
}()
// `zetty zmx …` runs the zmx inside this bundle, or the one a named session's
// daemon runs (ZmxBinaries).
ControlCLI.zmxResolver = { arguments in
    ZmxBinaries.resolveForCLI(arguments: arguments,
                              executable: Bundle.main.executableURL ?? URL(fileURLWithPath: CommandLine.arguments[0]))
}
if ControlCLI.recognizes(cliArguments) {
    exit(ControlCLI.run(cliArguments))
}
// An UNRECOGNIZED command (typo, or something like `zetty open`) is still a CLI
// attempt — report it and exit. Never fall through to a GUI launch: running the
// binary directly bypasses the single-instance guard and its socket setup would
// `unlink` the live instance's control socket, spawning a rogue window and
// breaking the CLI. (This is what happened when a session ran `zetty open`.)
if !cliArguments.isEmpty {
    exit(ControlCLI.run(cliArguments))   // hits the unknown-command path → usage, exit 1
}
// Bare `zetty` from a terminal is a help request, not a GUI launch. Only a
// no-argument launch with no controlling terminal (Finder / `open` /
// LaunchServices) proceeds to the GUI below.
if isatty(STDIN_FILENO) != 0 {
    print(ControlCLI.usage)
    exit(0)
}

// GUI from here on. A relaunch from inside a pane (`open -a` passes the shell's
// env) must not put every Default-login pane on that pane's account.
LaunchEnvironment.clearInherited()

// The embedded Tailscale node's tuning, set now whether or not Other
// Macs is on: every process-environment change has to happen before the first
// pane. libghostty copied environ once in ghostty_init until libghostty-spm
// 2.2.2026122402, and still reads it while building a pane on main
// (zt_prepare_env in Bridge/tailnet/bridge.go). It leaves
// the process's environment as it was, so panes never inherit the tuning.
zt_prepare_env()

// GHOSTTY_RESOURCES_DIR is NOT set here: libghostty-spm overwrites it with
// its own bundle just before `ghostty_init`, so the shell-integration scripts
// panes run are the ones the build copies into that bundle (Project.swift,
// "Use Ghostty's shell integration").
if let ghosttyResources = Bundle.main.resourceURL?
    .appendingPathComponent("ghostty", isDirectory: true).path {
    // Ghostty sets TERM=xterm-ghostty but the embedded lib doesn't install that
    // terminfo, so shells can't resolve it (breaking keys like backspace). Point
    // them at our bundled copy; a trailing empty entry keeps the system default
    // (so xterm-256color etc. still resolve).
    let terminfo = ghosttyResources + "/terminfo"
    let existing = ProcessInfo.processInfo.environment["TERMINFO_DIRS"]
    setenv("TERMINFO_DIRS", existing.map { "\(terminfo):\($0)" } ?? "\(terminfo):", 1)
}
PaneCwdStore.ensureDirectory()

// Programmatic AppKit entry point. We deliberately avoid `@main` /
// NSApplicationMain (see AppDelegate) because Tuist's default Info.plist
// declares NSMainStoryboardFile = "Main"; NSApplicationMain would try to load
// that nonexistent storyboard and crash. Bootstrapping NSApplication directly
// bypasses the storyboard lookup entirely — our AppDelegate builds the window.
let application = NSApplication.shared
let delegate = AppDelegate()
application.delegate = delegate
application.setActivationPolicy(.regular)
application.run()
