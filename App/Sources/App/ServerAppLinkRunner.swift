import Foundation
import ZettyCore
import ZettyServer

/// Keeps this app attached to its server's app link while `zetty-server` is
/// on (7k), so `zetty-rs view|focus|tiles|…` run here. Each call runs this
/// app's own executable as `zetty <verb> <argv…>` (`ServerAppCalls`), the
/// same code as today's command against this app's control socket. The link
/// has a thread of its own; calls run a few at a time on a queue of their
/// own (a burst waits its turn and holds no threads), so a slow verb never
/// holds up the link. Never touches the main thread.
final class ServerAppLinkRunner: @unchecked Sendable {
    private let lock = NSLock()
    /// Guarded: the socket attached to (nil: stopped), the live link, and a
    /// generation that tells a stale loop to end.
    private var socket: String?
    private var link: ServerAppLink?
    private var generation = 0
    private let calls: OperationQueue = {
        let queue = OperationQueue()
        queue.name = "co.webteractive.zetty.app-calls"
        queue.maxConcurrentOperationCount = 4
        return queue
    }()
    /// Other Macs callers, apart from the calls: a take is a quick local
    /// connect that must land inside zettyd's window, never behind app verbs
    /// that may run for most of a minute.
    private let callers = DispatchQueue(label: "co.webteractive.zetty.app-callers", qos: .userInitiated,
                                        attributes: .concurrent)
    /// This run's client token, claimed on every link it opens: the scratch
    /// panes zettyd makes for it (`ServerScratch.make`) end once the app has
    /// been gone `owners::GRACE` (it quit or crashed). A relaunch is a new
    /// client.
    let owner = UUID().uuidString.lowercased()
    /// How long to wait before attaching again (no server, another app).
    private static let retry: TimeInterval = 5
    /// Under the server's own wait for the app (60 s).
    private static let callLimit: TimeInterval = 55
    /// An Other Macs caller zettyd took on the machine's device, with the
    /// socket to take it from; on the callers queue (taking it blocks). Set
    /// before the first `apply`.
    var onIncoming: (@Sendable (ServerAppLink.Incoming, String) -> Void)?

    /// Attaches to `socket`, or with nil detaches. Calling it again with the
    /// same socket changes nothing.
    func apply(socket: String?) {
        lock.lock()
        guard socket != self.socket else { lock.unlock(); return }
        self.socket = socket
        generation += 1
        let current = generation
        let old = link
        link = nil
        lock.unlock()
        old?.interrupt()
        guard let socket else { return }
        let thread = Thread { [self] in attachLoop(socket, current) }
        thread.name = "zetty app link"
        thread.start()
    }

    /// Attached now, so `owner` is claimed: zettyd keeps what it owns.
    var isAttached: Bool {
        lock.lock(); defer { lock.unlock() }
        return link != nil
    }

    private func isCurrent(_ generation: Int) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return generation == self.generation
    }

    private func attachLoop(_ socket: String, _ generation: Int) {
        while isCurrent(generation) {
            guard let link = try? ServerAppLink(socket: socket, owner: owner) else {
                Thread.sleep(forTimeInterval: Self.retry)
                continue
            }
            lock.lock()
            guard generation == self.generation else {
                lock.unlock()
                link.interrupt()
                return
            }
            self.link = link
            lock.unlock()
            ZettyLog.lifecycle.log("server: attached as the app")
            while let event = try? link.next() {
                switch event {
                case .call(let call):
                    calls.addOperation { [self] in carry(call, on: link) }
                case .incoming(let incoming):
                    // Not taken (no handler): zettyd refuses it once its
                    // window passes.
                    guard let onIncoming else { break }
                    callers.async { onIncoming(incoming, socket) }
                }
            }
            lock.lock()
            if self.link === link { self.link = nil }
            lock.unlock()
            // The server restarted or updated: attach to the new one.
            Thread.sleep(forTimeInterval: 1)
        }
    }

    private func carry(_ call: ServerAppLink.Call, on link: ServerAppLink) {
        switch ServerAppCalls.plan(verb: call.verb, argv: call.argv, cwd: call.cwd, pane: call.pane,
                                   origin: call.origin) {
        case .refuse(let why):
            link.reply(call.id, output: "", error: why)
        case let .run(arguments, cwd):
            // Answered once it has run, `quit` included: a refusal reaches
            // the caller, and the server counts the app going as done.
            guard let executable = Bundle.main.executableURL else {
                link.reply(call.id, output: "", error: "no executable"); return
            }
            let result = CommandCapture.run(executable, arguments: arguments, cwd: Self.folder(cwd),
                                            limit: Self.callLimit)
            if result.status == 0 {
                link.reply(call.id, output: result.out, error: nil)
            } else {
                link.reply(call.id, output: result.out,
                           error: ServerAppCalls.errorText(stderr: result.err)
                               ?? "\(arguments[0]) failed (exit \(result.status))",
                           status: result.status)
            }
        }
    }

    /// The caller's folder when it is one, else the home folder.
    private static func folder(_ path: String?) -> URL {
        var isDirectory: ObjCBool = false
        if let path, FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory),
           isDirectory.boolValue {
            return URL(fileURLWithPath: path)
        }
        return FileManager.default.homeDirectoryForCurrentUser
    }
}
