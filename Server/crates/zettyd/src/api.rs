//! The supervisor's socket: list, create, resolve, and Info / Capture / Kill
//! passed on to a named session's holder.

use std::io::{self, ErrorKind};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::unix::OwnedReadHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, broadcast, mpsc};
use zetty_proto::local::socket_path;
use zetty_proto::{
    CreateSession, ErrorCode, Frame, MAX_FRAME, Msg, TailnetInfo, negotiate, read_frame,
    valid_name, write_frame,
};

use crate::agents::{self, Agents};
use crate::owners::Owners;
use crate::pipe;
use crate::registry::{Registry, holder_call, nobody_listening};
use crate::sessions::{self, KILL_TIMEOUT, SessionSpec};
use crate::transport::{self, Transport};
use crate::workspace::{Change, Workspaces};
use zetty_model::peers::{self, Status};

/// A holder's Info or Capture reply deadline.
const HOLDER_TIMEOUT: Duration = Duration::from_secs(5);

pub struct State {
    pub registry: Arc<Registry>,
    pub holder_exe: Arc<PathBuf>,
    pub workspace: Workspaces,
    pub owners: Owners,
    pub agents: Agents,
    pub hibernations: crate::hibernate::Hibernations,
    /// One wake of a project at a time.
    pub wakes: crate::wake::Wakes,
    /// The settings kept for the agent features zettyd runs.
    pub settings: std::sync::Arc<crate::settings::Settings>,
    /// The app's settings per project (environment, auto-hibernate).
    pub project_settings: std::sync::Arc<crate::project_settings::ProjectSettingsView>,
    /// What the apps show and when each project was used, for
    /// `hibernate-after`.
    pub auto: crate::auto_hibernate::AutoHibernate,
    /// The Zetty app attached to this server, if any.
    pub app: crate::app_link::AppLink,
    /// This server's tailnet node, once it runs one (it is never stopped).
    pub transport: OnceLock<Arc<dyn Transport>>,
    /// Held while the node starts, one start at a time; holds why the last
    /// start failed (an unreadable saved sign-in), for `tailnet status`.
    pub node_start: tokio::sync::Mutex<Option<String>>,
    /// The last start found the login Keychain locked: tried again at the
    /// next `GetTailnet`, `Peers` or `Dial`, until it is unlocked.
    pub start_locked: std::sync::atomic::AtomicBool,
    /// The app has handed hibernation over (`OwnHibernation`), now or
    /// before a restart (`HANDED_OVER` in the state folder):
    /// `ReplaceProject` keeps this server's `hibernated` flag.
    pub owns_hibernation: std::sync::atomic::AtomicBool,
    /// The state directory, where the node keeps its working files.
    pub state_root: PathBuf,
    /// Other Macs callers waiting for the app to take them.
    pub callers: crate::incoming::Callers,
    /// What this machine serves its peers (`SetServing`), watched by every
    /// peer connection so turning it off ends them.
    pub serving: tokio::sync::watch::Sender<crate::serving::Serving>,
}

/// Numbers each connection, for the app link.
static CONNECTIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Detaches the app when its connection ends, however it ends.
struct AppGuard {
    state: Arc<State>,
    conn: u64,
}

impl Drop for AppGuard {
    fn drop(&mut self) {
        let was_app = self.state.app.is_app(self.conn);
        self.state.app.detach(self.conn);
        self.state.auto.forget_view(self.conn);
        if was_app {
            self.state.callers.refuse_all();
        }
    }
}

fn link_only() -> Msg {
    error(
        ErrorCode::Unsupported,
        "the app link takes only replies: send other requests on another connection",
    )
}

fn origin_word(origin: Origin) -> &'static str {
    match origin {
        Origin::Local => "local",
        Origin::Relayed => "relayed",
        Origin::Peer => "peer",
    }
}

/// Releases a connection's claim when the connection ends, however it ends.
struct ClaimGuard {
    state: Arc<State>,
    token: Option<String>,
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            self.state.owners.release(&self.state, &token);
        }
    }
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// How long to wait before accepting again after an accept failed.
const ACCEPT_PAUSE: Duration = Duration::from_millis(250);

/// Local connections at once (the app's, the CLI's, SSH relays). Past it
/// a new one is closed at once: a client stuck opening connections in a
/// loop cannot make the server hold one task and descriptor each.
pub const MAX_LOCAL: usize = 512;

pub async fn serve(listener: UnixListener, state: Arc<State>) {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let slots = Arc::new(Semaphore::new(MAX_LOCAL));
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            // Out of descriptors, most likely: Linux keeps the connection
            // queued and the socket stays readable, so retrying at once
            // would spin until something closes.
            Err(_) => {
                tokio::time::sleep(ACCEPT_PAUSE).await;
                continue;
            }
        };
        // The directory is 0700 already; this is the second lock.
        if stream.peer_cred().map(|c| c.uid()).ok() != Some(uid) {
            continue;
        }
        // Held for the connection's life.
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            connection(stream, state).await;
            drop(slot);
        });
    }
}

/// Tailnet connections at once, admitted or waiting on their WhoIs (the
/// app's `RemoteServer.maxConnections`).
pub const MAX_PEERS: usize = 64;

/// Takes `transport` as this server's node and listens on it. A node
/// already taken stays; the one passed is returned either way.
pub fn adopt(state: &Arc<State>, transport: Arc<dyn Transport>) -> Arc<dyn Transport> {
    if state.transport.set(transport.clone()).is_err() {
        return state.transport.get().cloned().unwrap_or(transport);
    }
    if let Err(e) = listen_on(state.clone(), transport.clone()) {
        eprintln!("zettyd: not listening on the tailnet: {e}");
    }
    transport
}

fn io_error(e: io::Error) -> Msg {
    let code = match e.kind() {
        ErrorKind::Unsupported => ErrorCode::Unsupported,
        _ => ErrorCode::Internal,
    };
    error(code, e.to_string())
}

/// This server's node, started first if it runs none yet (`signing_in`:
/// even with no saved sign-in). One start at a time: two at once (two quick
/// `tailnet login`s) would run two tsnet servers saving to one Keychain item.
pub async fn start_node(
    state: &Arc<State>,
    signing_in: bool,
) -> Result<Option<Arc<dyn Transport>>, Msg> {
    let mut failed = state.node_start.lock().await;
    if let Some(t) = state.transport.get() {
        return Ok(Some(t.clone()));
    }
    let root = state.state_root.clone();
    let started = blocking(move || transport::start(&root, signing_in)).await?;
    *failed = started.as_ref().err().map(|e| e.to_string());
    state.start_locked.store(
        started.as_ref().is_err_and(transport::is_keychain_locked),
        std::sync::atomic::Ordering::Relaxed,
    );
    match started {
        Ok(Some(t)) => Ok(Some(adopt(state, t))),
        Ok(None) => Ok(None),
        Err(e) => Err(io_error(e)),
    }
}

/// Tries the start again in the background when the last one found the
/// login Keychain locked (no prompt is asked, so this is cheap); one at a
/// time, and none while a start is under way.
fn retry_locked_start(state: &Arc<State>) {
    if state.transport.get().is_some()
        || !state
            .start_locked
            .load(std::sync::atomic::Ordering::Relaxed)
        || state.node_start.try_lock().is_err()
    {
        return;
    }
    let st = state.clone();
    tokio::spawn(async move {
        let _ = start_node(&st, false).await;
    });
}

