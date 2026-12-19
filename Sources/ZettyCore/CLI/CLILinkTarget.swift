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
}
