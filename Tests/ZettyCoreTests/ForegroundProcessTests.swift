import Testing
@testable import ZettyCore

// Trimmed real `ps -axo` output in `ProcessTable.psFormat`: a codex TUI in the
// foreground of ttys026, MCP helpers in background groups, root shell idle.
private let psSample = """
64617 1 64617 S+ ttys026 0:01.00 1024 codex
64685 1 64685 S ttys026 0:01.00 1024 npm exec @playwright/mcp@latest
64687 1 64687 S ttys026 0:01.00 1024 ./SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient
94059 1 94059 Ss ttys026 0:01.00 1024 -zsh
11111 1 11111 S+ ttys027 0:01.00 1024 vim
22222 1 22222 Ss ttys027 0:01.00 1024 -zsh
33333 1 33333 Ss+ ttys028 0:01.00 1024 -zsh
44444 1 44444 S ?? 0:01.00 1024 some-daemon
"""

@Test func foregroundResolvesTheForegroundGroupLeader() {
    #expect(ForegroundProcess.command(forSessionPID: 94059, psOutput: psSample) == "codex")
    #expect(ForegroundProcess.command(forSessionPID: 22222, psOutput: psSample) == "vim")
}

@Test func foregroundIgnoresIdleShellInForeground() {
    // ttys028: the shell itself is the foreground group — an idle prompt.
    #expect(ForegroundProcess.command(forSessionPID: 33333, psOutput: psSample) == nil)
}

@Test func foregroundReturnsNilForUnknownPIDOrNoTTY() {
    #expect(ForegroundProcess.command(forSessionPID: 99999, psOutput: psSample) == nil)
    #expect(ForegroundProcess.command(forSessionPID: 44444, psOutput: psSample) == nil)
}

@Test func foregroundResolvesInterpreterScriptsToTheScriptName() {
    // Python/node CLIs report the interpreter as the process; the tool
    // identity is the script (hermes here), skipping any flags.
    let sample = """
    300 1 300 S+ ttys031 0:01.00 1024 /Users/x/.hermes/venv/bin/python3 /Users/x/.hermes/venv/bin/hermes
    400 1 400 Ss ttys031 0:01.00 1024 -zsh
    500 1 500 S+ ttys032 0:01.00 1024 /usr/local/bin/node --max-old-space-size=4096 /opt/tools/mytool
    600 1 600 Ss ttys032 0:01.00 1024 -zsh
    700 1 700 S+ ttys033 0:01.00 1024 python3 -m hermes
    800 1 800 Ss ttys033 0:01.00 1024 -zsh
    """
    #expect(ForegroundProcess.command(forSessionPID: 400, psOutput: sample) == "hermes")
    #expect(ForegroundProcess.command(forSessionPID: 600, psOutput: sample) == "mytool")
    #expect(ForegroundProcess.command(forSessionPID: 800, psOutput: sample) == "hermes")
}

@Test func foregroundBareInterpreterKeepsItsOwnName() {
    // An interactive `python3` REPL has no script — it IS the tool.
    let sample = """
    100 1 100 S+ ttys034 0:01.00 1024 /usr/bin/python3
    200 1 200 Ss ttys034 0:01.00 1024 -zsh
    """
    #expect(ForegroundProcess.command(forSessionPID: 200, psOutput: sample) == "python3")
}

@Test func foregroundStripsPathsToBasenames() {
    let sample = """
    100 1 100 S+ ttys030 0:01.00 1024 /opt/homebrew/bin/htop
    200 1 200 Ss ttys030 0:01.00 1024 -zsh
    """
    #expect(ForegroundProcess.command(forSessionPID: 200, psOutput: sample) == "htop")
}