/// How the node stands, with why it failed to start if it did. A start under way (at launch, or a sign-in's)
/// mostly ends at once and is waited for; one that takes longer (a Keychain
/// prompt) is answered as starting.
async fn tailnet_info(state: &Arc<State>) -> Msg {
    retry_locked_start(state);
    let settled = tokio::time::timeout(START_WAIT, state.node_start.lock())
        .await
        .map(|failed| failed.clone());
    let tailnet = match (settled, state.transport.get().cloned()) {
        (_, Some(t)) => match blocking(move || t.info()).await {
            Ok(tailnet) => tailnet,
            Err(e) => return e,
        },
        (Err(_), None) => TailnetInfo {
            state: "Starting".into(),
            ..TailnetInfo::default()
        },
        (Ok(_), None)
            if state
                .start_locked
                .load(std::sync::atomic::Ordering::Relaxed) =>
        {
            TailnetInfo {
                state: TailnetInfo::KEYCHAIN_LOCKED.into(),
                ..TailnetInfo::default()
            }
        }
        (Ok(failed), None) => TailnetInfo {
            error: failed,
            ..TailnetInfo::off()
        },
    };
    Msg::Tailnet { tailnet }
}

/// This server's node, after any start under way (the server's own at
/// launch, or a sign-in's) has ended, waiting at most `NODE_WAIT` for it:
/// `Peers`, a `Dial` or a sign-out right after the server starts must not
/// find it missing.
pub(crate) async fn settled_node(state: &Arc<State>) -> Option<Arc<dyn Transport>> {
    if let Some(t) = state.transport.get() {
        return Some(t.clone());
    }
    retry_locked_start(state);
    let _ = tokio::time::timeout(NODE_WAIT, state.node_start.lock()).await;
    state.transport.get().cloned()
}

/// How long `Peers`, `Dial` and `TailnetLogout` wait on a start under way.
const NODE_WAIT: Duration = Duration::from_secs(5);

/// How long `GetTailnet` waits on a start under way.
const START_WAIT: Duration = Duration::from_secs(1);

/// Signing out with no node yet: waits out a start still under way (longer
/// than `NODE_WAIT`: a Keychain prompt), and a node it brought up is the one
/// to sign out. After a start that could not use the saved sign-in
/// (unreadable or corrupt), forgets it, as the app's Sign Out does, so the
/// next sign-in starts over as a new device; `None` then.
async fn forget_failed_start(state: &Arc<State>) -> Result<Option<Arc<dyn Transport>>, Msg> {
    let mut failed = state.node_start.lock().await;
    if let Some(node) = state.transport.get() {
        return Ok(Some(node.clone()));
    }
    if failed.is_some() {
        let root = state.state_root.clone();
        match blocking(move || transport::forget(&root)).await {
            Ok(Ok(())) => *failed = None,
            Ok(Err(e)) => return Err(io_error(e)),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// Signs the node in, starting it first if this server runs none yet.
async fn tailnet_login(state: &Arc<State>) -> Msg {
    let node = match start_node(state, true).await {
        Ok(Some(t)) => t,
        Ok(None) => return error(ErrorCode::Unsupported, "no Tailscale node to sign in"),
        Err(e) => return e,
    };
    match blocking(move || node.login()).await {
        Ok(Ok(tailnet)) => Msg::Tailnet { tailnet },
        Ok(Err(e)) => io_error(e),
        Err(e) => e,
    }
}

/// Names the device: kept for every start, and given to the node now if it
/// runs. Answered with the node's info.
async fn rename_tailnet(state: &Arc<State>, name: String) -> Msg {
    let name = name.trim().to_owned();
    if !peers::is_zetty(&name) {
        return error(
            ErrorCode::BadName,
            format!("{name:?} is not a Zetty device name (zetty-…)"),
        );
    }
    let root = state.state_root.clone();
    let saved = {
        let name = name.clone();
        blocking(move || transport::save_name(&root, &name)).await
    };
    match saved {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return io_error(e),
        Err(e) => return e,
    }
    match settled_node(state).await {
        None => Msg::Tailnet {
            tailnet: TailnetInfo::off(),
        },
        Some(t) => match blocking(move || t.rename(&name).map(|()| t.info())).await {
            Ok(Ok(tailnet)) => Msg::Tailnet { tailnet },
            Ok(Err(e)) => io_error(e),
            Err(e) => e,
        },
    }
}

/// Listens on the transport's node: the server protocol's port, whose
/// admitted peers are served here, and Other Macs' port, whose admitted
/// callers go to the attached app. Both share one cap on peers.
pub fn listen_on(state: Arc<State>, transport: Arc<dyn Transport>) -> io::Result<()> {
    let server = transport.listen(transport::server_port())?;
    let slots = Arc::new(Semaphore::new(MAX_PEERS));
    accept_loop(
        server,
        false,
        slots.clone(),
        state.clone(),
        transport.clone(),
    );
    match transport.listen(transport::app_port()) {
        Ok(app) => accept_loop(app, true, slots, state, transport),
        Err(e) => eprintln!("zettyd: not listening for Other Macs: {e}"),
    }
    Ok(())
}

/// Accepts on `listener` on its own thread, serving each peer as the
/// server protocol's or, with `app`, as an Other Macs caller.
fn accept_loop(
    listener: Box<dyn transport::Listener>,
    app: bool,
    slots: Arc<Semaphore>,
    state: Arc<State>,
    transport: Arc<dyn Transport>,
) {
    let runtime = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        loop {
            match listener.accept() {
                Ok((stream, addr)) => {
                    // Past the cap a peer is closed before its WhoIs: a
                    // device opening connections in a loop (even one that
                    // would be refused) cannot make this server do unbounded
                    // work. The slot is held for the connection's life.
                    let Ok(slot) = slots.clone().try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let (transport, state) = (transport.clone(), state.clone());
                    runtime.spawn(async move {
                        if app {
                            serve_app_caller(stream, addr, transport, state).await;
                        } else {
                            serve_peer(stream, addr, transport, state).await;
                        }
                        drop(slot);
                    });
                }
                Err(e) => {
                    eprintln!("zettyd: stopped listening on the tailnet: {e}");
                    return;
                }
            }
        }
    });
}

/// Who is at `addr`, asked before a byte it sent is read: this node and
/// the admitted peer, or why the peer is not admitted.
async fn admitted(
    addr: &str,
    transport: Arc<dyn Transport>,
) -> Result<(peers::Node, peers::Node), String> {
    let asked = addr.to_owned();
    let verdict = tokio::time::timeout(
        transport::WHOIS_TIMEOUT,
        tokio::task::spawn_blocking(move || {
            Ok::<_, io::Error>((transport.me()?, transport.whois(&asked)?))
        }),
    )
    .await;
    match verdict {
        Ok(Ok(Ok((me, peer)))) => match peers::admit(&me, peer.as_ref()) {
            Ok(()) => peer
                .map(|p| (me, p))
                .ok_or_else(|| format!("Tailscale could not say who {addr} is")),
            Err(r) => {
                let name = peer
                    .map(|p| p.host_name)
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| addr.to_owned());
                Err(r.message(&name))
            }
        },
        Ok(Ok(Err(e))) => Err(format!("Tailscale could not say who {addr} is: {e}")),
        _ => Err(format!("Tailscale did not say who {addr} is in time")),
    }
}

/// An Other Macs caller: admitted, then held for the attached app (told
/// of it with `AppIncoming`) until the app takes it or the window passes;
/// with no app, or not admitted, told why in Other Macs' framing.
pub async fn serve_app_caller(
    stream: std::os::unix::net::UnixStream,
    addr: String,
    transport: Arc<dyn Transport>,
    state: Arc<State>,
) {
    let refuse = |stream, why: String| {
        tokio::task::spawn_blocking(move || crate::incoming::refuse(stream, &why))
    };
    let (me, peer) = match admitted(&addr, transport).await {
        Ok(found) => found,
        Err(why) => {
            let _ = refuse(stream, why).await;
            return;
        }
    };
    if !state.serving.borrow().app {
        let _ = refuse(
            stream,
            format!("{} isn't sharing its projects", me.host_name),
        )
        .await;
        return;
    }
    let closed = format!("Zetty isn't open on {}", me.host_name);
    let (id, taken) = state.callers.park(stream, closed.clone());
    let told = state.app.push(Msg::AppIncoming {
        id,
        address: addr,
        peer: serde_json::to_value(&peer).unwrap_or_default(),
    });
    if !told {
        if let Some(stream) = state.callers.take(id) {
            let _ = refuse(stream, closed).await;
        }
        return;
    }
    // Its peer slot is held until it is taken (or refused), not for the
    // whole window.
    if tokio::time::timeout(crate::incoming::take_window(), taken)
        .await
        .is_ok()
    {
        return;
    }
    let _ = tokio::task::spawn_blocking({
        let state = state.clone();
        move || state.callers.expire(id)
    })
    .await;
}

