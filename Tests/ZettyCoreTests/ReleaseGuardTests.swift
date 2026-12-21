import Foundation
import Testing

// Source-level guards for bug classes that shipped once and must not again.
// Each reads the repository's own files, so a new occurrence fails `swift
// test` (and so every release, which requires it) with the reason attached.

private let repo = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()   // ZettyCoreTests
    .deletingLastPathComponent()   // Tests
    .deletingLastPathComponent()   // repo root

private func sources(under folders: [String], extensions: Set<String>) -> [(path: String, text: String)] {
    var found: [(String, String)] = []
    for folder in folders {
        let root = repo.appendingPathComponent(folder)
        guard let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) else { continue }
        for case let url as URL in walker where extensions.contains(url.pathExtension) {
            guard !url.lastPathComponent.hasSuffix("_test.go"),
                  let text = try? String(contentsOf: url, encoding: .utf8) else { continue }
            found.append((String(url.path.dropFirst(repo.path.count + 1)), text))
        }
    }
    return found
}

/// Every file git tracks with one of `extensions`: what the public
/// repository publishes. Empty if git can't list them (the caller checks).
private func trackedFiles(extensions: Set<String>) -> [(path: String, text: String)] {
    let git = Process()
    git.executableURL = URL(fileURLWithPath: "/usr/bin/git")
    git.arguments = ["-C", repo.path, "ls-files", "-z"]
    let out = Pipe()
    git.standardOutput = out
    git.standardError = FileHandle.nullDevice
    guard (try? git.run()) != nil else { return [] }
    let listing = out.fileHandleForReading.readDataToEndOfFile()
    git.waitUntilExit()
    guard git.terminationStatus == 0 else { return [] }
    return listing.split(separator: 0).compactMap { raw in
        let path = String(decoding: raw, as: UTF8.self)
        guard extensions.contains((path as NSString).pathExtension),
              let text = try? String(contentsOf: repo.appendingPathComponent(path), encoding: .utf8) else { return nil }
        return (path, text)
    }
}

/// Code lines only: a mention in a comment is not a call.
private func codeLines(_ text: String) -> [String] {
    text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init).filter {
        let trimmed = $0.trimmingCharacters(in: .whitespaces)
        return !trimmed.hasPrefix("//") && !trimmed.hasPrefix("///") && !trimmed.hasPrefix("*")
    }
}

