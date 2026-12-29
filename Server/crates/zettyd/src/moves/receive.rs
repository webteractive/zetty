//! The target's side of a move (`MoveIn` from a peer's zettyd): say what
//! it would do or why not, take the files or the bundle into staging, and
//! land them all or nothing. Nothing in the project changes before
//! `MoveLand`, and a dropped link leaves it as it was.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};
use zetty_model::moves::{
    Direction, Entry, EntryKind, GitMark, Manifest, PackInfo, Record, SourceGit, changed_since,
    git_landing, home_key, plan_sync, safe_relative,
};
use zetty_proto::Msg;

use super::files::{self, Staging};
use super::link::Link;
use super::{MoveLock, git, records};

/// How many paths one `MoveEntries` or `MoveNeed` carries.
pub const LIST_CHUNK: usize = 5000;

/// A `MoveIn`, as it arrived.
pub struct Incoming {
    pub id: String,
    pub rel_or_abs: String,
    pub mode: String,
    pub source: Value,
    /// The source asked to send its bytes deflated.
    pub deflate: bool,
}

/// Where a project named `rel_or_abs` lands here: `~/…` under this home
/// folder, else that absolute path; never the home folder or `/` itself.
pub fn landing_path(home: &Path, rel_or_abs: &str) -> Result<PathBuf, String> {
    let path = match rel_or_abs.strip_prefix("~/") {
        Some(rel) => home.join(safe_relative(rel)?),
        None => {
            let p = Path::new(rel_or_abs);
            let plain = p
                .components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
            if !p.is_absolute() || !plain {
                return Err(format!("{rel_or_abs:?} is not a place a project can land"));
            }
            p.to_path_buf()
        }
    };
    if path == home || path.parent().is_none() {
        return Err(format!("{} can't take a project", path.display()));
    }
    Ok(path)
}

/// Serves one `MoveIn` on `link` until it lands, is refused or drops.
pub fn serve(mut link: Link, state_root: &Path, home: &Path, i: Incoming) {
    if let Err(why) = receive(&mut link, state_root, home, &i) {
        link.refuse(why);
    }
}

/// What the target settled on in its probe.
enum Mode {
    Full,
    Sync { now: Manifest },
    Git,
}