/// A tailnet peer: asked who it is before a byte it sent is read, then
/// served as a local client, or told why not and closed.
pub async fn serve_peer(
    stream: std::os::unix::net::UnixStream,
    addr: String,
    transport: Arc<dyn Transport>,
    state: Arc<State>,
) {
    // Not served at all with the server off: no WhoIs, nothing read.
    let refusal = if state.serving.borrow().server {
        admitted(&addr, transport).await.err()
    } else {
        Some(NOT_SERVING.to_owned())
    };
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let Ok(mut s) = UnixStream::from_std(stream) else {
        return;
    };
    match refusal {
        Some(why) => {
            let _ = send(&mut s, error(ErrorCode::Refused, why)).await;
            let _ = s.shutdown().await;
        }
        None => {
            // Turning the server off ends the connection, whatever it is
            // doing.
            let mut serving = state.serving.subscribe();
            tokio::select! {
                _ = serve_connection(s, &state, Origin::Peer) => {}
                _ = serving.wait_for(|s| !s.server) => {}
            }
        }
    }
}

/// What a peer hears while this machine serves no one the server protocol.
const NOT_SERVING: &str =
    "this machine isn't serving its sessions over the tailnet (zetty-server is off there)";

/// Most of a frame read at once.
const READ_CHUNK: usize = 64 * 1024;

async fn read_frame_async(s: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Frame>> {
    let mut len = [0u8; 4];
    match s.read_exact(&mut len).await {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_be_bytes(len) as usize;
    if n == 0 || n > MAX_FRAME {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("bad frame length {n}"),
        ));
    }
    // Grown as the bytes arrive, never to the length the header claims
    // before they do: a header alone must not cost 16 MiB.
    let mut buf = Vec::with_capacity(4 + n.min(READ_CHUNK));
    buf.extend_from_slice(&len);
    let mut chunk = vec![0u8; n.min(READ_CHUNK)];
    while buf.len() < 4 + n {
        let want = (4 + n - buf.len()).min(chunk.len());
        let got = s.read(&mut chunk[..want]).await?;
        if got == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&chunk[..got]);
    }
    read_frame(&mut &buf[..]).map_err(|e| io::Error::new(ErrorKind::InvalidData, e.to_string()))
}

async fn send(s: &mut (impl AsyncWrite + Unpin), m: Msg) -> io::Result<()> {
    let mut buf = Vec::new();
    write_frame(&mut buf, &Frame::Control(m))?;
    s.write_all(&buf).await
}

async fn connection(s: UnixStream, state: Arc<State>) {
    let _ = serve_connection(s, &state, Origin::Local).await;
}

/// Where a connection comes from. Only `Local` may `Dial`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    Local,
    /// Through `zettyd relay`, over SSH.
    Relayed,
    /// A tailnet peer, admitted.
    Peer,
}

/// How long dialling a peer may take.
const DIAL_TIMEOUT: Duration = Duration::from_secs(10);

async fn serve_connection(mut s: UnixStream, state: &Arc<State>, origin: Origin) -> io::Result<()> {
    let mut origin = origin;
    let mut first = read_frame_async(&mut s).await?;
    if origin == Origin::Local && matches!(first, Some(Frame::Control(Msg::Relayed))) {
        origin = Origin::Relayed;
        first = read_frame_async(&mut s).await?;
    }
    match first {
        Some(Frame::Control(Msg::Hello { min, max, .. })) => match negotiate(min, max) {
            Ok(version) => {
                send(
                    &mut s,
                    Msg::Welcome {
                        version,
                        server: format!("zettyd {}", zetty_proto::VERSION),
                    },
                )
                .await?
            }
            Err(refusal) => return send(&mut s, refusal).await,
        },
        Some(_) => return send(&mut s, error(ErrorCode::Unsupported, "say hello first")).await,
        None => return Ok(()),
    }
    // Requests are read on their own task so that workspace changes can be
    // pushed to a subscribed connection while it is quiet. The writer is
    // never cut short by the client going: it answers every request read
    // before the end (a client may close its sending side and wait for the
    // replies), and a request it has started, an edit above all, finishes.
    let (rd, mut wr) = s.into_split();
    // The writer holds no sender: the channel closes when the reader ends.
    let (tx, mut requests) = mpsc::channel::<Incoming>(16);
    let mut reading = AbortOnDrop(tokio::spawn(read_requests(rd, tx)));
    let mut claim = ClaimGuard {
        state: state.clone(),
        token: None,
    };
    let conn = CONNECTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let _app = AppGuard {
        state: state.clone(),
        conn,
    };
    let mut app_calls: Option<mpsc::UnboundedReceiver<Msg>> = None;
    let writer = async {
        let mut pushes = Pushes::default();
        loop {
            tokio::select! {
                incoming = requests.recv() => {
                    let frame = match incoming {
                        None => break,
                        Some(Incoming::Frame(frame)) => frame,
                        Some(Incoming::Take(_, rd)) if state.app.is_app(conn) => {
                            send(&mut wr, link_only()).await?;
                            let (tx, rx) = mpsc::channel::<Incoming>(16);
                            requests = rx;
                            reading.0 = tokio::spawn(read_requests(rd, tx));
                            continue;
                        }
                        Some(Incoming::Move(_, rd)) if state.app.is_app(conn) => {
                            send(&mut wr, link_only()).await?;
                            let (tx, rx) = mpsc::channel::<Incoming>(16);
                            requests = rx;
                            reading.0 = tokio::spawn(read_requests(rd, tx));
                            continue;
                        }
                        Some(Incoming::Move(take, rd)) => match move_refusal(&take, origin) {
                            Some(refusal) => {
                                send(&mut wr, refusal).await?;
                                let (tx, rx) = mpsc::channel::<Incoming>(16);
                                requests = rx;
                                reading.0 = tokio::spawn(read_requests(rd, tx));
                                continue;
                            }
                            None => {
                                let stream = rd.reunite(wr).map_err(io::Error::other)?;
                                run_move(state, take, stream).await;
                                return Ok(());
                            }
                        },
                        Some(Incoming::Take(take, rd)) => match take_over(state, take, origin).await {
                            Ok((answer, other)) => {
                                send(&mut wr, answer).await?;
                                let client = rd.reunite(wr).map_err(io::Error::other)?;
                                pipe::splice(client, other).await;
                                return Ok(());
                            }
                            Err(refusal) => {
                                send(&mut wr, refusal).await?;
                                // Not joined: read requests again.
                                let (tx, rx) = mpsc::channel::<Incoming>(16);
                                requests = rx;
                                reading.0 = tokio::spawn(read_requests(rd, tx));
                                continue;
                            }
                        },
                    };
                    let reply = match frame {
                        Frame::Control(Msg::AppReply { id, output, error, status }) => {
                            // Not answered: the caller is.
                            state.app.reply(conn, id, output, error, status);
                            continue;
                        }
                        // The link is the app's own connection: calls must
                        // never queue behind a request of the app's.
                        _ if state.app.is_app(conn) => link_only(),
                        Frame::Control(Msg::AttachApp) if origin != Origin::Local => error(
                            ErrorCode::Refused,
                            "only this machine's Zetty app can attach",
                        ),
                        // The device's sign-in only ever comes from this
                        // machine's own app.
                        Frame::Control(Msg::AdoptTailnet { .. }) if origin != Origin::Local => {
                            error(
                                ErrorCode::Refused,
                                "only this machine's Zetty app can hand over its sign-in",
                            )
                        }
                        // The device carries this machine's Other Macs and
                        // its server: a tailnet peer never signs it in or
                        // out, or reads its whole view of the tailnet. (An
                        // SSH-relayed client is the owner, logged in there.)
                        Frame::Control(
                            Msg::TailnetLogin | Msg::TailnetLogout | Msg::GetTailnetStatus,
                        ) if origin == Origin::Peer => error(
                            ErrorCode::Refused,
                            "only this machine signs its Zetty device in or out",
                        ),
                        // What the machine serves is its own user's choice.
                        Frame::Control(Msg::SetServing { .. }) if origin != Origin::Local => error(
                            ErrorCode::Refused,
                            "only this machine chooses what it serves",
                        ),
                        // The device's name is the machine's own to set.
                        Frame::Control(Msg::RenameTailnet { .. }) if origin != Origin::Local => {
                            error(
                                ErrorCode::Refused,
                                "only this machine can rename its Zetty device",
                            )
                        }
                        // A prompt shows on this Mac's screen: only its
                        // own user may make one appear.
                        Frame::Control(Msg::RequestPermission { .. }) if origin != Origin::Local => {
                            error(
                                ErrorCode::Refused,
                                "only this machine can ask for a permission",
                            )
                        }
                        // A pane's hooks report on its own machine: what it
                        // resumes is never set from elsewhere (`SetAgent`
                        // is refused to every client).
                        Frame::Control(Msg::AgentReport { .. }) if origin != Origin::Local => {
                            error(
                                ErrorCode::Refused,
                                "only this machine's panes report their agents",
                            )
                        }
                        // So is the app that hands hibernation over.
                        Frame::Control(Msg::OwnHibernation) if origin != Origin::Local => {
                            error(
                                ErrorCode::Refused,
                                "only this machine's app hands hibernation over",
                            )
                        }
                        // A move starts, and is read, only on this machine.
                        Frame::Control(Msg::MovePlan { .. } | Msg::GetMove { .. })
                            if origin != Origin::Local =>
                        {
                            error(
                                ErrorCode::Refused,
                                "only this machine's own clients start or read a move",
                            )
                        }
                        // The settings are this machine's own.
                        Frame::Control(Msg::SetSettings { .. }) if origin != Origin::Local => {
                            error(
                                ErrorCode::Refused,
                                "only this machine sets its server's settings",
                            )
                        }
                        // What an app shows: this machine's, or another
                        // Mac's view of this server; never a relayed shell.
                        Frame::Control(Msg::AppUse { on_screen, used }) => {
                            if origin == Origin::Relayed {
                                error(ErrorCode::Refused, "only an app's view reports its use")
                            } else {
                                state.auto.app_use(state, conn, &on_screen, &used)
                            }
                        }
                        Frame::Control(Msg::AttachApp) => match state.app.attach(conn) {
                            Ok(calls) => {
                                app_calls = Some(calls);
                                Msg::AppAttached
                            }
                            Err(refusal) => refusal,
                        },
                        // Up to a minute: a subscribed caller is still
                        // pushed what changes meanwhile.
                        Frame::Control(Msg::AppRequest { verb, args }) => {
                            let call = state.app.call(verb, args, origin_word(origin));
                            pushes.while_waiting(call, &mut wr, state).await?
                        }
                        Frame::Control(Msg::Claim { token }) => {
                            if let Some(old) = claim.token.replace(token.clone()) {
                                state.owners.release(state, &old);
                            }
                            state.owners.claim(&token).await;
                            Msg::Claimed
                        }
                        Frame::Control(Msg::Subscribe) => pushes.subscribe(state),
                        Frame::Control(m) => handle(m, state).await,
                        _ => error(
                            ErrorCode::Unsupported,
                            "the supervisor takes no terminal bytes; attach to the session's holder",
                        ),
                    };
                    send(&mut wr, reply).await?;
                }
                call = next_call(&mut app_calls) => match call {
                    Some(call) => send(&mut wr, call).await?,
                    None => app_calls = None,
                },
                push = pushes.recv() => pushes.deliver(push, &mut wr, state).await?,
            }
        }
        Ok::<(), io::Error>(())
    };
    writer.await
}

