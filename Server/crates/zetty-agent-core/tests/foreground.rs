//! What is in front of a pane: the app's `ForegroundProcessTests`, case for
//! case (the zmx-list parsing cases stay with the app, which keeps zmx).

use std::collections::BTreeMap;

use zetty_agent_core::foreground::{
    PaneForeground, ProcessTable, front_from_holder, is_shell_name, tool_name,
};

// Trimmed real `ps -axo` output: a codex TUI in the foreground of ttys026,
// MCP helpers in background groups, root shell idle.
const PS_SAMPLE: &str = "\
64617 1 64617 S+ ttys026 0:01.00 1024 codex
64685 1 64685 S ttys026 0:01.00 1024 npm exec @playwright/mcp@latest
64687 1 64687 S ttys026 0:01.00 1024 ./SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient
94059 1 94059 Ss ttys026 0:01.00 1024 -zsh
11111 1 11111 S+ ttys027 0:01.00 1024 vim
22222 1 22222 Ss ttys027 0:01.00 1024 -zsh
33333 1 33333 Ss+ ttys028 0:01.00 1024 -zsh
44444 1 44444 S ?? 0:01.00 1024 some-daemon";

fn command(pid: i32, ps: &str) -> Option<String> {
    ProcessTable::parse(ps).command(pid)
}

#[test]
fn foreground_resolves_the_foreground_group_leader() {
    assert_eq!(command(94059, PS_SAMPLE).as_deref(), Some("codex"));
    assert_eq!(command(22222, PS_SAMPLE).as_deref(), Some("vim"));
}

#[test]
fn foreground_ignores_an_idle_shell_in_front() {
    assert_eq!(command(33333, PS_SAMPLE), None);
    assert_eq!(
        ProcessTable::parse(PS_SAMPLE).foreground(33333),
        PaneForeground::Shell
    );
}

#[test]
fn foreground_is_none_for_an_unknown_pid_or_no_tty() {
    assert_eq!(command(99999, PS_SAMPLE), None);
    assert_eq!(command(44444, PS_SAMPLE), None);
    let t = ProcessTable::parse(PS_SAMPLE);
    assert_eq!(t.foreground(99999), PaneForeground::Unknown);
    assert_eq!(t.foreground(44444), PaneForeground::Unknown);
}

#[test]
fn a_tool_in_front_carries_its_pid() {
    assert_eq!(
        ProcessTable::parse(PS_SAMPLE).foreground(94059),
        PaneForeground::Tool {
            name: "codex".into(),
            pid: 64617
        }
    );
}

#[test]
fn an_unreaped_leader_is_unknown() {
    let ps = "100 1 100 Ss ttys050 0:01.00 1024 -zsh\n101 100 101 Z+ ttys050 0:00.00 0 (claude)";
    assert_eq!(
        ProcessTable::parse(ps).foreground(100),
        PaneForeground::Unknown
    );
}

#[test]
fn foreground_resolves_interpreter_scripts_to_the_script_name() {
    let sample = "\
300 1 300 S+ ttys031 0:01.00 1024 /Users/me/.hermes/venv/bin/python3 /Users/me/.hermes/venv/bin/hermes
400 1 400 Ss ttys031 0:01.00 1024 -zsh
500 1 500 S+ ttys032 0:01.00 1024 /usr/local/bin/node --max-old-space-size=4096 /opt/tools/mytool
600 1 600 Ss ttys032 0:01.00 1024 -zsh
700 1 700 S+ ttys033 0:01.00 1024 python3 -m hermes
800 1 800 Ss ttys033 0:01.00 1024 -zsh";
    assert_eq!(command(400, sample).as_deref(), Some("hermes"));
    assert_eq!(command(600, sample).as_deref(), Some("mytool"));
    assert_eq!(command(800, sample).as_deref(), Some("hermes"));
}

#[test]
fn a_bare_interpreter_keeps_its_own_name() {
    let sample = "100 1 100 S+ ttys034 0:01.00 1024 /usr/bin/python3\n200 1 200 Ss ttys034 0:01.00 1024 -zsh";
    assert_eq!(command(200, sample).as_deref(), Some("python3"));
}

