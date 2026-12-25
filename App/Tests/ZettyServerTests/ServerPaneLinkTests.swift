import Foundation
import Testing
@testable import ZettyServer

/// Stands in for libghostty's in-memory terminal.
final class FakeTerminal: ServerPaneTerminal, @unchecked Sendable {
    private let lock = NSLock()
    private var bytes = Data()
    private var exit: UInt32?
    func receive(_ data: Data) { lock.lock(); bytes.append(data); lock.unlock() }
    func finish(exitCode: UInt32, runtimeMilliseconds: UInt64) { lock.lock(); exit = exitCode; lock.unlock() }
    var text: String { lock.lock(); defer { lock.unlock() }; return String(decoding: bytes, as: UTF8.self) }
    var exitCode: UInt32? { lock.lock(); defer { lock.unlock() }; return exit }

    func wait(_ seconds: Double = 5, until test: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(seconds)
        while !test() {
            if Date() > deadline { return false }
            usleep(20_000)
        }
        return true
    }
}

@Suite(.serialized) struct ServerPaneLinkTests {
    private func link(_ socket: String, _ name: String) -> (ServerPaneLink, FakeTerminal) {
        let link = ServerPaneLink(socket: socket, name: name, cwd: "/tmp", env: [:])
        let term = FakeTerminal()
        link.terminal = term
        return (link, term)
    }

