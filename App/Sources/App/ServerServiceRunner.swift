import Foundation
import ZettyCore
import ZettyServer

/// Keeps the bundled server's LaunchAgent in step with `zetty-server`
/// (zetty-server.md): runs `Contents/Helpers/zettyd service …` off the main
/// thread. With the setting off and nothing installed it runs nothing at all,
/// so today's Zetty is unchanged until the setting is turned on.
final class ServerServiceRunner: @unchecked Sendable {
    private let queue = DispatchQueue(label: "co.webteractive.zetty.server-service")
    /// The last status line, on the main thread.
    private(set) var status = ""
    /// Called on the main thread with each new status line.
    var onStatus: ((String) -> Void)?

    /// The helpers inside the running app.
    static var bundledBin: String {
        Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers").path
    }

    /// Which server this copy installs: the real one, or under another home
    /// (the isolated test app) a label and folders of its own
    /// (`ServerService.identity`).
    /// The server's directory when it is not zettyd's default: the
    /// service's own (a moved home) or this process's `ZETTY_SERVER_DIR`.
    static var serverDir: String? {
        identity.environment["ZETTY_SERVER_DIR"] ?? ProcessInfo.processInfo.environment["ZETTY_SERVER_DIR"]
    }

    static let identity: ServerServiceIdentity = {
        let accountHome = getpwuid(getuid()).flatMap { $0.pointee.pw_dir.map { String(cString: $0) } }
            ?? NSHomeDirectory()
        return ServerService.identity(
            home: NSHomeDirectory(), accountHome: accountHome,
            environment: ProcessInfo.processInfo.environment)
    }()

    static var label: String { identity.label }

    /// Where `zettyd service install` writes the LaunchAgent. `NSHomeDirectory()`
    /// honors `CFFIXED_USER_HOME`, and zettyd gets the same home.
    static var plistPath: String {
        NSHomeDirectory() + "/Library/LaunchAgents/\(label).plist"
    }

    /// Installs, removes or only reports, as `ServerService.action` says;
    /// with the app's own LaunchAgent in place, also restarts a server left
    /// running from before an update, or loads one that is not loaded
    /// (`ServerService.upkeep`). `socket` is the server's, read only then.
    ///
    /// What the Mac serves its peers (`serving`) is written first, so a
    /// server this installs or restarts never starts on a default nobody
    /// chose; with the service going away, both are written off first.
    func apply(enabled: Bool, socket: String, serving: (server: Bool, app: Bool)) {
        let serverPanes = enabled && serving.server
        queue.async { [self] in
            let installed = (try? String(contentsOfFile: Self.plistPath, encoding: .utf8))
                .flatMap(ServerService.installedBin(plist:))
            let action = ServerService.action(enabled: enabled, installedBin: installed, bundledBin: Self.bundledBin)
            // Nothing installed and nothing wanted: zettyd's state stays
            // untouched (never created for someone who never used it).
            if enabled || action == .uninstall {
                let written = enabled ? serving : (server: false, app: false)
                let wrote = run(ServerService.servingArguments(server: written.server, app: written.app))
                if wrote.hasPrefix("error") {
                    ZettyLog.remote.error("server: what this Mac serves wasn't written: \(wrote)")
                }
            }
            // Before a start, so the panes a starting zettyd rebuilds get it.
            if let args = ServerService.setupArguments(serverPanes: serverPanes,
                                                       serviceTouched: enabled || action == .uninstall) {
                let line = run(args)
                if line.hasPrefix("error") {
                    ZettyLog.remote.error("server: \(args.joined(separator: " ")) failed: \(line)")
                }
            }
            let line: String?
            switch action {
            case .none:
                line = enabled ? upkeep(socket: socket) : nil
            case .install:
                line = install()
            case .restart:
                line = restart()
            case .uninstall:
                let removed = run(["service", "uninstall"])
                line = removed.hasPrefix("error") ? removed : "Off"
            }
            guard let line else { return }
            DispatchQueue.main.async { [self] in
                status = line
                onStatus?(line)
            }
        }
    }

    private func install() -> String {
        let installedLine = run(["service", "install", "--bin-dir", Self.bundledBin])
        return installedLine.hasPrefix("installed") ? run(["service", "status"]) : installedLine
    }

    private func restart() -> String {
        let restarted = run(["service", "restart"])
        return restarted.hasPrefix("error") ? restarted : run(["service", "status"])
    }

    /// The LaunchAgent runs this app's helpers: compares the running
    /// server's build with the bundled one, and acts on the difference.
    private func upkeep(socket: String) -> String {
        let status = run(["service", "status"])
        let running: RunningServerVersion
        do {
            running = .build(try ServerInfo.version(socket: socket, timeout: 2))
        } catch is ServerUnreachable {
            running = .unreachable
        } catch is ServerVersionMismatch {
            // Its protocol is not the bundled one's: an update dropped it.
            running = .tooOld
        } catch let error as ServerError {
            running = RunningServerVersion(errorCode: error.code)
        } catch {
            running = .failed
        }
        let bundled = ServerService.bundledVersion(fromVersionOutput: run(["--version"]))
        switch ServerService.upkeep(status: status, running: running, bundled: bundled) {
        case .install: return install()
        case .restart: return restart()
        case .none: return status
        }
    }

    /// Runs the bundled zettyd and returns its output's first line, or why it
    /// failed (prefixed "error").
    private func run(_ args: [String]) -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Self.bundledBin + "/zettyd")
        process.arguments = args
        var env = ProcessInfo.processInfo.environment
        env["HOME"] = NSHomeDirectory()
        env.merge(Self.identity.environment) { _, ours in ours }
        process.environment = env
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe
        do {
            try process.run()
        } catch {
            return "error: cannot run zettyd: \(error.localizedDescription)"
        }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        let text = String(decoding: data, as: UTF8.self)
            .split(separator: "\n").first.map(String.init) ?? ""
        if process.terminationStatus != 0 {
            return text.hasPrefix("error") ? text : "error: \(text.isEmpty ? "zettyd \(args.joined(separator: " ")) failed" : text)"
        }
        return text
    }
}
