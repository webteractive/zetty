import Foundation

/// Runs a command and captures what it prints, for at most `limit` seconds.
/// Its output is read as it comes (a chatty command never blocks on a full
/// pipe) without holding a thread per pipe, and the caller is let go at the
/// limit even if a child the command left behind keeps the output open.
public enum CommandCapture {
    public struct Result: Sendable {
        /// The exit status; -1 when it had not ended when the caller was let go.
        public let status: Int32
        public let out: String
        public let err: String
        /// Still running at the limit (it was then ended).
        public let timedOut: Bool
    }

    public static func run(_ executable: URL, arguments: [String], cwd: URL? = nil,
                           environment: [String: String]? = nil, input: FileHandle? = .nullDevice,
                           limit: TimeInterval, grace: TimeInterval = 2) -> Result {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        if let cwd { process.currentDirectoryURL = cwd }
        if let environment { process.environment = environment }
        process.standardInput = input
        let out = Pipe(), err = Pipe()
        process.standardOutput = out
        process.standardError = err

        let state = State()
        let finished = DispatchGroup()
        for (pipe, isOut) in [(out, true), (err, false)] {
            finished.enter()
            pipe.fileHandleForReading.readabilityHandler = { handle in
                let data = handle.availableData
                if data.isEmpty {
                    handle.readabilityHandler = nil
                    if state.markEnded(isOut) { finished.leave() }
                } else {
                    state.append(data, isOut)
                }
            }
        }
        finished.enter()
        process.terminationHandler = { ended in
            state.setStatus(ended.terminationStatus)
            finished.leave()
        }
        do {
            try process.run()
        } catch {
            for pipe in [out, err] { pipe.fileHandleForReading.readabilityHandler = nil }
            return Result(status: -1, out: "", err: "\(error)", timedOut: false)
        }

        var timedOut = false
        if finished.wait(timeout: .now() + limit) == .timedOut {
            timedOut = process.isRunning
            if timedOut { process.terminate() }
            if finished.wait(timeout: .now() + grace) == .timedOut, process.isRunning {
                kill(process.processIdentifier, SIGKILL)
            }
        }
        for pipe in [out, err] { pipe.fileHandleForReading.readabilityHandler = nil }
        return state.result(timedOut: timedOut)
    }

    /// What the handlers collect, from whichever thread they run on.
    private final class State: @unchecked Sendable {
        private let lock = NSLock()
        private var out = Data(), err = Data()
        private var outEnded = false, errEnded = false
        private var status: Int32 = -1

        func append(_ data: Data, _ isOut: Bool) {
            lock.lock(); defer { lock.unlock() }
            if isOut { out.append(data) } else { err.append(data) }
        }

        /// True the first time a pipe's end is seen.
        func markEnded(_ isOut: Bool) -> Bool {
            lock.lock(); defer { lock.unlock() }
            if isOut { defer { outEnded = true }; return !outEnded }
            defer { errEnded = true }
            return !errEnded
        }

        func setStatus(_ value: Int32) {
            lock.lock(); defer { lock.unlock() }
            status = value
        }

        func result(timedOut: Bool) -> Result {
            lock.lock(); defer { lock.unlock() }
            return Result(status: status, out: String(decoding: out, as: UTF8.self),
                          err: String(decoding: err, as: UTF8.self), timedOut: timedOut)
        }
    }
}
