import Foundation
import Testing
@testable import ZettyCore

/// The asking Mac's side of one `remote run` command, against a fake serving
/// Mac on the other end of a socketpair. What matters most is the wording of
/// the outcome: "did not run" only when that is certain.

private let mine = RemoteHello(machine: "laptop", zettyVersion: "0.1.65", protocolVersion: RemoteProtocol.version,
                               features: RemoteFeature.all, command: true)
private let request = ControlRequest.close(target: .pane("ab12cd34"), wholeTab: false, force: true)

/// What the fake server saw.
private final class Seen: @unchecked Sendable {
    private let lock = NSLock()
    private var _messages: [RemoteMessage] = []
    var messages: [RemoteMessage] { lock.withLock { _messages } }
    func add(_ m: RemoteMessage) { lock.withLock { _messages.append(m) } }
}

private func write(_ message: RemoteMessage, to fd: Int32) {
    let frame = try! RemoteFrame.encode(message)
    _ = ControlSocketIO.writeAll(Array(frame), to: fd, timeout: 2)
}

/// Reads up to `count` messages (or until EOF / 2 s).
private func read(_ count: Int, from fd: Int32, into seen: Seen) {
    var decoder = RemoteFrameDecoder()
    var got = 0
    var chunk = [UInt8](repeating: 0, count: 4096)
    let deadline = Date().addingTimeInterval(2)
    while got < count, Date() < deadline {
        var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
        guard poll(&pfd, 1, 100) > 0 else { continue }
        let n = Darwin.read(fd, &chunk, chunk.count)
        guard n > 0 else { return }
        for message in (try? decoder.push(Data(chunk[0..<n]))) ?? [] { seen.add(message); got += 1 }
    }
}

/// Runs `server` on its own thread against one end, and the exchange on the other.
private func exchange(_ asked: ControlRequest = request, answerTimeout: TimeInterval = 110,
                      server: @escaping @Sendable (Int32, Seen) -> Void) -> (RemoteCommandOutcome, Seen) {
    var fds: [Int32] = [0, 0]
    precondition(socketpair(AF_UNIX, SOCK_STREAM, 0, &fds) == 0)
    RemoteProtocol.configureLink(fds[0]); RemoteProtocol.configureLink(fds[1])
    let seen = Seen()
    let done = DispatchSemaphore(value: 0)
    let serverFD = fds[1]
    Thread { server(serverFD, seen); done.signal() }.start()
    let outcome = RemoteCommandExchange.run(fd: fds[0], hello: mine, request: asked, machineName: "mini",
                                            helloTimeout: 2, answerTimeout: answerTimeout)
    close(fds[0])
    _ = done.wait(timeout: .now() + 5)
    close(serverFD)
    return (outcome, seen)
}

private func serverHello(features: [String] = RemoteFeature.all, version: Int = RemoteProtocol.version,
                         zetty: String = "0.1.65") -> RemoteMessage {
    .hello(RemoteHello(machine: "mini", zettyVersion: zetty, protocolVersion: version, features: features))
}

@Test func answeredByAServerThatOffersIt() throws {
    let (outcome, seen) = exchange { fd, seen in
        write(serverHello(), to: fd)
        read(2, from: fd, into: seen)
        write(.controlResult(.pane("ab12cd34")), to: fd)
    }
    #expect(outcome == .answered(.pane("ab12cd34")))
    guard seen.messages.count == 2, case .hello(let theirs) = seen.messages[0],
          case .command(let json) = seen.messages[1] else {
        Issue.record("server saw \(seen.messages)"); return
    }
    #expect(theirs.command == true)
    #expect(try ControlWire.decodeRequest(json) == request)
}

@Test func olderServerIsNotSentTheCommand() {
    let (outcome, seen) = exchange { fd, seen in
        write(serverHello(features: [RemoteFeature.attachMarker], zetty: "0.1.64"), to: fd)
        read(1, from: fd, into: seen)
    }
    #expect(outcome == .notRun("mini runs Zetty 0.1.64, which can't take commands from other Macs; update it"))
    #expect(seen.messages.isEmpty)
}

@Test func otherProtocolNeedsUpdate() {
    let (outcome, _) = exchange { fd, _ in write(serverHello(version: RemoteProtocol.version - 1), to: fd) }
    #expect(outcome == .notRun("mini needs an update to take commands from this Mac"))
}

@Test func aNewerProtocolThereMeansThisMacNeedsTheUpdate() {
    let (outcome, _) = exchange { fd, _ in write(serverHello(version: RemoteProtocol.version + 1), to: fd) }
    #expect(outcome == .notRun("this Mac needs an update to send commands to mini"))
}

