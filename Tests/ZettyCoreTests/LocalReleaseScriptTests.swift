import Foundation
import Testing

// The local release's scripts (scripts/release.sh --local,
// scripts/serve-local-releases.sh), run against temporary folders and a
// stand-in `tailscale` on PATH, so no test touches the real serve config.

private let scripts = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()   // ZettyCoreTests
    .deletingLastPathComponent()   // Tests
    .deletingLastPathComponent()   // repo root
    .appendingPathComponent("scripts")

private struct Run { let status: Int32; let out: String; let err: String }

private func run(_ script: String, _ args: [String], env: [String: String] = [:]) throws -> Run {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/bin/sh")
    p.arguments = [scripts.appendingPathComponent(script).path] + args
    p.environment = ["PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": NSTemporaryDirectory()]
        .merging(env) { $1 }
    let out = Pipe(), err = Pipe()
    p.standardOutput = out
    p.standardError = err
    try p.run()
    let o = out.fileHandleForReading.readDataToEndOfFile()
    let e = err.fileHandleForReading.readDataToEndOfFile()
    p.waitUntilExit()
    return Run(status: p.terminationStatus, out: String(decoding: o, as: UTF8.self), err: String(decoding: e, as: UTF8.self))
}

private func tempDir() throws -> URL {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("zlr-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    return dir
}

private func write(_ text: String, _ url: URL) throws {
    try text.write(to: url, atomically: true, encoding: .utf8)
}

/// A server dist folder: `listed` tarballs in SHA256SUMS, `stale` ones beside them.
private func dist(listed: [String], stale: [String]) throws -> URL {
    let dir = try tempDir()
    for name in listed + stale { try write("tarball \(name)\n", dir.appendingPathComponent(name)) }
    let sums = Process()
    sums.executableURL = URL(fileURLWithPath: "/usr/bin/shasum")
    sums.arguments = ["-a", "256"] + listed
    sums.currentDirectoryURL = dir
    let out = Pipe()
    sums.standardOutput = out
    try sums.run()
    let data = out.fileHandleForReading.readDataToEndOfFile()
    sums.waitUntilExit()
    try data.write(to: dir.appendingPathComponent("SHA256SUMS"))
    return dir
}

/// A stand-in `tailscale`: logs its arguments, names this Mac
/// mac.example.com, and prints `serveStatus` for `serve status --json`.
private func stubTailscale(serveStatus: String = "{}") throws -> (path: String, log: URL) {
    let dir = try tempDir()
    let log = dir.appendingPathComponent("calls.log")
    try write(serveStatus, dir.appendingPathComponent("serve-status.json"))
    let stub = dir.appendingPathComponent("tailscale")
    try write("""
        #!/bin/sh
        echo "$*" >> '\(log.path)'
        case "$*" in
            "status --json") echo '{"Self":{"DNSName":"mac.example.com."}}' ;;
            "serve status --json") cat '\(dir.appendingPathComponent("serve-status.json").path)' ;;
        esac
        """, stub)
    try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: stub.path)
    return (dir.path + ":/usr/bin:/bin:/usr/sbin:/sbin", log)
}

// Server/dist keeps every earlier version's tarball, and package-linux.sh's
// SHA256SUMS lists only the newest: shipping the rest made `zettyd update`
// pick the oldest.
@Test func aLocalReleaseShipsOnlyTheTarballsItsSumsList() throws {
    let new = ["zetty-server-0.1.0-linux-aarch64.tar.gz", "zetty-server-0.1.0-linux-x86_64.tar.gz"]
    let dir = try dist(listed: new, stale: ["zetty-server-0.0.9-linux-x86_64.tar.gz"])
    let r = try run("local-release-assets.sh", [dir.path])
    #expect(r.status == 0, "\(r.err)")
    #expect(r.out.split(separator: "\n").map(String.init) == new)
}

