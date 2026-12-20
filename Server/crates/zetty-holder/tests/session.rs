use std::path::Path;
use std::time::{Duration, Instant};

use zetty_holder::session::Session;

fn sh(script: &str) -> Vec<String> {
    vec!["/bin/sh".into(), "-c".into(), script.into()]
}

fn spawn(script: &str, cols: u16, rows: u16) -> Session {
    // One at a time: a pty is made close-on-exec just after it opens, and
    // another test's program started in between would inherit it. (A
    // holder starts one program, on one thread.)
    static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    Session::spawn(&sh(script), Path::new("/tmp"), &[], cols, rows).expect("spawn")
}

/// Pumps output until `done` holds for the plain capture, or panics after 5 s.
fn wait_for(s: &mut Session, what: &str, done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        s.pump().expect("pump");
        let screen = s.capture(false).expect("capture");
        if done(&screen) {
            return screen;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; screen:\n{screen}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Queues `data` and keeps the pty moving until all of it is written; returns
/// every byte of output pumped meanwhile.
fn send_all(s: &mut Session, data: &[u8]) -> Vec<u8> {
    s.queue_input(data);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut out = Vec::new();
    while s.input_backlog() > 0 {
        s.flush_input().expect("flush");
        out.extend(s.pump().expect("pump"));
        assert!(Instant::now() < deadline, "input never drained");
        std::thread::sleep(Duration::from_millis(1));
    }
    out
}

fn wait_exit(s: &mut Session) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        s.pump().expect("pump");
        if let Some(status) = s.try_wait().expect("wait") {
            return status;
        }
        assert!(Instant::now() < deadline, "child did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn output_reaches_the_screen() {
    let mut s = spawn("echo hello-screen; sleep 5", 80, 24);
    wait_for(&mut s, "output", |t| t.contains("hello-screen"));
}

#[test]
fn output_before_anyone_attaches_is_kept() {
    let mut s = spawn("echo kept-early; sleep 5", 80, 24);
    std::thread::sleep(Duration::from_millis(500));
    wait_for(&mut s, "early output", |t| t.contains("kept-early"));
    // Still there on a second capture: capturing does not consume it.
    assert!(s.capture(false).unwrap().contains("kept-early"));
}

#[test]
fn starts_at_its_creation_size() {
    let mut s = spawn("stty size; sleep 5", 123, 37);
    wait_for(&mut s, "stty size", |t| t.contains("37 123"));
}

#[test]
fn resize_reaches_the_program() {
    let mut s = spawn("sleep 0.5; stty size; sleep 5", 80, 24);
    s.resize(90, 30).unwrap();
    wait_for(&mut s, "resized stty size", |t| t.contains("30 90"));
}

#[test]
fn a_megabyte_of_input_arrives_whole() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let script = format!(
        "stty raw -echo; head -c 1048576 > '{}'; echo done-reading; sleep 5",
        out.display()
    );
    let mut s = spawn(&script, 80, 24);
    std::thread::sleep(Duration::from_millis(300));
    let data: Vec<u8> = (0..1_048_576u32).map(|i| b'a' + (i % 26) as u8).collect();
    send_all(&mut s, &data);
    wait_for(&mut s, "done-reading", |t| t.contains("done-reading"));
    assert_eq!(std::fs::read(&out).unwrap(), data);
}

#[test]
fn ctrl_backslash_is_just_input() {
    let mut s = spawn("stty raw -isig -echo; od -An -tx1 -N1; sleep 5", 80, 24);
    std::thread::sleep(Duration::from_millis(300));
    send_all(&mut s, &[0x1c]);
    wait_for(&mut s, "od output", |t| t.contains("1c"));
}

#[test]
fn exit_status_is_reported() {
    let mut s = spawn("exit 7", 80, 24);
    assert_eq!(wait_exit(&mut s), 7);
}

/// Sends a primary device attributes query and prints whether a reply arrived
/// within a second. perl, because `timeout` and `read -t` are not on both macOS
/// and Linux.
const ASKS_FOR_ATTRIBUTES: &str = r#"exec perl -e 'system("stty raw -echo"); $|=1; print "\e[c"; my $r=""; eval { local $SIG{ALRM}=sub{die "t\n"}; alarm 1; sysread(STDIN,$r,1); alarm 0; }; system("stty sane"); print(($r eq "\e") ? "GOT-REPLY\n" : "NO-REPLY\n"); sleep 5'"#;

#[test]
fn the_terminal_answers_queries_only_when_asked_to() {
    let mut on = spawn(ASKS_FOR_ATTRIBUTES, 80, 24);
    on.set_answering(true);
    wait_for(&mut on, "a reply", |t| t.contains("GOT-REPLY"));

    let mut off = spawn(ASKS_FOR_ATTRIBUTES, 80, 24);
    off.set_answering(false);
    wait_for(&mut off, "no reply", |t| t.contains("NO-REPLY"));
}

#[test]
fn vt_capture_keeps_styling() {
    let mut s = spawn("printf '\\033[1mbold-text\\033[0m\\n'; sleep 5", 80, 24);
    wait_for(&mut s, "bold text", |t| t.contains("bold-text"));
    let vt = s.capture(true).unwrap();
    assert!(vt.contains("\x1b[") && vt.contains("bold-text"), "{vt:?}");
    assert!(!s.capture(false).unwrap().contains('\x1b'));
}

#[test]
fn pump_hands_on_every_byte_while_input_is_queued() {
    // The program echoes everything while a lot is queued: both directions of
    // the pty fill, and every echoed byte must still come out of pump.
    let mut s = spawn("stty raw -echo; cat; sleep 5", 80, 24);
    std::thread::sleep(Duration::from_millis(300));
    let data: Vec<u8> = (0..262_144u32).map(|i| b'a' + (i % 26) as u8).collect();
    let mut seen = send_all(&mut s, &data).len();
    let deadline = Instant::now() + Duration::from_secs(5);
    while seen < data.len() && Instant::now() < deadline {
        seen += s.pump().unwrap().len();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen, data.len());
}

#[test]
fn write_some_never_blocks_on_a_program_that_is_not_reading() {
    let s = spawn("stty raw -echo; sleep 10", 80, 24);
    std::thread::sleep(Duration::from_millis(300));
    let data = vec![b'x'; 1_048_576];
    let t = Instant::now();
    let n = s.write_some(&data).unwrap();
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "took {:?}",
        t.elapsed()
    );
    assert!(n < data.len(), "the pty took all {n} bytes");
    // Linux moves input between two buffers in the background, so a little
    // room can open up between writes; what matters is that the second
    // write does not wait for the program either.
    let t = Instant::now();
    let more = s.write_some(&data[n..]).unwrap();
    assert!(
        t.elapsed() < Duration::from_secs(1),
        "took {:?}",
        t.elapsed()
    );
    assert!(more < data.len() - n, "a full pty took {more} more bytes");
}

#[test]
fn pump_never_blocks_on_a_program_that_ignores_its_replies() {
    // Floods device-attribute queries and never reads the answers: the
    // replies fill the pty's input side, and pump must still return promptly.
    let mut s = spawn("stty raw -echo; while :; do printf '\\033[c'; done", 80, 24);
    s.set_answering(true);
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        let t = Instant::now();
        s.pump().unwrap();
        assert!(
            t.elapsed() < Duration::from_secs(1),
            "pump blocked for {:?}",
            t.elapsed()
        );
        assert!(s.input_backlog() <= zetty_holder::session::INPUT_BACKLOG_MAX);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_program_has_no_terminal_open_but_its_own_three() {
    // Only stdin, stdout and stderr: a stray copy of the pty in the program
    // (or in its children, which inherit it) holds the terminal open.
    let mut s = spawn(
        "for f in /dev/fd/*; do n=${f##*/}; [ \"$n\" -gt 2 ] && [ -t \"$n\" ] && echo \"leaked-fd-$n\"; done; echo scan-done; sleep 5",
        80,
        24,
    );
    let screen = wait_for(&mut s, "the scan", |t| t.contains("scan-done"));
    assert!(!screen.contains("leaked-fd"), "{screen}");
}
