import Foundation
internal import ZettyClientC

// The config core (zetty-config), linked in the same library as the agent
// core and asked through the same handle. Requests and replies are JSON
// here: their types live with the app's config (ZettyCore's ConfigBridge),
// which this framework does not import.

/// The `type` member of a JSON object, if it has one.
func jsonType(_ data: Data) -> String? {
    ((try? JSONSerialization.jsonObject(with: data)) as? [String: Any])?["type"] as? String
}

/// One `configCallAsync` answer's callback, released once it has run.
private final class RawReplySink {
    let done: @Sendable (Result<Data, ServerError>) -> Void
    init(_ done: @escaping @Sendable (Result<Data, ServerError>) -> Void) { self.done = done }
}

private let deliverRawReply: zcore_on_reply = { ctx, reply, error in
    guard let ctx else { return }
    let sink = Unmanaged<RawReplySink>.fromOpaque(ctx).takeRetainedValue()
    if let reply {
        sink.done(.success(Data(String(cString: reply).utf8)))
    } else {
        sink.done(.failure(ServerError(message: error.map { String(cString: $0) } ?? "the config core did not answer")))
    }
}

extension AgentCore {
    /// The config requests that compute and touch no file (the core's
    /// `is_pure`): the only ones the main thread may ask.
    public static let pureConfigTypes: Set<String> = [
        "describe", "report_config", "resolve_project", "report_project", "plan_project_edit",
        "home_path_value", "capture_layout", "sanitize_env", "ghostty_lines",
    ]

    /// The event types the config core sends.
    public static let configEventTypes: Set<String> = ["config_changed"]

    /// A pure config request's answer, from any thread, main included: it
    /// reads no file and never asks the app.
    public func configPure(_ request: Data) throws -> Data {
        guard let type = jsonType(request), Self.pureConfigTypes.contains(type) else {
            throw ServerError(message: "only a pure config request may be asked this way")
        }
        return try rawCall(request)
    }

    /// A config request that reads or writes the user's files. Blocks: never
    /// on the main thread, where it throws rather than ask.
    public func configCall(_ request: Data) throws -> Data {
        guard !Thread.isMainThread else {
            throw ServerError(message: "the config core's files are never read on the main thread")
        }
        return try rawCall(request)
    }

    /// A config request's answer on a core thread, before `close()` returns.
    /// Never blocks, so any thread may ask.
    public func configCallAsync(_ request: Data, done: @escaping @Sendable (Result<Data, ServerError>) -> Void) {
        guard let core = enter() else {
            done(.failure(ServerError(message: "the agent core is closed")))
            return
        }
        defer { leave() }
        let reply = Unmanaged.passRetained(RawReplySink(done))
        if !zcore_call_async(core, String(decoding: request, as: UTF8.self), deliverRawReply, reply.toOpaque()) {
            reply.release()
            done(.failure(ServerError(message: "the config core could not take the request")))
        }
    }

    private func rawCall(_ request: Data) throws -> Data {
        guard let core = enter() else { throw ServerError(message: "the agent core is closed") }
        defer { leave() }
        var error: UnsafeMutablePointer<CChar>?
        guard let reply = takeString(zcore_call(core, String(decoding: request, as: UTF8.self), &error)) else {
            throw failure(error, "the config core did not answer")
        }
        return Data(reply.utf8)
    }
}
