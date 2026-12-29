//! The app link: one local connection says `AttachApp` and is the Zetty
//! app from then on. The window verbs any client asks for (`AppRequest`)
//! are pushed to it as `AppCall`s, and its `AppReply` is the caller's
//! answer. Its connection ending fails what it had not answered.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::{mpsc, oneshot};
use zetty_proto::{ErrorCode, Msg};

pub use zetty_proto::APP_CALL_TIMEOUT;

/// What the verb printed, or why it failed and the app's exit status.
type Answer = Result<String, (String, String, Option<i32>)>;

/// A call's app connection, whether it is a `quit`, and its caller.
type Pending = (u64, bool, oneshot::Sender<Answer>);

#[derive(Default)]
pub struct AppLink {
    /// The app's connection, and where its calls go.
    app: Mutex<Option<(u64, mpsc::UnboundedSender<Msg>)>>,
    /// Calls not answered yet: the app connection they went to, and the
    /// caller waiting.
    pending: Mutex<HashMap<u64, Pending>>,
    next_id: AtomicU64,
}

/// How long a call waits for the app: `APP_CALL_TIMEOUT`, which tests
/// shorten with `ZETTY_APP_CALL_MS` (debug builds only).
fn call_timeout(verb: &str) -> std::time::Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("ZETTY_APP_CALL_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return std::time::Duration::from_millis(ms);
    }
    zetty_proto::app_call_timeout(verb)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

impl AppLink {
    /// Makes connection `conn` the app; its calls arrive on the receiver.
    /// One app at a time: the receiver lives as long as its connection,
    /// whose end clears the slot (`detach`, from the connection's guard).
    pub fn attach(&self, conn: u64) -> Result<mpsc::UnboundedReceiver<Msg>, Msg> {
        let mut app = lock(&self.app);
        if app.is_some() {
            return Err(error(
                ErrorCode::Exists,
                "a Zetty app is attached to this server already",
            ));
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *app = Some((conn, tx));
        Ok(rx)
    }

    /// Connection `conn` has ended: if it was the app, every call it had
    /// not answered fails now.
    pub fn detach(&self, conn: u64) {
        {
            let mut app = lock(&self.app);
            if app.as_ref().is_some_and(|(c, _)| *c == conn) {
                *app = None;
            }
        }
        let mut pending = lock(&self.pending);
        let gone: Vec<u64> = pending
            .iter()
            .filter(|(_, (c, _, _))| *c == conn)
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            if let Some((_, quits, caller)) = pending.remove(&id) {
                // The app answers `quit` once it has run, so a refusal
                // reaches the caller; going first is that quit done.
                let _ = caller.send(if quits {
                    Ok(String::new())
                } else {
                    Err((
                        String::new(),
                        "the Zetty app went away before it answered".into(),
                        None,
                    ))
                });
            }
        }
    }

    /// Pushes `msg` to the attached app; false with no app.
    pub fn push(&self, msg: Msg) -> bool {
        lock(&self.app)
            .as_ref()
            .is_some_and(|(_, tx)| tx.send(msg).is_ok())
    }

    /// Whether an app is attached now.
    pub fn attached(&self) -> bool {
        lock(&self.app).is_some()
    }

    pub fn is_app(&self, conn: u64) -> bool {
        lock(&self.app).as_ref().is_some_and(|(c, _)| *c == conn)
    }

    /// Asks the app for `verb`: `AppDone` with what it printed, or its
    /// error.
    pub async fn call(&self, verb: String, args: serde_json::Value, origin: &str) -> Msg {
        let Some((conn, tx)) = lock(&self.app).clone() else {
            return error(
                ErrorCode::Unsupported,
                "no Zetty app is attached to this server",
            );
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer_tx, answer) = oneshot::channel();
        let quits = verb == "quit";
        let verb_name = verb.clone();
        lock(&self.pending).insert(id, (conn, quits, answer_tx));
        let call = Msg::AppCall {
            id,
            verb,
            args,
            origin: origin.to_owned(),
        };
        if tx.send(call).is_err() {
            lock(&self.pending).remove(&id);
            return error(
                ErrorCode::Unsupported,
                "no Zetty app is attached to this server",
            );
        }
        let limit = call_timeout(&verb_name);
        match tokio::time::timeout(limit, answer).await {
            Ok(Ok(Ok(output))) => Msg::AppDone {
                output,
                failure: None,
                status: None,
            },
            // The app's `zetty` refused the arguments: the caller's usage.
            Ok(Ok(Err((_, message, Some(2))))) => error(ErrorCode::Usage, message),
            // A failure with an answer of its own (`move --json`) or an exit
            // status that means something (3: a move that may have landed)
            // keeps both.
            Ok(Ok(Err((output, message, status))))
                if !output.is_empty() || status.is_some_and(|s| s > 2) =>
            {
                Msg::AppDone {
                    output,
                    failure: Some(message),
                    status,
                }
            }
            Ok(Ok(Err((_, message, _)))) => error(ErrorCode::Internal, message),
            Ok(Err(_)) => error(
                ErrorCode::Internal,
                "the Zetty app went away before it answered",
            ),
            Err(_) => {
                lock(&self.pending).remove(&id);
                error(
                    ErrorCode::Internal,
                    format!("the Zetty app did not answer within {} s", limit.as_secs()),
                )
            }
        }
    }

    /// The app's answer to call `id` (`status`: its exit status for a
    /// failure); dropped unless `conn` is the connection the call went to.
    pub fn reply(
        &self,
        conn: u64,
        id: u64,
        output: String,
        failure: Option<String>,
        status: Option<i32>,
    ) {
        let mut pending = lock(&self.pending);
        if pending.get(&id).is_some_and(|(c, _, _)| *c == conn)
            && let Some((_, _, caller)) = pending.remove(&id)
        {
            let _ = caller.send(match failure {
                Some(message) => Err((output, message, status)),
                None => Ok(output),
            });
        }
    }
}
