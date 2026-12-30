//! The holder's event loop: one thread polling the pty, the listening socket
//! and every client. Nothing in it blocks; a client that cannot keep up is
//! disconnected rather than waited on.

use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use zetty_proto::{
    ErrorCode, Frame, KIND_INPUT, MAX_FRAME, Msg, SessionInfo, negotiate, read_frame, write_frame,
};

use crate::meta;
use crate::session::{INPUT_BACKLOG_MAX, Session};

/// Output queued for one client beyond which it is disconnected.
pub const CLIENT_QUEUE_MAX: usize = 8 * 1024 * 1024;
/// An attach snapshot goes out in frames of at most this.
const SNAPSHOT_CHUNK: usize = 1024 * 1024;

/// How long a program has to leave after SIGHUP before its group is killed.
pub const KILL_GRACE: Duration = Duration::from_secs(3);

/// Most bytes read from one client per turn of the loop.
const CLIENT_READ_MAX: usize = 1024 * 1024;

const TICK: Duration = Duration::from_millis(100);

/// How long after the session's size last changed every view is sent the
/// screen again: a window being dragged resizes many times a second.
const RESYNC_DELAY: Duration = Duration::from_millis(150);

/// How long to leave waiting connections alone after one could not be
/// accepted (out of descriptors): Linux keeps it queued, and the listener
/// stays readable, so retrying at once would spin.
const ACCEPT_PAUSE: Duration = Duration::from_millis(250);

pub struct Config {
    pub dir: PathBuf,
    pub name: String,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
    pub env: Vec<(String, String)>,
    pub command: Vec<String>,
    /// A saved screen to show before the program starts; deleted once read.
    pub replay: Option<PathBuf>,
}

pub struct Holder {
    dir: PathBuf,
    /// `<name>.lock`, held while this holder runs.
    _lock: std::fs::File,
    listener: UnixListener,
    session: Session,
    info: SessionInfo,
    clients: Vec<Client>,
    kill_at: Option<Instant>,
    /// When the views marked `resync` are sent the screen again.
    resync_at: Option<Instant>,
    /// A client asked for the session to end.
    killing: bool,
    /// The program side of the pty has closed; stop polling it for output.
    master_hup: bool,
    /// No accepting until then: the last accept failed.
    accept_after: Option<Instant>,
    /// The last checkpoint written: its path, and its bytes' length and
    /// hash. An unchanged screen is told from this, never by reading the
    /// file back (up to 10 MB, from a disk that may be slow) in the loop.
    last_checkpoint: Option<(PathBuf, usize, u64)>,
    /// When an attached view last sent input (Unix milliseconds).
    last_input_unix_ms: Option<i64>,
}

struct Client {
    stream: UnixStream,
    inbuf: Vec<u8>,
    out: Vec<u8>,
    out_pos: usize,
    greeted: bool,
    attached: bool,
    /// The view's own size, once it attached.
    size: Option<(u16, u16)>,
    /// On screen (`Msg::Visibility`); a view that never says counts as shown.
    shown: bool,
    /// To be sent the screen again at `resync_at`.
    resync: bool,
    /// Close once `out` is flushed (after a refusal).
    closing: bool,
    /// The client closed its side; frames already read still count.
    eof: bool,
    dead: bool,
    /// Bytes written to the socket so far: `out_pos` counted from the start.
    sent: u64,
    /// Replies the client asked for (a snapshot, a capture) not yet wholly
    /// sent, as `[start, end)` in the same count. Their unsent bytes are
    /// room above the queue limit; output queued before them is not.
    replies: std::collections::VecDeque<(u64, u64)>,
}

impl Client {
    fn new(stream: UnixStream) -> Client {
        Client {
            stream,
            inbuf: Vec::new(),
            out: Vec::new(),
            out_pos: 0,
            greeted: false,
            attached: false,
            size: None,
            shown: true,
            resync: false,
            closing: false,
            eof: false,
            dead: false,
            sent: 0,
            replies: std::collections::VecDeque::new(),
        }
    }

    fn pending(&self) -> usize {
        self.out.len() - self.out_pos
    }

    /// Reply bytes still to send: room above the queue limit.
    fn slack(&self) -> usize {
        self.replies
            .iter()
            .map(|&(start, end)| (end - start.max(self.sent)) as usize)
            .sum()
    }