@Test func aShellAtItsPromptWithJobsOnItsTerminalHasJobs() {
    // ttys040: `npm run dev &` running; ttys041: vim stopped with ^Z;
    // ttys042: nothing but the shell; ttys043: a finished job not yet
    // reaped; ttys044: a program in front, so not a shell at its prompt.
    let sample = """
    100 1 100 Ss+ ttys040 0:01.00 1024 -zsh
    101 100 101 S ttys040 0:01.00 1024 node /x/node_modules/.bin/vite
    200 1 200 Ss+ ttys041 0:01.00 1024 -zsh
    201 200 201 T ttys041 0:01.00 1024 vim notes.md
    300 1 300 Ss+ ttys042 0:01.00 1024 -zsh
    400 1 400 Ss+ ttys043 0:01.00 1024 -zsh
    401 400 401 Z ttys043 0:00.00 0 (sleep)
    500 1 500 Ss ttys044 0:01.00 1024 -zsh
    501 500 501 S+ ttys044 0:01.00 1024 vim
    """
    #expect(ForegroundProcess.shellHasJobs(forSessionPID: 100, psOutput: sample))
    #expect(ForegroundProcess.shellHasJobs(forSessionPID: 200, psOutput: sample))
    #expect(!ForegroundProcess.shellHasJobs(forSessionPID: 300, psOutput: sample))
    #expect(!ForegroundProcess.shellHasJobs(forSessionPID: 400, psOutput: sample))
    #expect(!ForegroundProcess.shellHasJobs(forSessionPID: 500, psOutput: sample))
    #expect(!ForegroundProcess.shellHasJobs(forSessionPID: 999, psOutput: sample))
}

@Test func zmxListPIDsParse() {
    // The foreign line carries an extra `cmd=` token with spaces in it, which
    // is what this case is really for: it must not derail the parse. It is
    // skipped rather than kept — this used to assert supa-zzz survived, which
    // pinned the bug that put other tools' sessions in the task manager.
    let list = "  name=zetty-abc\tpid=123\tclients=1\tcreated=1782977929\tstart_dir=/x\n"
        + "  name=supa-zzz\tpid=456\tclients=1\tcreated=1\tstart_dir=/y\tcmd=/usr/bin/login -flp u\n"
        + "  name=zetty-def\tpid=789\tclients=0\tcreated=2\tstart_dir=/z\n"
    let pids = SessionPersistence.sessionPIDs(fromList: list)
    #expect(pids["zetty-abc"] == 123)
    #expect(pids["supa-zzz"] == nil)
    // The line AFTER the foreign one still parses.
    #expect(pids["zetty-def"] == 789)
}

// MARK: - Foreign sessions

@Test func sessionPIDsIgnoresSessionsThatAreNotOurs() {
    // zmx is shared with other tools (Supacode, Tinker, a hand-rolled
    // `zmx new`), so `zmx list` is NOT a list of Zetty's panes. Keeping a
    // foreign session here puts it in the task manager, where nothing owns it
    // and it therefore renders as an ORPHAN — the one row Zetty kills with no
    // confirmation at all.
    let list = """
      name=tinker-9d5fda29\tpid=18841\tclients=1\tstart_dir=/Users/x/Tinker
      name=zetty-2378a881\tpid=89844\tclients=1\tstart_dir=/Users/x/AI/zetty
      name=scratch\tpid=4242\tclients=0\tstart_dir=/Users/x
    """
    let pids = SessionPersistence.sessionPIDs(fromList: list)
    #expect(pids == ["zetty-2378a881": 89844])
}

@Test func sessionPIDsAgreesWithZettySessionsAboutWhatIsOurs() {
    // The two parse the same output for different callers; a session either
    // belongs to Zetty or it does not, and they must never disagree about
    // which — that disagreement is exactly how a foreign session reached the
    // task manager while the reap correctly left it alone.
    let list = """
      name=tinker-9d5fda29\tpid=18841\tclients=1
      name=zetty-2378a881\tpid=89844\tclients=1
      name=zetty-abd17d72\tpid=3224\tclients=0
    """
    let short = list
        .split(separator: "\n")
        .map { $0.trimmingCharacters(in: .whitespaces) }
        .map { String($0.split(separator: "\t")[0].dropFirst(5)) }
        .joined(separator: "\n")
    #expect(Set(SessionPersistence.sessionPIDs(fromList: list).keys)
            == Set(SessionPersistence.zettySessions(fromList: short)))
}

// MARK: - An agent's background work

// Real `ps` rows from a Claude pane (claude 2.1.292), paths shortened. Its
// helpers, a language server and an MCP bridge, sit on the pane's terminal in
// the agent's own process group. A command it started with the Bash tool is
// a session of its own with no terminal at all.
private let agentHelpers = """
30938 30937 30938 Ss ttys010 0:00.48 496 -zsh
94650 30938 94650 S+ ttys010 14:18.75 300912 claude --name app
1037 94650 94650 S+ ttys010 0:01.28 1968 /Applications/Xcode.app/Contents/Developer/usr/bin/sourcekit-lsp
83541 94650 94650 S+ ttys010 0:00.01 1712 caffeinate -i -t 300
94691 94650 94650 S+ ttys010 0:01.55 3648 npm exec mcp-remote https://example.com/mcp
95115 94691 94650 S+ ttys010 0:00.93 2672 node /Users/me/.npm/_npx/x/node_modules/.bin/mcp-remote https://example.com/mcp
"""