@Test func aTarballThatDoesNotMatchItsSumIsRefused() throws {
    let name = "zetty-server-0.1.0-linux-x86_64.tar.gz"
    let dir = try dist(listed: [name], stale: [])
    try write("changed\n", dir.appendingPathComponent(name))
    let r = try run("local-release-assets.sh", [dir.path])
    #expect(r.status != 0)
    #expect(r.err.contains(name))
}

// After a restart the pidfile outlives the file server, and its pid may be
// someone else's process by then.
@Test func aStalePidfileIsNotTakenForTheFileServer() throws {
    let root = try tempDir()
    let other = Process()
    other.executableURL = URL(fileURLWithPath: "/bin/sleep")
    other.arguments = ["30"]
    try other.run()
    defer { other.terminate() }
    let state = URL(fileURLWithPath: root.path + ".serve")
    try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true)
    try write("\(other.processIdentifier)\n", state.appendingPathComponent("pid"))
    let tailscale = try stubTailscale()
    let env = ["PATH": tailscale.path, "ZETTY_LOCAL_RELEASES": root.path]

    let status = try run("serve-local-releases.sh", ["status"], env: env)
    #expect(status.status != 0)
    #expect(status.out.contains("not sharing"))

    _ = try run("serve-local-releases.sh", ["stop"], env: env)
    #expect(other.isRunning, "stop killed a process that is not the file server")
}

// Funnel is set per port: a path added to a funnelled :443 is on the internet.
@Test func aFunnelledPortIsNotUsedForALocalRelease() throws {
    let root = try tempDir()
    let tailscale = try stubTailscale(serveStatus: #"{"AllowFunnel":{"mac.example.com:443":true}}"#)
    let env = ["PATH": tailscale.path, "ZETTY_LOCAL_RELEASES": root.path,
               "ZETTY_LOCAL_RELEASES_PORT": String(Int.random(in: 40_000...49_000))]
    let pidfile = URL(fileURLWithPath: root.path + ".serve/pid")
    defer {
        if let pid = try? String(contentsOf: pidfile, encoding: .utf8), let n = Int32(pid.trimmingCharacters(in: .whitespacesAndNewlines)) {
            kill(n, SIGTERM)
        }
    }

    let r = try run("serve-local-releases.sh", ["start"], env: env)
    #expect(r.status != 0)
    #expect(r.err.contains("Funnel"))
    let calls = (try? String(contentsOf: tailscale.log, encoding: .utf8)) ?? ""
    #expect(!calls.contains("serve --bg"))
    #expect(!FileManager.default.fileExists(atPath: pidfile.path), "the file server started anyway")
}

// The version names the local release's folder, which is emptied with
// `rm -rf` before it is filled: only X.Y.Z may reach it. The shell's own
// pattern let anything that starts like one through.
@Test func aVersionThatIsNotXYZIsRefusedFirst() throws {
    let notes = try tempDir().appendingPathComponent("notes.md")
    try write("Notes.\n", notes)
    for version in ["1.2.3/../../x", "1.2.3.4", "1.2.3-rc", "1.2.3\nx", "1.2..3"] {
        let r = try run("release.sh", ["--local", "--notes", notes.path, version, "--dry-run"])
        #expect(r.status != 0, "\(version)")
        #expect(r.err.contains("not a version"), "\(version): \(r.err)")
    }
}

// The served folder is the feed: the file server's own pid and log stay
// out of it, so its listing shows only the releases.
@Test func theFileServersOwnFilesAreNotServed() throws {
    let root = try tempDir()
    try write("{}\n", root.appendingPathComponent("release.json"))
    let tailscale = try stubTailscale()
    let port = Int.random(in: 40_000...49_000)
    let env = ["PATH": tailscale.path, "ZETTY_LOCAL_RELEASES": root.path,
               "ZETTY_LOCAL_RELEASES_PORT": String(port)]
    let started = try run("serve-local-releases.sh", ["start"], env: env)
    defer { _ = try? run("serve-local-releases.sh", ["stop"], env: env) }
    #expect(started.status == 0, "\(started.err)")

    let curl = Process()
    curl.executableURL = URL(fileURLWithPath: "/usr/bin/curl")
    curl.arguments = ["-s", "http://127.0.0.1:\(port)/"]
    let out = Pipe()
    curl.standardOutput = out
    try curl.run()
    let listing = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
    curl.waitUntilExit()
    #expect(listing.contains("release.json"), "\(listing)")
    #expect(!listing.contains(".server"), "\(listing)")
    let left = try FileManager.default.contentsOfDirectory(atPath: root.path)
    #expect(left == ["release.json"], "\(left)")
}

// package.sh regenerates the Xcode project from the bumped Project.swift,
// and the generated Info.plists are not tracked: putting Project.swift back
// alone left every later build saying it was the version cut locally
// (a Debug build of the next commit said 0.1.65 after the 0.1.65 local
// release, 2026-12-21). The exit trap regenerates after putting it back.
@Test func aLocalReleasePutsTheGeneratedProjectBackToo() throws {
    let script = try String(contentsOf: scripts.appendingPathComponent("release.sh"), encoding: .utf8)
    let trap = script.split(separator: "\n").first { $0.contains("trap ") && $0.contains("Project.swift") }
    let line = String(trap ?? "")
    #expect(line.contains("git checkout --quiet -- Project.swift"), "\(line)")
    let put = line.range(of: "git checkout --quiet -- Project.swift")
    let regen = line.range(of: "tuist generate --no-open")
    #expect(regen != nil && put != nil && put!.upperBound <= regen!.lowerBound,
            "the trap must regenerate after putting Project.swift back: \(line)")
}

