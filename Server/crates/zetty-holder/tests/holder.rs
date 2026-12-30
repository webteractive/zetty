use std::io::{BufRead, BufReader};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use zetty_proto::{Frame, Msg, SessionInfo, read_frame, write_frame};

const HOLDER: &str = env!("CARGO_BIN_EXE_zetty-holder");

struct Holder {
    child: Child,
    info: SessionInfo,
    dir: PathBuf,
}

impl Drop for Holder {
    fn drop(&mut self) {
        unsafe { libc::kill(-self.info.child_pid, libc::SIGKILL) };
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Holder {
    fn socket(&self) -> PathBuf {
        self.dir.join(format!("{}.sock", self.info.name))
    }
}

/// Starts a holder and returns its ready line, raw.
fn launch(dir: &Path, name: &str, script: &str) -> (Child, String) {
    launch_with(dir, name, script, &[])
}

fn launch_with(dir: &Path, name: &str, script: &str, extra: &[&str]) -> (Child, String) {
    let (read_end, write_end): (OwnedFd, OwnedFd) = nix::unistd::pipe().unwrap();
    let child = Command::new(HOLDER)
        .arg("--dir")
        .arg(dir)
        .args([
            "--name", name, "--cwd", "/tmp", "--cols", "80", "--rows", "24",
        ])
        .args(["--ready-fd", &write_end.as_raw_fd().to_string()])
        .args(extra)
        .args(["--", "/bin/sh", "-c", script])
        .spawn()
        .unwrap();
    drop(write_end);
    let mut line = String::new();
    BufReader::new(std::fs::File::from(read_end))
        .read_line(&mut line)
        .unwrap();
    (child, line)
}

fn start(script: &str) -> (Holder, tempfile::TempDir) {
    start_with(script, &[])
}

fn start_with(script: &str, extra: &[&str]) -> (Holder, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("holders");
    let (child, line) = launch_with(&dir, "s1", script, extra);
    let info: SessionInfo = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    (Holder { child, info, dir }, tmp)
}

struct Client {
    stream: UnixStream,
}

impl Client {
    fn connect(h: &Holder) -> Client {
        let stream = UnixStream::connect(h.socket()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut c = Client { stream };
        c.send(Msg::Hello {
            min: 1,
            max: 1,
            client: "test".into(),
        });
        match c.recv() {
            Some(Frame::Control(Msg::Welcome { version: 1, .. })) => c,
            other => panic!("no welcome: {other:?}"),
        }
    }
    fn send(&mut self, m: Msg) {
        write_frame(&mut self.stream, &Frame::Control(m)).unwrap();
    }
    fn input(&mut self, b: &[u8]) {
        write_frame(&mut self.stream, &Frame::Input(b.to_vec())).unwrap();
    }
    fn recv(&mut self) -> Option<Frame> {
        read_frame(&mut self.stream).ok().flatten()
    }
    fn attach(&mut self) -> String {
        self.send(Msg::Attach {
            cols: 80,
            rows: 24,
            shown: true,
        });
        assert!(matches!(
            self.recv(),
            Some(Frame::Control(Msg::Attached { .. }))
        ));
        match self.recv() {
            Some(Frame::Output(b)) => String::from_utf8_lossy(&b).into_owned(),
            other => panic!("no snapshot: {other:?}"),
        }
    }
    /// Reads output until it contains `what`.
    fn output_until(&mut self, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = String::new();
        while Instant::now() < deadline {
            match self.recv() {
                Some(Frame::Output(b)) => seen.push_str(&String::from_utf8_lossy(&b)),
                Some(_) => {}
                None => break,
            }
            if seen.contains(what) {
                return;
            }
        }
        panic!("never saw {what:?}; saw {seen:?}");
    }
    fn info(&mut self) -> SessionInfo {
        self.send(Msg::Info);
        loop {
            match self.recv() {
                Some(Frame::Control(Msg::InfoReply(i))) => return *i,
                Some(_) => {}
                None => panic!("no info reply"),
            }
        }
    }
    fn exited(&mut self) -> i32 {
        loop {
            match self.recv() {
                Some(Frame::Control(Msg::Exited { status })) => return status,
                Some(_) => {}
                None => panic!("closed without Exited"),
            }
        }
    }
}

fn gone_within(path: &Path, secs: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if !path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn ready_line_describes_the_session() {
    let (h, _tmp) = start("sleep 30");
    assert_eq!(
        (h.info.name.as_str(), h.info.cols, h.info.rows),
        ("s1", 80, 24)
    );
    assert_eq!(h.info.holder_pid, h.child.id() as i32);
    let mode = std::fs::metadata(h.socket()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert!(h.dir.join("s1.json").exists());
}

#[test]
fn attach_replays_earlier_output_then_streams() {
    let (h, _tmp) = start("echo before-attach; sleep 1; echo after-attach; sleep 30");
    std::thread::sleep(Duration::from_millis(500));
    let mut c = Client::connect(&h);
    assert!(c.attach().contains("before-attach"));
    c.output_until("after-attach");
}

#[test]
fn two_clients_both_see_output_and_either_can_type() {
    let (h, _tmp) = start("cat");
    let mut a = Client::connect(&h);
    let mut b = Client::connect(&h);
    a.attach();
    b.attach();
    a.input(b"ping-from-a\r");
    a.output_until("ping-from-a");
    b.output_until("ping-from-a");
}

#[test]
fn a_client_leaving_does_not_end_the_session() {
    let (h, _tmp) = start("sleep 30");
    let mut a = Client::connect(&h);
    a.attach();
    drop(a);
    std::thread::sleep(Duration::from_millis(200));
    let mut b = Client::connect(&h);
    assert_eq!(b.info().child_pid, h.info.child_pid);
}

#[test]
fn a_client_that_stops_reading_is_dropped_not_waited_on() {
    let (h, _tmp) = start("yes flood-line");
    let mut stuck = Client::connect(&h);
    stuck.send(Msg::Attach {
        cols: 80,
        rows: 24,
        shown: true,
    });
    // Never read from `stuck` again.
    std::thread::sleep(Duration::from_secs(2));
    let mut b = Client::connect(&h);
    let t = Instant::now();
    b.info();
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "info took {:?}",
        t.elapsed()
    );
    // Eventually the holder gives up on `stuck`: its stream ends. (macOS
    // refuses setsockopt once the peer has closed, hence no unwrap.)
    let _ = stuck.stream.set_read_timeout(Some(Duration::from_secs(20)));
    let mut buf = vec![0u8; 1 << 20];
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        use std::io::{ErrorKind, Read};
        match stuck.stream.read(&mut buf) {
            Ok(0) => break,
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                panic!("stuck client was never dropped")
            }
            Err(_) => break, // reset by the holder
            Ok(_) => assert!(Instant::now() < deadline, "stuck client was never dropped"),
        }
    }
}

#[test]
fn kill_ends_a_program_that_ignores_hangup() {
    let (h, _tmp) = start("trap '' HUP; echo trapped; sleep 60");
    let mut c = Client::connect(&h);
    // Kill only once the trap is set, or the hangup can land first.
    capture_until(&mut c, false, "trapped");
    c.send(Msg::Kill);
    let t = Instant::now();
    let status = c.exited();
    assert!(t.elapsed() < Duration::from_secs(5));
    assert_eq!(status, 128 + libc::SIGKILL);
    assert!(gone_within(&h.socket(), 2) && gone_within(&h.dir.join("s1.json"), 2));
}

#[test]
fn exit_cleans_up_and_tells_clients() {
    let (h, _tmp) = start("sleep 0.5; exit 3");
    let mut c = Client::connect(&h);
    c.attach();
    assert_eq!(c.exited(), 3);
    assert!(gone_within(&h.socket(), 2) && gone_within(&h.dir.join("s1.json"), 2));
}

#[test]
fn a_newer_only_client_is_refused() {
    let (h, _tmp) = start("sleep 30");
    let mut stream = UnixStream::connect(h.socket()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write_frame(
        &mut stream,
        &Frame::Control(Msg::Hello {
            min: 2,
            max: 9,
            client: "future".into(),
        }),
    )
    .unwrap();
    assert!(matches!(
        read_frame(&mut stream).unwrap(),
        Some(Frame::Control(Msg::Refuse { min: 1, max: 1, .. }))
    ));
    assert!(read_frame(&mut stream).unwrap().is_none());
}

#[test]
fn bad_name_never_touches_the_filesystem() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("holders");
    let (mut child, line) = launch(&dir, "../evil", "sleep 30");
    assert!(line.contains("\"error\""), "{line:?}");
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert!(!tmp.path().join("evil.sock").exists() && !tmp.path().join("evil.json").exists());
}

#[test]
fn input_sent_just_before_closing_still_arrives() {
    let (h, _tmp) = start("stty -echo; cat");
    let mut s = UnixStream::connect(h.socket()).unwrap();
    write_frame(
        &mut s,
        &Frame::Control(Msg::Hello {
            min: 1,
            max: 1,
            client: "t".into(),
        }),
    )
    .unwrap();
    write_frame(&mut s, &Frame::Input(b"last-words\r".to_vec())).unwrap();
    drop(s);
    let mut c = Client::connect(&h);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        c.send(Msg::Capture { vt: false });
        if let Some(Frame::Control(Msg::Captured { text })) = c.recv()
            && text.contains("last-words")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "input sent before closing was lost"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn capture(c: &mut Client, vt: bool) -> String {
    c.send(Msg::Capture { vt });
    loop {
        match c.recv() {
            Some(Frame::Control(Msg::Captured { text })) => return text,
            Some(_) => {}
            None => panic!("no capture"),
        }
    }
}

fn capture_until(c: &mut Client, vt: bool, what: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let t = capture(c, vt);
        if t.contains(what) {
            return t;
        }
        assert!(Instant::now() < deadline, "never captured {what:?}: {t:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn replayed_screen_is_in_capture_before_the_program_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let snap = tmp.path().join("snap.vt");
    std::fs::write(&snap, b"\x1b[1mold-screen-line\x1b[0m\r\nsecond line\r\n").unwrap();
    let (h, _t) = start_with("sleep 30", &["--replay", snap.to_str().unwrap()]);
    let mut c = Client::connect(&h);
    let text = capture(&mut c, false);
    let old = text
        .find("old-screen-line")
        .unwrap_or_else(|| panic!("{text:?}"));
    let divider = text.find("restored").unwrap_or_else(|| panic!("{text:?}"));
    assert!(old < divider && text.contains("second line"), "{text:?}");
    let vt = capture(&mut c, true);
    assert!(
        vt.contains("[1m") || vt.contains(";1m"),
        "bold kept: {vt:?}"
    );
}

#[test]
fn replay_keeps_text_and_colors_but_no_modes() {
    // A replayed screen must not switch the new session into the alternate
    // screen, mouse reporting or bracketed paste, or set its title.
    let tmp = tempfile::tempdir().unwrap();
    let snap = tmp.path().join("snap.vt");
    std::fs::write(
        &snap,
        b"\x1b[?1049h\x1b[?1000h\x1b[?2004h\x1b]0;evil title\x07\x1bP+q544e\x1b\\\x1b[31mred-text\x1b[0m\r\n",
    )
    .unwrap();
    let (h, _t) = start_with("sleep 30", &["--replay", snap.to_str().unwrap()]);
    let mut c = Client::connect(&h);
    let vt = capture_until(&mut c, true, "red-text");
    for mode in ["?1049h", "?1000h", "?2004h", "evil title"] {
        assert!(!vt.contains(mode), "{mode} leaked: {vt:?}");
    }
    assert!(
        vt.contains("31m") || vt.contains("38;5;1m") || vt.contains(";1m"),
        "colour kept: {vt:?}"
    );
}

#[test]
fn the_replay_file_is_kept_for_another_reboot() {
    // A second reboot before the next checkpoint replays it again.
    let tmp = tempfile::tempdir().unwrap();
    let snap = tmp.path().join("snap.vt");
    std::fs::write(&snap, b"x\r\n").unwrap();
    let (h, _t) = start_with(
        "echo started; sleep 30",
        &["--replay", snap.to_str().unwrap()],
    );
    capture_until(&mut Client::connect(&h), false, "started");
    assert!(snap.exists());
}

#[test]
fn a_missing_replay_file_still_starts_the_session() {
    let (h, _t) = start_with(
        "echo started; sleep 30",
        &["--replay", "/nonexistent/snap.vt"],
    );
    let mut c = Client::connect(&h);
    capture_until(&mut c, false, "started");
}

#[test]
fn an_empty_replay_file_starts_the_session_with_only_the_divider() {
    // A checkpoint cut short before any byte reached the disk.
    let tmp = tempfile::tempdir().unwrap();
    let snap = tmp.path().join("snap.vt");
    std::fs::write(&snap, b"").unwrap();
    let (h, _t) = start_with(
        "echo after-start; sleep 30",
        &["--replay", snap.to_str().unwrap()],
    );
    let text = capture_until(&mut Client::connect(&h), false, "after-start");
    assert!(text.contains("restored"), "{text:?}");
}

#[test]
fn a_torn_replay_file_never_swallows_the_new_sessions_output() {
    // A checkpoint cut short mid-sequence: an escape left open in the
    // screen would eat what the new program writes after it.
    for torn in [
        &b"old-line\r\n\x1b]0;a title that never ends"[..],
        &b"old-line\r\n\x1b[38;2;10;20"[..],
        &b"old-line\r\n\x1bP+q54"[..],
        &b"old-line\r\n\xe2\x94"[..],
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let snap = tmp.path().join("snap.vt");
        std::fs::write(&snap, torn).unwrap();
        let (h, _t) = start_with(
            "echo after-start; sleep 30",
            &["--replay", snap.to_str().unwrap()],
        );
        let text = capture_until(&mut Client::connect(&h), false, "after-start");
        let old = text.find("old-line").unwrap_or_else(|| panic!("{text:?}"));
        let divider = text.find("restored").unwrap_or_else(|| panic!("{text:?}"));
        assert!(old < divider, "{text:?}");
    }
}

#[test]
fn soft_wrapped_rows_survive_attach() {
    // zmx#303: a long line wraps at 80 columns; the attach snapshot must keep
    // it one logical line, not two lines with a hard newline between.
    let (h, _t) = start("printf '%0200d\\n' 0; sleep 30");
    let mut c = Client::connect(&h);
    capture_until(&mut c, false, "0000000000");
    let snapshot = c.attach();
    assert!(
        snapshot.contains(&"0".repeat(200)),
        "wrap became a hard break: {snapshot:?}"
    );
}

#[test]
fn osc_133_marks_reach_an_attached_client_verbatim() {
    // zmx#329: prompt marks were rewritten on the way through. Live output
    // must reach clients byte for byte. (A reattach snapshot does not carry
    // the marks: Ghostty's formatter has no extra for them.)
    let (h, _t) = start("sleep 0.5; printf '\\033]133;A\\007prompt$ \\033]133;B\\007'; sleep 30");
    let mut c = Client::connect(&h);
    c.attach();
    c.output_until("\x1b]133;A\x07prompt$ \x1b]133;B\x07");
}

fn attach_at(c: &mut Client, cols: u16, rows: u16, shown: bool) -> bool {
    c.send(Msg::Attach { cols, rows, shown });
    let shared = match c.recv() {
        Some(Frame::Control(Msg::Attached { shared, .. })) => shared,
        other => panic!("not attached: {other:?}"),
    };
    assert!(matches!(c.recv(), Some(Frame::Output(_))), "no snapshot");
    shared
}

fn size_within(c: &mut Client, want: (u16, u16)) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let i = c.info();
        if (i.cols, i.rows) == want {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "size {:?}, wanted {want:?}",
            (i.cols, i.rows)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn attached_says_the_size_is_shared() {
    let (h, _t) = start("sleep 30");
    let mut a = Client::connect(&h);
    assert!(attach_at(&mut a, 80, 24, true));
}

#[test]
fn the_smallest_shown_view_sizes_the_session() {
    // Each view can show what the program draws only if it is at least
    // that big, so the session takes the smallest width and height shown.
    let (h, _t) = start("sleep 30");
    let mut a = Client::connect(&h);
    let mut b = Client::connect(&h);
    let mut q = Client::connect(&h);
    attach_at(&mut a, 100, 30, true);
    attach_at(&mut b, 90, 40, true);
    size_within(&mut q, (90, 30));
    b.send(Msg::Resize {
        cols: 120,
        rows: 50,
    });
    size_within(&mut q, (100, 30));
}

/// A view's size is what a screen could show: one far past that (from a
/// peer, say) is refused, and the session keeps its size and memory.
#[test]
fn a_size_no_screen_could_show_is_refused() {
    let (h, _t) = start("sleep 30");
    let mut a = Client::connect(&h);
    let mut q = Client::connect(&h);
    attach_at(&mut a, 80, 24, true);
    a.send(Msg::Resize {
        cols: u16::MAX,
        rows: u16::MAX,
    });
    assert!(
        matches!(a.recv(), Some(Frame::Control(Msg::Error { .. }))),
        "a huge size was taken"
    );
    size_within(&mut q, (80, 24));
    let mut b = Client::connect(&h);
    b.send(Msg::Attach {
        cols: u16::MAX,
        rows: 40,
        shown: true,
    });
    assert!(
        matches!(b.recv(), Some(Frame::Control(Msg::Error { .. }))),
        "a huge view was attached"
    );
    size_within(&mut q, (80, 24));
}

#[test]
fn a_hidden_view_does_not_size_the_session() {
    let (h, _t) = start("sleep 30");
    let mut a = Client::connect(&h);
    let mut b = Client::connect(&h);
    let mut q = Client::connect(&h);
    attach_at(&mut a, 100, 30, true);
    attach_at(&mut b, 90, 20, false);
    size_within(&mut q, (100, 30));
    b.send(Msg::Visibility { shown: true });
    size_within(&mut q, (90, 20));
    b.send(Msg::Visibility { shown: false });
    size_within(&mut q, (100, 30));
}

#[test]
fn with_no_view_shown_the_session_keeps_its_size() {
    let (h, _t) = start("sleep 30");
    let mut a = Client::connect(&h);
    let mut q = Client::connect(&h);
    attach_at(&mut a, 100, 30, true);
    a.send(Msg::Visibility { shown: false });
    std::thread::sleep(Duration::from_millis(200));
    size_within(&mut q, (100, 30));
}

#[test]
fn a_view_leaving_gives_its_size_back() {
    let (h, _t) = start("sleep 30");
    let mut a = Client::connect(&h);
    let mut q = Client::connect(&h);
    attach_at(&mut a, 100, 30, true);
    {
        let mut b = Client::connect(&h);
        attach_at(&mut b, 90, 20, true);
        size_within(&mut q, (90, 20));
    }
    size_within(&mut q, (100, 30));
}

/// What a view's own terminal shows after taking in everything it was sent.
struct View {
    term: libghostty_vt::Terminal<'static>,
}

impl View {
    fn new(cols: u16, rows: u16) -> View {
        let mut term = libghostty_vt::Terminal::new(cols, rows).unwrap();
        term.set_scrollback_max_lines(Some(10_000)).unwrap();
        View { term }
    }
    fn take(&mut self, c: &mut Client, quiet: Duration) {
        c.stream.set_read_timeout(Some(quiet)).unwrap();
        while let Some(f) = c.recv() {
            if let Frame::Output(b) = f {
                self.term.vt_write(&b);
            }
        }
        c.stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
    }
    /// The screen's rows, top to bottom, trailing spaces trimmed.
    fn rows(&self) -> Vec<String> {
        use libghostty_vt::fmt::{Format, Formatter};
        let mut f = Formatter::new(&self.term).unwrap();
        f.set_format(Format::Plain).unwrap();
        let text = String::from_utf8_lossy(&f.format_alloc(None).unwrap()).into_owned();
        let rows = self.term.rows().unwrap() as usize;
        let total = self.term.total_rows().unwrap();
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        lines.resize(total.max(lines.len()), String::new());
        lines[total - rows..total].to_vec()
    }
}

fn session_rows(c: &mut Client) -> Vec<String> {
    let rows = c.info().rows as usize;
    let text = capture(c, false);
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    while lines.len() < rows {
        lines.push(String::new());
    }
    lines[lines.len() - rows..].to_vec()
}

#[test]
fn a_taller_view_shows_the_session_from_its_top_row() {
    // The session is 24 rows; the view, 30. The program's rows must land on
    // the view's first 24, now and after it scrolls, or a program that
    // moves the cursor draws over the wrong lines.
    // Each part ends on a printed row: plain capture drops blank rows at the end.
    let (h, _t) = start("seq 1 99; printf 100; read x; seq 101 139; printf 140; sleep 30");
    let mut tall = Client::connect(&h);
    let mut q = Client::connect(&h);
    let mut view = View::new(80, 30);
    tall.send(Msg::Attach {
        cols: 80,
        rows: 30,
        shown: true,
    });
    view.take(&mut tall, Duration::from_millis(500));
    let mut short = Client::connect(&h);
    attach_at(&mut short, 80, 24, true);
    size_within(&mut q, (80, 24));
    view.take(&mut tall, Duration::from_millis(600));
    let shown = view.rows();
    assert_eq!(
        shown[..24].to_vec(),
        session_rows(&mut q),
        "after the resize"
    );
    assert!(
        shown[24..].iter().all(|r| r.trim().is_empty()),
        "below the session: {:?}",
        &shown[24..]
    );
    short.input(b"\n");
    view.take(&mut tall, Duration::from_millis(600));
    let shown = view.rows();
    assert_eq!(
        shown[..24].to_vec(),
        session_rows(&mut q),
        "after it scrolled"
    );
}

#[test]
fn a_wider_view_keeps_the_sessions_rows() {
    // A line the 80-column session wrapped stays two rows in a 100-column
    // view, or every row below it would sit one higher than the session's.
    // 27 rows in all: less than the view's 30, so where the screen starts
    // depends on how many rows went above it.
    let (h, _t) = start("printf '%090d\\n' 0; seq 1 24; printf end; sleep 30");
    let mut wide = Client::connect(&h);
    let mut q = Client::connect(&h);
    let mut view = View::new(100, 30);
    wide.send(Msg::Attach {
        cols: 100,
        rows: 30,
        shown: true,
    });
    view.take(&mut wide, Duration::from_millis(500));
    let mut short = Client::connect(&h);
    attach_at(&mut short, 80, 24, true);
    size_within(&mut q, (80, 24));
    view.take(&mut wide, Duration::from_millis(600));
    assert_eq!(view.rows()[..24].to_vec(), session_rows(&mut q));
}

#[test]
fn a_view_is_sent_the_screen_again_when_the_size_changes() {
    let (h, _t) = start("printf 'hello-there'; sleep 30");
    let mut a = Client::connect(&h);
    // A fast shell has printed before the attach: then it is in the snapshot.
    if !a.attach().contains("hello-there") {
        a.output_until("hello-there");
    }
    let mut b = Client::connect(&h);
    attach_at(&mut b, 60, 20, true);
    a.output_until("\x1b[2J\x1b[3J");
}

fn pid_alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// CPU seconds a process has used, from ps (mm:ss.cc on macOS, hh:mm:ss on Linux).
fn cpu_seconds(pid: i32) -> f64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout)
        .trim()
        .replace('-', ":");
    s.split(':').fold(0.0, |acc, part| {
        acc * 60.0 + part.parse::<f64>().unwrap_or(0.0)
    })
}

#[test]
fn scrollback_keeps_ten_thousand_lines() {
    let (h, _t) = start("seq 1 9000; sleep 30");
    let mut c = Client::connect(&h);
    let text = capture_until(&mut c, false, "9000");
    assert!(
        text.starts_with("1\n2\n"),
        "early lines lost: {:?}",
        &text[..text.len().min(40)]
    );
}

#[test]
fn kill_ends_a_hangup_ignoring_background_job() {
    // An interactive shell puts each job in its own process group, so a
    // signal to the shell's group alone misses it.
    let (h, _t) = start(
        "set -m; perl -e '$SIG{HUP}=\"IGNORE\"; $|=1; print \"job=$$=\\n\"; sleep 100' & wait",
    );
    let mut c = Client::connect(&h);
    let text = capture_until(&mut c, false, "job=");
    let pid: i32 = text
        .split("job=")
        .nth(1)
        .unwrap()
        .split('=')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(pid_alive(pid));
    c.send(Msg::Kill);
    c.exited();
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) {
        assert!(Instant::now() < deadline, "job {pid} outlived the kill");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn resizes_do_not_wait_for_the_disk() {
    let (h, _t) = start("sleep 30");
    let mut c = Client::connect(&h);
    c.info();
    let t = Instant::now();
    for i in 0..200u16 {
        c.send(Msg::Resize {
            cols: 80 + i % 2,
            rows: 24,
        });
    }
    c.info();
    assert!(
        t.elapsed() < Duration::from_millis(1000),
        "200 resizes took {:?}",
        t.elapsed()
    );
}

#[test]
fn a_program_that_closes_its_terminal_does_not_spin_the_holder() {
    let (h, _t) = start("exec perl -e 'use POSIX; POSIX::close($_) for 0..255; sleep 30'");
    std::thread::sleep(Duration::from_millis(500));
    let pid = h.info.holder_pid;
    let before = cpu_seconds(pid);
    std::thread::sleep(Duration::from_secs(3));
    let used = cpu_seconds(pid) - before;
    assert!(used < 1.0, "holder used {used:.2}s of CPU in 3s while idle");
}

#[test]
fn input_queued_when_the_terminal_closes_does_not_spin_the_holder() {
    // The program reads nothing for a second, so input piles up in the
    // holder's queue; then it closes its terminal with the queue still full.
    let (h, _t) = start("exec perl -e 'use POSIX; sleep 1; POSIX::close($_) for 0..255; sleep 30'");
    let mut c = Client::connect(&h);
    // Whole lines: a terminal drops what goes past one line's limit, so
    // only lines fill it up and leave the rest queued in the holder.
    c.input(&b"xxxxxxxxxxxxxxx\n".repeat(16 * 1024));
    std::thread::sleep(Duration::from_millis(2000));
    let pid = h.info.holder_pid;
    let before = cpu_seconds(pid);
    std::thread::sleep(Duration::from_secs(3));
    let used = cpu_seconds(pid) - before;
    assert!(
        used < 1.0,
        "holder used {used:.2}s of CPU in 3s with input queued"
    );
}

#[test]
fn info_names_the_foreground_program() {
    // An interactive shell runs a job in its own group, in front.
    let (h, _t) = start("exec /bin/sh -i");
    let mut c = Client::connect(&h);
    c.input(b"sleep 30\r");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if c.info().foreground.as_deref() == Some("sleep") {
            break;
        }
        assert!(Instant::now() < deadline, "sleep never showed in front");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn an_idle_shell_has_no_foreground_program() {
    let (h, _t) = start("exec /bin/sh -i");
    let mut c = Client::connect(&h);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(c.info().foreground, None);
}

/// Fills the scrollback with cells that each have their own colours, so the
/// VT snapshot is far bigger than the plain text.
const STYLED_FLOOD: &str = "perl -e 'for $l (1..12000) { for $c (0..79) { printf \"\\e[38;2;%d;%d;%d;48;2;%d;%d;%dmX\", ($l+$c)%256, ($l*3)%256, ($c*5)%256, ($l*7+$c)%256, ($c*11)%256, ($l+$c*13)%256 } print \"\\e[0m\\n\" }'; echo all-written";

#[test]
fn a_big_snapshot_does_not_use_up_a_clients_allowance() {
    // A ~6 MB snapshot plus 3 MB of live output right after it is a client
    // catching up, not one that stopped reading.
    let script = format!(
        "{STYLED_FLOOD}; read go; yes 0123456789012345678901234567890123456789 | head -c 3000000; echo; echo after-flood; sleep 60"
    );
    let (h, _t) = start(&script);
    let mut c = Client::connect(&h);
    capture_until(&mut c, false, "all-written");
    c.send(Msg::Attach {
        cols: 80,
        rows: 24,
        shown: true,
    });
    c.input(b"go\r");
    std::thread::sleep(Duration::from_millis(1500));
    let mut tail = String::new();
    let mut total = 0usize;
    loop {
        match c.recv() {
            Some(Frame::Output(b)) => {
                total += b.len();
                tail.push_str(&String::from_utf8_lossy(&b));
                if tail.contains("after-flood") {
                    break;
                }
                let keep = tail.len().saturating_sub(64);
                tail = tail.split_off(tail.floor_char_boundary(keep));
            }
            Some(_) => {}
            None => panic!("dropped after {total} bytes"),
        }
    }
    c.info();
}

#[test]
fn a_big_capture_does_not_drop_the_client() {
    // The JSON reply is over 8 MiB (every ESC becomes \u001b): it is what
    // the client asked for, so it is sent, not taken as falling behind.
    let (h, _t) = start(&format!("{STYLED_FLOOD}; sleep 60"));
    let mut c = Client::connect(&h);
    capture_until(&mut c, false, "all-written");
    c.send(Msg::Capture { vt: true });
    match c.recv() {
        Some(Frame::Control(Msg::Captured { text })) => assert!(text.contains("all-written")),
        other => panic!("dropped: {other:?}"),
    }
    c.info();
}

#[test]
fn input_survives_a_close_with_an_unread_reply() {
    // Linux resets a connection closed with unread data in it: here the
    // Welcome, which this client never reads. Input sent before the close
    // must still reach the program.
    let (h, _tmp) = start("stty -echo; cat");
    let mut s = UnixStream::connect(h.socket()).unwrap();
    write_frame(
        &mut s,
        &Frame::Control(Msg::Hello {
            min: 1,
            max: 1,
            client: "t".into(),
        }),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    write_frame(&mut s, &Frame::Input(b"unread-reply\r".to_vec())).unwrap();
    drop(s);
    let mut c = Client::connect(&h);
    capture_until(&mut c, false, "unread-reply");
}

#[test]
fn the_foreground_tool_is_named_from_its_command_line() {
    use zetty_holder::session::tool_name;
    let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        tool_name(&v(&["claude", "--resume", "x"])).as_deref(),
        Some("claude")
    );
    assert_eq!(
        tool_name(&v(&["/usr/bin/perl", "/tmp/fakebin/claude"])).as_deref(),
        Some("claude")
    );
    assert_eq!(
        tool_name(&v(&["node", "--no-warnings", "/opt/codex/bin/codex.js"])).as_deref(),
        Some("codex.js")
    );
    assert_eq!(
        tool_name(&v(&["python3.11"])).as_deref(),
        Some("python3.11")
    );
    assert_eq!(tool_name(&v(&["-zsh"])).as_deref(), Some("zsh"));
    assert_eq!(tool_name(&[]), None);
}

#[test]
fn a_holder_out_of_descriptors_does_not_spin_on_waiting_connections() {
    // A holder at its descriptor limit cannot accept the connections
    // waiting on its socket; retrying at once would spin. (Linux leaves a
    // connection it could not accept in the queue; macOS drops it.)
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("holders");
    let (read_end, write_end): (OwnedFd, OwnedFd) = nix::unistd::pipe().unwrap();
    let mut cmd = Command::new(HOLDER);
    cmd.arg("--dir")
        .arg(&dir)
        .args([
            "--name", "s1", "--cwd", "/tmp", "--cols", "80", "--rows", "24",
        ])
        .args(["--ready-fd", &write_end.as_raw_fd().to_string()])
        .args(["--", "/bin/sh", "-c", "sleep 30"]);
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            let lim = libc::rlimit {
                rlim_cur: 64,
                rlim_max: 64,
            };
            if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().unwrap();
    drop(write_end);
    let mut line = String::new();
    BufReader::new(std::fs::File::from(read_end))
        .read_line(&mut line)
        .unwrap();
    let info: SessionInfo = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"));
    let h = Holder { child, info, dir };
    // More connections than the holder has descriptors left: the rest wait
    // in the listen queue.
    let waiting: Vec<UnixStream> = (0..100)
        .map(|_| UnixStream::connect(h.socket()).unwrap())
        .collect();
    std::thread::sleep(Duration::from_millis(500));
    let pid = h.info.holder_pid;

    let before = cpu_seconds(pid);
    std::thread::sleep(Duration::from_secs(3));
    let used = cpu_seconds(pid) - before;
    assert!(
        used < 1.0,
        "holder used {used:.2}s of CPU in 3s with connections it cannot accept"
    );
    drop(waiting);
}

#[test]
fn a_full_input_queue_does_not_stop_other_clients() {
    // The program never reads: input piles up past the queue's limit. A
    // second client must still get answers, and its Kill must end it.
    let (h, _t) = start("stty raw -echo; sleep 60");
    std::thread::sleep(Duration::from_millis(300));
    let mut flooder = Client::connect(&h);
    let flood = std::thread::spawn(move || {
        let chunk = Frame::Input(vec![b'x'; 64 * 1024]);
        for _ in 0..(12 * 16) {
            if write_frame(&mut flooder.stream, &chunk).is_err() {
                return;
            }
        }
        // Held open until the session ends.
        let _ = flooder.recv();
    });
    std::thread::sleep(Duration::from_millis(1500));
    let mut other = Client::connect(&h);
    assert_eq!(other.info().name, h.info.name);
    other.send(Msg::Kill);
    other.exited();
    flood.join().unwrap();
}

#[test]
fn input_from_a_client_that_left_while_the_queue_was_full_still_arrives() {
    // `zetty-rs send` writes and closes at once. With the queue full its
    // input must wait, not go with the connection.
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    let (h, _t) = start(&format!(
        "stty raw -echo; sleep 3; exec cat > '{}'",
        out.display()
    ));
    std::thread::sleep(Duration::from_millis(300));
    let mut flooder = Client::connect(&h);
    let flood = std::thread::spawn(move || {
        let chunk = Frame::Input(vec![b'x'; 64 * 1024]);
        for _ in 0..(10 * 16) {
            if write_frame(&mut flooder.stream, &chunk).is_err() {
                break;
            }
        }
        flooder
    });
    std::thread::sleep(Duration::from_millis(1500));
    let mut sender = Client::connect(&h);
    sender.input(b"MARKER-END");
    drop(sender);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let got = std::fs::read(&out).unwrap_or_default();
        if got.ends_with(b"MARKER-END") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the input never arrived ({} bytes)",
            got.len()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    drop(flood.join().unwrap());
}

#[test]
fn output_sent_before_a_reply_does_not_use_up_its_room() {
    // A client 6 MB behind asks for a ~7 MB capture: the room the reply
    // gets must shrink only as the reply itself goes out, not as the older
    // output ahead of it does, or 3 MB more output drops the client.
    let flood = "perl -e 'for $l (1..2000) { for $c (0..79) { printf \"\\e[38;2;%d;%d;%d;48;2;%d;%d;%dmX\", ($l+$c)%256, ($l*3)%256, ($c*5)%256, ($l*7+$c)%256, ($c*11)%256, ($l+$c*13)%256 } print \"\\e[0m\\n\" }'";
    let (h, _t) = start(&format!(
        "stty -echo; read go; {flood}; echo all-written; read go2; head -c 3000000 /dev/zero | tr '\\0' y; echo; echo after-flood; sleep 60"
    ));
    let mut a = Client::connect(&h);
    a.attach();
    let mut b = Client::connect(&h);
    b.input(b"go\r");
    capture_until(&mut b, false, "all-written");
    a.send(Msg::Capture { vt: true });
    // Everything ahead of the reply, and no further.
    read_output_until(&mut a, "all-written");
    b.input(b"go2\r");
    capture_until(&mut b, false, "after-flood");
    match a.recv() {
        Some(Frame::Control(Msg::Captured { text })) => assert!(text.contains("all-written")),
        other => panic!("dropped before the reply: {other:?}"),
    }
    read_output_until(&mut a, "after-flood");
}

/// Reads output frames until `what` has gone by, keeping only a tail.
fn read_output_until(c: &mut Client, what: &str) {
    let mut tail = String::new();
    let mut total = 0usize;
    while !tail.contains(what) {
        match c.recv() {
            Some(Frame::Output(bytes)) => {
                total += bytes.len();
                tail.push_str(&String::from_utf8_lossy(&bytes));
                let keep = tail.len().saturating_sub(64);
                tail = tail.split_off(tail.floor_char_boundary(keep));
            }
            other => panic!("after {total} bytes, waiting for {what:?}: {other:?}"),
        }
    }
}

#[test]
fn a_client_that_half_closes_still_gets_a_large_reply() {
    // It asks, closes its sending side, and waits for the answer: more
    // than the socket takes at once must still all arrive.
    let (h, _t) = start(&format!("{STYLED_FLOOD}; sleep 60"));
    let mut c = Client::connect(&h);
    capture_until(&mut c, false, "all-written");
    c.send(Msg::Capture { vt: true });
    c.stream.shutdown(std::net::Shutdown::Write).unwrap();
    match c.recv() {
        Some(Frame::Control(Msg::Captured { text })) => assert!(text.contains("all-written")),
        other => panic!("lost the reply: {other:?}"),
    }
}

fn checkpoint(c: &mut Client, path: &Path) -> bool {
    c.send(Msg::Checkpoint {
        path: path.display().to_string(),
    });
    loop {
        match c.recv() {
            Some(Frame::Control(Msg::Checkpointed { written })) => return written,
            Some(Frame::Control(Msg::Error { message, .. })) => panic!("{message}"),
            Some(_) => {}
            None => panic!("no answer to the checkpoint"),
        }
    }
}

#[test]
fn an_unchanged_screen_is_known_without_reading_the_last_snapshot() {
    // The loop must not stop to read a snapshot of up to 10 MB back from
    // the disk each round: the holder remembers what it last wrote.
    let (h, tmp) = start("echo steady; sleep 60");
    let mut c = Client::connect(&h);
    capture_until(&mut c, false, "steady");
    let snap = tmp.path().join("p.vt");
    assert!(checkpoint(&mut c, &snap));
    // Unreadable now: only a holder that reads it back would notice.
    std::fs::set_permissions(&snap, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unchanged = checkpoint(&mut c, &snap);
    std::fs::set_permissions(&snap, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!unchanged, "an unchanged screen was written again");
    // A snapshot that has gone is written again, changed or not.
    std::fs::remove_file(&snap).unwrap();
    assert!(checkpoint(&mut c, &snap));
    assert!(snap.exists());
}

/// Starts a holder with `HOLDER_ENV` set to `passed` and returns its ready
/// line, raw.
fn launch_passing(dir: &Path, script: &str, passed: &str) -> (Child, String) {
    let (read_end, write_end): (OwnedFd, OwnedFd) = nix::unistd::pipe().unwrap();
    let child = Command::new(HOLDER)
        .env(zetty_proto::HOLDER_ENV, passed)
        .arg("--dir")
        .arg(dir)
        .args([
            "--name", "s1", "--cwd", "/tmp", "--cols", "80", "--rows", "24",
        ])
        .args(["--ready-fd", &write_end.as_raw_fd().to_string()])
        .args(["--", "/bin/sh", "-c", script])
        .spawn()
        .unwrap();
    drop(write_end);
    let mut line = String::new();
    BufReader::new(std::fs::File::from(read_end))
        .read_line(&mut line)
        .unwrap();
    (child, line)
}

#[test]
fn a_passed_variable_list_it_cannot_set_is_refused() {
    for passed in [
        "not json",
        r#"[["", "x"]]"#,
        r#"[["A=B", "x"]]"#,
        r#"[["NUL\u0000", "x"]]"#,
        r#"[["A", "x\u0000y"]]"#,
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut child, line) = launch_passing(&tmp.path().join("holders"), "sleep 30", passed);
        assert!(line.contains("\"error\""), "{passed}: {line}");
        assert!(line.contains("ZETTY_HOLDER_ENV"), "{passed}: {line}");
        assert!(!child.wait().unwrap().success(), "{passed}");
    }
}

/// zettyd takes a gone holder's lock for a moment to see that it is free:
/// a holder starting under that name then waits it out, while a live
/// holder's lock still refuses a second one.
#[test]
fn a_lock_held_for_a_moment_does_not_refuse_a_new_holder() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("h");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    // First, which also has the holder binary started once (a first start
    // after a build can take longer than the moment below).
    let (mut first, _) = launch(&dir, "live", "sleep 30");
    let (mut second, line) = launch(&dir, "live", "sleep 30");
    let _ = second.wait();
    let _ = first.kill();
    let _ = first.wait();
    assert!(line.contains("already running"), "{line}");

    let lock = std::fs::File::create(dir.join("brief.lock")).unwrap();
    // SAFETY: flock on our own file.
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(lock);
    });
    let (mut child, line) = launch(&dir, "brief", "sleep 30");
    release.join().unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert!(line.contains("\"holder_pid\""), "{line}");
}

/// A holder ending unlinks its lock file, then lets go of it: one starting
/// meanwhile under that name, waiting on that same file, locks the file at
/// the path instead, so the next one to look still finds it held.
#[test]
fn a_new_holder_locks_the_file_at_the_path_not_one_unlinked() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("h");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Has the holder binary started once, so the next start is quick.
    let (mut warm, _) = launch(&dir, "warm", "exit 0");
    let _ = warm.wait();

    let path = dir.join("next.lock");
    let lock = std::fs::File::create(&path).unwrap();
    // SAFETY: flock on our own file.
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);
    let ending = std::thread::spawn({
        let path = path.clone();
        move || {
            std::thread::sleep(Duration::from_millis(100));
            std::fs::remove_file(&path).unwrap();
            drop(lock);
        }
    });
    let (mut child, line) = launch(&dir, "next", "sleep 30");
    ending.join().unwrap();
    assert!(line.contains("\"holder_pid\""), "{line}");
    let at_path = std::fs::File::open(&path);
    // SAFETY: flock on our own file.
    let held = at_path
        .as_ref()
        .is_ok_and(|f| unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 });
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        held,
        "the lock at the path is not the holder's: {at_path:?}"
    );
}

fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

// zettyd's auto-hibernate and its cancel-on-typing need to know when a
// person last typed into a pane; only an attached view is a person.
#[test]
fn typing_on_an_attached_client_stamps_last_input() {
    let (h, _tmp) = start("exec cat");
    let mut view = Client::connect(&h);
    view.attach();
    assert_eq!(view.info().last_input_unix_ms, None);
    let before = unix_now_ms();
    view.input(b"hello\n");
    view.output_until("hello");
    let at = view.info().last_input_unix_ms.expect("stamped");
    assert!(at >= before && at <= unix_now_ms(), "{at}");
}

#[test]
fn a_one_shot_send_does_not_stamp_last_input() {
    let (h, _tmp) = start("exec cat");
    let mut view = Client::connect(&h);
    view.attach();
    let mut one_shot = Client::connect(&h);
    one_shot.input(b"typed by an agent\n");
    view.output_until("typed by an agent");
    assert_eq!(view.info().last_input_unix_ms, None);
}

// A view gaining or losing focus writes `ESC [ I` / `ESC [ O` to a program
// that asked for focus reports (Claude does). The terminal sends those when
// the app redraws or moves focus, not because a person typed: stamped, they
// called off a hibernate the app had just asked for (2026-12-29).
#[test]
fn a_focus_report_alone_does_not_stamp_last_input() {
    let (h, _tmp) = start("exec cat");
    let mut view = Client::connect(&h);
    view.attach();
    view.input(b"\x1b[O\x1b[I");
    view.input(b"after\n");
    view.output_until("after");
    let typed = view
        .info()
        .last_input_unix_ms
        .expect("the typed line stamps");
    // A stamp in the same millisecond could not be told apart.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let mut other = Client::connect(&h);
    other.attach();
    other.input(b"\x1b[I");
    other.input(b"\x1b[O");
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(view.info().last_input_unix_ms, Some(typed));
}

