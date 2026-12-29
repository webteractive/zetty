import Foundation
import ZettyCore
import ZettyServer

// The config core's typed calls: ZettyCore's requests and replies over the
// agent core's JSON entry points.

extension AgentCore {
    /// A pure request's answer; allowed on main (it reads no file).
    func pure(_ request: ConfigRequest) throws -> ConfigReply {
        precondition(request.isPure, "\(request.type) reads files: ask it off main")
        return try JSONDecoder().decode(ConfigReply.self, from: configPure(JSONEncoder().encode(request)))
    }

    /// A request that reads or writes files, answered on a core thread.
    /// Never blocks, so main may ask it.
    func config(_ request: ConfigRequest, done: @escaping @Sendable (Result<ConfigReply, ServerError>) -> Void) {
        let data: Data
        do { data = try JSONEncoder().encode(request) } catch {
            done(.failure(ServerError(message: "the request could not be written")))
            return
        }
        configCallAsync(data) { result in
            done(result.flatMap { reply in
                Result { try JSONDecoder().decode(ConfigReply.self, from: reply) }
                    .mapError { _ in ServerError(message: "the config core's reply could not be read") }
            })
        }
    }

    /// A request that reads or writes files, waited for: off main only.
    func configBlocking(_ request: ConfigRequest) throws -> ConfigReply {
        dispatchPrecondition(condition: .notOnQueue(.main))
        return try JSONDecoder().decode(ConfigReply.self, from: configCall(JSONEncoder().encode(request)))
    }

    /// `configBlocking` from any thread: on main it asks from a background
    /// queue and waits. Only where main must have the answer before it goes
    /// on, as it once waited for the files itself: launch's one read before
    /// the window, and the socket's `zetty config`. The core never needs main
    /// to answer these (no window request), so the wait cannot deadlock.
    func configWaiting(_ request: ConfigRequest) throws -> ConfigReply {
        guard Thread.isMainThread else { return try configBlocking(request) }
        let done = DispatchSemaphore(value: 0)
        let answer = ConfigAnswer()
        DispatchQueue.global(qos: .userInitiated).async { [self] in
            answer.set(Result { try configBlocking(request) })
            done.signal()
        }
        done.wait()
        return try answer.get()
    }
}

/// One answer handed from the queue that asked to the thread waiting on it.
private final class ConfigAnswer: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<ConfigReply, Error> = .failure(ServerError(message: "the config core did not answer"))
    func set(_ r: Result<ConfigReply, Error>) { lock.lock(); result = r; lock.unlock() }
    func get() throws -> ConfigReply { lock.lock(); defer { lock.unlock() }; return try result.get() }
}
