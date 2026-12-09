import Foundation

extension String {
    /// The text of a NUL-terminated C buffer filled in by a system call
    /// (`sysctlbyname`, `getnameinfo`): everything before the first NUL, as
    /// UTF-8. Stands in for `String(cString:)` on an array, which is
    /// deprecated.
    init(nulTerminated buffer: [CChar]) {
        self.init(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }
}
