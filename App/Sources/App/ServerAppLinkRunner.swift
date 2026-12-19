import Foundation
import ZettyCore
import ZettyServer

/// Keeps this app attached to its server's app link while `zetty-server` is
/// on (7k), so `zetty-rs view|focus|tiles|…` run here. Each call runs this
/// app's own executable as `zetty <verb> <argv…>` (`ServerAppCalls`), the
/// same code as today's command against this app's control socket. The link
/// has a thread of its own; calls run on a concurrent queue, so a slow verb
/// never holds up the next. Never touches the main thread.
final class ServerAppLinkRunner: @unchecked Sendable {
    private let lock = NSLock()
    /// Guarded: the socket attached to (nil: stopped), the live link, and a
    /// generation that tells a stale loop to end.
    private var socket: String?
    private var link: ServerAppLink?
    private var generation = 0
    private let calls = DispatchQueue(label: "co.webteractive.zetty.app-calls", attributes: .concurrent)
    /// How long to wait before attaching again (no server, another app).
    private static let retry: TimeInterval = 5
    /// Under the server's own wait for the app (60 s).
    private static let callLimit: TimeInterval = 55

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

    private func isCurrent(_ generation: Int) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return generation == self.generation
    }

    private func attachLoop(_ socket: String, _ generation: Int) {
        while isCurrent(generation) {
            guard let link = try? ServerAppLink(socket: socket) else {
                Thread.sleep(forTimeInterval: Self.retry)
                continue
            }
            lock.lock()
            guard generation == self.generation else {
                lock.unlock()
                link.close()
                return
            }
            self.link = link
            lock.unlock()
            ZettyLog.lifecycle.log("server: attached as the app")
            while let call = try? link.next() {
                calls.async { [self] in carry(call, on: link) }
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
        case let .run(arguments, cwd, surface, answerFirst):
            if answerFirst { link.reply(call.id, output: "", error: nil) }
            let result = Self.runCommand(arguments, cwd: cwd, surface: surface)
            guard !answerFirst else { return }
            if result.status == 0 {
                link.reply(call.id, output: result.out, error: nil)
            } else {
                link.reply(call.id, output: result.out,
                           error: ServerAppCalls.errorText(stderr: result.err)
                               ?? "\(arguments[0]) failed (exit \(result.status))")
            }
        }
    }

    /// Runs this app's executable as the `zetty` command.
    private static func runCommand(_ arguments: [String], cwd: String?,
                                   surface: String?) -> (status: Int32, out: String, err: String) {
        guard let executable = Bundle.main.executableURL else { return (1, "", "no executable") }
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        var isDirectory: ObjCBool = false
        if let cwd, FileManager.default.fileExists(atPath: cwd, isDirectory: &isDirectory), isDirectory.boolValue {
            process.currentDirectoryURL = URL(fileURLWithPath: cwd)
        } else {
            process.currentDirectoryURL = FileManager.default.homeDirectoryForCurrentUser
        }
        var env = ProcessInfo.processInfo.environment
        env["ZETTY_SURFACE"] = surface
        process.environment = env
        let out = Pipe(), err = Pipe()
        process.standardOutput = out
        process.standardError = err
        process.standardInput = FileHandle.nullDevice
        do { try process.run() } catch { return (1, "", "\(error)") }
        // Both pipes drain while it runs, so a chatty verb never blocks.
        var outData = Data(), errData = Data()
        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global().async { outData = out.fileHandleForReading.readDataToEndOfFile(); group.leave() }
        group.enter()
        DispatchQueue.global().async { errData = err.fileHandleForReading.readDataToEndOfFile(); group.leave() }
        if group.wait(timeout: .now() + callLimit) == .timedOut {
            process.terminate()
            group.wait()
        }
        process.waitUntilExit()
        return (process.terminationStatus, String(decoding: outData, as: UTF8.self),
                String(decoding: errData, as: UTF8.self))
    }
}
