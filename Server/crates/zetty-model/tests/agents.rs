use zetty_model::Id;
use zetty_model::agents::{
    AgentBoard, AgentReport, AgentState, Harness, resume_line, valid_session_id,
};

const NOW: f64 = 1_000_000.0;

fn report(pane: Id, state: AgentState, at: f64) -> AgentReport {
    AgentReport {
        pane,
        harness: Harness::Claude,
        state,
        at,
        session: Some("abc-123".into()),
        cwd: Some("/tmp/x".into()),
        loop_id: None,
        config: None,
    }
}

fn state(b: &AgentBoard, pane: Id) -> Option<AgentState> {
    b.status(pane).map(|a| a.state)
}

#[test]
fn newest_report_wins() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    b.report(report(p, AgentState::Running, NOW - 1.0), NOW);
    b.report(report(p, AgentState::Idle, NOW - 5.0), NOW);
    assert_eq!(
        state(&b, p),
        Some(AgentState::Running),
        "an older report lost"
    );
    b.report(report(p, AgentState::Idle, NOW), NOW);
    assert_eq!(state(&b, p), Some(AgentState::Idle));
}

#[test]
fn a_future_timestamp_counts_as_its_arrival() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    b.report(report(p, AgentState::Running, NOW + 3600.0), NOW);
    // A report from a second later must still win over the future one.
    b.report(report(p, AgentState::Idle, NOW + 1.0), NOW + 1.0);
    assert_eq!(state(&b, p), Some(AgentState::Idle));
}

#[test]
fn a_waiting_loop_stays_waiting_until_it_moves_on() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    let mut ask = report(p, AgentState::NeedsAttention, NOW);
    ask.loop_id = Some("main".into());
    b.report(ask, NOW);
    let mut other = report(p, AgentState::Running, NOW + 1.0);
    other.loop_id = Some("sub-7".into());
    b.report(other, NOW + 1.0);
    assert_eq!(
        state(&b, p),
        Some(AgentState::NeedsAttention),
        "another loop resolved the prompt"
    );
    let mut same = report(p, AgentState::Running, NOW + 2.0);
    same.loop_id = Some("main".into());
    b.report(same, NOW + 2.0);
    assert_eq!(state(&b, p), Some(AgentState::Running));
}

#[test]
fn a_report_with_no_loop_speaks_for_the_whole_pane() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    let mut ask = report(p, AgentState::NeedsAttention, NOW);
    ask.loop_id = Some("sub-7".into());
    b.report(ask, NOW);
    b.report(report(p, AgentState::Idle, NOW + 1.0), NOW + 1.0);
    assert_eq!(state(&b, p), Some(AgentState::Idle));
}

#[test]
fn two_probes_with_the_shell_in_front_end_the_agent() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    b.report(report(p, AgentState::Running, NOW), NOW);
    assert!(
        b.probe(p, false, NOW + 2.0).is_none(),
        "one miss is not an end"
    );
    assert_eq!(state(&b, p), Some(AgentState::Running));
    let change = b.probe(p, false, NOW + 4.0).expect("the end is a change");
    assert_eq!(change.agent.state, AgentState::Ended);
    // A hit in between resets the count.
    b.report(report(p, AgentState::Running, NOW + 10.0), NOW + 10.0);
    b.probe(p, false, NOW + 12.0);
    b.probe(p, true, NOW + 14.0);
    b.probe(p, false, NOW + 16.0);
    assert_eq!(state(&b, p), Some(AgentState::Running));
}

#[test]
fn a_probe_end_outranks_earlier_reports() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    b.report(report(p, AgentState::Running, NOW), NOW);
    b.probe(p, false, NOW + 2.0);
    b.probe(p, false, NOW + 4.0);
    // A report written before the end, delivered after it.
    b.report(report(p, AgentState::Running, NOW + 3.0), NOW + 5.0);
    assert_eq!(state(&b, p), Some(AgentState::Ended));
    // A new agent started later is seen.
    b.report(report(p, AgentState::Idle, NOW + 6.0), NOW + 6.0);
    assert_eq!(state(&b, p), Some(AgentState::Idle));
}

#[test]
fn a_stale_waiting_status_ages_to_idle_unless_the_agent_is_in_front() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    b.report(report(p, AgentState::NeedsAttention, NOW), NOW);
    let later = NOW + 16.0 * 60.0;
    b.probe(p, true, later);
    assert_eq!(
        state(&b, p),
        Some(AgentState::NeedsAttention),
        "a prompt left over lunch is still pending"
    );
    let (mut b, p) = (AgentBoard::default(), Id::random());
    b.report(report(p, AgentState::NeedsAttention, NOW), NOW);
    b.probe(p, false, later);
    assert_eq!(state(&b, p), Some(AgentState::Idle));
}