/// What a connection's reader hands its writer: a request, or a `Join`
/// together with the reading half, which then belongs to the holder's
/// protocol (nothing after the `Join` is read here).
enum Incoming {
    Frame(Frame),
    Take(Take, OwnedReadHalf),
    /// A move, which runs the rest of the connection itself.
    Move(MoveTake, OwnedReadHalf),
}

/// A move request that takes the connection.
enum MoveTake {
    /// From this machine's own client: send a project to `peer`.
    Send {
        id: String,
        root: String,
        peer: String,
        manifest: serde_json::Value,
    },
    /// From a peer's zettyd: a project arriving.
    In(crate::moves::receive::Incoming),
}

/// A request that hands the connection to someone else.
enum Take {
    Join(String),
    /// A peer, and whether its app port (Other Macs) is wanted.
    Dial(String, bool),
    /// An Other Macs caller, for the app.
    Incoming(u64),
}

async fn read_requests(mut rd: OwnedReadHalf, tx: mpsc::Sender<Incoming>) {
    while let Ok(Some(frame)) = read_frame_async(&mut rd).await {
        let item = match frame {
            Frame::Control(Msg::Join { name }) => {
                let _ = tx.send(Incoming::Take(Take::Join(name), rd)).await;
                return;
            }
            Frame::Control(Msg::Dial { peer, app }) => {
                let _ = tx.send(Incoming::Take(Take::Dial(peer, app), rd)).await;
                return;
            }
            Frame::Control(Msg::TakeIncoming { id }) => {
                let _ = tx.send(Incoming::Take(Take::Incoming(id), rd)).await;
                return;
            }
            Frame::Control(Msg::MoveSend {
                id,
                root,
                peer,
                manifest,
            }) => {
                let take = MoveTake::Send {
                    id,
                    root,
                    peer,
                    manifest,
                };
                let _ = tx.send(Incoming::Move(take, rd)).await;
                return;
            }
            Frame::Control(Msg::MoveIn {
                id,
                rel_or_abs,
                mode,
                source,
                deflate,
            }) => {
                let take = MoveTake::In(crate::moves::receive::Incoming {
                    id,
                    rel_or_abs,
                    mode,
                    source,
                    deflate,
                });
                let _ = tx.send(Incoming::Move(take, rd)).await;
                return;
            }
            frame => Incoming::Frame(frame),
        };
        if tx.send(item).await.is_err() {
            break;
        }
    }
}

/// Opens what a `Join` or `Dial` hands the connection to, and the answer
/// that says so.
async fn take_over(
    state: &Arc<State>,
    take: Take,
    origin: Origin,
) -> Result<(Msg, UnixStream), Msg> {
    match take {
        Take::Join(name) => Ok((Msg::Joined, join(state, &name).await?)),
        Take::Dial(peer, app) => Ok((Msg::Dialed, dial(state, &peer, app, origin).await?)),
        Take::Incoming(id) => {
            if origin != Origin::Local {
                return Err(error(
                    ErrorCode::Refused,
                    "only this machine's Zetty app takes Other Macs callers",
                ));
            }
            let caller = state.callers.take(id).ok_or_else(|| {
                error(
                    ErrorCode::NotFound,
                    format!("no Other Macs caller {id} is waiting"),
                )
            })?;
            caller.set_nonblocking(true).map_err(io_error)?;
            let caller = UnixStream::from_std(caller).map_err(io_error)?;
            Ok((Msg::Taken, caller))
        }
    }
}

/// Why a move that takes the connection is refused from `origin`: a send
/// only from this machine's own clients, an arrival only from a peer.
fn move_refusal(take: &MoveTake, origin: Origin) -> Option<Msg> {
    match take {
        MoveTake::Send { .. } if origin != Origin::Local => Some(error(
            ErrorCode::Refused,
            "only this machine's own clients start or read a move",
        )),
        MoveTake::In(_) if origin != Origin::Peer => Some(error(
            ErrorCode::Refused,
            "a move arrives only from another Mac's server",
        )),
        _ => None,
    }
}

