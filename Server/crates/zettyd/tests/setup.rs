//! `zettyd setup [--off]`: Claude hooks, Codex notify and the mod, in a
//! made-up home.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{ZETTYD, private_dir};

/// What the app's own Codex hook line looks like.
const APP_NOTIFY: &str = r#"notify = [ "/Users/me/.zetty/hooks/zetty-hook.py", "codex", "/apps/Sky.app/bin", "turn-ended" ]"#;
const USER_NOTIFY: &str = r#"notify = [ "/apps/Sky.app/bin", "turn-ended" ]"#;

struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Home {
    fn new() -> Home {
        let dir = private_dir("zsu");
        let root = dir.path().to_owned();
        for d in [
            "home/.claude",
            "home/.codex",
            "work-codex",
            "mod/.claude-plugin",
            "mod/hooks",
            "mod/tests",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let h = Home { _dir: dir, root };
        h.mod_version("1.0.0");
        std::fs::write(h.root.join("mod/hooks/hooks.json"), "{}").unwrap();
        std::fs::write(h.root.join("mod/tests/t.ts"), "test").unwrap();
        h
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    fn mod_version(&self, v: &str) {
        std::fs::write(
            self.root.join("mod/.claude-plugin/plugin.json"),
            format!("{{\"name\":\"zetty-bridge\",\"version\":\"{v}\"}}"),
        )
        .unwrap();
    }

    /// A Codex account whose folder is `work-codex`.
    fn codex_account(&self) {
        std::fs::create_dir_all(self.state()).unwrap();
        std::fs::set_permissions(
            self.state(),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        std::fs::write(
            self.state().join("accounts.json"),
            format!(
                r#"[{{"id":"a1","harness":"codex","name":"work","config_dir":"{}"}}]"#,
                self.root.join("work-codex").display()
            ),
        )
        .unwrap();
    }

    fn zettyd(&self, args: &[&str]) -> Output {
        Command::new(ZETTYD)
            .args(args)
            .env("HOME", self.home())
            .env("ZETTY_STATE_DIR", self.state())
            .env("ZETTY_MOD_DIR", self.root.join("mod"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .output()
            .unwrap()
    }

    fn setup(&self, args: &[&str]) -> String {
        let o = self.zettyd(&[&["setup"][..], args].concat());
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap_or_default()
    }

    /// Every file under the root, by path, with its bytes.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.insert(p.clone(), std::fs::read(&p).unwrap());
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.root, &mut out);
        out
    }
}

fn zetty_rs() -> String {
    Path::new(ZETTYD)
        .with_file_name("zetty-rs")
        .display()
        .to_string()
}

fn our_notify(rest: &str) -> String {
    format!(r#"notify = [ "{}", "hook", "codex"{rest} ]"#, zetty_rs())
}

#[test]
fn setup_twice_changes_nothing() {
    let h = Home::new();
    h.codex_account();
    h.setup(&[]);
    let first = h.files();
    assert!(first.contains_key(&h.state().join("setup-on")));
    assert!(
        first.contains_key(
            &h.home()
                .join(".zetty/mods/zetty-bridge/.claude-plugin/plugin.json")
        )
    );
    assert!(
        !first.contains_key(&h.home().join(".zetty/mods/zetty-bridge/tests/t.ts")),
        "tests are not copied"
    );
    let settings = h.read("home/.claude/settings.json");
    assert!(
        settings.contains(&format!("'{}' hook claude idle", zetty_rs())),
        "{settings}"
    );
    h.setup(&[]);
    assert_eq!(h.files(), first);
}

#[test]
fn setup_chains_the_users_notify_and_the_apps() {
    let h = Home::new();
    h.codex_account();
    std::fs::write(
        h.home().join(".codex/config.toml"),
        format!("model = \"gpt-5\"\n{APP_NOTIFY}\n[tui]\n"),
    )
    .unwrap();
    std::fs::write(
        h.root.join("work-codex/config.toml"),
        format!("{USER_NOTIFY}\n"),
    )
    .unwrap();
    h.setup(&[]);
    let app_chain =
        r#", "/Users/me/.zetty/hooks/zetty-hook.py", "codex", "/apps/Sky.app/bin", "turn-ended""#;
    assert_eq!(
        h.read("home/.codex/config.toml"),
        format!("model = \"gpt-5\"\n{}\n[tui]\n", our_notify(app_chain))
    );
    assert_eq!(
        h.read("work-codex/config.toml"),
        format!("{}\n", our_notify(r#", "/apps/Sky.app/bin", "turn-ended""#))
    );
    // A config with no notify gets one, at the top level.
    let h2 = Home::new();
    std::fs::write(
        h2.home().join(".codex/config.toml"),
        "model = \"gpt-5\"\n[tui]\ntheme = \"dark\"\n",
    )
    .unwrap();
    h2.setup(&[]);
    assert_eq!(
        h2.read("home/.codex/config.toml"),
        format!(
            "model = \"gpt-5\"\n{}\n[tui]\ntheme = \"dark\"\n",
            our_notify("")
        )
    );
}

#[test]
fn setup_off_restores_the_users_notify() {
    let h = Home::new();
    h.codex_account();
    let codex = format!("model = \"gpt-5\"\n{APP_NOTIFY}\n");
    let work = "model = \"o3\"\n".to_owned();
    std::fs::write(h.home().join(".codex/config.toml"), &codex).unwrap();
    std::fs::write(h.root.join("work-codex/config.toml"), &work).unwrap();
    std::fs::write(
        h.home().join(".claude/settings.json"),
        "{\n  \"model\": \"opus\"\n}\n",
    )
    .unwrap();
    let before = h.read("home/.claude/settings.json");
    h.setup(&[]);
    h.setup(&["--off"]);
    assert_eq!(h.read("home/.codex/config.toml"), codex);
    assert_eq!(h.read("work-codex/config.toml"), work);
    let after: serde_json::Value =
        serde_json::from_str(&h.read("home/.claude/settings.json")).unwrap();
    assert_eq!(
        after,
        serde_json::from_str::<serde_json::Value>(&before).unwrap()
    );
    assert!(!h.state().join("setup-on").exists());
    assert!(
        !h.home()
            .join(".codex/.zetty-server-codex-notify-backup")
            .exists()
    );
}

#[test]
fn the_mod_is_copied_only_when_its_version_changes() {
    let h = Home::new();
    let installed = h.home().join(".zetty/mods/zetty-bridge");
    h.setup(&[]);
    // A file changed without a version bump stays as installed.
    std::fs::write(h.root.join("mod/hooks/hooks.json"), "{\"changed\":true}").unwrap();
    std::fs::write(h.root.join("mod/hooks/new.ts"), "x").unwrap();
    h.setup(&[]);
    assert_eq!(
        std::fs::read_to_string(installed.join("hooks/hooks.json")).unwrap(),
        "{}"
    );
    assert!(!installed.join("hooks/new.ts").exists());
    // A different version (a downgrade too) is copied, and drops a file the
    // mod no longer has.
    std::fs::remove_file(h.root.join("mod/hooks/new.ts")).unwrap();
    std::fs::write(installed.join("hooks/old.ts"), "stale").unwrap();
    h.mod_version("0.9.0");
    h.setup(&[]);
    assert_eq!(
        std::fs::read_to_string(installed.join("hooks/hooks.json")).unwrap(),
        "{\"changed\":true}"
    );
    assert!(!installed.join("hooks/old.ts").exists());
    assert!(
        std::fs::read_to_string(installed.join(".claude-plugin/plugin.json"))
            .unwrap()
            .contains("0.9.0")
    );
}

#[test]
fn serve_repeats_setup_when_it_is_on() {
    let h = Home::new();
    let settings = h.home().join(".claude/settings.json");
    let srv = common::server_dir();
    let start = || {
        common::Server::start_env(
            srv.path(),
            &[
                ("HOME", h.home().to_str().unwrap()),
                ("ZETTY_STATE_DIR", h.state().to_str().unwrap()),
                ("ZETTY_MOD_DIR", h.root.join("mod").to_str().unwrap()),
            ],
        )
    };
    // Off: serve leaves the user's settings alone.
    std::fs::write(&settings, "{}\n").unwrap();
    drop(start());
    assert_eq!(h.read("home/.claude/settings.json"), "{}\n");
    // On: a hook taken out since is put back at the next start.
    h.setup(&[]);
    std::fs::write(&settings, "{}\n").unwrap();
    let _s = start();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !h.read("home/.claude/settings.json").contains("hook claude") {
        assert!(
            std::time::Instant::now() < deadline,
            "serve did not set up again"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn a_multi_line_notify_is_replaced_whole_and_notify_level_is_kept() {
    let h = Home::new();
    let original =
        "notify_level = 3\nnotify = [\n  \"notify-send\",\n  \"codex\", # mine\n]\n[tui]\n";
    std::fs::write(h.home().join(".codex/config.toml"), original).unwrap();
    h.setup(&[]);
    assert_eq!(
        h.read("home/.codex/config.toml"),
        format!(
            "notify_level = 3\n{}\n[tui]\n",
            our_notify(r#", "notify-send", "codex""#)
        )
    );
    h.setup(&["--off"]);
    assert_eq!(
        h.read("home/.codex/config.toml"),
        "notify_level = 3\nnotify = [ \"notify-send\", \"codex\" ]\n[tui]\n"
    );
}

#[test]
fn ours_inside_the_apps_chain_is_moved_not_stacked() {
    let h = Home::new();
    // The app wrapped our line after we installed it.
    let wrapped = format!(
        r#"notify = [ "/Users/me/.zetty/hooks/zetty-hook.py", "codex", "{}", "hook", "codex", "/apps/Sky.app/bin" ]"#,
        zetty_rs()
    );
    std::fs::write(h.home().join(".codex/config.toml"), format!("{wrapped}\n")).unwrap();
    h.setup(&[]);
    let app_and_user = r#", "/Users/me/.zetty/hooks/zetty-hook.py", "codex", "/apps/Sky.app/bin""#;
    assert_eq!(
        h.read("home/.codex/config.toml"),
        format!("{}\n", our_notify(app_and_user))
    );
    h.setup(&[]);
    assert_eq!(
        h.read("home/.codex/config.toml")
            .matches("zetty-rs")
            .count(),
        1
    );
    h.setup(&["--off"]);
    assert_eq!(
        h.read("home/.codex/config.toml"),
        "notify = [ \"/Users/me/.zetty/hooks/zetty-hook.py\", \"codex\", \"/apps/Sky.app/bin\" ]\n"
    );
}

#[test]
fn a_notify_it_cannot_read_is_left_alone_and_reported() {
    let h = Home::new();
    let original = "notify = [ \"a\\u0041\", 7 ]\n";
    std::fs::write(h.home().join(".codex/config.toml"), original).unwrap();
    let o = h.zettyd(&["setup"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("notify"),
        "{o:?}"
    );
    assert_eq!(h.read("home/.codex/config.toml"), original);
}

/// Where the app has installed its own hooks it uses the same mod folder
/// and plugin-folder entry, so `--off` takes out only our hooks and leaves
/// those to the app (a running Claude would lose its module otherwise).
#[test]
fn setup_off_leaves_the_mod_to_the_app() {
    let h = Home::new();
    std::fs::create_dir_all(h.home().join(".zetty/hooks")).unwrap();
    std::fs::write(
        h.home().join(".zetty/hooks/zetty-hook.py"),
        "#!/usr/bin/env python3\n",
    )
    .unwrap();
    std::fs::write(
        h.home().join(".claude/settings.json"),
        "{\"env\":{\"CLAUDE_CODE_PLUGIN_DIRS\":\"/mine\"}}",
    )
    .unwrap();
    h.setup(&[]);
    h.setup(&["--off"]);
    let installed = h.home().join(".zetty/mods/zetty-bridge");
    assert!(installed.join(".claude-plugin/plugin.json").is_file());
    let settings = h.read("home/.claude/settings.json");
    assert!(
        settings.contains(&installed.display().to_string()),
        "{settings}"
    );
    assert!(
        !settings.contains("zetty-rs"),
        "our hooks are out: {settings}"
    );
}

// A server run under another home than the one set up (the isolated test
// app's LaunchAgent gets the account's HOME) repeats setup for the home it
// was set up for, never its own: it once wrote a test copy's hooks into the
// real ~/.claude and ~/.codex (2026-12-29).
#[test]
fn serve_repeats_setup_for_the_home_it_was_set_up_for() {
    let h = Home::new();
    let other = h.root.join("other-home");
    std::fs::create_dir_all(other.join(".claude")).unwrap();
    std::fs::write(other.join(".claude/settings.json"), "{}\n").unwrap();
    h.setup(&[]);
    std::fs::write(h.home().join(".claude/settings.json"), "{}\n").unwrap();
    let srv = common::server_dir();
    let _s = common::Server::start_env(
        srv.path(),
        &[
            ("HOME", other.to_str().unwrap()),
            ("ZETTY_STATE_DIR", h.state().to_str().unwrap()),
            ("ZETTY_MOD_DIR", h.root.join("mod").to_str().unwrap()),
        ],
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !h.read("home/.claude/settings.json").contains("hook claude") {
        assert!(
            std::time::Instant::now() < deadline,
            "serve did not set up the home it was set up for"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(h.read("other-home/.claude/settings.json"), "{}\n");
    // And off, run under that other home, takes it out of the one set up.
    let o = Command::new(ZETTYD)
        .args(["setup", "--off"])
        .env("HOME", &other)
        .env("ZETTY_STATE_DIR", h.state())
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!h.read("home/.claude/settings.json").contains("hook claude"));
    assert_eq!(h.read("other-home/.claude/settings.json"), "{}\n");
}

#[test]
fn serve_says_when_it_cannot_keep_setup_on() {
    let h = Home::new();
    h.setup(&[]);
    // A marker from before it named its home: serve falls back to HOME.
    std::fs::write(h.state().join("setup-on"), "").unwrap();
    let srv = common::server_dir();
    // No home: the panes' setup cannot be found.
    let mut child = Command::new(ZETTYD)
        .args(["serve", "--holder"])
        .arg(common::holder_exe())
        .env("HOME", "")
        .env("ZETTY_SERVER_DIR", srv.path())
        .env("ZETTY_STATE_DIR", h.state())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !srv.path().join("zettyd.sock").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("setup") && err.contains("HOME is not set"),
        "{err}"
    );
}
