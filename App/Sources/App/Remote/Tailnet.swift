import Foundation
import ZettyCore
import ZettyServer

/// The machine's one Zetty device on the user's tailnet, as this app sees
/// it. zettyd holds the device (one per machine, shared with the server's
/// own peers): it takes Other Macs callers and hands them to this app, and
/// dials other Macs' apps for it. This app runs no Tailscale node; it asks
/// zettyd how the device stands, every 2 s while it comes up and every
/// 10 s once it runs (`TailnetPoll`).
///
/// Every call to zettyd blocks, so they run on `queue` (or the dial queue);
/// `onState` lands on main.
final class Tailnet: @unchecked Sendable {
    /// zettyd's socket; nil while no server is wanted. Called off main.
    private let socket: @Sendable () -> String?
    private let onState: (TailnetState) -> Void
    private let queue = DispatchQueue(label: "co.webteractive.zetty.tailnet", qos: .utility)
    private let dialQueue = DispatchQueue(label: "co.webteractive.zetty.tailnet.dial", qos: .userInitiated,
                                          attributes: .concurrent)
    private static let timeout: TimeInterval = 5

    // Confined to `queue`.
    private var wanted = false
    private var hostname: String?
    /// The name zettyd last took (`RenameTailnet` answered), nil until then.
    private var nameTaken: String?
    private var poll: DispatchWorkItem?
    private var lastState: TailnetState?
    /// The last status read, kept through one slow or failed read so a
    /// running device doesn't flicker to "starting" and tear everything down.
    private var lastStatus: TailscaleStatus?

    /// The latest state, read on main.
    private(set) var latest: TailnetState = .off

    init(socket: @escaping @Sendable () -> String?, onState: @escaping (TailnetState) -> Void) {
        self.socket = socket
        self.onState = onState
    }

    // MARK: - Lifecycle

    /// Watches the device; names it `hostname` when that changed. Safe to
    /// call on every config reload.
    func start(hostname: String) {
        queue.async { [self] in
            self.hostname = hostname
            sendNameIfNeeded()
            guard !wanted else { return }
            wanted = true
            refresh()
        }
    }

    /// Try Again in Settings: asks zettyd again now.
    func retry() {
        queue.async { [self] in
            guard wanted else { return }
            nameTaken = nil
            sendNameIfNeeded()
            refresh()
        }
    }

    /// Both remote switches are off: stops watching. The device stays
    /// zettyd's, which keeps it while either is on in any app.
    func stop() {
        queue.async { [self] in
            wanted = false
            cancelPoll()
            publish(.off)
        }
    }

    /// On quit: stops watching. zettyd keeps the device up, so other Macs
    /// hear "Zetty isn't open" rather than nothing.
    func stopBeforeQuit() {
        queue.async { [self] in
            wanted = false
            cancelPoll()
        }
    }

    /// Asks zettyd to start signing in and hands `open` (on main) the page
    /// it gets from Tailscale, waiting up to 60 s for one. Only a page on
    /// Tailscale's own site is ever opened.
    func login(open: @escaping (URL) -> Void) {
        queue.async { [self] in
            guard let socket = socket() else { return }
            let deadline = Date().addingTimeInterval(60)
            var info = try? ServerTailnet.login(socket: socket, timeout: Self.timeout)
            while Date() < deadline {
                if let page = info?.authURL.flatMap(TailnetState.loginURL) {
                    DispatchQueue.main.async { open(page) }
                    break
                }
                if info?.isRunning == true { break }
                Thread.sleep(forTimeInterval: 1)
                info = try? ServerTailnet.status(socket: socket, timeout: Self.timeout)
            }
            refresh()
        }
    }

    /// Settings' Sign Out: zettyd signs the device out.
    func logout() {
        queue.async { [self] in
            guard let socket = socket() else { return }
            do {
                _ = try ServerTailnet.logout(socket: socket, timeout: Self.timeout)
            } catch {
                ZettyLog.remote.error("tailnet: sign-out failed: \(String(describing: error))")
            }
            refresh()
        }
    }

    func rename(_ name: String) {
        queue.async { [self] in
            hostname = name
            sendNameIfNeeded()
            refresh()
        }
    }

    // MARK: - Connections

    /// Dials another Mac's app at `ip` through zettyd; `completion` gets the
    /// descriptor or nil, on a background queue. `port` is the app's own,
    /// which zettyd knows.
    func dial(_ ip: String, port: UInt16, timeout: TimeInterval, completion: @escaping (Int32?) -> Void) {
        dialQueue.async { [self] in
            completion(try? dialNow(ip, port: port, timeout: timeout).get())
        }
    }

    /// The same, blocking: for the control socket's own queue.
    func dialNow(_ ip: String, port _: UInt16, timeout: TimeInterval) -> Result<Int32, TailnetError> {
        guard let socket = socket() else {
            return .failure(TailnetError(message: "Zetty's server isn't running"))
        }
        do {
            return .success(try ServerRawStream.dialApp(socket: socket, peer: ip, timeout: timeout))
        } catch {
            return .failure(TailnetError(message: String(describing: error)))
        }
    }

    // MARK: - State

    /// On `queue`.
    /// On `queue`: names the device until zettyd has taken the name; each
    /// poll tries again, logging a failure once per name.
    private func sendNameIfNeeded() {
        guard let name = TailnetPoll.nameToSend(wanted: hostname, taken: nameTaken),
              let socket = socket() else { return }
        do {
            _ = try ServerTailnet.rename(socket: socket, name: name, timeout: Self.timeout)
            nameTaken = name
            nameFailureLogged = nil
        } catch {
            guard nameFailureLogged != name else { return }
            nameFailureLogged = name
            ZettyLog.remote.error("tailnet: rename failed: \(String(describing: error))")
        }
    }

    private var nameFailureLogged: String?

    /// On `queue`: reads the device now, then again after its interval.
    private func refresh() {
        cancelPoll()
        guard wanted else { return }
        sendNameIfNeeded()
        let state = read()
        publish(state)
        let work = DispatchWorkItem { [weak self] in self?.refresh() }
        poll = work
        queue.asyncAfter(deadline: .now() + TailnetPoll.interval(for: state), execute: work)
    }

    private func cancelPoll() {
        poll?.cancel()
        poll = nil
    }

    /// On `queue`.
    private func read() -> TailnetState {
        guard let socket = socket(),
              let info = try? ServerTailnet.status(socket: socket, timeout: Self.timeout) else {
            lastStatus = nil
            return ServerTailnetState.from(info: nil, status: nil)
        }
        var status: TailscaleStatus?
        if info.isRunning, let data = try? ServerTailnet.fullStatus(socket: socket, timeout: Self.timeout) {
            status = TailscaleStatus.parseServer(data)
        }
        if status == nil, info.isRunning, case .running? = lastState { status = lastStatus }
        lastStatus = status
        return ServerTailnetState.from(
            info: ServerTailnetSnapshot(state: info.state, authURL: info.authURL, error: info.error),
            status: status)
    }

    /// On `queue`: reports only changes, on main.
    private func publish(_ state: TailnetState) {
        guard state != lastState else { return }
        lastState = state
        DispatchQueue.main.async { [weak self] in
            self?.latest = state
            self?.onState(state)
        }
    }
}

/// Why a dial through zettyd failed.
struct TailnetError: Error {
    let message: String
}