/// This machine's home folder, where projects land and briefs go.
fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(std::path::PathBuf::from)
}

/// This server's own name on the tailnet, for the target's records and
/// the commit that saves its work.
async fn own_name(state: &Arc<State>) -> String {
    let Some(t) = settled_node(state).await else {
        return "another Mac".to_owned();
    };
    match blocking(move || t.status()).await {
        Ok(Ok(status)) => status
            .me
            .map(|me| me.host_name)
            .unwrap_or_else(|| "another Mac".to_owned()),
        _ => "another Mac".to_owned(),
    }
}

/// How long the source waits on the target's hello.
const MOVE_HELLO: Duration = Duration::from_secs(10);
/// How long a move waits on the ping that tells its link.
const PATH_WAIT: Duration = Duration::from_secs(5);

/// How this node reaches `peer` (a name `dial` takes), if the ping tells.
async fn link_to(state: &Arc<State>, peer: &str) -> Option<peers::LinkPath> {
    let t = settled_node(state).await?;
    let wanted = peer.to_owned();
    blocking(move || {
        let status = t.status().ok()?;
        let address = peers::find(&status, &wanted)?.addresses.first()?.clone();
        t.path(&address, PATH_WAIT).ok()
    })
    .await
    .ok()
    .flatten()
}

/// Dials `peer` and runs `ask` against it on a blocking thread; the
/// connection to `peer` is said hello to first.
async fn move_against(
    state: &Arc<State>,
    peer: &str,
    id: String,
    root: String,
    manifest: serde_json::Value,
    plan_only: bool,
    mut progress: impl FnMut(u64, u64, u64) -> bool + Send + 'static,
) -> Result<crate::moves::send::Done, String> {
    let Some(home) = home_dir() else {
        return Err("this server has no home folder".to_owned());
    };
    let stream = dial(state, peer, false, Origin::Local)
        .await
        .map_err(|m| match m {
            Msg::Error { message, .. } => message,
            other => format!("{other:?}"),
        })?;
    let me = own_name(state).await;
    let path = link_to(state, peer).await;
    let state_root = state.state_root.clone();
    let peer = peer.to_owned();
    blocking(move || {
        let stream = stream.into_std().map_err(|e| e.to_string())?;
        stream.set_nonblocking(false).map_err(|e| e.to_string())?;
        let conn = crate::client::Conn::over(stream, "zettyd-move", MOVE_HELLO)
            .map_err(|e| format!("{peer} did not answer: {e}"))?;
        let mut link =
            crate::moves::link::Link::new(conn.into_stream()).map_err(|e| e.to_string())?;
        let ask = crate::moves::send::Ask {
            id: &id,
            root: std::path::Path::new(&root),
            home: &home,
            state_root: &state_root,
            me: &me,
            peer: &peer,
            manifest,
            plan_only,
            link: path,
        };
        crate::moves::send::run(&mut link, ask, &mut progress)
    })
    .await
    .map_err(|m| format!("{m:?}"))?
}

/// `MovePlan`: what a move would do, or why it can't.
async fn move_plan(state: &Arc<State>, root: String, peer: String) -> Msg {
    let id = format!("plan-{}", std::process::id());
    let id = format!(
        "{id}-{}",
        CONNECTIONS.load(std::sync::atomic::Ordering::Relaxed)
    );
    match move_against(
        state,
        &peer,
        id,
        root,
        serde_json::Value::Null,
        true,
        |_, _, _| true,
    )
    .await
    {
        Ok(crate::moves::send::Done::Planned(plan)) => Msg::MovePlanned { plan },
        Ok(crate::moves::send::Done::Moved { .. }) => error(ErrorCode::Internal, "a plan moved"),
        Err(why) => Msg::MovePlanned {
            plan: serde_json::json!({ "refusal": why }),
        },
    }
}

/// How often a quiet move tells its client it is still going: well inside
/// the app's 60 s silence limit (`ServerMoves.silence`).
fn move_heartbeat() -> Duration {
    if cfg!(debug_assertions)
        && let Some(ms) = std::env::var("ZETTY_TEST_MOVE_HEARTBEAT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    Duration::from_secs(15)
}

/// Runs a move that took the connection, to its end.
async fn run_move(state: &Arc<State>, take: MoveTake, stream: UnixStream) {
    match take {
        MoveTake::Send {
            id,
            root,
            peer,
            manifest,
        } => {
            let Ok(client) = stream.into_std() else {
                return;
            };
            let _ = client.set_nonblocking(false);
            let Ok(out) = client.try_clone() else { return };
            let Ok(mut out) = crate::moves::link::Link::new(out) else {
                return;
            };
            let Ok(progress_out) = client.try_clone() else {
                return;
            };
            let Ok(progress_out) = crate::moves::link::Link::new(progress_out) else {
                return;
            };
            // One writer for progress and the heartbeat, so their frames
            // never interleave; the last numbers are repeated while the move
            // is quiet (dialing, packing, the landing there), so the client
            // never takes a slow step for a dropped link.
            let posted = Arc::new(std::sync::Mutex::new((
                progress_out,
                std::time::Instant::now() - Duration::from_secs(1),
                (0u64, 0u64, 0u64),
            )));
            let beat_posted = posted.clone();
            // Set when a post fails: the app that asked has gone, and the
            // send stops before the landing (`send::run`).
            let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let beat_gone = gone.clone();
            let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let beat_done = done.clone();
            let every = move_heartbeat();
            let beat = std::thread::spawn(move || {
                use std::sync::atomic::Ordering;
                while !beat_done.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(100).min(every));
                    let Ok(mut p) = beat_posted.lock() else {
                        return;
                    };
                    if beat_done.load(Ordering::Acquire) {
                        return;
                    }
                    if p.1.elapsed() >= every {
                        let (sent, total, files) = p.2;
                        p.1 = std::time::Instant::now();
                        if p.0.send(Msg::MoveProgress { sent, total, files }).is_err() {
                            beat_gone.store(true, Ordering::Release);
                        }
                    }
                }
            });
            let progress = move |sent: u64, total: u64, files: u64| {
                use std::sync::atomic::Ordering;
                let Ok(mut p) = posted.lock() else {
                    return !gone.load(Ordering::Acquire);
                };
                p.2 = (sent, total, files);
                if p.1.elapsed() >= Duration::from_millis(200) || sent == total {
                    p.1 = std::time::Instant::now();
                    if p.0.send(Msg::MoveProgress { sent, total, files }).is_err() {
                        gone.store(true, Ordering::Release);
                    }
                }
                !gone.load(Ordering::Acquire)
            };
            let moved = move_against(state, &peer, id, root, manifest, false, progress).await;
            done.store(true, std::sync::atomic::Ordering::Release);
            let _ = blocking(move || beat.join()).await;
            let answer = match moved {
                Ok(crate::moves::send::Done::Moved { path, summary }) => {
                    Msg::MoveSent { path, summary }
                }
                Ok(crate::moves::send::Done::Planned(_)) => {
                    error(ErrorCode::Internal, "a move only planned")
                }
                Err(why) => error(ErrorCode::Refused, why),
            };
            let _ = blocking(move || out.send(answer)).await;
        }
        MoveTake::In(incoming) => {
            let Some(home) = home_dir() else { return };
            let state_root = state.state_root.clone();
            let Ok(peer) = stream.into_std() else { return };
            // Turning the server off drops this future: the cut ends the
            // blocking move's reads, so nothing more lands from that peer.
            let Ok(cut) = crate::moves::link::CutOnDrop::new(&peer) else {
                return;
            };
            let flag = cut.flag();
            let _ = blocking(move || {
                if let Ok(link) = crate::moves::link::Link::new(peer) {
                    let link = link.cancelled_by(flag);
                    crate::moves::receive::serve(link, &state_root, &home, incoming);
                }
            })
            .await;
            drop(cut);
        }
    }
}