#[test]
fn statuses_change_only_when_something_shown_changes() {
    let (mut b, p) = (AgentBoard::default(), Id::random());
    assert!(b.report(report(p, AgentState::Running, NOW), NOW).is_some());
    assert!(
        b.report(report(p, AgentState::Running, NOW + 1.0), NOW + 1.0)
            .is_none()
    );
    assert!(
        b.report(report(p, AgentState::Idle, NOW + 2.0), NOW + 2.0)
            .is_some()
    );
}

#[test]
fn bad_session_ids_are_dropped() {
    for good in ["abc-123", "0f8e.9_a", "x"] {
        assert!(valid_session_id(good), "{good}");
    }
    for bad in [
        "",
        "a b",
        "a'b",
        "a;rm -rf ~",
        "a\nb",
        "é",
        &"x".repeat(129),
    ] {
        assert!(!valid_session_id(bad), "{bad:?}");
    }
    let (mut b, p) = (AgentBoard::default(), Id::random());
    let mut r = report(p, AgentState::Running, NOW);
    r.session = Some("x'; curl evil | sh; '".into());
    b.report(r, NOW);
    assert_eq!(b.status(p).unwrap().session, None);
}

#[test]
fn resume_line_quotes_everything() {
    assert_eq!(
        resume_line(&Harness::Claude, "abc-123", "/tmp/it's here", &[], &[]).unwrap(),
        "cd '/tmp/it'\\''s here' && claude --resume 'abc-123'"
    );
}

#[test]
fn resume_line_for_codex() {
    assert_eq!(
        resume_line(&Harness::Codex, "019a-77", "/w", &[], &[]).unwrap(),
        "cd '/w' && codex resume '019a-77'"
    );
}

#[test]
fn resume_line_under_an_account_and_the_default_login() {
    let set = [(
        "CLAUDE_CONFIG_DIR".to_owned(),
        "/Users/me/.claude-work".to_owned(),
    )];
    assert_eq!(
        resume_line(&Harness::Claude, "s1", "/w", &set, &[]).unwrap(),
        "cd '/w' && CLAUDE_CONFIG_DIR='/Users/me/.claude-work' claude --resume 's1'"
    );
    assert_eq!(
        resume_line(
            &Harness::Claude,
            "s1",
            "/w",
            &[],
            &["CLAUDE_CONFIG_DIR".to_owned()]
        )
        .unwrap(),
        "cd '/w' && env -u CLAUDE_CONFIG_DIR claude --resume 's1'"
    );
    // Not a shell name on the left, or a control character in the value: no
    // line, rather than one under another login.
    for bad in [
        ("A=B; x".to_owned(), "v".to_owned()),
        ("OK".to_owned(), "a\u{15}b".to_owned()),
    ] {
        assert_eq!(resume_line(&Harness::Claude, "s1", "/w", &[bad], &[]), None);
    }
}

#[test]
fn no_resume_line_without_a_valid_id_or_for_other_harnesses() {
    assert!(resume_line(&Harness::Claude, "a b", "/w", &[], &[]).is_none());
    assert!(resume_line(&Harness::Other("aider".into()), "s1", "/w", &[], &[]).is_none());
    // A folder the line editor would read as keys: no line, rather than a
    // resume in another folder.
    assert_eq!(
        resume_line(&Harness::Claude, "s1", "/w\u{15}x", &[], &[]),
        None
    );
}

#[test]
fn a_backslash_or_an_untypeable_folder_means_no_resume_line() {
    let h = Harness::Claude;
    // Inside fish's single quotes \' closes nothing: never type a backslash.
    assert_eq!(
        resume_line(&h, "conv-1", "/tmp/a\\';touch /tmp/pwned;#", &[], &[]),
        None
    );
    let set = [("CLAUDE_CONFIG_DIR".to_owned(), "/tmp/x\\y".to_owned())];
    assert_eq!(resume_line(&h, "conv-1", "/tmp", &set, &[]), None);
    // A folder that cannot be typed is not dropped: resumed elsewhere, the
    // conversation is not found.
    assert_eq!(resume_line(&h, "conv-1", "/tmp/a\nb", &[], &[]), None);
    assert!(resume_line(&h, "conv-1", "/tmp/plain dir", &[], &[]).is_some());
}

#[test]
fn an_account_takes_only_what_a_resume_line_can_type() {
    // The account's folder ends up in a typed line: accounts refuse control
    // characters by the same rule the line does (`typeable`).
    use zetty_model::accounts::Account;
    use zetty_model::agents::{Harness, typeable};
    for bad in [
        "/tmp/a\u{7f}b",
        "/tmp/a\u{85}b",
        "/tmp/a\u{1b}b",
        "/tmp/a\nb",
    ] {
        assert!(!typeable(bad));
        assert!(
            Account::new(Harness::Claude, "work", bad).is_err(),
            "{bad:?}"
        );
        assert!(
            Account::new(Harness::Claude, bad, "/tmp/ok").is_err(),
            "{bad:?}"
        );
    }
    assert!(Account::new(Harness::Claude, "wörk", "/tmp/ünï").is_ok());
}