#[test]
fn foreground_strips_paths_to_basenames() {
    let sample = "100 1 100 S+ ttys030 0:01.00 1024 /opt/homebrew/bin/htop\n200 1 200 Ss ttys030 0:01.00 1024 -zsh";
    assert_eq!(command(200, sample).as_deref(), Some("htop"));
}

#[test]
fn a_shell_at_its_prompt_with_jobs_on_its_terminal_has_jobs() {
    let sample = "\
100 1 100 Ss+ ttys040 0:01.00 1024 -zsh
101 100 101 S ttys040 0:01.00 1024 node /x/node_modules/.bin/vite
200 1 200 Ss+ ttys041 0:01.00 1024 -zsh
201 200 201 T ttys041 0:01.00 1024 vim notes.md
300 1 300 Ss+ ttys042 0:01.00 1024 -zsh
400 1 400 Ss+ ttys043 0:01.00 1024 -zsh
401 400 401 Z ttys043 0:00.00 0 (sleep)
500 1 500 Ss ttys044 0:01.00 1024 -zsh
501 500 501 S+ ttys044 0:01.00 1024 vim";
    let t = ProcessTable::parse(sample);
    assert!(t.shell_has_jobs(100));
    assert!(t.shell_has_jobs(200));
    assert!(!t.shell_has_jobs(300));
    assert!(!t.shell_has_jobs(400));
    assert!(!t.shell_has_jobs(500));
    assert!(!t.shell_has_jobs(999));
}

// Real rows from a Claude pane (claude 2.1.292), paths shortened.
const AGENT_HELPERS: &str = "\
30938 30937 30938 Ss ttys010 0:00.48 496 -zsh
94650 30938 94650 S+ ttys010 14:18.75 300912 claude --name app
1037 94650 94650 S+ ttys010 0:01.28 1968 /Applications/Xcode.app/Contents/Developer/usr/bin/sourcekit-lsp
83541 94650 94650 S+ ttys010 0:00.01 1712 caffeinate -i -t 300
94691 94650 94650 S+ ttys010 0:01.55 3648 npm exec mcp-remote https://example.com/mcp
95115 94691 94650 S+ ttys010 0:00.93 2672 node /Users/me/.npm/_npx/x/node_modules/.bin/mcp-remote https://example.com/mcp";

const AGENT_TASK: &str = "\
84628 94650 84628 Ss ?? 0:00.01 1232 /bin/zsh -c source /Users/me/.claude/shell-snapshots/snapshot-zsh-1.sh 2>/dev/null || true && eval 'npm run dev'
84629 84628 84628 S ?? 0:00.00 448 node server.js";

const HELPER_BROWSER: &str = "\
60001 94691 60001 Ss ?? 0:03.00 90000 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome --remote-debugging-pipe
60002 60001 60001 S ?? 0:01.00 40000 /Applications/Google Chrome.app/Contents/Frameworks/Helper --type=renderer";

#[test]
fn an_agent_with_only_its_helpers_has_no_background_work() {
    assert!(!ProcessTable::parse(AGENT_HELPERS).detached_work(30938));
}

#[test]
fn a_command_the_agent_left_running_is_background_work() {
    assert!(ProcessTable::parse(&format!("{AGENT_HELPERS}\n{AGENT_TASK}")).detached_work(30938));
}

#[test]
fn someone_elses_detached_process_is_not_this_agents() {
    let stranger = "70001 1 70001 Ss ?? 0:00.01 1232 /bin/zsh -c eval 'npm run dev'";
    assert!(!ProcessTable::parse(&format!("{AGENT_HELPERS}\n{stranger}")).detached_work(30938));
}

#[test]
fn helpers_in_their_own_group_on_the_terminal_are_not_background_work() {
    let codex = "\
94059 94058 94059 Ss ttys026 0:01.00 1024 -zsh
64617 94059 64617 S+ ttys026 0:01.00 1024 codex
64685 64617 64685 S ttys026 0:01.00 1024 npm exec @playwright/mcp@latest";
    assert!(!ProcessTable::parse(codex).detached_work(94059));
}

#[test]
fn an_idle_shell_or_an_unknown_pane_has_no_background_work() {
    let t = ProcessTable::parse(PS_SAMPLE);
    assert!(!t.detached_work(33333));
    assert!(!t.detached_work(99999));
}