/// Opens a connection to another server on the tailnet, for `Dial`: only
/// for this machine's own clients, and only to a peer it would admit.
async fn dial(
    state: &Arc<State>,
    peer: &str,
    app: bool,
    origin: Origin,
) -> Result<UnixStream, Msg> {
    let port = if app {
        transport::app_port()
    } else {
        transport::server_port()
    };
    if origin != Origin::Local {
        return Err(error(
            ErrorCode::Refused,
            "Dial works only from this machine's own clients, not over Tailscale or SSH",
        ));
    }
    let Some(transport) = settled_node(state).await else {
        return Err(error(
            ErrorCode::NotFound,
            "this server is not on a tailnet",
        ));
    };
    let wanted = peer.to_owned();
    let stream = blocking(move || {
        let status = transport.status().map_err(io_error)?;
        let me = status.me.clone().ok_or_else(|| {
            error(
                ErrorCode::NotFound,
                "this server is not signed in to Tailscale",
            )
        })?;
        let node = peers::find(&status, &wanted).ok_or_else(|| {
            error(
                ErrorCode::NotFound,
                format!("no machine {wanted:?} on the tailnet"),
            )
        })?;
        peers::admit(&me, Some(node))
            .map_err(|r| error(ErrorCode::Refused, r.message(&node.host_name)))?;
        if !node.online {
            return Err(error(
                ErrorCode::NotFound,
                format!("{} is offline", node.host_name),
            ));
        }
        let address = node.addresses.first().ok_or_else(|| {
            error(
                ErrorCode::NotFound,
                format!("{} has no tailnet address", node.host_name),
            )
        })?;
        transport
            .dial(address, port, DIAL_TIMEOUT)
            .map_err(io_error)
    })
    .await??;
    stream
        .set_nonblocking(true)
        .and_then(|()| UnixStream::from_std(stream))
        .map_err(io_error)
}

/// The Zettys on the tailnet, admitted or not and why.
fn peer_list(status: &Status) -> Vec<serde_json::Value> {
    status
        .peers
        .iter()
        .filter(|p| peers::is_zetty(&p.host_name))
        .map(|p| {
            let refusal = match &status.me {
                Some(me) => peers::admit(me, Some(p)).err(),
                None => Some(peers::Refusal::Unknown),
            };
            serde_json::json!({
                // Unique on the tailnet, unlike the host name: the app keys
                // its rows and dials by it.
                "name": peers::listed_name(p),
                "address": p.addresses.first(),
                "node": p.stable_id,
                "os": p.os,
                "online": p.online,
                "admitted": refusal.is_none(),
                "refusal": refusal.map(|r| r.message(&p.host_name)),
                // How it is reached, once a background ping has told.
                "link": p.addresses.first().and_then(|a| crate::links::known(a)),
            })
        })
        .collect()
}

/// Opens a connection to the session's holder, for `Join`.
async fn join(state: &Arc<State>, name: &str) -> Result<UnixStream, Msg> {
    if state.registry.get(name).is_none() {
        return Err(error(ErrorCode::NotFound, format!("no session {name:?}")));
    }
    UnixStream::connect(socket_path(state.registry.holders(), name))
        .await
        .map_err(|e| {
            error(
                ErrorCode::NotFound,
                format!("session {name:?} is not answering: {e}"),
            )
        })
}

/// Stops the reading task when the connection's writer is done.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn next_call(calls: &mut Option<mpsc::UnboundedReceiver<Msg>>) -> Option<Msg> {
    match calls {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// What a subscribed connection is pushed: the workspace's changes and
/// the agents' statuses.
#[derive(Default)]
struct Pushes {
    changes: Option<broadcast::Receiver<Change>>,
    statuses: Option<broadcast::Receiver<Msg>>,
    handoffs: Option<broadcast::Receiver<()>>,
    last_seq: u64,
    /// The handoff states last pushed: none at first, so a subscriber is
    /// pushed them only once a pane has one.
    last_handoffs: std::collections::BTreeMap<String, String>,
    /// The handoff states are to be pushed next (after the workspace).
    handoffs_due: bool,
}

enum Push {
    Status(Result<Msg, broadcast::error::RecvError>),
    Change(Result<Change, broadcast::error::RecvError>),
    /// The handoff states, if they changed.
    Handoffs,
}

impl Pushes {
    /// `Subscribe`: pushes from now on, and the workspace as it is.
    fn subscribe(&mut self, state: &State) -> Msg {
        self.changes = Some(state.workspace.subscribe());
        self.statuses = Some(state.agents.subscribe());
        self.handoffs = Some(state.hibernations.subscribe());
        self.handoffs_due = true;
        let now = state.workspace.current();
        self.last_seq = now.seq;
        now.msg()
    }

    /// The next push; never ends for a connection that has not subscribed.
    /// Cancel-safe (a broadcast receive is).
    async fn recv(&mut self) -> Push {
        if self.handoffs_due {
            self.handoffs_due = false;
            return Push::Handoffs;
        }
        tokio::select! {
            s = next(&mut self.statuses) => Push::Status(s),
            c = next(&mut self.changes) => Push::Change(c),
            h = next(&mut self.handoffs) => {
                if matches!(h, Err(broadcast::error::RecvError::Closed)) {
                    self.handoffs = None;
                }
                Push::Handoffs
            }
        }
    }

    async fn deliver(
        &mut self,
        push: Push,
        wr: &mut (impl AsyncWrite + Unpin),
        state: &State,
    ) -> io::Result<()> {
        match push {
            Push::Status(Ok(m)) => send(wr, m).await?,
            // Fell behind: every status again.
            Push::Status(Err(broadcast::error::RecvError::Lagged(_))) => {
                for m in state.agents.all_msgs() {
                    send(wr, m).await?;
                }
            }
            Push::Status(Err(broadcast::error::RecvError::Closed)) => self.statuses = None,
            Push::Change(change) => {
                let change = match change {
                    Ok(c) => c,
                    // Fell behind: the latest state says it all.
                    Err(broadcast::error::RecvError::Lagged(_)) => state.workspace.current(),
                    Err(broadcast::error::RecvError::Closed) => {
                        self.changes = None;
                        return Ok(());
                    }
                };
                if change.seq > self.last_seq {
                    self.last_seq = change.seq;
                    send(wr, change.msg()).await?;
                    // A project put away or woken: its panes' states too.
                    self.handoffs_due = true;
                }
            }
            Push::Handoffs => {
                let now = crate::hibernate::handoff_states(state);
                if self.last_handoffs != now {
                    self.last_handoffs = now.clone();
                    send(wr, Msg::Handoffs { panes: now }).await?;
                }
            }
        }
        Ok(())
    }

    /// `reply`'s answer, pushing what comes meanwhile. A push that cannot
    /// be written still lets `reply` finish before the error is returned.
    async fn while_waiting(
        &mut self,
        reply: impl std::future::Future<Output = Msg>,
        wr: &mut (impl AsyncWrite + Unpin),
        state: &State,
    ) -> io::Result<Msg> {
        tokio::pin!(reply);
        loop {
            tokio::select! {
                m = &mut reply => return Ok(m),
                push = self.recv() => {
                    if let Err(e) = self.deliver(push, wr, state).await {
                        reply.await;
                        return Err(e);
                    }
                }
            }
        }
    }
}

async fn next<T: Clone>(
    changes: &mut Option<broadcast::Receiver<T>>,
) -> Result<T, broadcast::error::RecvError> {
    match changes {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Msg> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))
}