    fn send(&mut self, frame: &Frame) {
        if self.dead {
            return;
        }
        if write_frame(&mut self.out, frame).is_err()
            || self.pending() > CLIENT_QUEUE_MAX + self.slack()
        {
            // Too far behind, or a frame that cannot be sent: let it go
            // rather than hold everyone else up.
            self.dead = true;
            self.out.clear();
            self.out_pos = 0;
        }
    }

    /// Sends a reply the client asked for, however big: it is not a sign of
    /// the client falling behind.
    fn send_reply(&mut self, frame: &Frame) {
        if self.dead {
            return;
        }
        let start = self.sent + self.pending() as u64;
        if write_frame(&mut self.out, frame).is_err() {
            self.dead = true;
            self.out.clear();
            self.out_pos = 0;
            return;
        }
        let end = self.sent + self.pending() as u64;
        self.replies.push_back((start, end));
    }

    fn msg(&mut self, m: Msg) {
        self.send(&Frame::Control(m));
    }

    fn error(&mut self, code: ErrorCode, message: impl Into<String>) {
        self.msg(Msg::Error {
            code,
            message: message.into(),
        });
    }

    /// Writes what the socket takes now.
    fn flush(&mut self) {
        while self.pending() > 0 && !self.dead {
            match self.stream.write(&self.out[self.out_pos..]) {
                Ok(0) => self.dead = true,
                Ok(n) => {
                    self.out_pos += n;
                    self.sent += n as u64;
                    while self
                        .replies
                        .front()
                        .is_some_and(|&(_, end)| end <= self.sent)
                    {
                        self.replies.pop_front();
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => self.dead = true,
            }
        }
        if self.out_pos == self.out.len() {
            self.out.clear();
            self.out_pos = 0;
            if self.closing {
                self.dead = true;
            }
        } else if self.out_pos > self.out.len() / 2 {
            self.out.drain(..self.out_pos);
            self.out_pos = 0;
        }
    }

    /// Reads what has arrived, up to a per-turn limit.
    fn fill(&mut self) {
        let mut buf = [0u8; 64 * 1024];
        let mut got = 0;
        while got < CLIENT_READ_MAX {
            match self.stream.read(&mut buf) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(n) => {
                    self.inbuf.extend_from_slice(&buf[..n]);
                    got += n;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // Linux resets a connection closed with unread data in it
                // (a reply the client never read). Like an end of file, the
                // frames that came before it still count.
                Err(_) => {
                    self.eof = true;
                    break;
                }
            }
        }
    }

    /// Whether the next frame in `inbuf` is input (whole or not yet).
    fn input_is_next(&self) -> bool {
        self.inbuf.len() > 4 && self.inbuf[4] == KIND_INPUT
    }

    /// Whether `inbuf` holds a whole frame at its front.
    fn has_whole_frame(&self) -> bool {
        self.inbuf.len() >= 4
            && self.inbuf.len()
                >= 4 + u32::from_be_bytes([
                    self.inbuf[0],
                    self.inbuf[1],
                    self.inbuf[2],
                    self.inbuf[3],
                ]) as usize
    }

    /// The next whole frame in `inbuf`. A malformed one ends the client.
    fn next_frame(&mut self) -> Option<Frame> {
        if self.dead || self.inbuf.len() < 4 {
            return None;
        }
        let len = u32::from_be_bytes([self.inbuf[0], self.inbuf[1], self.inbuf[2], self.inbuf[3]])
            as usize;
        if len == 0 || len > MAX_FRAME {
            self.dead = true;
            return None;
        }
        if self.inbuf.len() < 4 + len {
            return None;
        }
        let frame = read_frame(&mut &self.inbuf[..4 + len]);
        self.inbuf.drain(..4 + len);
        match frame {
            Ok(Some(f)) => Some(f),
            _ => {
                self.dead = true;
                None
            }
        }
    }
}

/// An SGR mouse report's `Cb;Cx;Cy` that is the pointer moving (bit 32,
/// a button held or not: a drag began with a press, which counted) or the
/// wheel (64 to 67), never a click. Programs that track any motion (Claude
/// does) hear the pointer cross a pane, or a pane rebuilt under it.
fn pointer_only(params: &[u8]) -> bool {
    let first = params.split(|&b| b == b';').next().unwrap_or_default();
    let Some(cb) = std::str::from_utf8(first)
        .ok()
        .and_then(|t| t.parse::<u32>().ok())
    else {
        return false;
    };
    // Shift, meta and control (4, 8, 16) ride along with any of them.
    let button = cb & !(4 | 8 | 16);
    button & 32 != 0 || (64..=67).contains(&button)
}

/// Whether `bytes` is nothing but the terminal answering a program, never
/// a person: focus reports (`ESC [ I` / `ESC [ O`), and the replies to its
/// queries (device attributes `CSI ? … c` / `CSI > … c`, a size or window
/// report `CSI … t`, the cursor's place `CSI … R`, a status `CSI … n`, a
/// mode `CSI ? … $ y`, keyboard flags `CSI ? … u`, any OSC or DCS answer),
/// and the pointer passing over or a wheel turning (`pointer_only`). A key,
/// an arrow (`CSI A`) included, is a person's, and so is a click.
fn only_terminal_replies(bytes: &[u8]) -> bool {
    const ESC: u8 = 0x1b;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != ESC || i + 1 >= bytes.len() {
            return false;
        }
        match bytes[i + 1] {
            b'[' => {
                let start = i + 2;
                let mut j = start;
                while j < bytes.len() && (0x30..=0x3f).contains(&bytes[j]) {
                    j += 1;
                }
                let params = &bytes[start..j];
                let inter = j;
                while j < bytes.len() && (0x20..=0x2f).contains(&bytes[j]) {
                    j += 1;
                }
                let intermediates = &bytes[inter..j];
                let Some(&last) = bytes.get(j) else {
                    return false;
                };
                let private = matches!(params.first(), Some(b'?' | b'>'));
                let reply = match last {
                    b'I' | b'O' => params.is_empty() && intermediates.is_empty(),
                    b'c' => private,
                    b't' | b'R' | b'n' => !params.is_empty(),
                    b'y' => intermediates == b"$",
                    b'u' => params.first() == Some(&b'?'),
                    b'M' | b'm' if params.first() == Some(&b'<') => pointer_only(&params[1..]),
                    _ => false,
                };
                if !reply {
                    return false;
                }
                i = j + 1;
            }
            b']' | b'P' => {
                // Up to BEL (OSC only) or ST (`ESC \`).
                let osc = bytes[i + 1] == b']';
                let mut j = i + 2;
                loop {
                    match bytes.get(j) {
                        None => return false,
                        Some(0x07) if osc => {
                            j += 1;
                            break;
                        }
                        Some(&ESC) if bytes.get(j + 1) == Some(&b'\\') => {
                            j += 2;
                            break;
                        }
                        Some(_) => j += 1,
                    }
                }
                i = j;
            }
            _ => return false,
        }
    }
    !bytes.is_empty()
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(target_os = "macos")]
fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: getpeereid writes two ids.
    if unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

#[cfg(not(target_os = "macos"))]
fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: SO_PEERCRED fills one ucred.
    let rc = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if rc == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(cred.uid)
}

