import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// The physical form of a path: every symlink resolved, as getcwd(3) and the
/// kernel report it. `realpath(3)`, because Foundation's
/// `resolvingSymlinksInPath` strips a leading `/private` and so hands back
/// `/tmp` for `/private/tmp`, which is not what a process records.
public enum PhysicalPath {
    /// nil when `path` does not exist or cannot be resolved.
    public static func resolve(_ path: String) -> String? {
        guard let resolved = realpath(path, nil) else { return nil }
        defer { free(resolved) }
        return String(cString: resolved)
    }
}
