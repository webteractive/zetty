//! Finding an agent's transcript in a temp home: Claude's by its folder's
//! slug (or a scan), Codex's by a bounded walk of its sessions.

use std::path::Path;

use zetty_agent_core::transcripts::{
    conversation_exists, find, latest_session, read_from, read_head, read_tail,
};
use zetty_model::accounts::Account;
use zetty_model::agents::{AgentInfo, Harness};

fn agent(harness: Harness, session: &str, cwd: &str, config: Option<&str>) -> AgentInfo {
    AgentInfo {
        harness,
        session: session.to_owned(),
        cwd: Some(cwd.to_owned()),
        config: config.map(str::to_owned),
    }
}

fn touch(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn claude_transcript_by_slug_then_by_scan() {
    let home = private_dir("ztr");
    let h = home.path();
    let a = agent(Harness::Claude, "abc-1", "/Users/me/my app.v2", None);
    let by_slug = h.join(".claude/projects/-Users-me-my-app-v2/abc-1.jsonl");
    touch(&by_slug, "{}\n");
    assert_eq!(find(h, &a), Some(by_slug.clone()));
    std::fs::remove_file(&by_slug).unwrap();
    // Moved folders keep their transcript under the old slug.
    let elsewhere = h.join(".claude/projects/-old-place/abc-1.jsonl");
    touch(&elsewhere, "{}\n");
    assert_eq!(find(h, &a), Some(elsewhere));
    // An account's own store, not the default one.
    let cfg = h.join("work-claude");
    let a = agent(Harness::Claude, "abc-2", "/w", Some(cfg.to_str().unwrap()));
    let mine = cfg.join("projects/-w/abc-2.jsonl");
    touch(&mine, "{}\n");
    assert_eq!(find(h, &a), Some(mine));
    assert_eq!(find(h, &agent(Harness::Claude, "nope", "/w", None)), None);
}

#[test]
fn codex_rollout_found_by_walk() {
    let home = private_dir("ztr");
    let h = home.path();
    let rollout = h.join(".codex/sessions/2026/12/19/rollout-2026-12-19T08-00-00-0199-abc.jsonl");
    touch(&rollout, "{}\n");
    touch(
        &h.join(".codex/sessions/2026/12/19/rollout-2026-12-19T09-00-00-0199-abcd.jsonl"),
        "{}\n",
    );
    assert_eq!(
        find(h, &agent(Harness::Codex, "0199-abc", "/p", None)),
        Some(rollout)
    );
    assert_eq!(
        find(h, &agent(Harness::Codex, "0199-zzz", "/p", None)),
        None
    );
}

#[test]
fn a_walk_stops_at_its_limit() {
    let home = private_dir("ztr");
    let h = home.path();
    let day = h.join(".codex/sessions/2026/01/01");
    std::fs::create_dir_all(&day).unwrap();
    for i in 0..20_050 {
        std::fs::write(day.join(format!("a{i:05}")), "").unwrap();
    }
    // Walked newest name first: this one comes last.
    touch(&day.join("00/rollout-x-late.jsonl"), "{}\n");
    assert_eq!(find(h, &agent(Harness::Codex, "late", "/p", None)), None);
}

#[test]
fn an_account_store_counts_for_existence() {
    let home = private_dir("ztr");
    let h = home.path();
    let cfg = h.join("work-codex");
    let account = Account {
        id: "w".into(),
        harness: Harness::Codex,
        name: "Work".into(),
        config_dir: cfg.display().to_string(),
    };
    touch(&cfg.join("sessions/2026/01/01/rollout-t-s1.jsonl"), "{}\n");
    let a = agent(Harness::Codex, "s1", "/p", None);
    assert!(!conversation_exists(h, &a, &[]));
    assert!(conversation_exists(h, &a, &[account]));
}

#[test]
fn an_unreadable_store_counts_as_there() {
    use std::os::unix::fs::PermissionsExt;
    let home = private_dir("ztr");
    let h = home.path();
    let projects = h.join(".claude/projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o000)).unwrap();
    let there = conversation_exists(h, &agent(Harness::Claude, "s", "/p", None), &[]);
    std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(there);
}

#[test]
fn read_tail_reads_only_the_tail() {
    let home = private_dir("ztr");
    let f = home.path().join("t.jsonl");
    let line = format!("{{\"pad\":\"{}\"}}\n", "x".repeat(1000));
    let mut text = String::new();
    while text.len() < 6 << 20 {
        text.push_str(&line);
    }
    text.push_str("{\"type\":\"last\"}\n");
    std::fs::write(&f, &text).unwrap();
    let tail = read_tail(&f, 4 << 20).unwrap();
    assert!(tail.len() <= 4 << 20);
    assert!(tail.starts_with("{\"pad\""), "starts at a line");
    assert!(tail.ends_with("{\"type\":\"last\"}\n"));
    let head = read_head(&f, 4 << 20).unwrap();
    assert!(head.len() <= 4 << 20 && head.starts_with("{\"pad\""));
    let size = std::fs::metadata(&f).unwrap().len();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&f)
        .and_then(|mut w| std::io::Write::write_all(&mut w, b"{\"new\":1}\n"))
        .unwrap();
    let (appended, at) = read_from(&f, size).unwrap();
    assert_eq!(appended, "{\"new\":1}\n");
    assert_eq!(at, size + 10);
}

fn private_dir(prefix: &str) -> tempfile::TempDir {
    let d = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::set_permissions(
        d.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    d
}

fn rollout(home: &Path, day: &str, time: &str, id: &str, cwd: &str) {
    let dir = home.join(".codex/sessions").join(day);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("rollout-{time}-{id}.jsonl")),
        format!(
            "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{cwd}\"}}}}\n"
        ),
    )
    .unwrap();
}

