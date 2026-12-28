//! Accounts as the core reads them: both files' formats, the login a resume
//! comes back under (the app's `AgentAccountResolver.resumeLogin`), and the
//! handoff targets (`AgentHandoffTests`, case for case).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use zetty_agent_core::accounts::{
    Account, AccountList, DEFAULT_ID, TargetError, handle, resolve_target, targets,
};
use zetty_agent_core::lines::{ResumeLogin, resume_login};
use zetty_model::agents::Harness;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn account(id: &str, name: &str, harness: Harness, dir: &str) -> Account {
    Account {
        id: id.into(),
        harness,
        name: name.into(),
        config_dir: dir.into(),
    }
}

fn list() -> AccountList {
    AccountList(vec![
        account(
            "work",
            "Work",
            Harness::Claude,
            "/Users/me/.zetty/accounts/work",
        ),
        account(
            "side",
            "Side Codex",
            Harness::Codex,
            "/Users/me/.zetty/accounts/side",
        ),
    ])
}

#[test]
fn both_account_files_load() {
    let app =
        AccountList::load_app(&fixture("agent-accounts.json"), Path::new("/Users/me")).unwrap();
    let ids: Vec<_> = app.0.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["work", "side", "old"]);
    assert_eq!(app.0[0].harness, Harness::Claude);
    assert_eq!(
        app.0[0].config_dir,
        Path::new("/Users/me/.zetty/accounts/work")
    );
    assert_eq!(app.0[0].shim_name(), "claude-work");
    assert_eq!(app.0[1].harness, Harness::Codex);
    assert_eq!(app.0[1].shim_name(), "codex-side-codex");
    // An account written before accounts named their harness is Claude's.
    assert_eq!(app.0[2].harness, Harness::Claude);

    let server = AccountList::load_server(&fixture("accounts.json")).unwrap();
    assert_eq!(server.0.len(), 1);
    assert_eq!(server.0[0].harness, Harness::Codex);
    assert_eq!(server.0[0].config_dir, Path::new("/tmp/codex-work"));
}

#[test]
fn this_machines_list_is_the_apps_when_it_has_one() {
    let home = Path::new("/Users/me");
    let both = AccountList::for_this_machine(
        &fixture("agent-accounts.json"),
        &fixture("accounts.json"),
        home,
    );
    assert_eq!(both.0.len(), 3);
    let server_only =
        AccountList::for_this_machine(&fixture("missing.json"), &fixture("accounts.json"), home);
    assert_eq!(server_only.0[0].id, "a1");
    let none =
        AccountList::for_this_machine(&fixture("missing.json"), &fixture("missing.json"), home);
    assert!(none.0.is_empty());
}

// resumeLogin

fn login_env(var: &str, dir: &str) -> ResumeLogin {
    ResumeLogin {
        environment: BTreeMap::from([(var.to_owned(), dir.to_owned())]),
        unsetting: vec![],
    }
}

#[test]
fn a_resume_comes_back_under_the_login_that_was_running() {
    let l = list();
    // Spawned on the default login, running on `work` (`zetty run`).
    assert_eq!(
        resume_login(&Harness::Claude, Some("work"), None, &l),
        login_env("CLAUDE_CONFIG_DIR", "/Users/me/.zetty/accounts/work")
    );
    // Spawned on `work`, running on the default login: the variable goes.
    assert_eq!(
        resume_login(&Harness::Claude, Some(DEFAULT_ID), Some("work"), &l),
        ResumeLogin {
            environment: BTreeMap::new(),
            unsetting: vec!["CLAUDE_CONFIG_DIR".into()]
        }
    );
    // The shell already is that login.
    assert_eq!(
        resume_login(&Harness::Claude, Some("work"), Some("work"), &l),
        ResumeLogin::default()
    );
    assert_eq!(
        resume_login(&Harness::Claude, None, Some("work"), &l),
        ResumeLogin::default()
    );
    // A Codex account says nothing about which Claude login shares the pane.
    assert_eq!(
        resume_login(&Harness::Claude, Some("side"), None, &l),
        ResumeLogin::default()
    );
    // A removed account falls through, never strands the resume.
    assert_eq!(
        resume_login(&Harness::Claude, Some("gone"), None, &l),
        ResumeLogin::default()
    );
}

