import Darwin
import Foundation
import ZettyServer

/// Answers the agent core (`AgentCore`) about the app's zmx panes: the
/// process table, a session's shell, its screen, typing into it, and
/// SIGTERM to an agent. Each call blocks for at most `timeout`: it runs on
/// the core's threads, never the main one. The config core's window
/// requests go to `window`.
struct ZmxPaneHost {
    var zmxPath: String? = ZmxRunner.locate()
    var window: WindowHost?
    var timeout: TimeInterval = 2
    /// The most of a screen the core reads (its `compact::SCREEN_READ`).
    static let screenTail = 64 * 1024

    /// How long a shared table stands for a fresh read.
    static let sharedFor: TimeInterval = 1.5
    private static let sharedLock = NSLock()
    nonisolated(unsafe) private static var sharedTable: (ps: String, at: TimeInterval)?

    /// A process table just read (by the probe or the CLI's busy check),
    /// for the core's questions about the same moment.
    static func share(ps: String, at: TimeInterval = Date().timeIntervalSince1970) {
        sharedLock.lock(); defer { sharedLock.unlock() }
        sharedTable = (ps, at)
    }

    private static func shared() -> String? {
        sharedLock.lock(); defer { sharedLock.unlock() }
        guard let t = sharedTable, Date().timeIntervalSince1970 - t.at < sharedFor else { return nil }
        return t.ps
    }

    func answer(_ request: HostRequest) -> HostReply {
        switch request {
        case .processTable:
            // A table the probe or the CLI just read is used again rather
            // than a second ps; an empty one reads as "cannot be read".
            if let shared = Self.shared() { return .ps(output: shared) }
            return .ps(output: ZmxRunner.psSnapshot(timeout: timeout) ?? "")
        case .sessionPid(let session):
            guard let zmxPath else { return .pid(nil) }
            return .pid(ZmxRunner.sessionPIDs(zmxPath: zmxPath, timeout: timeout)[session])
        case .screen(let session):
            guard let zmxPath,
                  let data = ZmxRunner.historyVT(session: session, zmxPath: zmxPath, timeout: timeout)
            else { return .screen(vt: nil) }
            return .screen(vt: String(decoding: data.suffix(Self.screenTail), as: UTF8.self))
        case .send(let session, let text):
            guard let zmxPath else { return .sent(ok: false) }
            return .sent(ok: ZmxRunner.send(session: session, text: text, zmxPath: zmxPath, timeout: timeout))
        case .kill(let pid):
            return .killed(ok: pid > 1 && Darwin.kill(pid, SIGTERM) == 0)
        case .window(let ask, let request):
            return window?.answer(request, ask: ask) ?? .notShown
        }
    }
}