fn receive(link: &mut Link, state_root: &Path, home: &Path, i: &Incoming) -> Result<(), String> {
    if !super::valid_id(&i.id) {
        return Err("not a move id".to_owned());
    }
    let path = landing_path(home, &i.rel_or_abs)?;
    let key = home_key(home, &path);
    let _lock = MoveLock::take(&key)?;
    let mac: String = i.source["mac"]
        .as_str()
        .unwrap_or("another Mac")
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let source_git: Option<SourceGit> = serde_json::from_value(i.source["git"].clone()).ok();
    let mut plan = json!({ "path": path.display().to_string(), "free": free_here(&path) });
    let mode = match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Mode::Full,
        Err(e) => return Err(format!("could not look at {}: {e}", path.display())),
        Ok(m) if !m.file_type().is_dir() => {
            return Err(format!(
                "{} is there and is not a folder: move or rename it first",
                path.display()
            ));
        }
        Ok(_) if i.mode == "git" => {
            let Some(source_git) = &source_git else {
                return Err("the move named no git state".to_owned());
            };
            if !git::is_repo_root(&path) {
                return Err(format!(
                    "a folder already at {} is not this repository: move or rename it first",
                    path.display()
                ));
            }
            let target = git::target_state(&path)?;
            let landing = git_landing(&target, source_git, |_| true)?;
            plan["landing"] = json!(format!("{landing:?}"));
            plan["git"] = serde_json::to_value(&target).map_err(|e| e.to_string())?;
            Mode::Git
        }
        Ok(_) => {
            let record = records::load(state_root, &key).and_then(|r| r.manifest);
            let Some(record) = record else {
                return Err(format!(
                    "a folder already at {} was not put there by a move: move or rename it first",
                    path.display()
                ));
            };
            let now = files::scan(&path).map_err(|e| e.to_string())?;
            let changed = changed_since(&record, &now);
            if !changed.is_empty() {
                return Err(format!(
                    // Read on the Mac the move started from.
                    "the copy there ({}) changed since it moved away ({}{}): rename or remove that copy there, and the move brings a fresh one",
                    path.display(),
                    changed
                        .iter()
                        .take(5)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "),
                    if changed.len() > 5 { ", …" } else { "" }
                ));
            }
            Mode::Sync { now }
        }
    };
    plan["mode"] = json!(match mode {
        Mode::Full => "full",
        Mode::Sync { .. } => "sync",
        Mode::Git => "git",
    });
    let deflate = i.deflate;
    if deflate {
        plan["deflate"] = json!(true);
    }
    link.send(Msg::MoveProbe { plan: plan.clone() })
        .map_err(|e| e.to_string())?;
    if deflate {
        link.deflating();
    }

    let mut source = Manifest::default();
    let mut need: BTreeSet<String> = BTreeSet::new();
    let mut by_path: BTreeMap<String, Entry> = BTreeMap::new();
    let mut delete: Vec<String> = Vec::new();
    let mut staging: Option<Staging> = None;
    let mut bundle: Option<(PathBuf, PackInfo)> = None;
    let _bundle_gone = BundleGuard(
        state_root
            .join("moves/incoming")
            .join(format!("{}.bundle", i.id)),
    );
    let (mut files_in, mut bytes_in) = (0u64, 0u64);
    loop {
        match link.recv().map_err(|e| e.to_string())? {
            Msg::MoveEntries { entries, last } if !matches!(mode, Mode::Git) => {
                let mut part: Vec<Entry> =
                    serde_json::from_value(entries).map_err(|e| e.to_string())?;
                source.entries.append(&mut part);
                if last {
                    let wanted: Vec<String> = match &mode {
                        Mode::Sync { now } => {
                            let p = plan_sync(&source, now);
                            delete = p.delete;
                            p.send
                        }
                        _ => source.entries.iter().map(|e| e.path.clone()).collect(),
                    };
                    for e in &source.entries {
                        safe_relative(&e.path)?;
                        by_path.insert(e.path.clone(), e.clone());
                    }
                    need = wanted.iter().cloned().collect();
                    let mut chunks = wanted.chunks(LIST_CHUNK).peekable();
                    if chunks.peek().is_none() {
                        link.send(Msg::MoveNeed {
                            paths: Vec::new(),
                            last: true,
                        })
                        .map_err(|e| e.to_string())?;
                    }
                    while let Some(c) = chunks.next() {
                        link.send(Msg::MoveNeed {
                            paths: c.to_vec(),
                            last: chunks.peek().is_none(),
                        })
                        .map_err(|e| e.to_string())?;
                    }
                }
            }
            Msg::MoveFile { entry } if !matches!(mode, Mode::Git) => {
                let e: Entry = serde_json::from_value(entry).map_err(|e| e.to_string())?;
                if !need.remove(&e.path) || by_path.get(&e.path) != Some(&e) {
                    return Err(format!("{} was not asked for", e.path));
                }
                if staging.is_none() {
                    staging = Some(Staging::new(&path, &i.id).map_err(|e| e.to_string())?);
                }
                let st = staging.as_mut().expect("made above");
                let size = if e.kind == EntryKind::File { e.size } else { 0 };
                st.write(&e, &mut link.bytes(size))
                    .map_err(|err| format!("{}: {err}", e.path))?;
                // Files, as the plan counted them: not folders or links.
                files_in += u64::from(e.kind == EntryKind::File);
                bytes_in += size;
            }
            Msg::MoveBundle { size, info } if matches!(mode, Mode::Git) => {
                let info: PackInfo = serde_json::from_value(info).map_err(|e| e.to_string())?;
                let dir =
                    records::private_dir(state_root, "incoming").map_err(|e| e.to_string())?;
                let at = dir.join(format!("{}.bundle", i.id));
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&at)
                    .map_err(|e| e.to_string())?;
                let got =
                    std::io::copy(&mut link.bytes(size), &mut f).map_err(|e| e.to_string())?;
                if got != size {
                    return Err("the bundle arrived short".to_owned());
                }
                bytes_in = size;
                bundle = Some((at, info));
            }
            Msg::MoveLand {
                manifest,
                root_mode,
                git: mark,
            } => {
                if !need.is_empty() {
                    return Err(format!("{} files never arrived", need.len()));
                }
                if cfg!(debug_assertions)
                    && let Some(ms) = std::env::var("ZETTY_TEST_MOVE_LAND_DELAY_MS")
                        .ok()
                        .and_then(|v| v.parse::<u64>().ok())
                {
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                // The server may have been turned off since the last read.
                if link.is_cut() {
                    return Err("the move was stopped: this Mac stopped serving".to_owned());
                }
                let mut summary =
                    json!({ "mode": plan["mode"], "bytes": bytes_in, "files": files_in });
                let record_git = match &mode {
                    Mode::Full => {
                        let st = match staging.take() {
                            Some(st) => st,
                            None => Staging::new(&path, &i.id).map_err(|e| e.to_string())?,
                        };
                        if let Err(e) = link.begin_landing() {
                            st.abandon();
                            return Err(e);
                        }
                        st.finish_full(root_mode).map_err(|e| e.to_string())?;
                        serde_json::from_value::<GitMark>(mark).ok()
                    }
                    Mode::Sync { now } => {
                        let st = match staging.take() {
                            Some(st) => st,
                            None => Staging::new(&path, &i.id).map_err(|e| e.to_string())?,
                        };
                        land_sync(&path, now, st, &delete, &|| link.begin_landing())?;
                        summary["deleted"] = json!(delete.len());
                        None
                    }
                    Mode::Git => {
                        let Some((at, info)) = &bundle else {
                            return Err("the bundle never arrived".to_owned());
                        };
                        let landed =
                            git::land_when(&path, &i.id, &mac, at, info, &|| link.begin_landing())?;
                        summary["landing"] = json!(format!("{:?}", landed.landing));
                        summary["saved"] = json!(landed.saved);
                        summary["not_updated"] = json!(landed.not_updated);
                        Some(GitMark {
                            head: info.head.clone(),
                            branch: info.branch.clone(),
                            worktree: info.worktree.clone(),
                        })
                    }
                };
                let manifest_here = if record_git.is_some() {
                    None
                } else {
                    Some(files::scan(&path).map_err(|e| e.to_string())?)
                };
                records::save(
                    state_root,
                    &Record {
                        key: key.clone(),
                        direction: Direction::Received,
                        at: super::now(),
                        peer: mac.clone(),
                        manifest: manifest_here,
                        git: record_git,
                    },
                )
                .map_err(|e| format!("the move landed but its record was not kept: {e}"))?;
                let manifest = keep_app_manifest(state_root, home, &i.id, &path, manifest)?;
                summary["briefs"] = json!(manifest["agents"].as_array().map_or(0, Vec::len));
                link.send(Msg::MoveLanded {
                    path: path.display().to_string(),
                    summary,
                })
                .map_err(|e| e.to_string())?;
                return Ok(());
            }
            other => return Err(format!("unexpected in a move: {other:?}")),
        }
    }
}

