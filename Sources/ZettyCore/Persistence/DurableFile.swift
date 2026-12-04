import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Writes that survive a power cut.
///
/// `Data.write(options: .atomic)` renames a temp file over the target but never
/// flushes it, so after a power cut the file can come back empty or old. Here
/// the temp file is flushed to the drive (`F_FULLFSYNC`, which on macOS goes
/// past the drive's own cache; `fsync` where that is refused) before the
/// rename, so the target is always either the old file or the whole new one.
/// Files are created owner-only (0600): snapshots hold terminal scrollback,
/// which can carry anything a pane printed.
public enum DurableFile {

    public struct WriteError: Error, CustomStringConvertible {
        public let step: String
        public let code: Int32
        public var description: String { "\(step) failed: \(String(cString: strerror(code)))" }
    }

    public static func write(_ data: Data, to url: URL) throws {
        let directory = url.deletingLastPathComponent()
        let temp = directory.appendingPathComponent(".\(url.lastPathComponent).\(UUID().uuidString).tmp")
        let fd = open(temp.path, O_WRONLY | O_CREAT | O_EXCL, 0o600)
        guard fd >= 0 else { throw WriteError(step: "open", code: errno) }
        var renamed = false
        defer {
            if !renamed { unlink(temp.path) }
        }
        do {
            try writeAll(data, to: fd)
            // Closed once, in the catch: a second close could hit a descriptor
            // another thread was handed in between.
            if !flush(fd) { throw WriteError(step: "fsync", code: errno) }
        } catch {
            close(fd)
            throw error
        }
        guard close(fd) == 0 else { throw WriteError(step: "close", code: errno) }
        guard rename(temp.path, url.path) == 0 else { throw WriteError(step: "rename", code: errno) }
        renamed = true
    }

    /// A temp file an interrupted `write` left behind (the power went off
    /// between creating it and the rename) is never renamed or reused. This
    /// removes those in `directory`: names `write` makes, `.<target>.<UUID>.tmp`,
    /// last modified over `minimumAge` ago, so a write still under way in
    /// another thread or process is left alone. Returns how many it removed.
    @discardableResult
    public static func removeOrphanedTemps(in directory: URL, minimumAge: TimeInterval = 60,
                                           now: Date = Date()) -> Int {
        let fm = FileManager.default
        guard let names = try? fm.contentsOfDirectory(atPath: directory.path) else { return 0 }
        var removed = 0
        for name in names where isTempName(name) {
            let url = directory.appendingPathComponent(name)
            guard let modified = (try? fm.attributesOfItem(atPath: url.path))?[.modificationDate] as? Date,
                  now.timeIntervalSince(modified) >= minimumAge else { continue }
            if (try? fm.removeItem(at: url)) != nil { removed += 1 }
        }
        return removed
    }

    /// `.<target>.<UUID>.tmp`, as `write` names its temp file.
    static func isTempName(_ name: String) -> Bool {
        guard name.hasPrefix("."), name.hasSuffix(".tmp") else { return false }
        let stem = name.dropFirst().dropLast(".tmp".count)
        guard let dot = stem.lastIndex(of: "."), dot > stem.startIndex else { return false }
        return UUID(uuidString: String(stem[stem.index(after: dot)...])) != nil
    }

    private static func writeAll(_ data: Data, to fd: Int32) throws {
        try data.withUnsafeBytes { (buffer: UnsafeRawBufferPointer) in
            guard var pointer = buffer.baseAddress else { return }
            var remaining = buffer.count
            while remaining > 0 {
                let written = Foundation.write(fd, pointer, remaining)
                if written < 0 {
                    if errno == EINTR { continue }
                    throw WriteError(step: "write", code: errno)
                }
                remaining -= written
                pointer = pointer.advanced(by: written)
            }
        }
    }

    private static func flush(_ fd: Int32) -> Bool {
        #if canImport(Darwin)
        if fcntl(fd, F_FULLFSYNC) != -1 { return true }
        #endif
        return fsync(fd) == 0
    }
}