    @Test func aLinkFeedsTheTerminal() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let (link, term) = link(s.serverSocket, "p-111111111111")
        defer { link.end(kill: true) }
        link.input(Data("echo typed-early-$((2+3))\r".utf8))   // before the first size: held
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { term.text.contains("typed-early-5") }, "\(term.text)")
    }

    @Test func anExitedShellFinishesTheTerminal() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let (link, term) = link(s.serverSocket, "p-222222222222")
        link.resized(cols: 80, rows: 24)
        link.input(Data("exit 3\r".utf8))
        #expect(term.wait { term.exitCode != nil }, "\(term.text)")
        #expect(term.exitCode == 3)
    }

    #if DEBUG
    /// Closing a pane whose program is not reading (an input stuck in the
    /// stream) must still end its session at once. Uses the Debug-only seams.
    @Test func endKillsWhileAnInputIsStuck() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let (link, term) = link(s.serverSocket, "p-333333333333")
        link.onStreamOpened = { $0.beforeCall = { usleep(4_000_000) } }
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { (try? ServerPane.sessions(socket: s.serverSocket))?.contains("p-333333333333") == true })
        #expect(term.wait { !term.text.isEmpty })
        link.input(Data("x".utf8))
        usleep(200_000)
        let start = Date()
        link.end(kill: true)
        #expect(term.wait(3) { (try? ServerPane.sessions(socket: s.serverSocket))?.contains("p-333333333333") == false })
        #expect(Date().timeIntervalSince(start) < 2, "the kill waited behind the stuck input")
    }
    #endif

    /// What is typed at a pane whose server cannot be reached is dropped,
    /// never sent when the server comes back.
    @Test func inputTypedWhileUnreachableIsDropped() throws {
        let (link, term) = link("/tmp/zst-none/zettyd.sock", "p-444444444444")
        defer { link.end(kill: false) }
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { term.text.contains("not reachable") }, "\(term.text)")
        link.input(Data("rm -rf build\r".utf8))
        #expect(link.pendingBytes == 0)
    }

    /// With `zetty-server` off nothing runs the server: the pane says so,
    /// and where to turn it on, rather than only that it is unreachable.
    @Test func anUnreachablePaneSaysTheSettingIsOff() throws {
        let (link, term) = link("/tmp/zst-none/zettyd.sock", "p-464646464646")
        defer { link.end(kill: false) }
        link.serverEnabled = { false }
        link.retryDelay = 0.1
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { term.text.contains("session server is off") }, "\(term.text)")
        #expect(term.text.contains("Settings"), "\(term.text)")
    }

    /// When the retries run out the pane says so, and how to try again.
    @Test func anUnreachablePaneSaysWhenItStopsTrying() throws {
        let (link, term) = link("/tmp/zst-none/zettyd.sock", "p-474747474747")
        defer { link.end(kill: false) }
        link.retryDelay = 0.1
        link.retryLimit = 2
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { term.text.contains("resize the pane to try again") }, "\(term.text)")
    }

    /// A server restarting as the app updates is down for a moment: the
    /// first failed open retries quietly, and only a second one says so.
    @Test func aFirstFailedOpenRetriesQuietly() throws {
        let (link, term) = link("/tmp/zst-none/zettyd.sock", "p-454545454545")
        defer { link.end(kill: false) }
        link.resized(cols: 80, rows: 24)
        usleep(1_000_000)
        #expect(!term.text.contains("not reachable"), "\(term.text)")
        #expect(term.wait { term.text.contains("not reachable") }, "\(term.text)")
    }

    /// A session that goes away under an attached pane without its "exited"
    /// reaching it (a holder killed, or a client dropped before its last
    /// frames) ends the pane; the reattach never starts a new shell in it.
    /// Another Mac's screen opened the pane at its own size (the holder takes
    /// the size of the last attach or resize); `reclaim` attaches again at
    /// this pane's size, onto a clean screen, and the pane keeps working.
    @Test func reclaimRepaintsOntoACleanScreenAndKeepsAnswering() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let name = "p-787878787878"
        let (link, term) = link(s.serverSocket, name)
        defer { link.end(kill: true) }
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { (try? ServerPane.sessions(socket: s.serverSocket))?.contains(name) == true })
        #expect(term.wait { !term.text.isEmpty })
        link.reclaim()
        #expect(term.wait { term.text.contains("\u{1b}[H\u{1b}[2J\u{1b}[3J") }, "a reclaim repaints onto a clean screen")
        // The old stream's end must not take the new one down (a reattach is
        // a second later): the pane still answers after it.
        usleep(1_500_000)
        link.input(Data("echo still-$((4+4))\r".utf8))
        #expect(term.wait { term.text.contains("still-8") }, "\(term.text)")
    }

    @Test func aLinkKnowsItsHolderSharesTheSize() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let (link, term) = link(s.serverSocket, "p-343434343434")
        defer { link.end(kill: true) }
        #expect(!link.sharesSize)
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { link.sharesSize })
    }

    @Test func aHiddenPaneStopsSizingTheSession() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let name = "p-121212121212"
        let (link, term) = link(s.serverSocket, name)
        defer { link.end(kill: true) }
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { link.sharesSize })
        let (small, smallTerm) = self.link(s.serverSocket, name)
        defer { small.end(kill: false) }
        small.setShown(false)
        small.resized(cols: 60, rows: 20)
        #expect(smallTerm.wait { small.sharesSize })
        link.input(Data("stty size\r".utf8))
        #expect(term.wait { term.text.contains("24 80") }, "hidden, it sizes nothing: \(term.text)")
        small.setShown(true)
        usleep(300_000)
        link.input(Data("echo shown-$((1+1)); stty size\r".utf8))
        #expect(term.wait { term.text.contains("shown-2\r\n20 60") }, "shown, the smaller size: \(term.text)")
        small.setShown(false)
        usleep(300_000)
        link.input(Data("echo hidden-$((1+2)); stty size\r".utf8))
        #expect(term.wait { term.text.contains("hidden-3\r\n24 80") }, "hidden again: \(term.text)")
    }

    @Test func aSessionGoneUnderAnAttachedPaneEndsIt() throws {
        let s = try ServerFixture(); defer { s.stop() }
        let name = "p-565656565656"
        let (link, term) = link(s.serverSocket, name)
        defer { link.end(kill: true) }
        link.resized(cols: 80, rows: 24)
        #expect(term.wait { (try? ServerPane.sessions(socket: s.serverSocket))?.contains(name) == true })
        #expect(term.wait { !term.text.isEmpty })
        let pgrep = Process()
        pgrep.executableURL = URL(fileURLWithPath: "/usr/bin/pkill")
        pgrep.arguments = ["-KILL", "-f", "zetty-holder .*--name \(name)"]
        try pgrep.run(); pgrep.waitUntilExit()
        #expect(term.wait { term.exitCode != nil }, "\(term.text)")
        usleep(1_500_000)
        #expect((try? ServerPane.sessions(socket: s.serverSocket))?.contains(name) == false)
    }

    #if DEBUG
    /// Each resize while the server cannot be reached opens at once, but
    /// leaves one retry going, not one more each time.
    @Test func resizesWhileUnreachableKeepOneRetryGoing() throws {
        let (link, term) = link("/tmp/zst-none/zettyd.sock", "p-575757575757")
        defer { link.end(kill: false) }
        let attempts = Counter()
        link.onOpenAttempt = { attempts.add() }
        link.retryDelay = 0.2
        for size in 0..<5 { link.resized(cols: 80 + UInt16(size), rows: 24) }
        usleep(300_000)
        let before = attempts.value
        usleep(1_000_000)
        // One retry going: about five tries a second, not five times that.
        #expect(attempts.value - before <= 7, "\(attempts.value - before) tries in a second")
        _ = term
    }
    #endif
}

final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func add() { lock.lock(); count += 1; lock.unlock() }
    var value: Int { lock.lock(); defer { lock.unlock() }; return count }
}