private let agentTask = """
84628 94650 84628 Ss ?? 0:00.01 1232 /bin/zsh -c source /Users/me/.claude/shell-snapshots/snapshot-zsh-1.sh 2>/dev/null || true && eval 'npm run dev'
84629 84628 84628 S ?? 0:00.00 448 node server.js
"""

@Test func anAgentWithOnlyItsHelpersHasNoBackgroundWork() {
    #expect(!ForegroundProcess.hasDetachedWork(forSessionPID: 30938, psOutput: agentHelpers))
}

// The dev server an idle agent left running: hibernate-after must not take it.
@Test func aCommandTheAgentLeftRunningIsBackgroundWork() {
    #expect(ForegroundProcess.hasDetachedWork(forSessionPID: 30938,
                                              psOutput: agentHelpers + "\n" + agentTask))
}

// The CLI's request reading takes this for every session from one snapshot.
@Test func detachedWorkIsReadForEverySessionAtOnce() {
    let pids: [String: Int32] = ["zetty-busy": 30938, "zetty-shell": 33333]
    #expect(ForegroundProcess.detachedWork(forSessionPIDs: pids, psOutput: agentHelpers + "\n" + agentTask)
        == ["zetty-busy"])
    #expect(ForegroundProcess.detachedWork(forSessionPIDs: pids, psOutput: agentHelpers).isEmpty)
}

@Test func someoneElsesDetachedProcessIsNotThisAgents() {
    let stranger = "70001 1 70001 Ss ?? 0:00.01 1232 /bin/zsh -c eval 'npm run dev'"
    #expect(!ForegroundProcess.hasDetachedWork(forSessionPID: 30938,
                                               psOutput: agentHelpers + "\n" + stranger))
}

// Codex keeps its MCP helpers in process groups of their own, but on the
// pane's terminal: a different group alone is not a task.
@Test func helpersInTheirOwnGroupOnTheTerminalAreNotBackgroundWork() {
    let codex = """
    94059 94058 94059 Ss ttys026 0:01.00 1024 -zsh
    64617 94059 64617 S+ ttys026 0:01.00 1024 codex
    64685 64617 64685 S ttys026 0:01.00 1024 npm exec @playwright/mcp@latest
    """
    #expect(!ForegroundProcess.hasDetachedWork(forSessionPID: 94059, psOutput: codex))
}

@Test func anIdleShellOrAnUnknownPaneHasNoBackgroundWork() {
    #expect(!ForegroundProcess.hasDetachedWork(forSessionPID: 33333, psOutput: psSample))
    #expect(!ForegroundProcess.hasDetachedWork(forSessionPID: 99999, psOutput: psSample))
}

// MARK: - A helper's own processes

// A browser an MCP server launched: detached like a task, but it hangs off a
// helper, not off the agent. It is not work the agent is doing, so it must
// not hold the project awake. Hibernating closes it anyway: everything
// beneath a Claude was gone afterwards, even a child in a session of its own
// that ignored TERM and HUP.
private let helperBrowser = """
60001 94691 60001 Ss ?? 0:03.00 90000 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome --remote-debugging-pipe
60002 60001 60001 S ?? 0:01.00 40000 /Applications/Google Chrome.app/Contents/Frameworks/Helper --type=renderer
"""

@Test func aHelpersDetachedBrowserIsNotTheAgentsWork() {
    #expect(!ForegroundProcess.hasDetachedWork(forSessionPID: 30938,
                                               psOutput: agentHelpers + "\n" + helperBrowser))
}

@Test func everySessionIsReadFromOneSnapshot() {
    let commands = ForegroundProcess.commands(
        forSessionPIDs: ["zetty-codex": 94059, "zetty-vim": 22222, "zetty-idle": 33333, "zetty-gone": 99999],
        psOutput: psSample)
    // "" is a reading too: a bare shell, or a session the snapshot does not have.
    #expect(commands == ["zetty-codex": "codex", "zetty-vim": "vim", "zetty-idle": "", "zetty-gone": ""])
}
