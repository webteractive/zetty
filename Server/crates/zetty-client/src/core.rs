//! The app's core behind `zcore_*`: the agent core (`zetty-agent-core`)
//! and the config core (`zetty-config`), each asked in JSON and told apart
//! by the request's `type`. The agent core asks the app, through `host`,
//! for what only it can read or do to its panes; the config core asks it,
//! the same way, to show a question in its window. Events go to
//! `on_event`. After `zcore_close` returns, no callback runs again.

use std::ffi::{CStr, c_char, c_void};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;

use zetty_agent_core::bridge::{
    Core, CoreConfig, CoreReply, CoreRequest, Host, HostReply, HostRequest,
};
use zetty_agent_core::seams::{Event, Events};
use zetty_config::bridge::{ConfigCore, ConfigEvent, ConfigRequest, WindowRequest};
use zetty_config::files::Paths;
use zetty_config::seams::{ConfigEvents, Window};

use crate::{ErrorSlot, arg, c_string};

/// Answers one `HostRequest` (JSON) with a `HostReply` (JSON) it allocated
/// with malloc, or NULL when it cannot; the library frees it.
pub type ZcoreHostCall =
    Option<unsafe extern "C" fn(ctx: *mut c_void, request_json: *const c_char) -> *mut c_char>;
/// One `CoreEvent` (JSON), valid only during the call.
pub type ZcoreOnEvent = Option<unsafe extern "C" fn(ctx: *mut c_void, event_json: *const c_char)>;
/// One reply (JSON), or `error` when the request could not be read.
pub type ZcoreOnReply =
    Option<unsafe extern "C" fn(ctx: *mut c_void, reply_json: *const c_char, error: *const c_char)>;

unsafe extern "C" {
    fn free(p: *mut c_void);
}

/// The caller's context pointer, carried to the core's threads.
#[derive(Clone, Copy)]
struct Ctx(*mut c_void);
// SAFETY: the header's contract: the context is usable from any thread
// until `zcore_close` returns, after which it is never touched.
unsafe impl Send for Ctx {}
unsafe impl Sync for Ctx {}

/// The callbacks, cut off at close: every call holds the read lock, close
/// takes the write lock, so it waits out a callback that is running and no
/// other starts after it.
struct Callbacks {
    open: RwLock<bool>,
    host: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
    on_event: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
    ctx: Ctx,
}

impl Callbacks {
    /// The host's answer to one request (JSON), none when closed or it has
    /// none.
    fn ask_host(&self, json: String) -> Option<String> {
        let open = self.open.read().unwrap_or_else(|e| e.into_inner());
        if !*open {
            return None;
        }
        let json = std::ffi::CString::new(json).ok()?;
        // SAFETY: the header's contract for `host`; open, so ctx is live.
        let reply = unsafe { (self.host)(self.ctx.0, json.as_ptr()) };
        if reply.is_null() {
            return None;
        }
        // SAFETY: a NUL-terminated string the host allocated with malloc,
        // read once and freed once.
        let text = unsafe { CStr::from_ptr(reply) }
            .to_str()
            .ok()
            .map(str::to_owned);
        unsafe { free(reply as *mut c_void) };
        text
    }

    /// One event (JSON) to `on_event`, unless closed.
    fn tell(&self, json: String) {
        let open = self.open.read().unwrap_or_else(|e| e.into_inner());
        let (true, Some(on_event)) = (*open, self.on_event) else {
            return;
        };
        let Ok(json) = std::ffi::CString::new(json) else {
            return;
        };
        // SAFETY: the header's contract for `on_event`; open, so ctx is live.
        unsafe { on_event(self.ctx.0, json.as_ptr()) };
    }
}

impl Host for Callbacks {
    fn call(&self, request: &HostRequest) -> Option<HostReply> {
        let text = self.ask_host(serde_json::to_string(request).ok()?)?;
        serde_json::from_str(&text).ok()
    }
}

impl Events for Callbacks {
    fn emit(&self, event: Event) {
        if let Ok(json) = serde_json::to_string(&event) {
            self.tell(json);
        }
    }
}

/// The host is sent `{"type":"window","ask":N,"request":{…}}` and answers
/// `{"type":"shown"}` at once; the person's answer comes later, as a
/// `window_answer` request.
impl Window for Callbacks {
    fn ask(&self, ask: u64, request: &WindowRequest) -> bool {
        let json = serde_json::json!({"type": "window", "ask": ask, "request": request});
        let Some(text) = self.ask_host(json.to_string()) else {
            return false;
        };
        serde_json::from_str::<serde_json::Value>(&text).is_ok_and(|v| v["type"] == "shown")
    }
}

impl ConfigEvents for Callbacks {
    fn emit(&self, event: ConfigEvent) {
        if let Ok(json) = serde_json::to_string(&event) {
            self.tell(json);
        }
    }
}

/// An open core.
pub struct ZcCore {
    cores: Arc<Cores>,
    callbacks: Arc<Callbacks>,
    /// The threads `zcore_call_async` started, joined at close.
    calls: Mutex<Vec<JoinHandle<()>>>,
}

/// The two cores one handle carries.
struct Cores {
    agent: Core,
    config: ConfigCore,
}

fn answer(cores: &Cores, request: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(request).map_err(|e| format!("not a core request: {e}"))?;
    let is_config = value["type"]
        .as_str()
        .is_some_and(|t| ConfigRequest::TYPES.contains(&t));
    if is_config {
        let request: ConfigRequest =
            serde_json::from_value(value).map_err(|e| format!("not a config request: {e}"))?;
        return serde_json::to_string(&cores.config.call(request)).map_err(|e| e.to_string());
    }
    let request: CoreRequest =
        serde_json::from_value(value).map_err(|e| format!("not a core request: {e}"))?;
    let reply: CoreReply = cores.agent.call(request);
    serde_json::to_string(&reply).map_err(|e| e.to_string())
}

