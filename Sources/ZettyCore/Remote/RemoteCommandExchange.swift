import Foundation

/// How one `zetty remote run` command ended, from the asking Mac's side.
public enum RemoteCommandOutcome: Equatable, Sendable {
    /// The serving Mac ran it (or refused it itself) and answered.
    case answered(ControlResponse)
    /// Certainly not run: refused, or never sent.
    case notRun(String)
    /// Sent, but no answer came: it may have run there.
    case mayHaveRun(String)

    /// What this Mac's CLI is told. An error the other Mac's handler gave is
    /// marked with that Mac's name; a refusal or a transport failure already
    /// names it, so it isn't named twice.
    public func response(machineName: String) -> ControlResponse {
        switch self {
        case .answered(.error(let message)): return .error("\(machineName): \(message)")
        case .answered(let response): return response
        case .notRun(let message), .mayHaveRun(let message): return .error(message)
        }
    }
}

/// The asking Mac's half of a command connection, over a descriptor already
/// dialled to the serving Mac's node: read its hello, check it takes
/// commands, send our hello with `command` and then the request, and wait for
/// `controlResult`. Blocking, so it runs on the control socket's remote
/// queue, never main. The caller owns and closes `fd`.
public enum RemoteCommandExchange {
    /// How long the asking Mac waits for the answer once the command is sent.
    public static let answerTimeout: TimeInterval = 110

    /// The longest one command can take here: the dial, the server's hello,
    /// sending ours and the command, and the answer. The CLI waits longer
    /// (`ControlCLI.remoteRunTimeout`), so this side's answer always reaches it.
    public static func worstCase(dial: TimeInterval) -> TimeInterval {
        dial + RemoteProtocol.helloTimeout * 2 + answerTimeout
    }

    /// The server's side of the contract: after reading a command it sends
    /// `refused` only for a command it ran nothing of (it couldn't read it,
    /// or the policy refused it), and `controlResult` for anything it ran.
    public static func run(fd: Int32, hello: RemoteHello, request: ControlRequest, machineName name: String,
                           helloTimeout: TimeInterval = RemoteProtocol.helloTimeout,
                           answerTimeout: TimeInterval = RemoteCommandExchange.answerTimeout) -> RemoteCommandOutcome {
        var decoder = RemoteFrameDecoder()
        switch readMessage(fd, &decoder, until: Date().addingTimeInterval(helloTimeout)) {
        case .message(.refused(let reason)):
            return .notRun(reason)
        case .message(.hello(let theirs)):
            guard theirs.protocolVersion == RemoteProtocol.version else {
                return .notRun("\(name) needs an update to take commands from this Mac")
            }
            guard theirs.offers(RemoteFeature.remoteControl) else {
                return .notRun("\(name) runs Zetty \(theirs.zettyVersion), which can't take commands "
                               + "from other Macs; update it")
            }
        default:
            return .notRun("\(name) didn't answer")
        }

        guard let json = try? JSONEncoder().encode(request),
              let ours = try? RemoteFrame.encode(.hello(hello)),
              let command = try? RemoteFrame.encode(.command(String(decoding: json, as: UTF8.self))),
              ControlSocketIO.writeAll(Array(ours + command), to: fd, timeout: helloTimeout) else {
            return .notRun("couldn't send the command to \(name)")
        }

        let check = "(check with zetty remote run \(name) status)"
        switch readMessage(fd, &decoder, until: Date().addingTimeInterval(answerTimeout)) {
        case .message(.controlResult(let response)):
            return .answered(response)
        case .message(.refused(let reason)):
            return .notRun(reason)
        case .closed where request.isQuit:
            // A Mac told to quit closes the link as it goes, often before
            // its answer is written: the close is the quit working.
            return .answered(.ok)
        case .timedOut:
            return .mayHaveRun("no answer from \(name) in \(Int(answerTimeout)) s; the command may still have "
                               + "run there \(check)")
        case .closed, .message:
            return .mayHaveRun("the link to \(name) dropped after the command was sent; it may still have run "
                               + "there \(check)")
        }
    }

    private enum Read {
        case message(RemoteMessage)
        /// EOF, a bad frame or a read error.
        case closed
        case timedOut
    }

    private static func readMessage(_ fd: Int32, _ decoder: inout RemoteFrameDecoder,
                                    until deadline: Date) -> Read {
        do {
            if let buffered = try decoder.push(Data(), stopAfter: 1).first { return .message(buffered) }
        } catch {
            return .closed
        }
        var chunk = [UInt8](repeating: 0, count: 65_536)
        while true {
            let left = deadline.timeIntervalSinceNow
            guard left > 0 else { return .timedOut }
            var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
            let ready = poll(&pfd, 1, Int32(min(left * 1_000, Double(Int32.max)).rounded(.up)))
            if ready < 0 { if errno == EINTR { continue }; return .closed }
            if ready == 0 { continue }
            let count = read(fd, &chunk, chunk.count)
            if count < 0 { if errno == EINTR || errno == EAGAIN { continue }; return .closed }
            if count == 0 { return .closed }
            guard let messages = try? decoder.push(Data(chunk[0..<count]), stopAfter: 1) else { return .closed }
            if let message = messages.first { return .message(message) }
        }
    }
}

private extension ControlRequest {
    var isQuit: Bool {
        if case .quit = self { return true }
        return false
    }
}
