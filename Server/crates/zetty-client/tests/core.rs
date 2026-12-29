//! The agent core behind `zcore_*`: opened with host callbacks, asked in
//! JSON, answering in JSON and telling its events through the callback.

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use zetty_client::{ZcCore, zc_string_free, zcore_call, zcore_call_async, zcore_close, zcore_open};

const PANE: &str = "1A2B3C4D-0000-4000-8000-000000000001";
const SHELL: &str = "100 1 100 Ss+ ttys001 0:00.01 1000 -zsh";
const SHELL_BEHIND: &str = "100 1 100 Ss ttys001 0:00.01 1000 -zsh";
const CLAUDE: &str = "200 100 200 S+ ttys001 0:01.00 5000 claude";

/// What the scripted host saw and answers with.
#[derive(Default)]
struct Host {
    events: Mutex<Vec<String>>,
    kills: AtomicUsize,
    sent: Mutex<Vec<String>>,
    /// The agent is in front: before the kill, and again once a line is typed.
    claude_up: Mutex<bool>,
    /// How long a process-table read takes.
    ps_delay: Mutex<Duration>,
    replies: AtomicUsize,
    /// What the prompt box holds; empty for none.
    draft: Mutex<String>,
}

fn malloced(s: &str) -> *mut c_char {
    let c = CString::new(s).unwrap();
    let bytes = c.as_bytes_with_nul();
    // SAFETY: a fresh allocation of the right size, filled before use.
    unsafe {
        let p = libc::malloc(bytes.len()) as *mut c_char;
        std::ptr::copy_nonoverlapping(bytes.as_ptr() as *const c_char, p, bytes.len());
        p
    }
}

fn host_of<'a>(ctx: *mut c_void) -> &'a Host {
    // SAFETY: every test passes a `Host` that outlives its core.
    unsafe { &*(ctx as *const Host) }
}

unsafe extern "C" fn host_call(ctx: *mut c_void, request: *const c_char) -> *mut c_char {
    let host = host_of(ctx);
    // SAFETY: the library passes a NUL-terminated string.
    let req: serde_json::Value =
        serde_json::from_str(unsafe { CStr::from_ptr(request) }.to_str().unwrap()).unwrap();
    let reply = match req["type"].as_str().unwrap() {
        "process_table" => {
            std::thread::sleep(*host.ps_delay.lock().unwrap());
            let output = if *host.claude_up.lock().unwrap() {
                format!("{SHELL_BEHIND}\n{CLAUDE}\n")
            } else {
                format!("{SHELL}\n")
            };
            serde_json::json!({"type": "ps", "output": output})
        }
        "session_pid" => serde_json::json!({"type": "pid", "pid": 100}),
        "screen" => {
            let rule = "─".repeat(40);
            let line = "cd '/w' && claude --resume 'abc'";
            let draft = host.draft.lock().unwrap().clone();
            serde_json::json!({"type": "screen", "vt": format!("➜ w {line}\n{rule}\n❯ {draft}\n{rule}\n")})
        }
        "send" => {
            host.sent
                .lock()
                .unwrap()
                .push(req["text"].as_str().unwrap().to_owned());
            if req["text"].as_str().unwrap().contains("--resume") {
                *host.claude_up.lock().unwrap() = true;
            }
            serde_json::json!({"type": "sent", "ok": true})
        }
        "kill" => {
            host.kills.fetch_add(1, Ordering::SeqCst);
            *host.claude_up.lock().unwrap() = false;
            serde_json::json!({"type": "killed", "ok": true})
        }
        other => panic!("unexpected host request {other}"),
    };
    malloced(&reply.to_string())
}

unsafe extern "C" fn on_event(ctx: *mut c_void, event: *const c_char) {
    // SAFETY: the library passes a NUL-terminated string.
    let e = unsafe { CStr::from_ptr(event) }
        .to_str()
        .unwrap()
        .to_owned();
    host_of(ctx).events.lock().unwrap().push(e);
}

