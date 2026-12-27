import Foundation

/// The app's own Tailscale sign-in, from before zettyd held the machine's
/// one Zetty device, moves to zettyd once (`AdoptTailnet`). What the app's
/// Keychain item reads decides the step; an unreadable item is never moved
/// or deleted, since an empty store in zettyd would enroll a second device.
public enum TailnetAdoption {
    public enum Load: Equatable, Sendable {
        case empty
        case blob(Data)
        /// The Keychain's status (`OSStatus`).
        case unreadable(Int32)
    }

    public enum Step: Equatable, Sendable {
        case nothing
        case send(Data)
        case keep(String)
    }

    public static func step(for load: Load) -> Step {
        switch load {
        case .empty: .nothing
        case .blob(let data): data.isEmpty ? .nothing : .send(data)
        case .unreadable(let status):
            .keep("Zetty's old Tailscale sign-in can't be read (\(status)); it stays where it is")
        }
    }

    /// How zettyd answered `AdoptTailnet`.
    public enum Reply: Equatable, Sendable {
        /// `oldDeviceLeft`: zettyd could not sign out the device it had.
        case adopted(oldDeviceLeft: Bool)
        /// zettyd said no, and why.
        case refused(String)
        /// The connection ended with no answer: whether zettyd took the
        /// sign-in is not known.
        case ended
    }

    public enum Outcome: Equatable, Sendable {
        /// No old sign-in: nothing to move.
        case nothing
        /// zettyd holds the sign-in and is up again; the old item is gone.
        case moved
        /// Moved, but zettyd's old device could not be signed out: what
        /// to tell its owner, who removes it.
        case movedLeavingOld(String)
        /// The old item can't be read, so it stays; nothing was sent.
        case kept(String)
        /// Not moved this time; the item stays for the next launch.
        case failed(String)
    }

    /// The move, in its one safe order: send the sign-in, see zettyd come
    /// back up on it, and only then delete the old item. Anything less
    /// keeps the item (zettyd takes the same sign-in again harmlessly).
    public static func run(load: Load,
                           adopt: (Data) -> Reply,
                           waitUntilUp: () -> Bool,
                           delete: () -> Void) -> Outcome {
        switch step(for: load) {
        case .nothing: return .nothing
        case .keep(let why): return .kept(why)
        case .send(let blob):
            switch adopt(blob) {
            case .refused(let why):
                return .failed("Zetty's server didn't take the old Tailscale sign-in: \(why)")
            case .ended:
                return .failed("Zetty's server didn't answer about the old Tailscale sign-in; it's tried again next launch")
            case .adopted(let oldDeviceLeft):
                guard waitUntilUp() else {
                    return .failed("Zetty's server didn't come back after taking the old Tailscale sign-in; it's tried again next launch")
                }
                delete()
                return oldDeviceLeft ? .movedLeavingOld(oldDeviceNote) : .moved
            }
        }
    }

    /// What a move that left zettyd's old device behind tells its owner.
    public static let oldDeviceNote =
        "Zetty's server couldn't sign out the Tailscale device it had before this one; remove it in Tailscale's admin console"

    /// The sign-in as `AdoptTailnet` carries it.
    public static func hex(_ data: Data) -> String {
        data.map { String(format: "%02x", $0) }.joined()
    }
}