/// Takes `<name>.lock` for as long as this holder runs (it closes on exec,
/// so the program never holds it): how zettyd tells a holder that is
/// stopped or not accepting from one that is gone. Held already is a live
/// holder of that name.
fn lock(dir: &Path, name: &str) -> io::Result<std::fs::File> {
    use std::os::unix::fs::MetadataExt;
    let path = meta::lock_path(dir, name);
    // zettyd takes a gone holder's lock for a moment to see that it is free:
    // a held lock gets a short while before it counts as a live holder's.
    let deadline = Instant::now() + Duration::from_millis(200);
    loop {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)?;
        // SAFETY: flock on a descriptor of ours.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            // A holder ending unlinks its lock, then lets go of it: the file
            // locked must still be the one at the path, or open that anew.
            let (held, now) = (file.metadata()?, std::fs::metadata(&path));
            if now.is_ok_and(|now| (now.dev(), now.ino()) == (held.dev(), held.ino())) {
                return Ok(file);
            }
            continue;
        }
        let e = io::Error::last_os_error();
        if e.kind() != ErrorKind::WouldBlock {
            return Err(e);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!("a session named {name} is already running"),
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Binds `<name>.sock`, replacing a stale one but never a live holder's.
/// Called holding the name's lock: a holder of an older build keeps none,
/// so a socket that still answers is one of those.
fn bind(dir: &Path, name: &str) -> io::Result<UnixListener> {
    let path = meta::socket_path(dir, name);
    meta::check_socket_path(&path)?;
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                format!("a session named {name} is already running"),
            ));
        }
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

