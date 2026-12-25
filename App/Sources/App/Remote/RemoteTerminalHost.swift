import Darwin
import Foundation
import ZettyCore
import ZettyServer

/// What `TerminalViewController.prepareRemoteAttach` found.
enum RemoteAttachPreparation {
    case ready(surfaceID: UUID)
    /// A pane on Zetty's own server: its session, `p-<12 hex>`.
    case readyOnServer(session: String)
    /// Plain words for the other Mac's pane.
    case refused(String)
}

/// The serving Zetty's answer to a terminal connection: finds the pane, makes
/// it live without moving this Mac's screen, waits for its zmx session, and
/// says what the server runs on the pty. It never creates a session: the plan
/// ends in `zmx attach` only once `zmx list` shows the pane's own.
final class RemoteTerminalHost: RemoteTerminalHosting {
    private weak var viewController: TerminalViewController?
    private let machineName: String
    private let zmxPath: () -> String?
    private let work = DispatchQueue(label: "co.webteractive.zetty.remote-terminal-host",
                                     qos: .utility, attributes: .concurrent)

    /// How long a just-spawned pane has to show up in `zmx list`.
    private static let sessionWait: TimeInterval = 3

    init(viewController: TerminalViewController, machineName: String,
         zmxPath: @escaping () -> String? = { ZmxRunner.locate() }) {
        self.viewController = viewController
        self.machineName = machineName
        self.zmxPath = zmxPath
    }

    func plan(for request: RemoteAttachRequest,
              completion: @escaping (Result<RemoteAttachPlan, RemoteAttachRefusal>) -> Void) {
        let machine = machineName
        DispatchQueue.main.async { [weak self] in
            guard let self, let viewController = self.viewController else {
                completion(.failure(RemoteAttachRefusal(message: "\(machine) is shutting down")))
                return
            }
            switch viewController.prepareRemoteAttach(pane: request.pane, machine: machine) {
            case .refused(let message):
                completion(.failure(RemoteAttachRefusal(message: message)))
            case .ready(let surfaceID):
                let session = SessionPersistence.sessionName(for: surfaceID)
                self.work.async { self.waitForSession(session, request: request, completion: completion) }
            case .readyOnServer(let session):
                self.work.async { self.waitForServerSession(session, completion: completion) }
            }
        }
    }

    /// Off main: polls `zmx list` until the session exists, then plans.
    private func waitForSession(_ session: String, request: RemoteAttachRequest,
                                completion: @escaping (Result<RemoteAttachPlan, RemoteAttachRefusal>) -> Void) {
        guard let zmx = zmxPath() else {
            completion(.failure(RemoteAttachRefusal(message: "Zetty's zmx is missing on \(machineName); reinstall Zetty there")))
            return
        }
        let deadline = Date().addingTimeInterval(Self.sessionWait)
        while ZmxRunner.sessionPIDs(zmxPath: zmx, timeout: 1)[session] == nil {
            guard Date() < deadline else {
                completion(.failure(RemoteAttachRefusal(message: "that pane's session didn't start on \(machineName)")))
                return
            }
            Thread.sleep(forTimeInterval: 0.2)
        }
        // The attach runs the zmx the session's daemon runs: another version
        // would hang against it (ZmxBinaries).
        guard let binary = ZmxBinaries.binary(for: session) else {
            completion(.failure(RemoteAttachRefusal(message: "that pane's session runs a zmx that is gone from \(machineName)")))
            return
        }
        completion(.success(Self.plan(session: session, zmx: binary, scrollback: request.scrollback)))
    }