// AgentHandoffTests (targets)

fn target(name: Option<&str>, from: Harness, on: &str) -> Option<(Harness, String)> {
    resolve_target(name, &from, on, &list())
        .ok()
        .map(|t| (t.harness, t.account_id))
}

#[test]
fn no_target_is_a_fresh_session_on_the_same_login() {
    assert_eq!(
        target(None, Harness::Claude, "work"),
        Some((Harness::Claude, "work".into()))
    );
    assert_eq!(
        target(Some("  "), Harness::Codex, DEFAULT_ID),
        Some((Harness::Codex, DEFAULT_ID.into()))
    );
}

#[test]
fn a_harness_name_is_its_default_login() {
    assert_eq!(
        target(Some("codex"), Harness::Claude, "work"),
        Some((Harness::Codex, DEFAULT_ID.into()))
    );
    assert_eq!(
        target(Some("Claude"), Harness::Codex, DEFAULT_ID),
        Some((Harness::Claude, DEFAULT_ID.into()))
    );
}

#[test]
fn an_account_is_found_by_its_handle_or_its_command_name() {
    let t = |n| target(Some(n), Harness::Claude, DEFAULT_ID);
    assert_eq!(t("claude-work"), Some((Harness::Claude, "work".into())));
    assert_eq!(t("codex-side"), Some((Harness::Codex, "side".into())));
    assert_eq!(t("codex-side-codex"), Some((Harness::Codex, "side".into())));
    let names: Vec<_> = targets(&list()).into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["claude", "claude-work", "codex", "codex-side"]);
}

#[test]
fn an_account_is_found_by_name_or_id_and_carries_its_harness() {
    let t = |n| target(Some(n), Harness::Claude, DEFAULT_ID);
    assert_eq!(t("work"), Some((Harness::Claude, "work".into())));
    assert_eq!(t("side codex"), Some((Harness::Codex, "side".into())));
    assert_eq!(t("SIDE"), Some((Harness::Codex, "side".into())));
}

#[test]
fn an_unknown_target_is_an_error_naming_the_choices() {
    let err = resolve_target(Some("wrk"), &Harness::Claude, "work", &list()).unwrap_err();
    assert_eq!(
        err,
        TargetError::Unknown {
            name: "wrk".into(),
            choices: vec![
                "claude".into(),
                "codex".into(),
                "claude-work".into(),
                "codex-side".into()
            ]
        }
    );
    assert_eq!(
        err.to_string(),
        "no account or agent named \"wrk\" — choose one of: claude, codex, claude-work, codex-side"
    );
}

#[test]
fn an_account_of_another_harness_cannot_be_handed_to() {
    let gemini = AccountList(vec![account(
        "g",
        "G",
        Harness::Other("gemini".into()),
        "/g",
    )]);
    let err = resolve_target(Some("g"), &Harness::Claude, "work", &gemini).unwrap_err();
    assert_eq!(err, TargetError::OtherHarness("G".into()));
    assert_eq!(
        err.to_string(),
        "account \"G\" is for a harness that cannot be handed to (Claude and Codex can)"
    );
}

#[test]
fn the_menu_lists_each_harness_default_then_its_accounts() {
    let titles: Vec<_> = targets(&list()).into_iter().map(|t| t.title).collect();
    assert_eq!(
        titles,
        [
            "Claude · Default",
            "Claude · Work",
            "Codex · Default",
            "Codex · Side Codex"
        ]
    );
    assert_eq!(handle(&list().0[0]), "claude-work");
}