async fn handle(m: Msg, state: &Arc<State>) -> Msg {
    match m {
        Msg::MovePlan { root, peer } => move_plan(state, root, peer).await,
        Msg::GetMove { id } => match crate::moves::receive::landed(&state.state_root, &id) {
            Some((path, manifest)) => Msg::MoveInfo { path, manifest },
            None => error(ErrorCode::NotFound, format!("no move {id:?} landed here")),
        },
        Msg::GetTailnet => tailnet_info(state).await,
        Msg::TailnetLogin => tailnet_login(state).await,
        Msg::Peers => match settled_node(state).await {
            None => Msg::PeerList { peers: Vec::new() },
            Some(t) => match blocking({
                let t = t.clone();
                move || t.status()
            })
            .await
            {
                Ok(Ok(status)) => {
                    let reachable = status
                        .peers
                        .iter()
                        .filter(|p| peers::is_zetty(&p.host_name) && p.online)
                        .filter(|p| {
                            status
                                .me
                                .as_ref()
                                .is_some_and(|me| peers::admit(me, Some(p)).is_ok())
                        })
                        .filter_map(|p| p.addresses.first().cloned())
                        .collect();
                    crate::links::refresh(t, reachable);
                    Msg::PeerList {
                        peers: peer_list(&status),
                    }
                }
                Ok(Err(e)) => io_error(e),
                Err(e) => e,
            },
        },
        Msg::RenameTailnet { name } => rename_tailnet(state, name).await,
        Msg::SetServing { server, app } => {
            let chosen = crate::serving::Serving { server, app };
            let root = state.state_root.clone();
            match blocking(move || crate::serving::save(&root, chosen)).await {
                Ok(Ok(())) => {
                    state.serving.send_replace(chosen);
                    Msg::Serving { server, app }
                }
                Ok(Err(e)) => io_error(e),
                Err(e) => e,
            }
        }
        Msg::AdoptTailnet { state: hex, name } => {
            match crate::adopt::adopt(state, &hex, &name).await {
                Ok(crate::adopt::Adoption::Done { old_device_left }) => {
                    crate::adopt::exit_soon();
                    Msg::Adopted {
                        restarting: true,
                        old_device_left,
                    }
                }
                Ok(crate::adopt::Adoption::Already) => Msg::Adopted {
                    restarting: false,
                    old_device_left: false,
                },
                Err(refusal) => refusal,
            }
        }
        Msg::GetTailnetStatus => match settled_node(state).await {
            None => Msg::TailnetStatus {
                status: serde_json::Value::Null,
            },
            Some(t) => match blocking(move || t.status()).await {
                Ok(Ok(status)) => Msg::TailnetStatus {
                    status: serde_json::to_value(&status).unwrap_or_default(),
                },
                Ok(Err(e)) => io_error(e),
                Err(e) => e,
            },
        },
        Msg::TailnetLogout => {
            let node = match settled_node(state).await {
                Some(t) => Some(t),
                None => match forget_failed_start(state).await {
                    Ok(node) => node,
                    Err(e) => return e,
                },
            };
            match node {
                None => Msg::Tailnet {
                    tailnet: TailnetInfo::off(),
                },
                Some(t) => match blocking(move || t.logout().map(|()| t.info())).await {
                    Ok(Ok(tailnet)) => Msg::Tailnet { tailnet },
                    Ok(Err(e)) => io_error(e),
                    Err(e) => e,
                },
            }
        }
        Msg::GetStatus => Msg::Status {
            status: crate::status::snapshot(state).await,
        },
        Msg::GetWorkspace => Msg::WorkspaceState {
            workspace: (*state.workspace.current().workspace).clone(),
        },
        Msg::Edit { edit } => match serde_json::from_value::<zetty_model::Edit>(edit) {
            // The server's own record of what a pane resumes, kept from hook
            // reports: a client (a tailnet peer included) never sets it.
            Ok(zetty_model::Edit::SetAgent { .. }) => error(
                ErrorCode::Refused,
                "a pane's agent is recorded from its hooks, not set by a client",
            ),
            Ok(edit) if unknown_account(state, &edit) => {
                error(ErrorCode::NotFound, "no such account on this server")
            }
            Ok(edit) => match state
                .workspace
                .edit(&state.registry, &state.holder_exe, edit)
                .await
            {
                Ok((seq, applied)) => Msg::Edited {
                    seq,
                    applied: crate::workspace::applied_for_clients(applied),
                },
                Err(e) => e,
            },
            Err(e) => error(ErrorCode::Unsupported, format!("not an edit: {e}")),
        },
        Msg::Busy { panes, hibernating } => crate::busy::busy(state, panes, hibernating).await,
        Msg::Clone { project, name } => crate::clone::clone(state, &project, name).await,
        Msg::UpdateClone { project } => crate::clone::sync(state, &project, "update").await,
        Msg::MergeClone { project } => crate::clone::sync(state, &project, "merge").await,
        Msg::PushClone { project } => crate::clone::sync(state, &project, "push").await,
        Msg::RemoveClone {
            project,
            fetch,
            discard,
        } => crate::clone::remove(state, &project, fetch, discard).await,
        Msg::OpenProject {
            path,
            name,
            create,
            git,
        } => crate::projects::open(state, path, name, create, git).await,
        Msg::AppRequest { .. } => error(
            ErrorCode::Unsupported,
            "no Zetty app is attached to this server",
        ),
        Msg::AgentReport { report } => agents::report(state, report).await,
        Msg::RestartAgent {
            pane,
            force,
            keep_input,
        } => crate::pane_handoff::restart(state, &pane, force, keep_input).await,
        m @ Msg::Handoff { .. } => crate::pane_handoff::handoff(state, m).await,
        Msg::Wake { project, mode } => crate::wake::wake(state, &project, &mode).await,
        Msg::WakePane {
            project,
            pane,
            start,
        } => crate::wake::wake_pane(state, &project, &pane, &start).await,
        Msg::DeleteHandoff { pane } => crate::wake::delete_handoff(state, &pane).await,
        Msg::GetHandoffs { project } => crate::wake::handoffs_of(state, &project).await,
        Msg::TakeHandoff { pane, account } => {
            crate::wake::take_handoff(state, &pane, account.as_deref()).await
        }
        Msg::Hibernate {
            project,
            handoff,
            own,
        } => {
            let kind = zetty_agent_core::hibernate::HibernateKind::Manual;
            crate::hibernate::hibernate(state, &project, handoff, own, kind).await
        }
        Msg::Scratch { owner } => crate::scratch::make(state, owner).await,
        Msg::ScratchClear { force } => crate::scratch::clear(state, force).await,
        Msg::GetSettings => Msg::Settings {
            values: state.settings.values(),
            app: state.app.attached(),
            from_file: state.settings.from_file(),
        },
        Msg::OwnHibernation => {
            state
                .owns_hibernation
                .store(true, std::sync::atomic::Ordering::SeqCst);
            // Kept past a restart: a layout the app sends before it says
            // this again must not wake what zettyd put away.
            let marker = state.state_root.join(HANDED_OVER);
            if !marker.exists()
                && let Err(e) = crate::durable::write(&marker, b"")
            {
                eprintln!("zettyd: the hibernation handover was not kept: {e}");
            }
            // Handoffs the app wrote for these projects before handing over.
            let (store, ws) = (
                crate::hibernate::store(&state.state_root),
                state.workspace.workspace(),
            );
            let app = zetty_agent_core::records::RecordStore {
                dir: std::path::Path::new(&crate::sessions::app_home()).join(".zetty/handoffs"),
            };
            let moved = tokio::task::spawn_blocking(move || {
                crate::hibernate::import_app_records(&store, &app, &ws)
            })
            .await
            .unwrap_or(0);
            if moved > 0 {
                eprintln!("zettyd: brought in {moved} handoff(s) the app wrote");
            }
            Msg::Edited {
                seq: state.workspace.workspace().seq,
                applied: serde_json::json!({}),
            }
        }
        // Retired: an app of the previous release still pushes its values
        // at attach. zettyd reads the config file itself.
        Msg::SetSettings { .. } => Msg::Edited {
            seq: state.workspace.workspace().seq,
            applied: serde_json::json!({}),
        },
        // Answered where the connection is known (`serve_connection`).
        Msg::AppUse { .. } => error(ErrorCode::Unsupported, "AppUse needs its connection"),
        Msg::ImportProject {
            project,
            elsewhere,
            client,
        } => crate::switch::import(state, project, elsewhere, client).await,
        Msg::ReplaceProject {
            project,
            elsewhere,
            client,
        } => crate::switch::replace(state, project, elsewhere, client).await,
        Msg::ExportProject { project, release } => {
            crate::switch::export(state, &project, release).await
        }
        Msg::CancelHibernate { project } => match zetty_model::Id::parse(&project) {
            Some(id) if state.hibernations.cancel(id) => Msg::HibernateCancelled,
            Some(_) => error(ErrorCode::NotFound, "that project is not being hibernated"),
            None => error(ErrorCode::BadName, format!("not a project id: {project}")),
        },
        Msg::GetVersion => Msg::Version {
            server: zetty_proto::VERSION.to_owned(),
        },
        Msg::GetPermissions => {
            let exe = state.holder_exe.clone();
            blocking(move || crate::permissions::get(&exe))
                .await
                .unwrap_or_else(|e| e)
        }
        Msg::RequestPermission { kind } => {
            let exe = state.holder_exe.clone();
            blocking(move || crate::permissions::request(&exe, &kind))
                .await
                .unwrap_or_else(|e| e)
        }
        Msg::GetAccounts => state.workspace.accounts().msg(),
        Msg::AddAccount {
            harness,
            name,
            config_dir,
        } => state.workspace.accounts().add(&harness, &name, &config_dir),
        Msg::RemoveAccount { id } => {
            let in_use = state
                .workspace
                .workspace()
                .panes()
                .any(|(_, _, p)| p.account.as_deref() == Some(id.as_str()));
            state.workspace.accounts().remove(&id, in_use)
        }
        Msg::GetAgents => Msg::Agents {
            agents: state.agents.all(),
        },
        Msg::List => Msg::Sessions {
            sessions: state.registry.list(),
        },
        Msg::Create(c) => {
            let st = state.clone();
            blocking(move || create(&st, c)).await.unwrap_or_else(|e| e)
        }
        Msg::Resolve { name } => match state.registry.get(&name) {
            Some(_) => Msg::Resolved {
                socket: socket_path(state.registry.holders(), &name)
                    .display()
                    .to_string(),
            },
            None => error(ErrorCode::NotFound, format!("no session named {name}")),
        },
        Msg::To { name, msg } => {
            let timeout = match *msg {
                Msg::Info | Msg::Capture { .. } => HOLDER_TIMEOUT,
                Msg::Kill => KILL_TIMEOUT,
                ref other => {
                    return error(
                        ErrorCode::Unsupported,
                        format!("cannot pass {} to a session", kind(other)),
                    );
                }
            };
            // What the answer forgets: this holder, never one started under
            // the same name while the call ran.
            let Some(pid) = state.registry.get(&name).map(|s| s.holder_pid) else {
                return error(ErrorCode::NotFound, format!("no session named {name}"));
            };
            let st = state.clone();
            let n = name.clone();
            let result =
                blocking(move || holder_call(st.registry.holders(), &n, *msg, timeout)).await;
            if let Some(ms) = std::env::var("ZETTY_TEST_KILL_PAUSE_MS")
                .ok()
                .and_then(|v| v.parse().ok())
            {
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            match result {
                Ok(Ok(reply)) => {
                    if matches!(reply, Msg::Exited { .. }) {
                        state.registry.remove_if(&name, pid);
                    }
                    reply
                }
                // A holder that did not answer may only be busy or stopped:
                // forget it only once it is really gone. Nobody listening on
                // its socket is proof, whoever has its pid now.
                Ok(Err(e))
                    if !nobody_listening(state.registry.holders(), &name, &e)
                        && state.registry.get(&name).is_some() =>
                {
                    error(
                        ErrorCode::Internal,
                        format!("session {name} did not answer ({e})"),
                    )
                }
                Ok(Err(e)) => {
                    state.registry.remove_if(&name, pid);
                    error(
                        ErrorCode::NotFound,
                        format!("session {name} has ended ({e})"),
                    )
                }
                Err(e) => e,
            }
        }
        Msg::Unknown => error(
            ErrorCode::Unsupported,
            "this zettyd does not know that request: its client is newer; update zettyd",
        ),
        other => error(
            ErrorCode::Unsupported,
            format!("the supervisor does not take {}", kind(&other)),
        ),
    }
}

/// An edit naming an account this server does not have.
fn unknown_account(state: &State, edit: &zetty_model::Edit) -> bool {
    let named = match edit {
        zetty_model::Edit::NewTab { account, .. }
        | zetty_model::Edit::Split { account, .. }
        | zetty_model::Edit::SetAccount { account, .. } => account.as_deref(),
        _ => None,
    };
    named.is_some_and(|id| state.workspace.accounts().get(id).is_none())
}

fn kind(m: &Msg) -> String {
    serde_json::to_value(m)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned))
        .unwrap_or_default()
}

