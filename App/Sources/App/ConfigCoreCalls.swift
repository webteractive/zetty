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

    /// A request that reads or writes files, waited for: off main only (the
    /// control socket's queue, launch's one read before the window).
    func configBlocking(_ request: ConfigRequest) throws -> ConfigReply {
        dispatchPrecondition(condition: .notOnQueue(.main))
        return try JSONDecoder().decode(ConfigReply.self, from: configCall(JSONEncoder().encode(request)))
    }
}
