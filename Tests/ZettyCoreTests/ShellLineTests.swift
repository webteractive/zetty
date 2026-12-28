import Darwin
import Foundation
import Testing
@testable import ZettyCore

/// Reads the master until `needle` shows up, the child closes it, or `timeout`.
private func read(_ process: PTYProcess, until needle: String, timeout: TimeInterval = 5) -> String {
    var out = Data()
    let deadline = Date().addingTimeInterval(timeout)
    var buffer = [UInt8](repeating: 0, count: 4096)
    while Date() < deadline {
        var fds = pollfd(fd: process.masterFD, events: Int16(POLLIN), revents: 0)
        guard poll(&fds, 1, 100) > 0 else { continue }
        let n = Darwin.read(process.masterFD, &buffer, buffer.count)
        if n <= 0 { break }
        out.append(contentsOf: buffer[0 ..< n])
        if String(decoding: out, as: UTF8.self).contains(needle) { break }
    }
    return String(decoding: out, as: UTF8.self)
}

private func type(_ text: String, into process: PTYProcess) {
    let bytes = Array(text.utf8)
    _ = bytes.withUnsafeBufferPointer { Darwin.write(process.masterFD, $0.baseAddress, $0.count) }
}

/// An interactive shell with no startup files, its prompt `READY> `, in a
/// throwaway home.
private func startShell(_ shell: String, _ arguments: [String]) throws -> (PTYProcess, URL) {
    let home = FileManager.default.temporaryDirectory
        .appendingPathComponent("shell-line-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
    let p = try PTYProcess.spawn(
        executable: shell, arguments: arguments,
        environment: ["PATH": "/usr/bin:/bin", "TERM": "xterm-256color", "HOME": home.path,
                      "PS1": "READY> "],
        rows: 24, cols: 200)
    return (p, home)
}

/// A woken project's resume line was typed after two stray keys that reached
/// the new pane before its shell was ready, and zsh ran `iocd '…' && claude
/// --resume …`: "command not found: iocd" (laptop, 0.1.73, 2026-12-28).
/// Whatever already sits on the command line must not be glued to the line.
@Test(arguments: [
    ("/bin/zsh", ["-f", "-i"]),
    ("/bin/bash", ["--norc", "--noprofile", "-i"]),
])
func aTypedLineRunsAloneWhateverWasTypedBeforeIt(shell: String, arguments: [String]) throws {
    let (p, home) = try startShell(shell, arguments)
    defer { p.terminate(); try? FileManager.default.removeItem(at: home) }

    type("io", into: p) // before the shell has even started
    #expect(read(p, until: "READY> ").contains("READY> "))
    type(ShellLine.typed("echo resumed-$((40 + 2))"), into: p)

    let out = read(p, until: "resumed-42\r\n")
    #expect(out.contains("resumed-42\r\n"))
    #expect(!out.contains("not found"))
}

/// The same with the line itself arriving before the shell reads: the tty's
/// own line editing takes the clear then (a template's command, typed 0.8 s
/// after its pane spawns).
@Test(arguments: [
    ("/bin/zsh", ["-f", "-i"]),
    ("/bin/bash", ["--norc", "--noprofile", "-i"]),
])
func aLineTypedBeforeTheShellReadsRunsAlone(shell: String, arguments: [String]) throws {
    let (p, home) = try startShell(shell, arguments)
    defer { p.terminate(); try? FileManager.default.removeItem(at: home) }

    type("io" + ShellLine.typed("echo resumed-$((40 + 2))"), into: p)

    let out = read(p, until: "resumed-42\r\n")
    #expect(out.contains("resumed-42\r\n"))
    #expect(!out.contains("not found"))
}