impl Holder {
    /// Listens, starts the program and writes the meta file. On error nothing
    /// is left behind.
    pub fn start(cfg: Config) -> io::Result<Holder> {
        if !zetty_proto::valid_name(&cfg.name) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("bad session name {:?}", cfg.name),
            ));
        }
        meta::ensure_dir(&cfg.dir)?;
        let lock = lock(&cfg.dir, &cfg.name)?;
        let listener = bind(&cfg.dir, &cfg.name)?;
        let prelude = cfg.replay.as_deref().map(read_replay).unwrap_or_default();
        let started = Session::spawn_after(
            &cfg.command,
            &cfg.cwd,
            &cfg.env,
            cfg.cols,
            cfg.rows,
            &prelude,
        )
        .and_then(|session| {
            let info = SessionInfo {
                name: cfg.name.clone(),
                holder_pid: std::process::id() as i32,
                child_pid: session.child_pid(),
                foreground_pgid: session.foreground_pgid(),
                foreground: None,
                cols: cfg.cols,
                rows: cfg.rows,
                cwd: cfg.cwd.display().to_string(),
                command: cfg.command.clone(),
                created_unix: now_unix(),
                holder_protocol: crate::HOLDER_PROTOCOL,
                last_input_unix_ms: None,
                attached_views: None,
            };
            meta::write(&cfg.dir, &info)?;
            Ok((session, info))
        });
        match started {
            Ok((session, info)) => Ok(Holder {
                dir: cfg.dir,
                _lock: lock,
                listener,
                session,
                info,
                clients: Vec::new(),
                kill_at: None,
                resync_at: None,
                killing: false,
                master_hup: false,
                accept_after: None,
                last_checkpoint: None,
                last_input_unix_ms: None,
            }),
            Err(e) => {
                meta::remove(&cfg.dir, &cfg.name);
                Err(e)
            }
        }
    }

    pub fn info(&self) -> &SessionInfo {
        &self.info
    }

    /// Serves until the program exits; returns its exit status.
    pub fn run(mut self) -> i32 {
        loop {
            if let Some(status) = self.session.try_wait().unwrap_or(None) {
                return self.finish(status);
            }
            self.turn();
        }
    }

    fn turn(&mut self) {
        let input_full = self.session.input_backlog() > INPUT_BACKLOG_MAX;
        let (listen_ev, master_ev, client_ev) = {
            let mut fds = Vec::with_capacity(2 + self.clients.len());
            if self.accept_after.is_some_and(|t| Instant::now() >= t) {
                self.accept_after = None;
            }
            let listen_flags = if self.accept_after.is_none() {
                PollFlags::POLLIN
            } else {
                PollFlags::empty()
            };
            fds.push(PollFd::new(self.listener.as_fd(), listen_flags));
            let mut master_flags = PollFlags::empty();
            if !self.master_hup {
                master_flags |= PollFlags::POLLIN;
            }
            if !self.master_hup && self.session.input_backlog() > 0 {
                master_flags |= PollFlags::POLLOUT;
            }
            // After a hangup poll reports POLLHUP whatever was asked for, so
            // a terminal with nothing to wait on stays out of the set (the
            // tick still notices the program exiting).
            let poll_master = !master_flags.is_empty();
            if poll_master {
                fds.push(PollFd::new(self.session.master_fd(), master_flags));
            }
            for c in &self.clients {
                let mut f = PollFlags::empty();
                // A client whose next frame is input waits while the queue
                // is full, and is read no further once that frame is in;
                // every other client is still read and answered.
                let waits = input_full && c.input_is_next() && c.has_whole_frame();
                if !waits && !c.closing && !c.eof {
                    f |= PollFlags::POLLIN;
                }
                if c.pending() > 0 {
                    f |= PollFlags::POLLOUT;
                }
                fds.push(PollFd::new(c.stream.as_fd(), f));
            }
            let timeout = PollTimeout::try_from(TICK).unwrap_or(PollTimeout::NONE);
            match poll(&mut fds, timeout) {
                Ok(_) => {}
                Err(nix::errno::Errno::EINTR) => return,
                Err(_) => {
                    std::thread::sleep(TICK);
                    return;
                }
            }
            let ev: Vec<PollFlags> = fds
                .iter()
                .map(|f| f.revents().unwrap_or(PollFlags::empty()))
                .collect();
            if poll_master {
                (ev[0], ev[1], ev[2..].to_vec())
            } else {
                (ev[0], PollFlags::empty(), ev[1..].to_vec())
            }
        };

        let hup = PollFlags::POLLHUP | PollFlags::POLLERR;
        if master_ev.intersects(PollFlags::POLLIN | hup) {
            let out = self.session.pump().unwrap_or_default();
            if out.is_empty() && master_ev.intersects(hup) {
                // Nothing will read queued input now, and waiting to write
                // it would keep the hung-up terminal in the poll set.
                self.master_hup = true;
                self.session.drop_input();
            }
            self.broadcast(&out);
        } else if master_ev.contains(PollFlags::POLLOUT) {
            let _ = self.session.flush_input();
        }

        for (c, ev) in self.clients.iter_mut().zip(client_ev) {
            if ev.intersects(PollFlags::POLLIN | hup) {
                c.fill();
            }
        }
        for i in 0..self.clients.len() {
            loop {
                if self.clients[i].input_is_next()
                    && self.session.input_backlog() > INPUT_BACKLOG_MAX
                {
                    break;
                }
                let Some(frame) = self.clients[i].next_frame() else {
                    break;
                };
                self.handle(i, frame);
            }
        }
        for c in &mut self.clients {
            c.flush();
            // A client that closed its sending side stays until its
            // input is queued (it may be waiting for room) and every reply
            // has gone out (it may be waiting to read them).
            if c.eof && !c.has_whole_frame() && c.pending() == 0 {
                c.dead = true;
            }
        }

        if listen_ev.contains(PollFlags::POLLIN) {
            self.accept();
        }

        if self.kill_at.is_some_and(|t| Instant::now() >= t) {
            self.kill_at = None;
            self.session.kill_all();
        }

        let before = self.clients.len();
        self.clients.retain(|c| !c.dead);
        if self.clients.len() != before {
            self.update_answering();
            self.fit();
        }
        if self.resync_at.is_some_and(|t| Instant::now() >= t) {
            self.resync();
        }
    }

    fn accept(&mut self) {
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    // The directory is 0700 already; this is the second lock.
                    if peer_uid(&stream).ok() != Some(uid) || stream.set_nonblocking(true).is_err()
                    {
                        continue;
                    }
                    self.clients.push(Client::new(stream));
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.accept_after = Some(Instant::now() + ACCEPT_PAUSE);
                    break;
                }
            }
        }
    }

    fn broadcast(&mut self, out: &[u8]) {
        if out.is_empty() {
            return;
        }
        let frame = Frame::Output(out.to_vec());
        for c in self.clients.iter_mut().filter(|c| c.attached) {
            c.send(&frame);
        }
    }

    fn update_answering(&mut self) {
        let attached = self.clients.iter().any(|c| c.attached && !c.dead);
        self.session.set_answering(!attached);
    }

    /// The size every view shown can show: the smallest width and the
    /// smallest height among them. None while no view is shown.
    fn shared_size(&self) -> Option<(u16, u16)> {
        self.clients
            .iter()
            .filter(|c| c.attached && !c.dead && c.shown)
            .filter_map(|c| c.size)
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
    }

    /// Sizes the session to the views shown. When that changes, each view's
    /// terminal still holds the screen as it was drawn for the old size, so
    /// every view is sent it again (`resync`). With none shown, the size stays.
    fn fit(&mut self) {
        let Some((cols, rows)) = self.shared_size() else {
            return;
        };
        if (cols, rows) == (self.info.cols, self.info.rows) || self.resize(cols, rows).is_err() {
            return;
        }
        for c in self.clients.iter_mut().filter(|c| c.attached) {
            c.resync = true;
        }
        self.resync_at = Some(Instant::now() + RESYNC_DELAY);
    }

    fn mark_resync(&mut self, i: usize) {
        self.clients[i].resync = true;
        self.resync_at.get_or_insert(Instant::now() + RESYNC_DELAY);
    }

    /// Sends each marked view the screen again, drawn for its own height.
    fn resync(&mut self) {
        self.resync_at = None;
        for i in 0..self.clients.len() {
            let c = &mut self.clients[i];
            if !std::mem::take(&mut c.resync) || !c.attached || c.dead {
                continue;
            }
            let view = c.size.unwrap_or((self.info.cols, self.info.rows));
            if let Ok(bytes) = self.session.view_snapshot(view, true) {
                let c = &mut self.clients[i];
                for chunk in bytes.chunks(SNAPSHOT_CHUNK) {
                    c.send_reply(&Frame::Output(chunk.to_vec()));
                }
            }
        }
    }

    fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        if (cols, rows) == (self.info.cols, self.info.rows) {
            return Ok(());
        }
        self.session.resize(cols, rows)?;
        self.info.cols = cols;
        self.info.rows = rows;
        let _ = meta::write(&self.dir, &self.info);
        Ok(())
    }

    fn handle(&mut self, i: usize, frame: Frame) {
        if !self.clients[i].greeted {
            let c = &mut self.clients[i];
            match frame {
                Frame::Control(Msg::Hello { min, max, .. }) => match negotiate(min, max) {
                    Ok(version) => {
                        c.greeted = true;
                        c.msg(Msg::Welcome {
                            version,
                            server: format!("zetty-holder {}", env!("CARGO_PKG_VERSION")),
                        });
                    }
                    Err(refusal) => {
                        c.msg(refusal);
                        c.closing = true;
                    }
                },
                _ => {
                    c.error(ErrorCode::Unsupported, "say hello first");
                    c.closing = true;
                }
            }
            return;
        }
        match frame {
            Frame::Input(bytes) => {
                // Only a view is a person typing; a one-shot send is a
                // program (an agent, zettyd) acting on the pane. A focus
                // report or a reply to a query is the terminal's.
                if self.clients[i].attached && !only_terminal_replies(&bytes) {
                    self.last_input_unix_ms = Some(now_unix_ms());
                }
                self.session.queue_input(&bytes)
            }
            Frame::Output(_) => {
                self.clients[i].error(ErrorCode::Unsupported, "output goes the other way")
            }
            Frame::Control(m) => self.control(i, m),
        }
    }

    fn control(&mut self, i: usize, m: Msg) {
        match m {
            Msg::Attach { cols, rows, shown } => {
                if let Err(e) = crate::session::check_size(cols, rows) {
                    self.clients[i].error(ErrorCode::Unsupported, e.to_string());
                    return;
                }
                let c = &mut self.clients[i];
                c.attached = true;
                c.size = Some((cols, rows));
                c.shown = shown;
                self.fit();
                // This view is sent the screen now, not again in a moment.
                self.clients[i].resync = false;
                let snapshot = self
                    .session
                    .view_snapshot((cols, rows), false)
                    .unwrap_or_default();
                let (cols, rows) = (self.info.cols, self.info.rows);
                let c = &mut self.clients[i];
                c.msg(Msg::Attached {
                    cols,
                    rows,
                    shared: true,
                });
                for chunk in snapshot.chunks(SNAPSHOT_CHUNK) {
                    c.send_reply(&Frame::Output(chunk.to_vec()));
                }
                self.update_answering();
            }
            Msg::Resize { cols, rows } if self.clients[i].attached => {
                if let Err(e) = crate::session::check_size(cols, rows) {
                    self.clients[i].error(ErrorCode::Unsupported, e.to_string());
                    return;
                }
                if self.clients[i].size != Some((cols, rows)) {
                    self.clients[i].size = Some((cols, rows));
                    // Its terminal rewrapped what it showed at its new size.
                    self.mark_resync(i);
                }
                self.fit();
            }
            Msg::Resize { cols, rows } => {
                if let Err(e) = self.resize(cols, rows) {
                    self.clients[i].error(ErrorCode::Unsupported, e.to_string());
                }
            }
            Msg::Visibility { shown } => {
                let c = &mut self.clients[i];
                let appeared = shown && !c.shown && c.attached;
                c.shown = shown;
                if appeared {
                    // Hidden, it may have been smaller than the session.
                    self.mark_resync(i);
                }
                self.fit();
            }
            Msg::Capture { vt } => match self.session.capture(vt) {
                Ok(text) => {
                    let reply = Frame::Control(Msg::Captured { text });
                    let mut probe = Vec::new();
                    if write_frame(&mut probe, &reply).is_ok() {
                        self.clients[i].send_reply(&reply);
                    } else {
                        self.clients[i].error(
                            ErrorCode::Unsupported,
                            format!(
                                "the capture is over {} MiB, too big to send",
                                MAX_FRAME >> 20
                            ),
                        );
                    }
                }
                Err(e) => self.clients[i].error(ErrorCode::Internal, e.to_string()),
            },
            Msg::Checkpoint { path } => match self.checkpoint(Path::new(&path)) {
                Ok(written) => self.clients[i].msg(Msg::Checkpointed { written }),
                Err(e) => {
                    self.clients[i].error(ErrorCode::Internal, format!("checkpoint {path}: {e}"))
                }
            },
            Msg::Info => {
                let mut info = self.info.clone();
                info.foreground_pgid = self.session.foreground_pgid();
                info.foreground = self.session.foreground_name();
                info.last_input_unix_ms = self.last_input_unix_ms;
                info.attached_views = Some(
                    self.clients
                        .iter()
                        .filter(|c| c.attached && !c.dead)
                        .count() as u32,
                );
                self.clients[i].msg(Msg::InfoReply(Box::new(info)));
            }
            Msg::Kill => {
                self.session.hang_up_all();
                self.kill_at.get_or_insert(Instant::now() + KILL_GRACE);
                self.killing = true;
            }
            other => {
                let kind = serde_json::to_value(&other)
                    .ok()
                    .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned))
                    .unwrap_or_default();
                self.clients[i].error(
                    ErrorCode::Unsupported,
                    format!("a session holder does not take {kind}"),
                );
            }
        }
    }

    /// Writes the screen for a later replay, whole or not at all, unless the
    /// file already holds it. No flush to disk here, which would stall the
    /// loop: zettyd flushes the file once this answers that it was written.
    fn checkpoint(&mut self, path: &Path) -> io::Result<bool> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "the path must be absolute",
            ));
        }
        let bytes = self.session.capture_for_replay()?;
        let seal = (path.to_path_buf(), bytes.len(), hash(&bytes));
        // A file someone removed is written again, unchanged or not.
        if self.last_checkpoint.as_ref() == Some(&seal) && path.exists() {
            return Ok(false);
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
        let create = || {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
        };
        let mut f = match create() {
            // Left by an earlier checkpoint of this holder that failed midway.
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                std::fs::remove_file(&tmp)?;
                create()?
            }
            other => other?,
        };
        let written = f
            .write_all(&bytes)
            .and_then(|_| std::fs::rename(&tmp, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        written?;
        self.last_checkpoint = Some(seal);
        Ok(true)
    }

    /// The program has exited: hand on its last output, tell every client,
    /// and remove the holder's files.
    fn finish(mut self, status: i32) -> i32 {
        for _ in 0..16 {
            let out = self.session.pump().unwrap_or_default();
            if out.is_empty() {
                break;
            }
            self.broadcast(&out);
        }
        if self.killing {
            // Killed: whatever is left of the session goes now, including
            // jobs that ignored the hangup.
            self.session.kill_all();
        } else {
            // Anything the program left running in its group goes with it,
            // as when a terminal window closes.
            self.session.hang_up();
        }
        meta::remove(&self.dir, &self.info.name);
        let deadline = Instant::now() + Duration::from_secs(1);
        for c in &mut self.clients {
            if c.greeted {
                c.msg(Msg::Exited { status });
            }
            while c.pending() > 0 && !c.dead && Instant::now() < deadline {
                c.flush();
                if c.pending() > 0 {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
        status
    }
}

fn hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// The divider drawn under a replayed screen, dim.
pub const RESTORED_DIVIDER: &[u8] =
    b"\r\n\x1b[2m\xe2\x94\x80\xe2\x94\x80 restored \xe2\x94\x80\xe2\x94\x80\x1b[0m\r\n";

/// A replay file's text and colours plus the divider, or nothing if it
/// cannot be read: a lost screen never stops a session from starting.
fn read_replay(path: &Path) -> Vec<u8> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let mut out = crate::replay::text_and_colours(&bytes);
            out.extend_from_slice(RESTORED_DIVIDER);
            out
        }
        Err(e) => {
            eprintln!("zetty-holder: replay {}: {e}", path.display());
            Vec::new()
        }
    }
}