private let server = scripts.deletingLastPathComponent().appendingPathComponent("Server")

/// Server/Cargo.toml and Server/Cargo.lock copied into a fresh folder.
private func serverManifests() throws -> URL {
    let dir = try tempDir()
    for name in ["Cargo.toml", "Cargo.lock"] {
        try FileManager.default.copyItem(at: server.appendingPathComponent(name), to: dir.appendingPathComponent(name))
    }
    return dir
}

private func runServerScript(_ script: String, _ args: [String]) throws -> Run {
    try run("../Server/scripts/\(script)", args)
}

/// Each workspace crate's version in a Cargo.lock: the packages with no `source`.
private func ownCrates(_ lock: String) -> [String: String] {
    var found: [String: String] = [:]
    for block in lock.components(separatedBy: "[[package]]").dropFirst() {
        guard !block.contains("\nsource = "),
              let name = block.firstMatch(of: /\nname = "([^"]+)"/)?.output.1,
              let version = block.firstMatch(of: /\nversion = "([^"]+)"/)?.output.1 else { continue }
        found[String(name)] = String(version)
    }
    return found
}

// The server's version moves with the app's (Glen, 2026-12-21): one script
// sets it in Cargo.toml and in the lock's lines for our own crates, which
// `cargo build --locked` would otherwise refuse.
@Test func setVersionMovesTheServerAndOnlyItsOwnCrates() throws {
    let dir = try serverManifests()
    let lockBefore = try String(contentsOf: dir.appendingPathComponent("Cargo.lock"), encoding: .utf8)
    let r = try runServerScript("set-version.sh", ["9.8.7", dir.path])
    #expect(r.status == 0, "\(r.err)")
    let toml = try String(contentsOf: dir.appendingPathComponent("Cargo.toml"), encoding: .utf8)
    #expect(toml.contains("[workspace.package]\nversion = \"9.8.7\"\n"))
    let lock = try String(contentsOf: dir.appendingPathComponent("Cargo.lock"), encoding: .utf8)
    let own = ownCrates(lock)
    #expect(own.count == 8 && own.values.allSatisfy { $0 == "9.8.7" }, "\(own)")
    let before = lockBefore.split(separator: "\n", omittingEmptySubsequences: false)
    let after = lock.split(separator: "\n", omittingEmptySubsequences: false)
    #expect(before.count == after.count)
    #expect(zip(before, after).filter { $0 != $1 }.count == 8, "only our eight crates' version lines change")
}

