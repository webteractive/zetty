import Foundation
import ZettyCore
import ZettyServer

/// Moves the app's own Tailscale sign-in, from before zettyd held this
/// Mac's one Zetty device, to zettyd: once, after zettyd is up and has
/// what this Mac serves. The order is `TailnetAdoption.run`'s: the old
/// Keychain item is deleted only once zettyd is seen back up on the
/// sign-in; anything less keeps it for the next launch. Off main: the
/// Keychain may prompt.
enum TailnetAdoptionRunner {
    /// How long zettyd has to come back after it took the sign-in
    /// (launchd may hold a restart back ten seconds).
    static let upBudget: TimeInterval = 30

    static func run(socket: String, name: String) -> TailnetAdoption.Outcome {
        let store = TailnetStateStore(account: RemoteMachineID.stateAccount(home: NSHomeDirectory(),
                                                                             hardware: MacHardware.uuid))
        return TailnetAdoption.run(
            load: load(store),
            adopt: { blob in
                do {
                    let adopted = try ServerTailnet.adopt(socket: socket, state: blob, name: name, timeout: 10)
                    return .adopted(oldDeviceLeft: adopted.oldDeviceLeft)
                } catch let error as ServerError where error.code != nil {
                    return .refused(error.message)
                } catch {
                    return .ended
                }
            },
            waitUntilUp: { waitUntilUp(socket: socket) },
            delete: { store.clear() })
    }

    private static func load(_ store: TailnetStateStore) -> TailnetAdoption.Load {
        switch store.load() {
        case .empty: .empty
        case .blob(let data): .blob(data)
        case .unreadable(let status): .unreadable(status)
        }
    }

    /// zettyd answers with its node started on the sign-in (signed in, or
    /// asking for a sign-in or an approval): polled every second.
    private static func waitUntilUp(socket: String) -> Bool {
        let deadline = Date().addingTimeInterval(upBudget)
        while Date() < deadline {
            if let info = try? ServerTailnet.status(socket: socket, timeout: 2),
               ["Running", "NeedsLogin", "NeedsMachineAuth"].contains(info.state) {
                return true
            }
            Thread.sleep(forTimeInterval: 1)
        }
        return false
    }
}