/// Opens the core with `config_json` (`bridge::CoreConfig`). NULL on
/// failure, with `*error` set when `error` is not NULL.
///
/// # Safety
/// `config_json` is NULL or NUL-terminated; `host` and `on_event` keep the
/// header's contract with `ctx` until `zcore_close` returns; `error` is
/// NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zcore_open(
    config_json: *const c_char,
    host: ZcoreHostCall,
    on_event: ZcoreOnEvent,
    ctx: *mut c_void,
    error: *mut *mut c_char,
) -> *mut ZcCore {
    // SAFETY: this function's contract.
    let error = unsafe { ErrorSlot::new(error) };
    // SAFETY: this function's contract.
    let config = match unsafe { arg(config_json, "config") } {
        Ok(c) => c,
        Err(e) => return error.fail(&e),
    };
    let config: CoreConfig = match serde_json::from_str(config) {
        Ok(c) => c,
        Err(e) => return error.fail(&format!("not a core config: {e}")),
    };
    let Some(host) = host else {
        return error.fail("no host callback given");
    };
    let callbacks = Arc::new(Callbacks {
        open: RwLock::new(true),
        host,
        on_event,
        ctx: Ctx(ctx),
    });
    let defaults = Paths::current();
    let paths = Paths {
        config_file: config.config_file.clone().unwrap_or(defaults.config_file),
        app_support: config.app_support.clone().unwrap_or(defaults.app_support),
        home: config.home.clone(),
    };
    let config_core = ConfigCore::open(paths, callbacks.clone(), callbacks.clone());
    let agent = Core::open(config, callbacks.clone(), callbacks.clone());
    Box::into_raw(Box::new(ZcCore {
        cores: Arc::new(Cores {
            agent,
            config: config_core,
        }),
        callbacks,
        calls: Mutex::new(Vec::new()),
    }))
}

/// Answers `request_json` (an agent `CoreRequest` or a `ConfigRequest`)
/// with a reply the caller frees with `zc_string_free`. A pure config
/// request touches no file and no lock and may run on the main thread;
/// the rest block on files or the host: never on the main thread. NULL,
/// with `*error` set, when the request cannot be read.
///
/// # Safety
/// `core` is NULL or open; `request_json` is NULL or NUL-terminated;
/// `error` is NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zcore_call(
    core: *mut ZcCore,
    request_json: *const c_char,
    error: *mut *mut c_char,
) -> *mut c_char {
    // SAFETY: this function's contract.
    let error = unsafe { ErrorSlot::new(error) };
    if core.is_null() {
        return error.fail("no core given");
    }
    // SAFETY: open, by this function's contract.
    let core = unsafe { &*core };
    // SAFETY: this function's contract.
    let request = match unsafe { arg(request_json, "request") } {
        Ok(r) => r,
        Err(e) => return error.fail(&e),
    };
    match answer(&core.cores, request) {
        Ok(reply) => c_string(&reply),
        Err(e) => error.fail(&e),
    }
}

/// Answers `request_json` on a core thread: `done` gets the reply, or the
/// error, once, before `zcore_close` returns. False (and `done` is never
/// called) when the arguments are not usable.
///
/// # Safety
/// `core` is NULL or open; `request_json` is NULL or NUL-terminated; `done`
/// may run on any thread with `done_ctx` until `zcore_close` returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zcore_call_async(
    core: *mut ZcCore,
    request_json: *const c_char,
    done: ZcoreOnReply,
    done_ctx: *mut c_void,
) -> bool {
    let (false, Some(done)) = (core.is_null(), done) else {
        return false;
    };
    // SAFETY: open, by this function's contract.
    let zc = unsafe { &*core };
    // SAFETY: this function's contract.
    let Ok(request) = (unsafe { arg(request_json, "request") }).map(str::to_owned) else {
        return false;
    };
    let (core, ctx) = (zc.cores.clone(), Ctx(done_ctx));
    let thread = std::thread::Builder::new()
        .name("zetty-core-call".into())
        .spawn(move || {
            let ctx = ctx;
            let (reply, failure) = match answer(&core, &request) {
                Ok(r) => (std::ffi::CString::new(r).ok(), None),
                Err(e) => (None, std::ffi::CString::new(e).ok()),
            };
            let ptr =
                |s: &Option<std::ffi::CString>| s.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
            // SAFETY: this function's contract for `done`.
            unsafe { done(ctx.0, ptr(&reply), ptr(&failure)) };
        });
    match thread {
        Ok(t) => {
            let mut calls = zc.calls.lock().unwrap_or_else(|e| e.into_inner());
            calls.retain(|t| !t.is_finished());
            calls.push(t);
            true
        }
        Err(_) => false,
    }
}

/// Stops the core's jobs, waits for every answer `zcore_call_async` owes
/// and every callback running, and frees it. No callback runs after it
/// returns.
///
/// # Safety
/// `core` is NULL or open, closed once, after every other call on it
/// returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn zcore_close(core: *mut ZcCore) {
    if core.is_null() {
        return;
    }
    // SAFETY: this function's contract: ours, once.
    let zc = unsafe { Box::from_raw(core) };
    // First, so a call waiting on the window's answer returns (declined).
    zc.cores.config.shutdown();
    let calls = std::mem::take(&mut *zc.calls.lock().unwrap_or_else(|e| e.into_inner()));
    for t in calls {
        let _ = t.join();
    }
    zc.cores.agent.shutdown();
    *zc.callbacks.open.write().unwrap_or_else(|e| e.into_inner()) = false;
}
