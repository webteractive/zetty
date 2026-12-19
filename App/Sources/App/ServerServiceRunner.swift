import Foundation
import ZettyCore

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

    /// zettyd's launchd label: `ZETTY_SERVICE_LABEL` (the isolated test app
    /// sets its own), else the real one.
    static var label: String {
        let env = ProcessInfo.processInfo.environment["ZETTY_SERVICE_LABEL"] ?? ""
        return env.isEmpty ? "co.webteractive.zetty.server" : env
    }

    /// Where `zettyd service install` writes the LaunchAgent. `NSHomeDirectory()`
    /// honors `CFFIXED_USER_HOME`, and zettyd gets the same home.
    static var plistPath: String {
        NSHomeDirectory() + "/Library/LaunchAgents/\(label).plist"
    }

    /// Installs, removes or only reports, as `ServerService.action` says.
    func apply(enabled: Bool) {
        queue.async { [self] in
            let installed = (try? String(contentsOfFile: Self.plistPath, encoding: .utf8))
                .flatMap(ServerService.installedBin(plist:))
            let line: String?
            switch ServerService.action(enabled: enabled, installedBin: installed, bundledBin: Self.bundledBin) {
            case .none:
                line = enabled ? run(["service", "status"]) : nil
            case .install:
                let installedLine = run(["service", "install", "--bin-dir", Self.bundledBin])
                line = installedLine.hasPrefix("installed") ? run(["service", "status"]) : installedLine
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

    /// Runs the bundled zettyd and returns its output's first line, or why it
    /// failed (prefixed "error").
    private func run(_ args: [String]) -> String {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: Self.bundledBin + "/zettyd")
        process.arguments = args
        var env = ProcessInfo.processInfo.environment
        env["HOME"] = NSHomeDirectory()
        env["ZETTY_SERVICE_LABEL"] = Self.label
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
