//! The config file, byte for byte as Swift's `AppConfig` read and wrote it
//! (fixtures written by the app's `ConfigFixtureTests`).

use std::path::{Path, PathBuf};

use zetty_config::app_config::{AppConfig, DEFAULT_FILE};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every `.conf` directly in `dir`, by base path (no extension).
fn inputs(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "conf"))
        .map(|p| p.with_extension(""))
        .collect();
    found.sort();
    assert!(!found.is_empty(), "no inputs in {}", dir.display());
    found
}

fn with(base: &Path, ext: &str) -> PathBuf {
    PathBuf::from(format!("{}.{ext}", base.display()))
}

/// Equal, or a failure that names the first line that differs.
fn same(got: &str, want: &str, what: &str) {
    if got == want {
        return;
    }
    let (g, w): (Vec<&str>, Vec<&str>) = (got.split('\n').collect(), want.split('\n').collect());
    let line = g
        .iter()
        .zip(&w)
        .position(|(a, b)| a != b)
        .unwrap_or(g.len().min(w.len()));
    panic!(
        "{what}: line {} differs\n  got:  {:?}\n  want: {:?}",
        line + 1,
        g.get(line),
        w.get(line)
    );
}

fn directives(c: &AppConfig) -> String {
    c.ghostty_directives()
        .iter()
        .map(|d| format!("{} = {}\n", d.key, d.value))
        .collect()
}

fn unsupported(c: &AppConfig) -> String {
    c.unsupported_keys
        .iter()
        .map(|k| format!("{k}\n"))
        .collect()
}

fn check(base: &Path) {
    let config = AppConfig::parse(&read(&with(base, "conf")));
    let name = base.display().to_string();
    same(
        &config.render(),
        &read(&with(base, "rendered")),
        &format!("{name}.rendered"),
    );
    same(
        &directives(&config),
        &read(&with(base, "ghostty")),
        &format!("{name}.ghostty"),
    );
    same(
        &unsupported(&config),
        &read(&with(base, "unsupported")),
        &format!("{name}.unsupported"),
    );
}

#[test]
fn rendered_matches_the_swift_fixtures() {
    for base in inputs(&root()) {
        let config = AppConfig::parse(&read(&with(&base, "conf")));
        same(
            &config.render(),
            &read(&with(&base, "rendered")),
            &base.display().to_string(),
        );
    }
}

#[test]
fn directives_match_the_swift_fixtures() {
    for base in inputs(&root()) {
        let config = AppConfig::parse(&read(&with(&base, "conf")));
        same(
            &directives(&config),
            &read(&with(&base, "ghostty")),
            &base.display().to_string(),
        );
    }
}

#[test]
fn reserved_keys_match_the_swift_fixtures() {
    for base in inputs(&root()) {
        let config = AppConfig::parse(&read(&with(&base, "conf")));
        same(
            &unsupported(&config),
            &read(&with(&base, "unsupported")),
            &base.display().to_string(),
        );
    }
}

#[test]
fn the_default_file_matches_swift() {
    same(
        DEFAULT_FILE,
        &read(&root().join("default.conf")),
        "DEFAULT_FILE",
    );
    assert!(AppConfig::parse(DEFAULT_FILE).ghostty.is_empty());
}

/// What a written file loses, and only that: unsupported keys, and the
/// fractions Swift writes away (`Int(seconds)`, `Int(width)`).
#[test]
fn a_rendered_file_reads_back_the_same() {
    let mut bases = inputs(&root());
    bases.extend(inputs(&root().join("divergent")));
    for base in bases {
        let config = AppConfig::parse(&read(&with(&base, "conf")));
        let mut kept = config.clone();
        kept.unsupported_keys.clear();
        kept.hibernate_after = kept.hibernate_after.trunc();
        kept.free_background_panes_after = kept.free_background_panes_after.trunc();
        kept.file_tree.width = kept.file_tree.width.trunc();
        assert_eq!(
            AppConfig::parse(&config.render()),
            kept,
            "{}",
            base.display()
        );
    }
}

#[test]
fn divergent_inputs_read_as_the_port_says() {
    let bases = inputs(&root().join("divergent"));
    assert_eq!(bases.len(), 4, "{bases:?}");
    for base in bases {
        check(&base);
    }
}

// P4: Swift dropped a binding line it could not read on the next save.
#[test]
fn binding_lines_are_kept_verbatim() {
    let c = AppConfig::parse("bind = zz nonsense\nprefix = not a chord\n");
    let back = AppConfig::parse(&c.render());
    assert_eq!(back.key_lines, c.key_lines);
    assert!(
        c.render()
            .contains("\nbind = zz nonsense\nprefix = not a chord\n")
    );
}

#[test]
fn ssh_hosts_match_the_swift_fixture() {
    let path = root().parent().unwrap().join("ssh-hosts.json");
    let fixture: serde_json::Value = serde_json::from_str(&read(&path)).unwrap();
    for case in fixture["hosts"].as_array().unwrap() {
        let host = case["host"].as_str().unwrap();
        assert_eq!(
            zetty_config::app_config::ssh_host_valid(host),
            case["valid"].as_bool().unwrap(),
            "{host:?}"
        );
    }
    for case in fixture["lists"].as_array().unwrap() {
        let hosts: Vec<String> = serde_json::from_value(case["hosts"].clone()).unwrap();
        let usable: Vec<String> = serde_json::from_value(case["usable"].clone()).unwrap();
        assert_eq!(
            zetty_config::app_config::ssh_hosts_usable(&hosts),
            usable,
            "{hosts:?}"
        );
    }
}