@Test func refusedBeforeHelloIsNotRun() {
    let (outcome, _) = exchange { fd, _ in write(.refused("WebteractiveGlen isn't a Zetty"), to: fd) }
    #expect(outcome == .notRun("WebteractiveGlen isn't a Zetty"))
}

@Test func refusedAfterTheCommandIsNotRun() {
    let (outcome, _) = exchange { fd, seen in
        write(serverHello(), to: fd)
        read(2, from: fd, into: seen)
        write(.refused("mini is shutting down"), to: fd)
    }
    #expect(outcome == .notRun("mini is shutting down"))
}

@Test func silentServerDidNotAnswer() {
    let (outcome, _) = exchange { _, _ in Thread.sleep(forTimeInterval: 2.5) }
    #expect(outcome == .notRun("mini didn't answer"))
}

@Test func droppedAfterSendingMayHaveRun() {
    let (outcome, _) = exchange { fd, seen in
        write(serverHello(), to: fd)
        read(2, from: fd, into: seen)
        shutdown(fd, SHUT_RDWR)
    }
    guard case .mayHaveRun(let message) = outcome else { Issue.record("\(outcome)"); return }
    #expect(message == "the link to mini dropped after the command was sent; it may still have run there "
            + "(check with zetty remote run mini status)")
}

@Test func lateAnswerMayHaveRun() {
    let (outcome, _) = exchange(answerTimeout: 0.3) { fd, seen in
        write(serverHello(), to: fd)
        read(2, from: fd, into: seen)
        Thread.sleep(forTimeInterval: 1)
    }
    guard case .mayHaveRun(let message) = outcome else { Issue.record("\(outcome)"); return }
    #expect(message == "no answer from mini in 0 s; the command may still have run there "
            + "(check with zetty remote run mini status)")
}

/// A serving Mac answers a quit before it goes (the answer is queued before
/// it stops serving), so a link that drops instead is not the quit working:
/// Serve may have been switched off, or the Mac gone, before the quit ran.
@Test func aQuitWhoseLinkDropsMayNotHaveRun() {
    let (outcome, _) = exchange(.quit(killSessions: false, simulateRestart: false, force: true)) { fd, seen in
        write(serverHello(), to: fd)
        read(2, from: fd, into: seen)
        shutdown(fd, SHUT_RDWR)
    }
    guard case .mayHaveRun(let message) = outcome else { Issue.record("\(outcome)"); return }
    #expect(message == "the link to mini dropped after the command was sent; it may still have run there "
            + "(check with zetty remote run mini status)")
}

@Test func aQuitThatIsAnsweredSucceeded() {
    let (outcome, _) = exchange(.quit(killSessions: false, simulateRestart: false, force: true)) { fd, seen in
        write(serverHello(), to: fd)
        read(2, from: fd, into: seen)
        write(.controlResult(.ok), to: fd)
    }
    #expect(outcome == .answered(.ok))
}

@Test func aQuitWithNoAnswerInTimeMayHaveRun() {
    let (outcome, _) = exchange(.quit(killSessions: false, simulateRestart: false, force: true),
                                answerTimeout: 0.3) { fd, seen in
        write(serverHello(), to: fd)
        read(2, from: fd, into: seen)
        Thread.sleep(forTimeInterval: 1)
    }
    guard case .mayHaveRun = outcome else { Issue.record("\(outcome)"); return }
}

// MARK: - What the CLI is told

/// An error the other Mac's handler gave is marked with its name; a refusal
/// or a transport failure already says which Mac, so it isn't named twice.
@Test func outcomesBecomeResponsesNamedOnce() {
    #expect(RemoteCommandOutcome.answered(.error("no such directory")).response(machineName: "mini")
            == .error("mini: no such directory"))
    #expect(RemoteCommandOutcome.answered(.pane("ab12cd34")).response(machineName: "mini") == .pane("ab12cd34"))
    #expect(RemoteCommandOutcome.notRun("mini's Zetty (0.1.64) doesn't know `x`; update it").response(machineName: "mini")
            == .error("mini's Zetty (0.1.64) doesn't know `x`; update it"))
    #expect(RemoteCommandOutcome.mayHaveRun("no answer").response(machineName: "mini") == .error("no answer"))
}

/// The CLI waits longer than the app can take in the worst case (dial, the
/// server's hello, sending, the answer), so the app's own "may still have
/// run" reaches the CLI instead of a generic socket timeout.
@Test func theCLIOutwaitsTheWholeExchange() {
    #expect(ControlCLI.remoteRunTimeout > RemoteCommandExchange.worstCase(dial: 3))
}