unsafe extern "C" fn on_reply(ctx: *mut c_void, reply: *const c_char, error: *const c_char) {
    assert!(error.is_null());
    assert!(!reply.is_null());
    host_of(ctx).replies.fetch_add(1, Ordering::SeqCst);
}

struct Opened {
    core: *mut ZcCore,
    _dir: tempfile::TempDir,
}

fn open(host: &Host) -> Opened {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let config = serde_json::json!({
        "home": d,
        "handoffs_dir": d.join("handoffs"),
        "transfers_dir": d.join("transfers"),
        "app_accounts": d.join("agent-accounts.json"),
        "server_accounts": d.join("accounts.json"),
    })
    .to_string();
    let config = CString::new(config).unwrap();
    let mut error: *mut c_char = std::ptr::null_mut();
    // SAFETY: valid strings, callbacks and a host that outlives the core.
    let core = unsafe {
        zcore_open(
            config.as_ptr(),
            Some(host_call),
            Some(on_event),
            host as *const Host as *mut c_void,
            &mut error,
        )
    };
    assert!(!core.is_null(), "open failed");
    Opened { core, _dir: dir }
}

fn call(core: *mut ZcCore, request: serde_json::Value) -> serde_json::Value {
    let req = CString::new(request.to_string()).unwrap();
    let mut error: *mut c_char = std::ptr::null_mut();
    // SAFETY: an open core and a valid string.
    let reply = unsafe { zcore_call(core, req.as_ptr(), &mut error) };
    assert!(!reply.is_null(), "call failed");
    // SAFETY: the library's own string, freed once.
    let text = unsafe { CStr::from_ptr(reply) }
        .to_str()
        .unwrap()
        .to_owned();
    unsafe { zc_string_free(reply) };
    serde_json::from_str(&text).unwrap()
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_core_answers_a_board_report() {
    let host = Host::default();
    let o = open(&host);
    let reply = call(
        o.core,
        serde_json::json!({
            "type": "apply_report",
            "report": {"pane": PANE, "harness": "claude", "state": "running", "at": 1.0},
            "replay": false,
        }),
    );
    assert_eq!(reply["type"], "applied", "{reply}");
    assert_eq!(reply["accepted"], true, "{reply}");
    let events = host.events.lock().unwrap().clone();
    assert!(
        events
            .iter()
            .any(|e| e.contains("\"type\":\"agent_status\"") && e.contains(PANE)),
        "{events:?}"
    );
    // SAFETY: every call has returned.
    unsafe { zcore_close(o.core) };
}

#[test]
fn a_restart_drives_the_host_pane() {
    let host = Host::default();
    *host.claude_up.lock().unwrap() = true;
    let o = open(&host);
    let reply = call(
        o.core,
        serde_json::json!({
            "type": "restart",
            "facts": {
                "pane": PANE,
                "harness": "claude",
                "status": "idle",
                "session": {"id": "abc", "cwd": "/w"},
                "cwd": "/w",
            },
            "session": "zetty-x",
            "force": false,
            "keeping_input": false,
        }),
    );
    assert_eq!(reply["type"], "started", "{reply}");
    wait_for("the restart to finish", 20, || {
        host.events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.contains("job_finished"))
    });
    let events = host.events.lock().unwrap().clone();
    assert!(
        events
            .iter()
            .any(|e| e.contains("job_finished") && e.contains("\"back\"")),
        "{events:?}"
    );
    assert_eq!(host.kills.load(Ordering::SeqCst), 1);
    let sent = host.sent.lock().unwrap().clone();
    assert!(
        sent.iter().any(|s| s.contains("claude --resume 'abc'")),
        "{sent:?}"
    );
    // SAFETY: every call has returned.
    unsafe { zcore_close(o.core) };
}

