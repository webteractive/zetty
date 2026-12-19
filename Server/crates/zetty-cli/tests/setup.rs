//! What `zettyd setup` changes for the panes the server starts.

mod common;

use common::*;

fn printed(s: &Server, pane: &str, var: &str) -> String {
    ok(s.run(&[
        "send",
        "--pane",
        &pane[..8],
        &format!("echo \"{var}=[${var}]\""),
        "--enter",
    ]));
    let line = screen_shows_prefix(s, pane, &format!("{var}=["));
    line.trim_start_matches(&format!("{var}=["))
        .trim_end_matches(']')
        .to_owned()
}

/// The first screen line starting with `prefix` that is output, not the
/// typed command.
fn screen_shows_prefix(s: &Server, pane: &str, prefix: &str) -> String {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let shown = stdout(&s.run(&["capture", "--pane", &pane[..8]]));
        if let Some(l) = shown.lines().find(|l| l.starts_with(prefix)) {
            return l.trim_end().to_owned();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no {prefix:?} in:\n{shown}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[test]
fn panes_get_the_mod_and_zetty_bin_only_when_setup_is_on() {
    let home = private_dir("zsh");
    let modsrc = home.path().join("modsrc");
    std::fs::create_dir_all(modsrc.join(".claude-plugin")).unwrap();
    std::fs::write(
        modsrc.join(".claude-plugin/plugin.json"),
        r#"{"version":"1.0.0"}"#,
    )
    .unwrap();
    let h = home.path().to_str().unwrap();
    let s = Server::start_env(&[
        ("HOME", h),
        ("CLAUDE_CODE_PLUGIN_DIRS", "/mine"),
        ("SHELL", "/bin/sh"),
        ("PS1", "$ "),
    ]);
    let setup = |args: &[&str]| {
        let o = std::process::Command::new(sibling("zettyd"))
            .arg("setup")
            .args(args)
            .env("ZETTY_SERVER_DIR", s.dir.path())
            .env("HOME", h)
            .env("ZETTY_MOD_DIR", &modsrc)
            .env_remove("ZETTY_STATE_DIR")
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
    };
    let before = project(&s, "before");
    prompt_drawn(&s, &before);
    assert_eq!(printed(&s, &before, "ZETTY_BIN"), "");
    assert_eq!(printed(&s, &before, "CLAUDE_CODE_PLUGIN_DIRS"), "/mine");
    setup(&[]);
    let on = project(&s, "on");
    prompt_drawn(&s, &on);
    assert_eq!(
        printed(&s, &on, "ZETTY_BIN"),
        sibling("zetty-rs").to_str().unwrap()
    );
    assert_eq!(
        printed(&s, &on, "CLAUDE_CODE_PLUGIN_DIRS"),
        format!("/mine:{h}/.zetty/mods/zetty-bridge")
    );
    setup(&["--off"]);
    let off = project(&s, "off");
    prompt_drawn(&s, &off);
    assert_eq!(printed(&s, &off, "ZETTY_BIN"), "");
}