const OLD: &str = "11111111-1111-4111-8111-111111111111";
const NEW: &str = "22222222-2222-4222-8222-222222222222";

// A Codex rollout's path does not say its folder: its first line does.
#[test]
fn the_newest_codex_rollout_for_the_folder_is_found() {
    let home = private_dir("ls");
    rollout(home.path(), "2026/12/28", "2026-12-28T10-00-00", OLD, "/w");
    rollout(home.path(), "2026/12/29", "2026-12-29T09-00-00", NEW, "/w");
    rollout(
        home.path(),
        "2026/12/29",
        "2026-12-29T11-00-00",
        "33333333-3333-4333-8333-333333333333",
        "/elsewhere",
    );
    let none = std::collections::BTreeSet::new();
    assert_eq!(
        latest_session(home.path(), &Harness::Codex, "/w", None, &none).as_deref(),
        Some(NEW)
    );
}

// An id another pane's hooks already named is not handed out as a guess.
#[test]
fn a_claimed_conversation_is_never_handed_out() {
    let home = private_dir("ls");
    rollout(home.path(), "2026/12/28", "2026-12-28T10-00-00", OLD, "/w");
    rollout(home.path(), "2026/12/29", "2026-12-29T09-00-00", NEW, "/w");
    let claimed = std::collections::BTreeSet::from([NEW.to_owned()]);
    assert_eq!(
        latest_session(home.path(), &Harness::Codex, "/w", None, &claimed).as_deref(),
        Some(OLD)
    );
    let both = std::collections::BTreeSet::from([NEW.to_owned(), OLD.to_owned()]);
    assert_eq!(
        latest_session(home.path(), &Harness::Codex, "/w", None, &both),
        None
    );
}

// The account's store, not the default one, holds an account's conversations.
#[test]
fn an_accounts_conversations_are_looked_for_in_its_own_store() {
    let home = private_dir("ls");
    let account = home.path().join("acct");
    std::fs::create_dir_all(account.join("sessions/2026/12/29")).unwrap();
    std::fs::write(
        account.join(format!(
            "sessions/2026/12/29/rollout-2026-12-29T09-00-00-{NEW}.jsonl"
        )),
        format!("{{\"payload\":{{\"id\":\"{NEW}\",\"cwd\":\"/w\"}}}}\n"),
    )
    .unwrap();
    let none = std::collections::BTreeSet::new();
    let dir = account.display().to_string();
    assert_eq!(
        latest_session(home.path(), &Harness::Codex, "/w", Some(&dir), &none).as_deref(),
        Some(NEW)
    );
    assert_eq!(
        latest_session(home.path(), &Harness::Codex, "/w", None, &none),
        None
    );
}

// A rollout's first line is its content, not its name: an id that is not
// the one the file is named for is not trusted (commit security review).
#[test]
fn a_rollout_whose_name_does_not_carry_its_id_is_not_used() {
    let home = private_dir("ls");
    let dir = home.path().join(".codex/sessions/2026/12/29");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("rollout-2026-12-29T09-00-00-{NEW}.jsonl")),
        format!("{{\"payload\":{{\"id\":\"{OLD}\",\"cwd\":\"/w\"}}}}\n"),
    )
    .unwrap();
    let none = std::collections::BTreeSet::new();
    assert_eq!(
        latest_session(home.path(), &Harness::Codex, "/w", None, &none),
        None
    );
}
