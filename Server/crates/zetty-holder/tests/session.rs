use std::path::Path;
use std::time::{Duration, Instant};

use zetty_holder::session::Session;

fn sh(script: &str) -> Vec<String> {
    vec!["/bin/sh".into(), "-c".into(), script.into()]
}

fn spawn(script: &str, cols: u16, rows: u16) -> Session {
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
        assert!(Instant::now() < deadline, "timed out waiting for {what}; screen:\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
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
    let script = format!("stty raw -echo; head -c 1048576 > '{}'; echo done-reading; sleep 5", out.display());
    let mut s = spawn(&script, 80, 24);
    std::thread::sleep(Duration::from_millis(300));
    let data: Vec<u8> = (0..1_048_576u32).map(|i| b'a' + (i % 26) as u8).collect();
    s.write_input(&data).unwrap();
    wait_for(&mut s, "done-reading", |t| t.contains("done-reading"));
    assert_eq!(std::fs::read(&out).unwrap(), data);
}

#[test]
fn ctrl_backslash_is_just_input() {
    let mut s = spawn("stty raw -isig -echo; od -An -tx1 -N1; sleep 5", 80, 24);
    std::thread::sleep(Duration::from_millis(300));
    s.write_input(&[0x1c]).unwrap();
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
fn output_read_while_input_waits_still_reaches_clients() {
    // The program echoes everything while we write a lot: the pty fills both
    // ways, write_input drains output to make progress, and pump must still
    // hand every echoed byte on.
    let mut s = spawn("stty raw -echo; cat; sleep 5", 80, 24);
    std::thread::sleep(Duration::from_millis(300));
    let data: Vec<u8> = (0..262_144u32).map(|i| b'a' + (i % 26) as u8).collect();
    let mut seen = 0usize;
    for chunk in data.chunks(16 * 1024) {
        s.write_input(chunk).unwrap();
        seen += s.pump().unwrap().len();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while seen < data.len() && Instant::now() < deadline {
        seen += s.pump().unwrap().len();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen, data.len());
}
