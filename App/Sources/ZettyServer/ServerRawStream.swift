import Foundation
internal import ZettyClientC

/// Raw connections zettyd hands this app for Other Macs, which speak the
/// app's own protocol from the first byte: a caller zettyd took on the
/// machine's device (47391), or a dial to another Mac's app. Each is a
/// descriptor the caller owns and closes. Blocking: never on the main thread.
public enum ServerRawStream {
    private static let client = "zetty-app"

    /// Takes Other Macs caller `id` (`ServerAppLink.Incoming`); throws when
    /// it was taken already, has gone, or waited past zettyd's window.
    public static func takeIncoming(socket: String, id: UInt64) throws -> Int32 {
        var error: UnsafeMutablePointer<CChar>?
        let fd = zc_take_incoming(socket, client, id, &error)
        guard fd >= 0 else { throw failure(error, "could not take caller \(id)") }
        return fd
    }

    /// Another Mac's app (`peer`: a name or address zettyd's peers list
    /// shows), dialled by zettyd on the machine's device.
    public static func dialApp(socket: String, peer: String, timeout: TimeInterval) throws -> Int32 {
        var error: UnsafeMutablePointer<CChar>?
        let millis = UInt32(clamping: Int((max(timeout, 0) * 1000).rounded()))
        let fd = zc_dial_app(socket, client, peer, millis, &error)
        guard fd >= 0 else { throw failure(error, "cannot reach \(peer)") }
        return fd
    }
}
