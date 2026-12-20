//! `zettyd update [--from FILE] [--check]`: a Linux install
//! (`<data>/zetty/versions/<v>`, `current -> versions/<v>`) brought up to
//! the latest release. Nothing changes until the new version is unpacked,
//! checked against the release's `SHA256SUMS` and has run: `current` is
//! flipped by renaming a new link over it, so it always names a complete
//! version. On macOS the server ships inside the app, which updates it.
//!
//! Downloads go through `curl`, unpacking through `tar` and checking
//! through `sha256sum`: every Linux this targets has them, and they keep
//! an HTTP and archive stack out of the server.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The app's releases, newest first. Each is tagged with the app's version;
/// the server tarball in it carries the server's own, and a release made
/// without one is passed over.
pub const RELEASES: &str = "https://api.github.com/repos/webteractive/zetty/releases?per_page=30";

/// `${XDG_DATA_HOME:-~/.local/share}/zetty`.
pub fn data_root() -> io::Result<PathBuf> {
    if let Some(d) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(d).join("zetty"));
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or_else(|| io::Error::other("HOME is not set"))?;
    Ok(PathBuf::from(home).join(".local/share/zetty"))
}

/// The folder to name in a unit or a hook for binaries in `exe_dir`: an
/// installed version's `bin` is named through `current`, so it outlives
/// the version an update prunes.
pub fn stable_bin(exe_dir: &Path) -> PathBuf {
    let root = exe_dir
        .parent()
        .and_then(Path::parent)
        .filter(|versions| versions.file_name().is_some_and(|n| n == "versions"))
        .and_then(Path::parent);
    match root {
        Some(root)
            if exe_dir.file_name().is_some_and(|n| n == "bin") && root.join("current").exists() =>
        {
            root.join("current/bin")
        }
        _ => exe_dir.to_path_buf(),
    }
}

/// `zetty-server-<v>-linux-<arch>.tar.gz`.
pub fn tarball_name(version: &str) -> String {
    format!(
        "zetty-server-{version}-linux-{}.tar.gz",
        std::env::consts::ARCH
    )
}

/// The version in a tarball's name.
pub fn version_of(name: &str) -> Option<String> {
    let rest = name.strip_prefix("zetty-server-")?;
    let v = rest.strip_suffix(&format!("-linux-{}.tar.gz", std::env::consts::ARCH))?;
    valid_version(v).then(|| v.to_owned())
}

/// A version is a folder name: digits, letters, dots, dashes and plus.
fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && !v.starts_with('.')
        && v.len() <= 64
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// Orders two versions: dotted numbers compared as numbers, and a
/// version with a pre-release part (`-rc1`) before the same one without.
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let split = |v: &str| -> (Vec<String>, Option<String>) {
        let core_end = v.find(['-', '+']).unwrap_or(v.len());
        let pre = v[core_end..]
            .strip_prefix('-')
            .map(|p| p.split('+').next().unwrap_or_default().to_owned());
        (v[..core_end].split('.').map(str::to_owned).collect(), pre)
    };
    let ((ac, ap), (bc, bp)) = (split(a), split(b));
    for i in 0..ac.len().max(bc.len()) {
        let (x, y) = (
            ac.get(i).map_or("0", String::as_str),
            bc.get(i).map_or("0", String::as_str),
        );
        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => x.cmp(&y),
    }
}

/// How long a restarted service must stay up to count as running.
fn settle() -> std::time::Duration {
    // Tests shorten it (debug builds only).
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("ZETTY_UPDATE_SETTLE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return std::time::Duration::from_millis(ms);
    }
    std::time::Duration::from_secs(2)
}

/// The programs a version's `bin` must hold.
const PROGRAMS: [&str; 3] = ["zettyd", "zetty-holder", "zetty-rs"];

