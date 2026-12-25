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

    /// The sign-in as `AdoptTailnet` carries it.
    public static func hex(_ data: Data) -> String {
        data.map { String(format: "%02x", $0) }.joined()
    }
}