@Test func theProcessEnvironmentChangesOnlyBeforeTheFirstPane() {
    // libghostty copies `environ` once in ghostty_init and reads that copy for
    // every later pane; a setenv/unsetenv afterwards crashed the laptop in
    // ghostty_surface_new (c16e7db, surfaces-and-memory.md). These are the
    // places allowed to change it, each before the first pane or in the CLI
    // process. A new one needs to prove the same, then be added here.
    let allowed: [String: Int] = [
        "App/Sources/App/main.swift": 1,                      // TERMINFO_DIRS, before NSApplication
        "App/Sources/App/AppDelegate.swift": 1,               // ZETTY, before the first TerminalController
        "App/Sources/App/ModInstaller.swift": 1,              // applyEnvironment's first call only
        "Sources/ZettyCore/Accounts/LaunchEnvironment.swift": 1, // clearInherited, from main.swift
        "Sources/ZettyCore/CLI/ControlCLI.swift": 2,          // the CLI process, right before exec
        "Bridge/tailnet/bridge.go": 5,                        // zt_prepare_env (3 knobs, then libcRestore puts libc back), from main.swift
    ]
    let pattern = try! NSRegularExpression(
        pattern: #"\b(setenv|unsetenv|putenv)\(|os\.Setenv\(|envknob\.Setenv\(|envknob\.SetNoLogsNoSupport\("#)
    var counts: [String: Int] = [:]
    for (path, text) in sources(under: ["App/Sources", "Sources", "Bridge"], extensions: ["swift", "go"]) {
        for line in codeLines(text) {
            let range = NSRange(line.startIndex..., in: line)
            counts[path, default: 0] += pattern.numberOfMatches(in: line, range: range)
        }
    }
    counts = counts.filter { $0.value > 0 }
    #expect(counts == allowed, "process-environment changes moved: \(counts)")
}

@Test func zmxIsNeverListedWithShort() {
    // zmx 1.0's `list --short` leaves out every session of another zmx
    // version; a teardown that listed with it freed live sessions' surfaces
    // (0419953 review). List with the full `list` and parse names from it.
    for (path, text) in sources(under: ["App/Sources", "Sources"], extensions: ["swift"]) {
        for line in codeLines(text) where line.contains("\"--short\"") && line.contains("\"list\"") {
            Issue.record("\(path): \(line.trimmingCharacters(in: .whitespaces))")
        }
    }
}

@Test func stoppingTheControlSocketNeverWaitsForItsQueue() {
    // applicationWillTerminate runs on main and calls ControlSocketServer.stop.
    // While a request handler on the socket queue was inside
    // DispatchQueue.main.sync (`zetty accounts --json`, during `zetty quit`),
    // a stop() that did queue.sync left each waiting on the other: the app
    // logged "quit: reason ordinary" and hung with no socket until killed
    // (b0ed43e install on 2026-11-14). stop() hands the teardown to the queue
    // instead of waiting for it.
    let url = repo.appendingPathComponent("App/Sources/App/ControlSocketServer.swift")
    let text = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
    guard let start = text.range(of: "func stop()"),
          let end = text.range(of: "\n    }\n", range: start.upperBound..<text.endIndex) else {
        Issue.record("ControlSocketServer.stop() not found")
        return
    }
    let body = String(text[start.lowerBound..<end.upperBound])
    for line in codeLines(body) where line.contains(".sync") || line.contains("asyncAndWait") {
        Issue.record("stop() waits for a queue: \(line.trimmingCharacters(in: .whitespaces))")
    }
}

@Test func thePanesFolderNeverComesFromOSC7() {
    // Any program's output can carry OSC 7, and the pane's folder is where a
    // new split's shell starts: `cat` of a file or a remote host picked it
    // for bash and fish panes (security reviews, 2026-11-20 and of
    // 9e58763..cb4df1b). The folder comes from the shell's cwd file or its
    // own process (`CurrentDirectory.choose`), never from OSC 7.
    for file in ["Sources/ZettyCore/Model/CurrentDirectory.swift", "App/Sources/App/TerminalViewController.swift"] {
        let text = (try? String(contentsOf: repo.appendingPathComponent(file), encoding: .utf8)) ?? ""
        #expect(!text.isEmpty, "\(file) is missing")
        let offending = codeLines(text).filter { $0.lowercased().contains("osc7") }
        #expect(offending.isEmpty, "\(file) reads OSC 7 into the pane's folder: \(offending)")
    }
}

@Test func noTailnetAddressInPublishedDocsOrScripts() {
    // The repository is public. A rule file named a Mac's SSH login and
    // Tailscale address (100.64.0.0/10) as the e2e peer (pre-release security
    // review of v0.1.64..58a3a58). Say "the other Mac's Tailscale address"
    // instead; the address itself stays on the machine that uses it.
    let pattern = try! NSRegularExpression(
        pattern: #"\b100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.\d{1,3}\.\d{1,3}\b"#)
    // What git tracks is what publishes; an untracked working plan doesn't.
    let files = trackedFiles(extensions: ["md", "sh", "txt"])
    #expect(files.count > 5, "the docs weren't found")
    // Every published text file, not a list of folders that misses new ones
    // (bug sweep of f01adb5: these three were tracked and never read).
    let scanned = Set(files.map(\.path))
    for published in ["CONTRIBUTING.md", ".agents/MEMORY.md", ".claude/skills/verify/SKILL.md"] {
        #expect(scanned.contains(published), "\(published) is published but not scanned")
    }
    for (path, text) in files {
        for line in text.split(separator: "\n").map(String.init)
        where pattern.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)) != nil {
            Issue.record("\(path) names a tailnet address: \(line.trimmingCharacters(in: .whitespaces))")
        }
    }
}

@Test func noTaskLocalHoldsAFunctionType() {
    // Binding a @TaskLocal whose type is a function (`(@Sendable (A) -> B)?`)
    // with withValue crashed every optimized build (SIGSEGV in
    // swift_task_localValuePushImpl, Swift 6.3): `zetty remote run` died in
    // the release app while Debug and every test passed (2026-12-21). Wrap
    // the function in a struct, as ControlTransport and HelpSink do.
    let declaration = try! NSRegularExpression(pattern: #"@TaskLocal\b[^=]*?:\s*\(*\s*(@\w+\s+)*\([^)]*\)\s*(async\s+)?(throws\s+)?->"#)
    for (path, text) in sources(under: ["App/Sources", "Sources"], extensions: ["swift"]) {
        for line in codeLines(text) where line.contains("@TaskLocal") {
            let range = NSRange(line.startIndex..., in: line)
            if declaration.firstMatch(in: line, range: range) != nil {
                Issue.record("\(path): \(line.trimmingCharacters(in: .whitespaces))")
            }
        }
    }
}

@Test func theServerMovesWithTheAppsVersion() throws {
    // Glen's ruling (2026-12-21): the server's version is the app's, so a
    // release's tarballs and bundled zettyd say which Zetty they came with,
    // and every release reaches boxes that compare versions (`zettyd update`
    // answers "already at" otherwise). scripts/release.sh moves both through
    // Server/scripts/set-version.sh.
    let project = try String(contentsOf: repo.appendingPathComponent("Project.swift"), encoding: .utf8)
    let cargo = try String(contentsOf: repo.appendingPathComponent("Server/Cargo.toml"), encoding: .utf8)
    let app = project.firstMatch(of: /"CFBundleShortVersionString": "([0-9.]+)"/)?.output.1
    let server = cargo.firstMatch(of: /\[workspace\.package\]\s*\nversion = "([0-9.]+)"/)?.output.1
    #expect(app != nil && server != nil)
    #expect(app.map(String.init) == server.map(String.init), "Project.swift is \(app ?? "?"), Server/Cargo.toml is \(server ?? "?")")
}
