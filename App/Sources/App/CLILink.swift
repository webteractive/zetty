import AppKit
import ZettyCore

/// State of the `zetty` CLI symlink relative to *this* app build.
enum CLIStatus {
    case current        // ~/.local/bin/zetty → this build's binary
    case outdated       // symlink exists but points at a different/old build
    case notInstalled   // no symlink

    var needsInstall: Bool { self != .current }
}

/// The `zetty` CLI is this app's binary reached through a symlink at
/// `~/.local/bin/zetty`, or, while `zetty-server` is on, the bundled
/// `zetty-rs` (`CLILinkTarget`), which hands the app's verbs to it. "Up to
/// date" means the symlink points at the running build's target; an
/// old/moved build or a missing link is what leaves users on a stale CLI.
/// Shared by Settings and the status bar. Main-actor bound (the setting is
/// applied there); only `url` may be read from anywhere.
@MainActor
enum CLILink {
    nonisolated static var url: URL {
        URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".local/bin/zetty")
    }

    /// The config's `zetty-server`, set where the config is applied.
    static var serverOn = false

    private static var target: String? {
        Bundle.main.executablePath.map { CLILinkTarget.path(appExecutable: $0, serverOn: serverOn) }
    }

    static func status() -> CLIStatus {
        let dest = try? FileManager.default.destinationOfSymbolicLink(atPath: url.path)
        if let dest, dest == target { return .current }
        // A symlink that exists (even dangling) but doesn't point here is stale.
        if (try? url.checkResourceIsReachable()) == true
            || FileManager.default.fileExists(atPath: url.path)
            || dest != nil {
            return .outdated
        }
        return .notInstalled
    }

    /// (Re)points the symlink at this build's binary. Returns success.
    @discardableResult
    static func install() -> Bool {
        guard let executable = target else { return false }
        let fm = FileManager.default
        try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? fm.removeItem(at: url)
        do {
            try fm.createSymbolicLink(atPath: url.path, withDestinationPath: executable)
            return true
        } catch {
            return false
        }
    }

    /// Repoints a link that is this build's, in either form, at the target
    /// for the current setting, and one left dangling by a Zetty that moved
    /// or was deleted (`CLILinkTarget.shouldRepoint`); a missing or foreign
    /// link is left alone.
    static func follow() {
        guard let app = Bundle.main.executablePath,
              let dest = try? FileManager.default.destinationOfSymbolicLink(atPath: url.path),
              CLILinkTarget.shouldRepoint(dest: dest, appExecutable: app, serverOn: serverOn,
                                          destExists: FileManager.default.fileExists(atPath: dest))
        else { return }
        install()
    }
}