#[test]
fn close_joins_the_core_threads() {
    let host = Host::default();
    *host.ps_delay.lock().unwrap() = Duration::from_millis(300);
    let o = open(&host);
    let req = CString::new(
        serde_json::json!({
            "type": "busy",
            "panes": [{"pane": PANE, "session_pid": 100}],
            "hibernating": false,
        })
        .to_string(),
    )
    .unwrap();
    // SAFETY: an open core, a valid string and a host that outlives it.
    let queued = unsafe {
        zcore_call_async(
            o.core,
            req.as_ptr(),
            Some(on_reply),
            &host as *const Host as *mut c_void,
        )
    };
    assert!(queued);
    // SAFETY: every synchronous call has returned.
    unsafe { zcore_close(o.core) };
    assert_eq!(
        host.replies.load(Ordering::SeqCst),
        1,
        "the answer came after close returned"
    );
}

#[test]
fn null_is_an_error_not_a_crash() {
    let mut error: *mut c_char = std::ptr::null_mut();
    // SAFETY: NULLs are this test's point.
    let core = unsafe {
        zcore_open(
            std::ptr::null(),
            None,
            None,
            std::ptr::null_mut(),
            &mut error,
        )
    };
    assert!(core.is_null());
    assert!(!error.is_null());
    // SAFETY: the library's own string.
    unsafe { zc_string_free(error) };
    let req = CString::new("{}").unwrap();
    // SAFETY: a NULL core is refused.
    let reply = unsafe { zcore_call(std::ptr::null_mut(), req.as_ptr(), &mut error) };
    assert!(reply.is_null());
    unsafe { zc_string_free(error) };
}

#[test]
fn a_report_answers_with_the_panes_agent() {
    let host = Host::default();
    let o = open(&host);
    let reply = call(
        o.core,
        serde_json::json!({
            "type": "apply_report",
            "report": {"pane": PANE, "harness": "claude", "state": "running", "at": 1.0,
                       "session": "conv-1", "cwd": "/w"},
            "replay": false,
        }),
    );
    assert_eq!(reply["agent"]["harness"], "claude", "{reply}");
    assert_eq!(reply["agent"]["state"], "running", "{reply}");
    assert_eq!(reply["agent"]["session"], "conv-1", "{reply}");
    let events = host.events.lock().unwrap().clone();
    assert!(
        events
            .iter()
            .any(|e| e.contains("\"agent_status\"") && e.contains("\"conv-1\"")),
        "the event carries the agent too: {events:?}"
    );
    // SAFETY: every call has returned.
    unsafe { zcore_close(o.core) };
}

#[test]
fn a_pruned_pane_is_forgotten_and_a_finish_is_posted_once() {
    let host = Host::default();
    let o = open(&host);
    let report = |state: &str, at: f64| {
        serde_json::json!({
            "type": "apply_report",
            "report": {"pane": PANE, "harness": "claude", "state": state, "at": at},
            "replay": false,
        })
    };
    call(o.core, report("idle", 1.0));
    let finish = serde_json::json!({"type": "note_finished", "pane": PANE, "at": 2.0});
    let first = call(o.core, finish.clone());
    assert_eq!(first["type"], "finish_noted", "{first}");
    let second = call(o.core, finish);
    assert_ne!(
        first["post"], second["post"],
        "one banner for one finish: {first} {second}"
    );
    let pruned = call(o.core, serde_json::json!({"type": "prune", "keeping": []}));
    assert_eq!(pruned["type"], "done", "{pruned}");
    let again = call(o.core, report("idle", 0.5));
    assert_eq!(
        again["previous"],
        serde_json::Value::Null,
        "forgotten: {again}"
    );
    // SAFETY: every call has returned.
    unsafe { zcore_close(o.core) };
}

#[test]
fn the_box_is_read_through_the_core() {
    let host = Host::default();
    let o = open(&host);
    let ask =
        serde_json::json!({"type": "box_empty", "session": "zetty-1a2b3c4d", "harness": "claude"});
    assert_eq!(
        call(o.core, ask.clone()),
        serde_json::json!({"type": "box", "empty": true})
    );
    *host.draft.lock().unwrap() = "half a thought".into();
    assert_eq!(
        call(o.core, ask),
        serde_json::json!({"type": "box", "empty": false})
    );
    // SAFETY: opened above, closed once.
    unsafe { zcore_close(o.core) };
}
