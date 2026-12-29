//! `zetty-rs config` with no Zetty app: the user's config file edited
//! through the app's own editors (zetty-config), and a project's settings
//! in the app's settings file, the project found through zettyd. Keys the
//! app must check are refused, naming the app.

mod common;

use std::process::Output;

use common::*;
use serde_json::Value;
use zetty_config::files::canonical_key;

/// `zetty-rs config …` as a person types it, with the test's home (no app
/// socket there).
fn config(s: &Server, args: &[&str]) -> Output {
    let mut all = vec!["config"];
    all.extend_from_slice(args);
    s.cli().env("HOME", s.home()).args(&all).output().unwrap()
}

fn json(out: Output) -> Value {
    serde_json::from_str(&ok(out)).unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn settings_file(s: &Server) -> Value {
    let text = std::fs::read_to_string(s.home().join("app-support/project-settings.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn config_set_without_an_app_writes_the_file() {
    let s = Server::start();
    let out = ok(config(&s, &["set", "hibernate-after", "2h"]));
    assert!(out.contains("hibernate-after"), "{out}");
    let file = std::fs::read_to_string(s.config_file()).unwrap();
    assert!(
        file.lines().any(|l| l == "hibernate-after = 7200"),
        "{file}"
    );
    let got = json(config(&s, &["get", "--json", "hibernate-after"]));
    assert_eq!(got["scope"], "app");
    assert_eq!(got["settings"][0]["key"], "hibernate-after");
    assert_eq!(got["settings"][0]["value"], 7200);
    // And back to its default.
    ok(config(&s, &["unset", "hibernate-after"]));
    let got = json(config(&s, &["get", "--json", "hibernate-after"]));
    assert_eq!(got["settings"][0]["isDefault"], true);
}

#[test]
fn config_list_without_an_app_reads_every_key() {
    let s = Server::start();
    std::fs::create_dir_all(s.config_file().parent().unwrap()).unwrap();
    std::fs::write(s.config_file(), "appearance = dark\n").unwrap();
    let all = json(config(&s, &["list", "--all", "--json"]));
    let settings = all["settings"].as_array().unwrap();
    assert!(settings.len() > 30, "{}", settings.len());
    let appearance = settings.iter().find(|e| e["key"] == "appearance").unwrap();
    assert_eq!(appearance["value"], "dark");
    // Only what differs from the defaults, for people.
    let changed = ok(config(&s, &["list"]));
    assert!(changed.contains("appearance"), "{changed}");
    assert!(!changed.contains("hibernate-after"), "{changed}");
}

#[test]
fn an_app_only_key_is_refused_without_the_app() {
    let s = Server::start();
    for (key, value) in [
        ("ghostty.font-size", "13"),
        ("bind", "s split-vertical"),
        ("theme-dark", "Midnight"),
    ] {
        let o = config(&s, &["set", key, value]);
        assert_eq!(o.status.code(), Some(1), "{key}: {o:?}");
        assert!(
            stderr(&o).contains(&format!("{key} needs the Zetty app to check it")),
            "{key}: {}",
            stderr(&o)
        );
    }
    let file = std::fs::read_to_string(s.config_file()).unwrap_or_default();
    assert!(!file.contains("font-size = 13"), "{file}");
}

#[test]
fn a_missing_file_is_seeded_before_a_set() {
    let s = Server::start();
    // Reading never makes it.
    ok(config(&s, &["list", "--all"]));
    assert!(!s.config_file().exists(), "a read wrote the file");
    ok(config(&s, &["set", "zetty-sidebar-hibernating", "true"]));
    let file = std::fs::read_to_string(s.config_file()).unwrap();
    assert!(file.starts_with("# Zetty configuration"), "{file}");
    assert!(
        file.lines()
            .any(|l| l == "zetty-sidebar-hibernating = true"),
        "{file}"
    );
}

#[test]
fn project_env_is_set_in_the_settings_file() {
    let s = plain();
    project(&s, "api");
    let out = ok(config(&s, &["set", "--project", "api", "env.FOO", "bar"]));
    assert!(out.contains("env.FOO"), "{out}");
    let file = settings_file(&s);
    let key = canonical_key("/tmp", std::path::Path::new("/"));
    assert_eq!(file["settings"][&key]["env"]["FOO"], "bar", "{file}");
    // Read back, masked as the app shows it.
    let got = json(config(
        &s,
        &["get", "--json", "--project", "api", "env.FOO"],
    ));
    assert_eq!(got["scope"], "project");
    assert_eq!(got["project"]["name"], "api");
}

#[test]
fn an_ambiguous_project_name_lists_ids() {
    let s = plain();
    project(&s, "api");
    project(&s, "api");
    let o = config(&s, &["get", "--project", "api", "color"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let err = stderr(&o);
    assert!(err.contains("2 projects named \"api\": api ("), "{err}");
    assert!(err.contains("— use the id"), "{err}");
}

#[test]
fn an_id_prefix_picks_one_project() {
    let s = plain();
    project(&s, "api");
    project(&s, "api");
    let ws = workspace_of(&s);
    let id = ws["projects"][1]["id"].as_str().unwrap().to_owned();
    let got = json(config(
        &s,
        &["list", "--all", "--json", "--project", &id[..8]],
    ));
    assert_eq!(got["project"]["id"], &id[..8]);
    let o = config(&s, &["list", "--project", "nosuch"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        stderr(&o).contains("no project named \"nosuch\""),
        "{}",
        stderr(&o)
    );
}

#[test]
fn project_needs_the_server_that_knows_it() {
    let s = Server::start();
    let none = private_dir("zn");
    let o = s
        .cli()
        .env("HOME", s.home())
        .env("ZETTY_SERVER_DIR", none.path())
        .args(["config", "list", "--project", "api"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        stderr(&o).contains("--project needs the Zetty app or its server, which knows the project"),
        "{}",
        stderr(&o)
    );
    // The app's settings need no server.
    let o = s
        .cli()
        .env("HOME", s.home())
        .env("ZETTY_SERVER_DIR", none.path())
        .args(["config", "list", "--all"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
}

/// The app's usage errors, word for word, exit 2 (the fixture the Swift
/// parser is held to).
#[test]
fn config_output_matches_the_apps() {
    let s = Server::start();
    let fixture = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../zetty-config/tests/fixtures/config-cli.jsonl"
    ))
    .unwrap();
    let mut checked = 0;
    for line in fixture.lines() {
        let case: Value = serde_json::from_str(line).unwrap();
        let (Some(args), Some(usage)) = (
            case["case"]["args"].as_array(),
            case["result"]["usage"].as_str(),
        ) else {
            continue;
        };
        let args: Vec<&str> = args.iter().map(|a| a.as_str().unwrap()).collect();
        let o = config(&s, &args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {o:?}");
        assert!(stderr(&o).contains(usage), "{args:?}: {}", stderr(&o));
        checked += 1;
    }
    assert!(checked >= 10, "{checked}");
}

/// The workspace as a client sees it.
fn workspace_of(s: &Server) -> Value {
    let mut c = zettyd::client::Conn::connect(&s.socket(), "test").unwrap();
    match c.request(zetty_proto::Msg::GetWorkspace).unwrap() {
        zetty_proto::Msg::WorkspaceState { workspace } => workspace,
        other => panic!("{other:?}"),
    }
}

/// An app that runs but is not attached to this server would overwrite
/// the file on its next save: its own `zetty config` is the way.
#[test]
fn a_running_app_keeps_the_file_to_itself() {
    let s = Server::start();
    std::fs::create_dir_all(s.home().join(".zetty")).unwrap();
    let _app = std::os::unix::net::UnixListener::bind(s.home().join(".zetty/zetty.sock")).unwrap();
    let o = config(&s, &["set", "hibernate-after", "2h"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        stderr(&o).contains("the Zetty app is running; its `zetty config` changes this"),
        "{}",
        stderr(&o)
    );
    assert!(!s.config_file().exists());
}

/// A value or name carrying a terminal escape prints as text, never as the
/// escape (the file and a project's name are not the CLI's to trust).
#[test]
fn control_characters_never_reach_the_terminal() {
    let s = plain();
    std::fs::create_dir_all(s.config_file().parent().unwrap()).unwrap();
    std::fs::write(s.config_file(), "editor = Zed\u{1b}[2J\u{7}\n").unwrap();
    for args in [&["get", "editor"][..], &["list"]] {
        let out = ok(config(&s, args));
        assert!(
            !out.contains('\u{1b}') && !out.contains('\u{7}'),
            "{args:?}: {out:?}"
        );
        assert!(out.contains("editor"), "{out:?}");
    }
    // The message a set prints quotes the value it was given.
    let out = ok(config(&s, &["set", "editor", "Zed\u{1b}]0;owned\u{7}"]));
    assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
    // JSON escapes them itself, so scripts still get the exact value.
    let got = json(config(&s, &["get", "--json", "editor"]));
    assert_eq!(got["settings"][0]["value"], "Zed\u{1b}]0;owned\u{7}");
}
