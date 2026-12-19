//! `zettyd update`: Linux installs update themselves from a release; macOS
//! leaves it to the app. Releases here are `file://` folders, the service a
//! stand-in `systemctl`, the home a temp folder.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{ZETTYD, private_dir};

#[cfg(target_os = "macos")]
#[test]
fn macos_says_the_app_updates_it() {
    let dir = private_dir("zup");
    let o = Command::new(ZETTYD)
        .args(["update", "--check"])
        .env("HOME", dir.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("the server updates with the Zetty app"),
        "{o:?}"
    );
}

const LABEL: &str = "zettyd-update-test";

#[cfg(target_os = "linux")]
fn arch() -> &'static str {
    std::env::consts::ARCH
}

struct Install {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Install {
    /// A home with version 1.0.0 installed and its service unit in place.
    fn new() -> Install {
        let dir = private_dir("zup");
        let root = dir.path().to_owned();
        let i = Install { _dir: dir, root };
        let v1 = i.data().join("versions/1.0.0");
        i.fake_version(&v1, "1.0.0", true);
        std::os::unix::fs::symlink("versions/1.0.0", i.data().join("current")).unwrap();
        let unit = i
            .home()
            .join(format!(".config/systemd/user/{LABEL}.service"));
        std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
        std::fs::write(&unit, "[Service]\n").unwrap();
        std::fs::create_dir_all(i.root.join("fake")).unwrap();
        let systemctl = i.root.join("fake/systemctl");
        std::fs::write(
            &systemctl,
            format!(
                "#!/bin/sh\necho \"systemctl $*\" >> '{}'\n",
                i.root.join("calls").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &systemctl,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::fs::create_dir_all(i.root.join("release")).unwrap();
        i
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn data(&self) -> PathBuf {
        self.home().join(".local/share/zetty")
    }

    /// A version folder whose `zettyd --version` works or fails.
    fn fake_version(&self, dir: &Path, v: &str, works: bool) {
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let script = if works {
            format!("#!/bin/sh\necho \"zettyd {v} (abc1234, 2026-12-19)\"\n")
        } else {
            "#!/bin/sh\nexit 1\n".to_owned()
        };
        for exe in ["zettyd", "zetty-rs", "zetty-holder"] {
            let p = dir.join("bin").join(exe);
            std::fs::write(&p, &script).unwrap();
            std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
    }

    /// Publishes `v` as the latest release: its tarball, `SHA256SUMS` and
    /// the release's JSON. `tamper` breaks the checksum line.
    #[cfg(target_os = "linux")]
    fn release(&self, v: &str, works: bool, tamper: bool) -> PathBuf {
        let rel = self.root.join("release");
        let build = self.root.join(format!("build-{v}"));
        let top = format!("zetty-server-{v}");
        self.fake_version(&build.join(&top), v, works);
        let name = format!("zetty-server-{v}-linux-{}.tar.gz", arch());
        let tarball = rel.join(&name);
        let o = Command::new("tar")
            .arg("-czf")
            .arg(&tarball)
            .arg("-C")
            .arg(&build)
            .arg(&top)
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        let sum = Command::new("sha256sum").arg(&tarball).output().unwrap();
        let mut hash = String::from_utf8_lossy(&sum.stdout)
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
        if tamper {
            hash = hash.replace(|c: char| c != '0', "0");
        }
        std::fs::write(rel.join("SHA256SUMS"), format!("{hash}  {name}\n")).unwrap();
        let url = |f: &str| format!("file://{}", rel.join(f).display());
        std::fs::write(
            rel.join("latest.json"),
            serde_json::json!({
                "tag_name": format!("v{v}"),
                "assets": [
                    {"name": name, "browser_download_url": url(&name)},
                    {"name": "SHA256SUMS", "browser_download_url": url("SHA256SUMS")},
                ],
            })
            .to_string(),
        )
        .unwrap();
        tarball
    }

    fn update(&self, args: &[&str]) -> Output {
        Command::new(ZETTYD)
            .arg("update")
            .args(args)
            .env("HOME", self.home())
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env("ZETTY_SERVICE_LABEL", LABEL)
            .env("ZETTY_SYSTEMCTL", self.root.join("fake/systemctl"))
            .env(
                "ZETTY_UPDATE_URL",
                format!("file://{}", self.root.join("release/latest.json").display()),
            )
            .output()
            .unwrap()
    }

    fn current(&self) -> String {
        std::fs::read_link(self.data().join("current"))
            .unwrap()
            .display()
            .to_string()
    }

    fn versions(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.data().join("versions"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("calls")).unwrap_or_default()
    }
}

#[cfg(target_os = "linux")]
fn ok(o: Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[cfg(target_os = "linux")]
#[test]
fn update_from_a_tarball_flips_current_and_restarts() {
    let i = Install::new();
    i.release("1.1.0", true, false);
    let out = ok(i.update(&[]));
    assert!(out.contains("1.0.0") && out.contains("1.1.0"), "{out}");
    assert_eq!(i.current(), "versions/1.1.0");
    assert!(
        i.calls()
            .lines()
            .any(|l| l == format!("systemctl --user restart {LABEL}.service")),
        "{}",
        i.calls()
    );
    // Already there: nothing to do.
    assert!(ok(i.update(&[])).contains("already"), "up to date");
    // --from a tarball beside its SHA256SUMS, no network.
    let tarball = i.release("1.2.0", true, false);
    std::fs::write(i.root.join("release/latest.json"), "not json").unwrap();
    ok(i.update(&["--from", tarball.to_str().unwrap()]));
    assert_eq!(i.current(), "versions/1.2.0");
}

#[cfg(target_os = "linux")]
#[test]
fn a_bad_checksum_changes_nothing() {
    let i = Install::new();
    i.release("1.1.0", true, true);
    let o = i.update(&[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("checksum"),
        "{o:?}"
    );
    assert_eq!(i.current(), "versions/1.0.0");
    assert_eq!(i.versions(), ["1.0.0"]);
    assert!(i.calls().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn a_broken_binary_changes_nothing() {
    let i = Install::new();
    i.release("1.1.0", false, false);
    let o = i.update(&[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("does not run"),
        "{o:?}"
    );
    assert_eq!(i.current(), "versions/1.0.0");
    assert_eq!(i.versions(), ["1.0.0"]);
    assert!(i.calls().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn update_keeps_the_previous_version() {
    let i = Install::new();
    for v in ["1.1.0", "1.2.0", "1.3.0"] {
        i.release(v, true, false);
        ok(i.update(&[]));
    }
    assert_eq!(i.current(), "versions/1.3.0");
    assert_eq!(i.versions(), ["1.2.0", "1.3.0"]);
}

#[cfg(target_os = "linux")]
#[test]
fn update_check_changes_nothing() {
    let i = Install::new();
    i.release("1.1.0", true, false);
    let out = ok(i.update(&["--check"]));
    assert!(
        out.contains("would update") && out.contains("1.1.0"),
        "{out}"
    );
    assert_eq!(i.current(), "versions/1.0.0");
    assert_eq!(i.versions(), ["1.0.0"]);
    assert!(i.calls().is_empty());
}

/// The app's releases carry the server: tagged with the app's version,
/// the tarball named with the server's, and not every release has one.
#[cfg(target_os = "linux")]
#[test]
fn update_finds_the_server_in_the_newest_release_that_has_one() {
    let i = Install::new();
    i.release("1.1.0", true, false);
    let feed = i.root.join("release/latest.json");
    let mut with_server: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&feed).unwrap()).unwrap();
    with_server["tag_name"] = "v0.1.63".into();
    let app_only = serde_json::json!({
        "tag_name": "v0.1.64",
        "assets": [{"name": "Zetty-0.1.64.dmg", "browser_download_url": "file:///nowhere.dmg"}],
    });
    std::fs::write(
        &feed,
        serde_json::json!([app_only, with_server]).to_string(),
    )
    .unwrap();
    let out = ok(i.update(&[]));
    assert!(out.contains("1.1.0"), "{out}");
    assert_eq!(i.current(), "versions/1.1.0");
}

/// A setup step that fails (a `settings.json` that is not a JSON object)
/// still leaves the service installed, and says what did not finish.
#[cfg(target_os = "linux")]
#[test]
fn install_sh_installs_the_service_even_when_setup_fails() {
    let i = Install::new();
    let unpacked = i.root.join("unpacked");
    std::fs::create_dir_all(unpacked.join("bin")).unwrap();
    let calls = i.root.join("calls");
    let zettyd = format!(
        "#!/bin/sh\n\
         case \"$1\" in\n\
         --version) echo 'zettyd 2.0.0 (abc1234, 2026-12-19)' ;;\n\
         setup) echo 'zettyd: settings.json is not a JSON object' >&2; exit 1 ;;\n\
         *) echo \"zettyd $*\" >> '{}' ;;\n\
         esac\n",
        calls.display()
    );
    for exe in ["zettyd", "zetty-rs", "zetty-holder"] {
        let p = unpacked.join("bin").join(exe);
        std::fs::write(&p, &zettyd).unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh");
    std::fs::copy(&script, unpacked.join("install.sh")).unwrap();
    let o = Command::new("sh")
        .arg(unpacked.join("install.sh"))
        .env("HOME", i.home())
        .env_remove("XDG_DATA_HOME")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(i.calls().contains("zettyd service install"), "{o:?}");
    assert!(
        err.contains("settings.json") && err.contains("zettyd setup"),
        "{err}"
    );
    assert_eq!(i.current(), "versions/2.0.0");
}
