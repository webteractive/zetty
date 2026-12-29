import Darwin
import Foundation
import ZettyServer

/// Answers the agent core (`AgentCore`) about the app's zmx panes: the
/// process table, a session's shell, its screen, typing into it, and
/// SIGTERM to an agent. Each call blocks for at most `timeout`: it runs on
/// the core's threads, never the main one.
struct ZmxPaneHost {
    var zmxPath: String? = ZmxRunner.locate()
    var timeout: TimeInterval = 2
    /// The most of a screen the core reads (its `compact::SCREEN_READ`).
    static let screenTail = 64 * 1024

    func answer(_ request: HostRequest) -> HostReply {
        switch request {
        case .processTable:
            // An empty table reads as "cannot be read", never as a shell.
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
        }
    }
}
