import Foundation

/// A project's key in the per-project settings and in tile slots. The config
/// core has the same rule (`canonical_key`); this copy serves the workspace
/// model's lookups until slice 3 moves them.
public enum CanonicalPath {
    /// The Home project's key: not a real path, so it never collides with a
    /// user-added `~` project.
    public static let homeKey = "@home"

    /// A rootPath as the key: tilde expanded, `.`/`..` and symlinks
    /// resolved, no trailing slash. The Home key passes through.
    public static func canonicalKey(_ rootPath: String) -> String {
        if rootPath == homeKey { return homeKey }
        var path = (rootPath as NSString).expandingTildeInPath
        path = (path as NSString).standardizingPath
        return URL(fileURLWithPath: path).standardizedFileURL.resolvingSymlinksInPath().path
    }
}