/// The installed version: what `current` names.
fn current_version(root: &Path) -> Option<String> {
    let target = std::fs::read_link(root.join("current")).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

fn run(cmd: &mut Command, what: &str) -> Result<Vec<u8>, String> {
    let out = cmd.output().map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn fetch(url: &str, to: Option<&Path>) -> Result<Vec<u8>, String> {
    if !(url.starts_with("https://") || url.starts_with("file://")) {
        return Err(format!("refusing to download {url}: only https"));
    }
    let mut cmd = Command::new("curl");
    // A redirect must stay on https too (curl's own default lets one go
    // to http).
    cmd.args([
        "-fsSL",
        "--proto",
        "=https,file",
        "--proto-redir",
        "=https",
        "--max-time",
        "600",
    ]);
    if let Some(to) = to {
        cmd.arg("-o").arg(to);
    }
    cmd.arg(url);
    run(&mut cmd, &format!("downloading {url}"))
}

/// Where the release is: the tarball's URL (or path) and the sums'.
struct Source {
    version: String,
    tarball: String,
    sums: String,
    local: bool,
}

/// The newest release with a server tarball for this machine. The feed is
/// GitHub's list of releases, or one release on its own.
fn latest() -> Result<Source, String> {
    let url = std::env::var("ZETTY_UPDATE_URL").unwrap_or_else(|_| RELEASES.to_owned());
    let body = fetch(&url, None)?;
    let feed: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| format!("the releases at {url} are not JSON: {e}"))?;
    let releases = match feed.as_array() {
        Some(list) => list.iter().collect(),
        None => vec![&feed],
    };
    releases.into_iter().find_map(server_in).ok_or_else(|| {
        format!(
            "no release at {url} has a server for this machine ({})",
            tarball_name("<version>")
        )
    })
}

/// The server tarball in one release, and the sums beside it.
fn server_in(release: &serde_json::Value) -> Option<Source> {
    let assets = release["assets"].as_array()?;
    let url = |a: &serde_json::Value| a["browser_download_url"].as_str().map(str::to_owned);
    let (version, tarball) = assets.iter().find_map(|a| {
        let version = version_of(a["name"].as_str()?)?;
        Some((version, url(a)?))
    })?;
    let sums = assets
        .iter()
        .find(|a| a["name"] == "SHA256SUMS")
        .and_then(url)?;
    Some(Source {
        version,
        tarball,
        sums,
        local: false,
    })
}

fn from_file(file: &Path) -> Result<Source, String> {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let version = version_of(&name).ok_or_else(|| {
        format!(
            "{} is not named {}",
            file.display(),
            tarball_name("<version>")
        )
    })?;
    let sums = file.with_file_name("SHA256SUMS");
    if !sums.is_file() {
        return Err(format!("no SHA256SUMS beside {}", file.display()));
    }
    Ok(Source {
        version,
        tarball: file.display().to_string(),
        sums: sums.display().to_string(),
        local: true,
    })
}

/// The line for `name` in a `SHA256SUMS` file.
fn expected_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, file) = l.split_once(char::is_whitespace)?;
        (file.trim_start().trim_start_matches('*') == name).then(|| hash.to_ascii_lowercase())
    })
}

pub fn update(from: Option<&Path>, check: bool) -> Result<String, String> {
    if cfg!(target_os = "macos") {
        return Err("the server updates with the Zetty app".into());
    }
    let root = data_root().map_err(|e| e.to_string())?;
    let current = current_version(&root).ok_or_else(|| {
        format!(
            "no installed server at {} (install it with install.sh)",
            root.display()
        )
    })?;
    let source = match from {
        Some(f) => from_file(f)?,
        None => latest()?,
    };
    let v = &source.version;
    if *v == current {
        return Ok(format!("already at {v}"));
    }
    if compare_versions(v, &current).is_lt() {
        return match from {
            Some(_) => Err(format!(
                "{v} is older than the installed {current}; nothing changed"
            )),
            None => Ok(format!(
                "{current} is newer than the latest release ({v}); nothing to do"
            )),
        };
    }
    if check {
        return Ok(format!("would update {current} to {v}"));
    }
    // One update at a time: another's work folder, or a version it just
    // made current, is never taken away from under it.
    let _one = lock(&root)?;
    // Read again under the lock: another update may have moved it on.
    let current = current_version(&root).unwrap_or(current);
    if *v == current {
        return Ok(format!("already at {v}"));
    }
    let work = root.join(format!("update-{}.partial", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("cannot create {}: {e}", work.display()))?;
    let result = install_version(&root, &source, &work);
    let _ = std::fs::remove_dir_all(&work);
    result?;
    let previous = current;
    flip(&root, v)?;
    prune(&root, &[v.as_str(), previous.as_str()]);
    if !crate::service::unit_path().is_ok_and(|p| p.exists()) {
        return Ok(format!(
            "updated {previous} to {v} (no service installed to restart)"
        ));
    }
    if let Err(e) = crate::service::restart() {
        return Err(format!(
            "updated {previous} to {v}, but the service did not restart ({e}); run `zettyd service restart`"
        ));
    }
    std::thread::sleep(settle());
    if crate::service::is_running() {
        return Ok(format!("updated {previous} to {v}, restarted the service"));
    }
    // The new supervisor does not stay up: back to the one that did.
    let back = flip(&root, &previous).and_then(|()| crate::service::restart());
    Err(match back {
        Ok(_) => format!(
            "{v} did not stay up after the restart; went back to {previous} (its log: zettyd.log in the server's state folder)"
        ),
        Err(e) => format!(
            "{v} did not stay up after the restart, and going back to {previous} failed: {e}"
        ),
    })
}

/// Downloads (or copies), checks and unpacks `source` into
/// `versions/<v>`, and runs its zettyd.
fn install_version(root: &Path, source: &Source, work: &Path) -> Result<(), String> {
    let v = &source.version;
    let name = tarball_name(v);
    let tarball = work.join(&name);
    let sums_file = work.join("SHA256SUMS");
    if source.local {
        std::fs::copy(&source.tarball, &tarball)
            .map_err(|e| format!("cannot read {}: {e}", source.tarball))?;
        std::fs::copy(&source.sums, &sums_file)
            .map_err(|e| format!("cannot read {}: {e}", source.sums))?;
    } else {
        fetch(&source.tarball, Some(&tarball))?;
        fetch(&source.sums, Some(&sums_file))?;
    }
    let sums = std::fs::read_to_string(&sums_file).map_err(|e| e.to_string())?;
    let want =
        expected_sum(&sums, &name).ok_or_else(|| format!("SHA256SUMS has no line for {name}"))?;
    let got = run(Command::new("sha256sum").arg(&tarball), "sha256sum")?;
    let got = String::from_utf8_lossy(&got)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if got != want {
        return Err(format!(
            "{name} does not match its checksum; nothing changed"
        ));
    }
    let unpacked = work.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
    run(
        Command::new("tar")
            .arg("-xzf")
            .arg(&tarball)
            .arg("-C")
            .arg(&unpacked)
            .args(["--no-same-owner", "--strip-components=1"]),
        "unpacking",
    )?;
    for program in PROGRAMS {
        let path = unpacked.join("bin").join(program);
        let runs = std::fs::metadata(&path).is_ok_and(|m| {
            use std::os::unix::fs::PermissionsExt;
            m.is_file() && m.permissions().mode() & 0o111 != 0
        });
        if !runs {
            return Err(format!(
                "the release has no bin/{program} to run; nothing changed"
            ));
        }
    }
    let zettyd = unpacked.join("bin/zettyd");
    let says = Command::new(&zettyd)
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if !says.starts_with(&format!("zettyd {v}")) {
        return Err(format!(
            "the new zettyd does not run (or is not {v}); nothing changed"
        ));
    }
    let versions = root.join("versions");
    std::fs::create_dir_all(&versions).map_err(|e| e.to_string())?;
    let dest = versions.join(v);
    // A copy left by an earlier attempt, never the one in use.
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&unpacked, &dest).map_err(|e| format!("cannot place {}: {e}", dest.display()))
}