/// Lands a sync on the copy the probe checked (`now`).
/// Anything changed since (someone worked here mid-move) refuses it, the
/// copy untouched and the staging removed.
/// `begin` claims the landing (`Link::begin_landing`) just before it.
fn land_sync(
    path: &Path,
    now: &Manifest,
    st: Staging,
    delete: &[String],
    begin: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    let fresh = files::scan(path).map_err(|e| e.to_string())?;
    let changed = changed_since(now, &fresh);
    if !changed.is_empty() {
        st.abandon();
        return Err(format!(
            "the copy there ({}) changed while it was moving ({}{}): move again",
            path.display(),
            changed
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            if changed.len() > 5 { ", …" } else { "" }
        ));
    }
    if let Err(e) = begin() {
        st.abandon();
        return Err(e);
    }
    st.finish_sync(delete).map_err(|e| e.to_string())
}

/// Removes a received bundle however the move ends.
struct BundleGuard(PathBuf);

impl Drop for BundleGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Writes each agent's brief to `~/.zetty/transfers/move-<id>-<tab>-<leaf>.md`
/// and keeps the app's manifest, each agent given its `brief_path`, for
/// `GetMove`.
fn keep_app_manifest(
    state_root: &Path,
    home: &Path,
    id: &str,
    path: &Path,
    mut manifest: Value,
) -> Result<Value, String> {
    let transfers = home.join(".zetty/transfers");
    if let Some(agents) = manifest["agents"].as_array_mut() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&transfers)
            .map_err(|e| e.to_string())?;
        for a in agents.iter_mut() {
            let (Some(tab), Some(leaf)) = (a["tab"].as_u64(), a["leaf"].as_u64()) else {
                continue;
            };
            let brief = a["brief"].as_str().unwrap_or_default();
            let at = transfers.join(format!("move-{id}-{tab}-{leaf}.md"));
            crate::durable::write(&at, brief.as_bytes()).map_err(|e| e.to_string())?;
            a["brief_path"] = json!(at.display().to_string());
        }
    }
    let dir = records::private_dir(state_root, "incoming").map_err(|e| e.to_string())?;
    let kept = json!({ "path": path.display().to_string(), "manifest": manifest });
    crate::durable::write(&dir.join(format!("{id}.json")), kept.to_string().as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(manifest)
}