@Test func setVersionRefusesWhatIsNotXYZ() throws {
    let dir = try serverManifests()
    for version in ["1.2", "1.2.3.4", "1.2.3/x", "v1.2.3", ""] {
        let r = try runServerScript("set-version.sh", [version, dir.path])
        #expect(r.status != 0, "\(version)")
    }
    let toml = try String(contentsOf: dir.appendingPathComponent("Cargo.toml"), encoding: .utf8)
    #expect(!toml.contains("1.2.3"))
}

// A local release's bump is not committed, so its tarballs are built with
// `package-linux.sh --version <the release's>`; ones built at any other
// version would never reach a box that has the previous release.
@Test func aLocalReleaseRefusesTarballsOfAnotherVersion() throws {
    let names = ["zetty-server-0.1.0-linux-aarch64.tar.gz", "zetty-server-0.1.0-linux-x86_64.tar.gz"]
    let dir = try dist(listed: names, stale: [])
    let wrong = try run("local-release-assets.sh", [dir.path, "0.2.0"])
    #expect(wrong.status != 0)
    #expect(wrong.err.contains("0.1.0") && wrong.err.contains("package-linux.sh --version 0.2.0"), "\(wrong.err)")
    let right = try run("local-release-assets.sh", [dir.path, "0.1.0"])
    #expect(right.status == 0, "\(right.err)")
    #expect(right.out.split(separator: "\n").map(String.init) == names)
}

@Test func aReleaseMovesTheServersVersionWithTheApps() throws {
    let script = try String(contentsOf: scripts.appendingPathComponent("release.sh"), encoding: .utf8)
    let lines = script.split(separator: "\n").map(String.init)
    #expect(lines.contains { $0.contains("Server/scripts/set-version.sh \"$VERSION\"") }, "release.sh must set the server's version")
    let add = lines.first { $0.trimmingCharacters(in: .whitespaces).hasPrefix("git add Project.swift") } ?? ""
    #expect(add.contains("Server/Cargo.toml") && add.contains("Server/Cargo.lock"), "the release commit: \(add)")
    let trap = lines.first { $0.contains("trap ") && $0.contains("git checkout --quiet --") } ?? ""
    #expect(trap.contains("Server/Cargo.toml") && trap.contains("Server/Cargo.lock"), "a local release puts them back: \(trap)")
    let linux = lines.first { $0.contains("local-release-assets.sh \"$LINUX_DIR\"") } ?? ""
    #expect(linux.contains("\"$VERSION\""), "a local release checks its tarballs' version: \(linux)")
}

@Test func packageLinuxRefusesABadVersionBeforeBuilding() throws {
    let r = try runServerScript("package-linux.sh", ["--version", "1.2"])
    #expect(r.status != 0)
    #expect(r.err.contains("not a version"), "\(r.err)")
}

// MARK: - Cutting a local release in a throwaway repo