fn random_name() -> String {
    let mut b = [0u8; 4];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = io::Read::read_exact(&mut f, &mut b);
    }
    format!("s-{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3])
}

fn create(state: &State, c: CreateSession) -> Msg {
    let name = c.name.unwrap_or_else(random_name);
    if !valid_name(&name) {
        return error(
            ErrorCode::BadName,
            format!("bad session name {name:?}: use 1-64 of A-Z a-z 0-9 . _ -"),
        );
    }
    // Held until the holder is registered: two creates of one name would
    // otherwise both pass the check below, and the second holder could
    // take the first one's socket, leaving it running and unreachable.
    let lock = state.registry.name_lock(&name);
    let _ordered = lock.lock().unwrap_or_else(|e| e.into_inner());
    if state.registry.get(&name).is_some() {
        return error(
            ErrorCode::Exists,
            format!("a session named {name} already exists"),
        );
    }
    if let Some((k, _)) = c.env.iter().find(|(k, _)| k.is_empty() || k.contains('=')) {
        return error(
            ErrorCode::Unsupported,
            format!("bad environment variable name {k:?}"),
        );
    }
    let spec = SessionSpec {
        name: name.clone(),
        cwd: c.cwd,
        command: c.command,
        env: c.env,
        cols: c.cols,
        rows: c.rows,
        replay: None,
    };
    match sessions::start(&state.registry, &state.holder_exe, spec) {
        Ok(info) => Msg::Created(Box::new(info)),
        // A holder of that name this server has not registered (yet): its
        // bind settled it.
        Err(e) if e.kind() == ErrorKind::Other && e.to_string().contains("is already running") => {
            error(
                ErrorCode::Exists,
                format!("a session named {name} already exists"),
            )
        }
        Err(e) => error(
            ErrorCode::Internal,
            format!("could not start the session: {e}"),
        ),
    }
}

/// The file in the state folder that says the app handed hibernation over.
pub const HANDED_OVER: &str = "hibernation-handed-over";

/// Whether the app handed hibernation over before this start.
pub fn handed_over(state_root: &std::path::Path) -> bool {
    state_root.join(HANDED_OVER).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    /// Sends a frame header promising `MAX_FRAME` bytes and a few of them,
    /// then nothing; notes the most room any read offered.
    struct Promise {
        sent: Vec<u8>,
        pos: usize,
        most_room: usize,
    }

    impl AsyncRead for Promise {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            self.most_room = self.most_room.max(buf.remaining());
            if self.pos == self.sent.len() {
                return Poll::Pending;
            }
            let n = buf.remaining().min(self.sent.len() - self.pos);
            let start = self.pos;
            buf.put_slice(&self.sent[start..start + n]);
            self.pos += n;
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_frame_header_alone_does_not_claim_its_whole_length() {
        // A client that says 16 MiB follow and sends five bytes must not
        // cost the server 16 MiB per connection.
        let mut sent = (MAX_FRAME as u32).to_be_bytes().to_vec();
        sent.extend_from_slice(&[2, b'a', b'b', b'c', b'd']);
        let mut p = Promise {
            sent,
            pos: 0,
            most_room: 0,
        };
        let read = tokio::time::timeout(Duration::from_millis(200), read_frame_async(&mut p));
        assert!(read.await.is_err(), "a frame cannot be whole yet");
        assert!(
            p.most_room < 1024 * 1024,
            "a read offered {} bytes of room",
            p.most_room
        );
    }
}