#[test]
fn a_helpers_detached_browser_is_not_the_agents_work() {
    assert!(
        !ProcessTable::parse(&format!("{AGENT_HELPERS}\n{HELPER_BROWSER}")).detached_work(30938)
    );
}

#[test]
fn every_session_is_read_from_one_snapshot() {
    let pids = BTreeMap::from([
        ("zetty-codex".to_string(), 94059),
        ("zetty-vim".to_string(), 22222),
        ("zetty-idle".to_string(), 33333),
        ("zetty-gone".to_string(), 99999),
    ]);
    let t = ProcessTable::parse(PS_SAMPLE);
    let commands: BTreeMap<String, String> = pids
        .iter()
        .map(|(k, &pid)| (k.clone(), t.command(pid).unwrap_or_default()))
        .collect();
    assert_eq!(commands["zetty-codex"], "codex");
    assert_eq!(commands["zetty-vim"], "vim");
    assert_eq!(commands["zetty-idle"], "");
    assert_eq!(commands["zetty-gone"], "");
}

#[test]
fn a_nested_shell_reads_as_the_shell() {
    assert_eq!(
        front_from_holder(Some(900), 800, Some("bash")),
        PaneForeground::Shell
    );
    assert_eq!(
        front_from_holder(Some(800), 800, None),
        PaneForeground::Shell
    );
    assert_eq!(front_from_holder(None, 800, None), PaneForeground::Unknown);
    assert_eq!(
        front_from_holder(Some(900), 800, Some("claude")),
        PaneForeground::Tool {
            name: "claude".into(),
            pid: 900
        }
    );
    // A program whose name could not be read cannot be judged, as in the app.
    assert_eq!(
        front_from_holder(Some(900), 800, None),
        PaneForeground::Unknown
    );
}

#[test]
fn codex_js_is_named_codex_js() {
    assert_eq!(tool_name("node /x/codex.js").as_deref(), Some("codex.js"));
    assert!(is_shell_name("-zsh"));
    assert!(is_shell_name("BASH"));
    assert!(!is_shell_name("claude"));
}

// Linux's ps writes "?" for no terminal where macOS writes "??" (seen in
// the Lima VM, 2026-12-29: a dev server an agent left running went unseen,
// so a hibernate would have ended it without asking).
#[test]
fn a_command_the_agent_left_running_is_background_work_on_linux() {
    let table = "\
3000 2999 3000 Ss pts/3 00:00:00 496 -bash
3010 3000 3010 S+ pts/3 00:01:00 300912 claude --name app
3020 3010 3020 Ss ? 00:00:00 1232 /bin/bash -c eval 'npm run dev'
3021 3020 3020 S ? 00:00:00 448 node server.js";
    let t = ProcessTable::parse(table);
    assert!(t.detached_work(3000));
    let helpers_only = "\
3000 2999 3000 Ss pts/3 00:00:00 496 -bash
3010 3000 3010 S+ pts/3 00:01:00 300912 claude --name app";
    assert!(!ProcessTable::parse(helpers_only).detached_work(3000));
}

// A process with no terminal is no pane's session, on Linux as on macOS.
#[test]
fn a_session_with_no_terminal_reads_as_unknown_on_linux() {
    let table = "4000 1 4000 Ss ? 00:00:00 496 -bash";
    assert_eq!(
        ProcessTable::parse(table).foreground(4000),
        PaneForeground::Unknown
    );
}

// A pane whose command was exec'd in place of the shell (`exec claude`, or a
// pane command that is not a shell) has the session's own group in front:
// its name says what it is (final review, Important 8).
#[test]
fn a_program_execd_in_place_of_the_shell_is_not_the_shell() {
    assert_eq!(
        front_from_holder(Some(100), 100, Some("claude")),
        PaneForeground::Tool {
            name: "claude".into(),
            pid: 100
        }
    );
    assert_eq!(
        front_from_holder(Some(100), 100, Some("zsh")),
        PaneForeground::Shell
    );
    assert_eq!(
        front_from_holder(Some(100), 100, None),
        PaneForeground::Shell
    );
}
