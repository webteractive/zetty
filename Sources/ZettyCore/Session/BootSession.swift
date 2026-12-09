import Foundation
#if canImport(Darwin)
import Darwin
#endif

/// The id of the current boot. It changes on every boot, and no zmx session
/// outlives one, so a recovery checkpoint written under another id describes
/// sessions that are certainly dead (`RecoveryCheckpoint.decide`).
public enum BootSession {

    /// `kern.bootsessionuuid`, or nil where it can't be read.
    public static func current() -> String? {
        #if canImport(Darwin)
        var size = 0
        guard sysctlbyname("kern.bootsessionuuid", nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname("kern.bootsessionuuid", &buffer, &size, nil, 0) == 0 else { return nil }
        let value = String(nulTerminated: buffer)
        return value.isEmpty ? nil : value
        #else
        return nil
        #endif
    }
}