    /// Off main: waits until the server has the pane's session (a pane just
    /// started offscreen opens it at its first size), then plans its attach.
    private func waitForServerSession(_ session: String,
                                      completion: @escaping (Result<RemoteAttachPlan, RemoteAttachRefusal>) -> Void) {
        let socket = ServerPanes.socketPath(serverDir: ServerServiceRunner.serverDir, uid: getuid())
        let deadline = Date().addingTimeInterval(Self.sessionWait)
        while (try? ServerPane.sessions(socket: socket))?.contains(session) != true {
            guard Date() < deadline else {
                completion(.failure(RemoteAttachRefusal(message: "that pane's session didn't start on \(machineName)")))
                return
            }
            Thread.sleep(forTimeInterval: 0.2)
        }
        let zettyRS = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/zetty-rs").path
        guard FileManager.default.isExecutableFile(atPath: zettyRS) else {
            completion(.failure(RemoteAttachRefusal(message: "Zetty's zetty-rs is missing on \(machineName); reinstall Zetty there")))
            return
        }
        completion(.success(Self.serverPlan(session: session, zettyRS: zettyRS,
                                            serverDir: ServerServiceRunner.serverDir)))
    }

    /// A server pane's attach (`RemoteServedAttach.serverArguments`). Its
    /// holder sizes the session to the smallest view shown, and the attach
    /// says so (`RemoteSizeHandoff.sharedMarker`). An older holder gives it
    /// the size of the last attach or resize, so the screen that takes the
    /// size over is resized to, not typed at.
    static func serverPlan(session: String, zettyRS: String, serverDir: String?) -> RemoteAttachPlan {
        var environment = ProcessInfo.processInfo.environment
        environment["ZMX_SESSION"] = nil
        environment["TERM"] = "xterm-256color"
        if let serverDir { environment["ZETTY_SERVER_DIR"] = serverDir }
        environment[RemoteSizeHandoff.sharedMarkerVariable] = "1"
        return RemoteAttachPlan(executable: "/bin/sh",
                                arguments: RemoteServedAttach.serverArguments(zettyRS: zettyRS, session: session),
                                environment: environment, session: session,
                                repaintArguments: RemoteServedAttach.serverArguments(zettyRS: zettyRS, session: session,
                                                                                     clearing: true),
                                sizeByResize: true)
    }

    /// Scrollback first on a first attach, then the attach, through
    /// `RemoteServedAttach`, which never creates a session that has gone.
    /// `ZMX_SESSION` is stripped: inherited, `zmx attach` would end that
    /// session instead.
    static func plan(session: String, zmx: String, scrollback: Bool) -> RemoteAttachPlan {
        var environment = ProcessInfo.processInfo.environment
        environment["ZMX_SESSION"] = nil
        environment["TERM"] = "xterm-256color"
        return RemoteAttachPlan(executable: "/bin/sh",
                                arguments: RemoteServedAttach.arguments(zmx: zmx, session: session, scrollback: scrollback),
                                environment: environment, session: session,
                                repaintArguments: RemoteServedAttach.arguments(zmx: zmx, session: session, scrollback: true, clearing: true))
    }

    func remoteTookSize(session: String) {
        DispatchQueue.main.async { [weak self] in
            self?.viewController?.remoteSizeHandoff.remoteTookSize(session: session)
        }
    }

    /// The remote client may have typed last, which leaves the session at its
    /// size. SIGWINCH to this Mac's own `zmx attach` clients makes zmx apply
    /// their size again (checked on zmx 0.6.0, see remote-machines.md). When
    /// it had the size, this Mac's view was drawn for the other screen, so it
    /// is repainted too, once the program has redrawn.
    func detached(session: String, wasDriving: Bool) {
        // A server pane gets its size back from its own reattach
        // (`remoteLetGo`, `ServerPaneLink.reclaim`); there are no zmx clients.
        if !ServerPanes.isSessionName(session) {
            work.async {
                guard let ps = ZmxRunner.psSnapshot(timeout: 2) else { return }
                for pid in ZmxAttachProcesses.pids(attaching: session, psOutput: ps) {
                    kill(pid, SIGWINCH)
                }
            }
        }
        guard wasDriving else { return }
        DispatchQueue.main.async { [weak self] in
            self?.viewController?.remoteSizeHandoff.remoteLetGo(session: session)
        }
    }
}