/// A move that landed here, for `GetMove`: its path and the app's manifest.
pub fn landed(state_root: &Path, id: &str) -> Option<(String, Value)> {
    if !super::valid_id(id) {
        return None;
    }
    let at = state_root.join("moves/incoming").join(format!("{id}.json"));
    let v: Value = serde_json::from_slice(&std::fs::read(at).ok()?).ok()?;
    Some((v["path"].as_str()?.to_owned(), v["manifest"].clone()))
}

/// Free bytes at `path`; a debug build's tests may say less.
fn free_here(path: &Path) -> u64 {
    if cfg!(debug_assertions)
        && let Some(n) = std::env::var("ZETTY_TEST_MOVE_FREE")
            .ok()
            .and_then(|v| v.parse().ok())
    {
        return n;
    }
    super::free_bytes(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_lands_under_home_or_at_its_absolute_path() {
        let home = Path::new("/Users/me");
        assert_eq!(
            landing_path(home, "~/AI/x").unwrap(),
            Path::new("/Users/me/AI/x")
        );
        assert_eq!(landing_path(home, "/opt/x").unwrap(), Path::new("/opt/x"));
        for bad in ["~/../x", "~/", "relative", "/opt/../etc", "/", "~/a/./b"] {
            assert!(landing_path(home, bad).is_err(), "{bad}");
        }
    }

    // Security review 2026-12-29: a sync lands only on the copy it checked;
    // a file changed after the probe refuses it, untouched.
    #[test]
    fn a_sync_refuses_a_copy_changed_after_its_probe() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("p");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("f.txt"), "as checked").unwrap();
        let now = files::scan(&root).unwrap();
        std::fs::write(root.join("f.txt"), "changed since the check").unwrap();
        let st = Staging::new(&root, "m1").unwrap();
        let err = land_sync(&root, &now, st, &["f.txt".to_owned()], &|| Ok(())).unwrap_err();
        assert!(err.contains("f.txt"), "{err}");
        assert_eq!(
            std::fs::read_to_string(root.join("f.txt")).unwrap(),
            "changed since the check"
        );
        assert_eq!(
            std::fs::read_dir(t.path()).unwrap().count(),
            1,
            "staging removed"
        );
    }

    // Security review 2026-12-29: a sync stopped before it lands leaves
    // the copy as it was and removes the staging.
    #[test]
    fn a_stopped_sync_changes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("p");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("f.txt"), "here").unwrap();
        let now = files::scan(&root).unwrap();
        let st = Staging::new(&root, "m1").unwrap();
        let err = land_sync(&root, &now, st, &["f.txt".to_owned()], &|| {
            Err("stopped".to_owned())
        })
        .unwrap_err();
        assert_eq!(err, "stopped");
        assert_eq!(std::fs::read_to_string(root.join("f.txt")).unwrap(), "here");
        assert_eq!(
            std::fs::read_dir(t.path()).unwrap().count(),
            1,
            "staging removed"
        );
    }
}
