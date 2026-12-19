//! The app link: one local connection says `AttachApp` and is the Zetty
//! app from then on. The window verbs any client asks for (`AppRequest`)
//! are pushed to it as `AppCall`s, and its `AppReply` is the caller's
//! answer. Its connection ending fails what it had not answered.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use zetty_proto::{ErrorCode, Msg};

/// How long a caller waits for the app.
pub const APP_CALL_TIMEOUT: Duration = Duration::from_secs(60);

type Answer = Result<String, String>;

#[derive(Default)]
pub struct AppLink {
    /// The app's connection, and where its calls go.
    app: Mutex<Option<(u64, mpsc::UnboundedSender<Msg>)>>,
    /// Calls not answered yet: the app connection they went to, and the
    /// caller waiting.
    pending: Mutex<HashMap<u64, (u64, oneshot::Sender<Answer>)>>,
    next_id: AtomicU64,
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
    pub fn attach(&self, conn: u64) -> Result<mpsc::UnboundedReceiver<Msg>, Msg> {
        let mut app = lock(&self.app);
        if app.as_ref().is_some_and(|(_, tx)| !tx.is_closed()) {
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
            .filter(|(_, (c, _))| *c == conn)
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            if let Some((_, caller)) = pending.remove(&id) {
                let _ = caller.send(Err("the Zetty app went away before it answered".into()));
            }
        }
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
        lock(&self.pending).insert(id, (conn, answer_tx));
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
        match tokio::time::timeout(APP_CALL_TIMEOUT, answer).await {
            Ok(Ok(Ok(output))) => Msg::AppDone { output },
            Ok(Ok(Err(message))) => error(ErrorCode::Internal, message),
            Ok(Err(_)) => error(
                ErrorCode::Internal,
                "the Zetty app went away before it answered",
            ),
            Err(_) => {
                lock(&self.pending).remove(&id);
                error(
                    ErrorCode::Internal,
                    format!(
                        "the Zetty app did not answer within {} s",
                        APP_CALL_TIMEOUT.as_secs()
                    ),
                )
            }
        }
    }

    /// The app's answer to call `id`; dropped unless `conn` is the
    /// connection the call went to.
    pub fn reply(&self, conn: u64, id: u64, output: String, failure: Option<String>) {
        let mut pending = lock(&self.pending);
        if pending.get(&id).is_some_and(|(c, _)| *c == conn)
            && let Some((_, caller)) = pending.remove(&id)
        {
            let _ = caller.send(match failure {
                Some(message) => Err(message),
                None => Ok(output),
            });
        }
    }
}