// A program's queries are answered by the terminal through the view: the
// device attributes, a size report, a colour, a mode. Those answers are the
// terminal's, not a person's; stamped, they called off a hibernate the
// moment Claude redrew (2026-12-29). A key, an arrow included, still counts.
#[test]
fn a_terminal_reply_alone_does_not_stamp_last_input() {
    let (h, _tmp) = start("exec cat");
    let mut view = Client::connect(&h);
    view.attach();
    for reply in [
        &b"\x1b[?62;22;52c"[..],
        b"\x1b[6;37;17t",
        b"\x1b[12;40R",
        b"\x1b[?2026;2$y",
        b"\x1b[?1u",
        b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\",
        b"\x1b]10;rgb:ffff/ffff/ffff\x07",
        b"\x1bP>|ghostty 1.2\x1b\\",
        b"\x1b[O\x1b[?62;22;52c\x1b[I",
    ] {
        view.input(reply);
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(view.info().last_input_unix_ms, None);
    view.input(b"\x1b[A");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(
        view.info().last_input_unix_ms.is_some(),
        "an arrow key is a person"
    );
}

// Claude turns on any-motion mouse tracking (`?1003h`, SGR `?1006h`), so
// the pointer crossing a pane, or a pane rebuilt under it (the hibernate
// banner resizes the view), sends `ESC [ < 35;x;y M` with nobody typing.
// Stamped, every hibernate started from the window was called off about a
// second in, after `/compact` was already typed (2026-12-30). The wheel is
// reading, not typing. A click, or a drag's press, is a person's.
#[test]
fn pointer_motion_and_the_wheel_do_not_stamp_last_input() {
    let (h, _tmp) = start("exec cat");
    let mut view = Client::connect(&h);
    view.attach();
    for report in [
        &b"\x1b[<35;40;12M"[..],
        b"\x1b[<35;41;12M\x1b[<35;42;13M",
        b"\x1b[<64;40;12M",
        b"\x1b[<65;40;12M",
        b"\x1b[<43;40;12M",
        b"\x1b[O\x1b[<35;40;12M\x1b[I",
    ] {
        view.input(report);
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(view.info().last_input_unix_ms, None);
    view.input(b"\x1b[<0;40;12M");
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(
        view.info().last_input_unix_ms.is_some(),
        "a click is a person"
    );
}
