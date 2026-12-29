//! The config core behind the same `zcore_*` handle as the agent core: its
//! requests are told apart by `type`, and its trust prompt reaches the app
//! through the host callback as a `window` request.

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

use zetty_client::{ZcCore, zc_string_free, zcore_call, zcore_close, zcore_open};

/// What the host saw: each window request, sent on as it arrives.
struct Host {
    windows: Mutex<mpsc::Sender<serde_json::Value>>,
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

unsafe extern "C" fn host_call(ctx: *mut c_void, request: *const c_char) -> *mut c_char {
    // SAFETY: every test passes a `Host` that outlives its core.
    let host = unsafe { &*(ctx as *const Host) };
    // SAFETY: the library passes a NUL-terminated string.
    let req: serde_json::Value =
        serde_json::from_str(unsafe { CStr::from_ptr(request) }.to_str().unwrap()).unwrap();
    match req["type"].as_str() {
        Some("window") => {
            host.windows.lock().unwrap().send(req).unwrap();
            malloced(r#"{"type":"shown"}"#)
        }
        _ => std::ptr::null_mut(),
    }
}

struct Opened {
    core: *mut ZcCore,
    dir: tempfile::TempDir,
}

fn open(host: &Host) -> Opened {
    let dir = tempfile::tempdir().unwrap();
    let p = |sub: &str| dir.path().join(sub).to_string_lossy().into_owned();
    let config = serde_json::json!({
        "home": p(""),
        "handoffs_dir": p("h"),
        "transfers_dir": p("t"),
        "app_accounts": p("a.json"),
        "server_accounts": p("s.json"),
        "config_file": p("config/zetty/config"),
        "app_support": p("support"),
    })
    .to_string();
    let config = CString::new(config).unwrap();
    let mut error = std::ptr::null_mut();
    // SAFETY: valid arguments; `host` outlives the core.
    let core = unsafe {
        zcore_open(
            config.as_ptr(),
            Some(host_call),
            None,
            host as *const Host as *mut c_void,
            &mut error,
        )
    };
    assert!(!core.is_null());
    Opened { core, dir }
}

#[derive(Clone, Copy)]
struct Core(*mut ZcCore);
// SAFETY: the handle may be called from any thread until it is closed.
unsafe impl Send for Core {}
unsafe impl Sync for Core {}

fn call(core: Core, request: serde_json::Value) -> serde_json::Value {
    let request = CString::new(request.to_string()).unwrap();
    let mut error = std::ptr::null_mut();
    // SAFETY: an open core and a valid request.
    let reply = unsafe { zcore_call(core.0, request.as_ptr(), &mut error) };
    assert!(!reply.is_null());
    // SAFETY: a reply string from the library, freed once.
    let text = unsafe { CStr::from_ptr(reply) }
        .to_str()
        .unwrap()
        .to_owned();
    unsafe { zc_string_free(reply) };
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_config_request_goes_through_zcore_call() {
    let (tx, _rx) = mpsc::channel();
    let host = Host {
        windows: Mutex::new(tx),
    };
    let o = open(&host);
    let core = Core(o.core);
    let described = call(core, serde_json::json!({"type": "describe"}));
    assert_eq!(described["type"], "descriptors");
    assert!(described["app"].as_array().unwrap().len() > 20);
    // A file request uses the paths the config gave.
    let loaded = call(core, serde_json::json!({"type": "load_config"}));
    assert_eq!(loaded["type"], "config", "{loaded}");
    assert!(o.dir.path().join("config/zetty/config").exists());
    // The agent core still answers its own.
    assert_eq!(
        call(core, serde_json::json!({"type": "targets"}))["type"],
        "targets"
    );
    // SAFETY: open, closed once.
    unsafe { zcore_close(o.core) };
}

#[test]
fn a_window_ask_reaches_the_host_callback() {
    let (tx, windows) = mpsc::channel();
    let host = Host {
        windows: Mutex::new(tx),
    };
    let o = open(&host);
    let core = Core(o.core);
    let approve = serde_json::json!({
        "type": "approve_commands",
        "key": "/w",
        "project_name": "web",
        "source": "repo_file",
        "commands": [{"workingDir": ".", "command": "npm run dev"}],
    });
    std::thread::scope(|s| {
        let waiting = s.spawn(move || call(core, approve));
        let window = windows
            .recv_timeout(Duration::from_secs(5))
            .expect("the host was never asked");
        assert_eq!(window["request"]["kind"], "trust_commands", "{window}");
        assert_eq!(window["request"]["project_name"], "web");
        let ask = window["ask"].as_u64().unwrap();
        let answer = serde_json::json!({"type": "window_answer", "ask": ask, "answer": {"kind": "trust", "run": true}});
        assert_eq!(call(core, answer)["type"], "done");
        assert_eq!(
            waiting.join().unwrap(),
            serde_json::json!({"type": "approval", "run": true})
        );
    });
    // SAFETY: open, closed once.
    unsafe { zcore_close(o.core) };
}

/// Closing declines an ask still waiting for its answer rather than hang.
#[test]
fn closing_answers_a_waiting_ask() {
    let (tx, windows) = mpsc::channel();
    let host = Host {
        windows: Mutex::new(tx),
    };
    let o = open(&host);
    let core = Core(o.core);
    let approve = serde_json::json!({
        "type": "approve_commands", "key": "/w", "project_name": "web", "source": "repo_file",
        "commands": [{"workingDir": ".", "command": "make"}],
    });
    let (done, replies) = mpsc::channel::<String>();
    let c = CString::new(approve.to_string()).unwrap();
    unsafe extern "C" fn on_reply(ctx: *mut c_void, reply: *const c_char, error: *const c_char) {
        // SAFETY: the test's sender, alive until close returns.
        let done = unsafe { &*(ctx as *const mpsc::Sender<String>) };
        // SAFETY: one of the two is a NUL-terminated string for the call.
        let text = unsafe { CStr::from_ptr(if reply.is_null() { error } else { reply }) };
        done.send(text.to_str().unwrap().to_owned()).unwrap();
    }
    // SAFETY: valid arguments; `done` outlives the close below.
    assert!(unsafe {
        zetty_client::zcore_call_async(
            core.0,
            c.as_ptr(),
            Some(on_reply),
            &done as *const _ as *mut c_void,
        )
    });
    windows
        .recv_timeout(Duration::from_secs(5))
        .expect("the host was never asked");
    // SAFETY: open, closed once; the async call is the library's to finish.
    unsafe { zcore_close(o.core) };
    let text = replies.recv().unwrap();
    let reply: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert_eq!(reply, serde_json::json!({"type": "approval", "run": false}));
}