/// A throwaway repo holding the real release.sh, with stand-ins for what it
/// runs: package.sh passes its preflight and fails to package (so the run
/// ends at the exit trap), set-version.sh writes the version where the real
/// one does, and `mise` and `tailscale` on PATH succeed.
private func releaseRepo(version: String = "0.1.64") throws -> (dir: URL, path: String) {
    let dir = try tempDir()
    let fm = FileManager.default
    for sub in ["scripts", "Server/scripts"] {
        try fm.createDirectory(at: dir.appendingPathComponent(sub), withIntermediateDirectories: true)
    }
    try fm.copyItem(at: scripts.appendingPathComponent("release.sh"), to: dir.appendingPathComponent("scripts/release.sh"))
    try write("""
        #!/bin/sh
        [ "${1:-}" = --preflight ] && exit 0
        echo "package.sh stand-in: not packaging" >&2; exit 1
        """, dir.appendingPathComponent("scripts/package.sh"))
    try write("""
        #!/bin/sh
        printf 'version = "%s"\\n' "$1" > Server/Cargo.toml
        printf 'lock %s\\n' "$1" > Server/Cargo.lock
        """, dir.appendingPathComponent("Server/scripts/set-version.sh"))
    try write("\"CFBundleShortVersionString\": \"\(version)\",\n", dir.appendingPathComponent("Project.swift"))
    try write("version = \"\(version)\"\n", dir.appendingPathComponent("Server/Cargo.toml"))
    try write("lock \(version)\n", dir.appendingPathComponent("Server/Cargo.lock"))
    for script in ["scripts/release.sh", "scripts/package.sh", "Server/scripts/set-version.sh"] {
        try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: dir.appendingPathComponent(script).path)
    }
    let tailscale = try stubTailscale()
    let bin = URL(fileURLWithPath: String(tailscale.path.split(separator: ":")[0]))
    try write("#!/bin/sh\nexit 0\n", bin.appendingPathComponent("mise"))
    try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: bin.appendingPathComponent("mise").path)
    for args in [["init", "-q"], ["add", "-A"],
                 ["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "init"]] {
        let git = Process()
        git.executableURL = URL(fileURLWithPath: "/usr/bin/git")
        git.arguments = args
        git.currentDirectoryURL = dir
        try git.run()
        git.waitUntilExit()
    }
    return (dir, tailscale.path)
}

private func release(in repo: (dir: URL, path: String), _ args: [String], localRoot: URL) throws -> Run {
    let notes = try tempDir().appendingPathComponent("notes.md")   // outside the repo: only what a test adds is dirty
    try write("Notes.\n", notes)
    let p = Process()
    p.executableURL = URL(fileURLWithPath: "/bin/sh")
    p.arguments = [repo.dir.appendingPathComponent("scripts/release.sh").path, "--local", "--notes", notes.path] + args
    p.currentDirectoryURL = repo.dir
    p.environment = ["PATH": repo.path, "HOME": NSTemporaryDirectory(), "ZETTY_LOCAL_RELEASES": localRoot.path]
    let out = Pipe(), err = Pipe()
    p.standardOutput = out
    p.standardError = err
    try p.run()
    let o = out.fileHandleForReading.readDataToEndOfFile()
    let e = err.fileHandleForReading.readDataToEndOfFile()
    p.waitUntilExit()
    return Run(status: p.terminationStatus, out: String(decoding: o, as: UTF8.self), err: String(decoding: e, as: UTF8.self))
}

// A local release is cut from a commit (Glen, 2026-12-24: "commit all then
// local release"): the build stamp names it, and the exit trap's
// `git checkout` of the version files would throw away edits in them.
@Test func aLocalReleaseStillRefusesADirtyWorkingTree() throws {
    let repo = try releaseRepo()
    try write("uncommitted\n", repo.dir.appendingPathComponent("wip.txt"))
    let r = try release(in: repo, ["patch", "--dry-run"], localRoot: try tempDir())
    #expect(r.status != 0)
    #expect(r.err.contains("working tree is dirty"), "\(r.err)")
}

// Project.swift keeps the public version (the bump is never committed), so
// `patch` counts from the newest local release when that is ahead.
@Test func aLocalPatchCountsFromTheNewestLocalRelease() throws {
    let repo = try releaseRepo()
    let root = try tempDir()
    try write(#"{"tag_name": "v0.1.65", "assets": []}"#, root.appendingPathComponent("release.json"))
    let r = try release(in: repo, ["patch", "--dry-run"], localRoot: root)
    #expect(r.status == 0, "\(r.err)")
    #expect(r.out.contains("0.1.64 -> 0.1.66"), "\(r.out)")
}

@Test func aLocalPatchWithNoLocalReleaseCountsFromProjectSwift() throws {
    let repo = try releaseRepo()
    let r = try release(in: repo, ["patch", "--dry-run"], localRoot: try tempDir())
    #expect(r.status == 0, "\(r.err)")
    #expect(r.out.contains("0.1.64 -> 0.1.65"), "\(r.out)")
}
