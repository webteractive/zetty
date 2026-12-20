import Foundation

/// What `~/.local/bin/zetty` points at: the app's own binary, or, while
/// `zetty-server` is on, the bundled `zetty-rs`, which hands every verb the
/// app serves to that binary and runs the server's own verbs and
/// `--server` calls itself (zetty-server.md).
public enum CLILinkTarget {
    public static func path(appExecutable: String, serverOn: Bool) -> String {
        guard serverOn else { return appExecutable }
        let contents = URL(fileURLWithPath: appExecutable).deletingLastPathComponent().deletingLastPathComponent()
        return contents.appendingPathComponent("Helpers/zetty-rs").path
    }

    /// Whether the link at `dest` should be pointed at this build's target:
    /// it is this build's (either form) but not the target for the setting,
    /// or it dangles at a Zetty app that is gone (moved or deleted; the user
    /// installed that link, and nothing else will mend it). Another tool's
    /// link, or a Zetty that is still there, is left alone.
    public static func shouldRepoint(dest: String, appExecutable: String, serverOn: Bool,
                                     destExists: Bool) -> Bool {
        let target = path(appExecutable: appExecutable, serverOn: serverOn)
        guard dest != target else { return false }
        if [appExecutable, path(appExecutable: appExecutable, serverOn: true)].contains(dest) { return true }
        let zettys = [".app/Contents/MacOS/zetty", ".app/Contents/Helpers/zetty-rs"]
        return !destExists && zettys.contains(where: dest.hasSuffix)
    }
}