/// `<root>/update.lock`, held (flock) until dropped; refused when another
/// update holds it.
fn lock(root: &Path) -> Result<std::fs::File, String> {
    use std::os::fd::AsRawFd;
    let path = root.join("update.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    // SAFETY: flock on an open descriptor; released when it closes.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("another zettyd update is running; nothing changed".into());
    }
    Ok(file)
}

/// Points `current` at `versions/<v>` in one rename.
fn flip(root: &Path, v: &str) -> Result<(), String> {
    let tmp = root.join(format!("current.{}.new", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(Path::new("versions").join(v), &tmp)
        .and_then(|()| std::fs::rename(&tmp, root.join("current")))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot switch to {v}: {e}")
        })
}

/// Keeps the versions named; others, and leftovers of an interrupted
/// update, go.
fn prune(root: &Path, keep: &[&str]) {
    for e in std::fs::read_dir(root.join("versions"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        if !keep.contains(&name.as_str()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("update-") && name.ends_with(".partial") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_bin_is_named_through_current() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("zetty");
        std::fs::create_dir_all(root.join("versions/1.0.0/bin")).unwrap();
        std::os::unix::fs::symlink("versions/1.0.0", root.join("current")).unwrap();
        assert_eq!(
            stable_bin(&root.join("versions/1.0.0/bin")),
            root.join("current/bin")
        );
        assert_eq!(stable_bin(Path::new("/opt/x/bin")), Path::new("/opt/x/bin"));
    }

    #[test]
    fn versions_compare_as_numbers() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("0.1.10", "0.1.9"), Greater);
        assert_eq!(compare_versions("1.0.0", "1.0"), Equal);
        assert_eq!(compare_versions("1.0.0-rc1", "1.0.0"), Less);
        assert_eq!(compare_versions("1.0.0-rc2", "1.0.0-rc1"), Greater);
        assert_eq!(compare_versions("2.0.0", "10.0.0"), Less);
    }

    #[test]
    fn names_and_sums() {
        let name = tarball_name("1.2.3");
        assert_eq!(version_of(&name).as_deref(), Some("1.2.3"));
        assert_eq!(version_of("zetty-server-../x-linux-amd.tar.gz"), None);
        assert!(!valid_version("../etc"));
        let sums = format!("abc  other.tar.gz\nDEF *{name}\n");
        assert_eq!(expected_sum(&sums, &name).as_deref(), Some("def"));
        assert_eq!(expected_sum(&sums, "missing"), None);
    }
}
