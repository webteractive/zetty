//! Finding an agent's transcript in a temp home: Claude's by its folder's
//! slug (or a scan), Codex's by a bounded walk of its sessions.

use std::path::Path;

use zetty_agent_core::transcripts::{conversation_exists, find, read_from, read_head, read_tail};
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
