//! The source's side of a move (`MoveSend`, `MovePlan`): ask the target
//! what it would do, then send only what it asked for, and keep a record
//! of what was handed away once it landed.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;

use serde_json::{Value, json};
use zetty_model::moves::{Direction, EntryKind, GitMark, Manifest, Record, TargetGit, home_key};
use zetty_model::peers::LinkPath;
use zetty_proto::Msg;

use super::files;
use super::link::{CHUNK, DEFLATE, Link};
use super::receive::LIST_CHUNK;
use super::{MoveLock, git, records};

/// What a move is asked to do.
pub struct Ask<'a> {
    pub id: &'a str,
    pub root: &'a Path,
    pub home: &'a Path,
    pub state_root: &'a Path,
    /// This Mac's name on the tailnet, and the target's.
    pub me: &'a str,
    pub peer: &'a str,
    /// The app's layout and briefs, carried unread.
    pub manifest: Value,
    /// Only say what would happen (`--dry-run`).
    pub plan_only: bool,
    /// How the target is reached, if the ping told: anything but a direct
    /// link asks for the bytes compressed.
    pub link: Option<LinkPath>,
}

pub enum Done {
    Planned(Value),
    Moved { path: String, summary: Value },
}

/// Room the target needs beyond what is sent.
fn with_headroom(bytes: u64) -> u64 {
    bytes.saturating_add(bytes / 10)
}

/// Bytes of file data after which the link drops (debug builds' tests).
fn drop_after() -> Option<u64> {
    if cfg!(debug_assertions) {
        std::env::var("ZETTY_TEST_MOVE_DROP_AFTER")
            .ok()?
            .parse()
            .ok()
    } else {
        None
    }
}

/// Debug builds only: a pause after each chunk sent, so a test can act
/// mid-send.
fn chunk_delay() -> Option<std::time::Duration> {
    if cfg!(debug_assertions) {
        std::env::var("ZETTY_TEST_MOVE_CHUNK_DELAY_MS")
            .ok()?
            .parse()
            .ok()
            .map(std::time::Duration::from_millis)
    } else {
        None
    }
}

/// Why a send stopped when the app that asked for it went away.
const APP_GONE: &str = "the app that started the move went away; nothing landed";

/// `progress` posts how far the send is, and answers whether the app that
/// asked for it is still there: once it is gone, the send stops before the
/// landing, since nothing would park this copy or open the other (two-Mac
/// run, 2026-12-29).
pub fn run(
    link: &mut Link,
    ask: Ask<'_>,
    progress: &mut dyn FnMut(u64, u64, u64) -> bool,
) -> Result<Done, String> {
    if !super::valid_id(ask.id) {
        return Err("not a move id".to_owned());
    }
    let root = ask.root;
    match std::fs::symlink_metadata(root) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err(format!("{} is not a folder", root.display())),
        Err(e) => return Err(format!("could not read {}: {e}", root.display())),
    }
    if root == ask.home {
        return Err("the home folder can't be moved".to_owned());
    }
    let key = home_key(ask.home, root);
    let is_git = git::is_repo_root(root);
    if is_git && let Some(why) = git::refusal(root) {
        return Err(format!("{} can't be moved: {why}", root.display()));
    }
    let _lock = MoveLock::take(&key)?;
    let started = std::time::Instant::now();
    let ask_deflate = !ask.link.as_ref().is_some_and(|l| l.direct);
    let source_git = if is_git {
        Some(git::source_state(root)?)
    } else {
        None
    };
    link.send(Msg::MoveIn {
        id: ask.id.to_owned(),
        rel_or_abs: key.clone(),
        mode: if is_git { "git" } else { "files" }.to_owned(),
        source: json!({ "mac": ask.me, "git": source_git }),
        deflate: ask_deflate,
    })
    .map_err(|e| format!("{} did not take the move: {e}", ask.peer))?;
    let plan = match link.recv().map_err(|e| e.to_string())? {
        Msg::MoveProbe { plan } => plan,
        Msg::Error { message, .. } => return Err(message),
        other => return Err(format!("{} answered {other:?}", ask.peer)),
    };
    let mode = plan["mode"].as_str().unwrap_or_default().to_owned();
    let path = plan["path"].as_str().unwrap_or_default().to_owned();
    let free = plan["free"].as_u64().unwrap_or(0);
    // A git move only for a repository, a sync only for a plain folder: a
    // peer's answer never decides what this Mac reads.
    if matches!((mode.as_str(), is_git), ("git", false) | ("sync", true)) {
        return Err(format!(
            "{} offered a {mode} move, which does not fit this project",
            ask.peer
        ));
    }
    let room = |bytes: u64| {
        if free < with_headroom(bytes) {
            Err(format!(
                "{} has too little room at {path}: {bytes} bytes to send, {free} free",
                ask.peer
            ))
        } else {
            Ok(())
        }
    };
    let deflate = ask_deflate && plan["deflate"] == json!(true);
    if deflate {
        link.deflating();
    }
    let mut summary = json!({ "mode": mode, "link": ask.link });
    if deflate {
        summary["compress"] = json!(DEFLATE);
    }
    let mut wire = 0u64;
    let mark: Option<GitMark>;
    let mut handed: Option<Manifest> = None;
    match mode.as_str() {
        "full" | "sync" => {
            let (manifest, skipped) = files::scan_counting(root).map_err(|e| e.to_string())?;
            let mut chunks = manifest.entries.chunks(LIST_CHUNK).peekable();
            if chunks.peek().is_none() {
                link.send(Msg::MoveEntries {
                    entries: json!([]),
                    last: true,
                })
                .map_err(|e| e.to_string())?;
            }
            while let Some(c) = chunks.next() {
                link.send(Msg::MoveEntries {
                    entries: serde_json::to_value(c).map_err(|e| e.to_string())?,
                    last: chunks.peek().is_none(),
                })
                .map_err(|e| e.to_string())?;
            }
            let mut need = BTreeSet::new();
            loop {
                match link.recv().map_err(|e| e.to_string())? {
                    Msg::MoveNeed { paths, last } => {
                        need.extend(paths);
                        if last {
                            break;
                        }
                    }
                    Msg::Error { message, .. } => return Err(message),
                    other => return Err(format!("{} answered {other:?}", ask.peer)),
                }
            }
            let sending: Vec<_> = manifest
                .entries
                .iter()
                .filter(|e| need.contains(&e.path))
                .collect();
            let total: u64 = sending
                .iter()
                .filter(|e| e.kind == EntryKind::File)
                .map(|e| e.size)
                .sum();
            let file_count = sending.iter().filter(|e| e.kind == EntryKind::File).count() as u64;
            summary["skipped"] = json!(skipped);
            room(total)?;
            if ask.plan_only {
                return Ok(Done::Planned(json!({
                    "mode": mode, "path": path, "files": file_count, "bytes": total,
                    "skipped": skipped, "free": free, "link": ask.link,
                })));
            }
            let limit = drop_after();
            let delay = chunk_delay();
            let (mut sent, mut done_files) = (0u64, 0u64);
            let mut buf = vec![0u8; CHUNK];
            for e in sending {
                link.send(Msg::MoveFile {
                    entry: serde_json::to_value(e).map_err(|e| e.to_string())?,
                })
                .map_err(|e| e.to_string())?;
                if e.kind != EntryKind::File {
                    continue;
                }
                let f =
                    files::open_for_send(root, e).map_err(|err| format!("{}: {err}", e.path))?;
                let mut left = e.size;
                let mut f = f.take(e.size);
                while left > 0 {
                    let n = f
                        .read(&mut buf)
                        .map_err(|err| format!("{}: {err}", e.path))?;
                    if n == 0 {
                        return Err(format!("{} changed while it was sent", e.path));
                    }
                    wire += link.send_bytes(&buf[..n]).map_err(|e| e.to_string())? as u64;
                    left -= n as u64;
                    sent += n as u64;
                    if limit.is_some_and(|l| sent >= l) {
                        return Err("the link dropped (test)".to_owned());
                    }
                    if let Some(pause) = delay {
                        std::thread::sleep(pause);
                    }
                    if !progress(sent, total, done_files) {
                        return Err(APP_GONE.to_owned());
                    }
                }
                done_files += 1;
                if !progress(sent, total, done_files) {
                    return Err(APP_GONE.to_owned());
                }
            }
            mark = source_git.as_ref().map(|g| GitMark {
                head: g.head.clone(),
                branch: g.branch.clone(),
                worktree: String::new(),
            });
            if mark.is_none() {
                handed = Some(manifest);
            }
            link.send(Msg::MoveLand {
                manifest: ask.manifest,
                root_mode: files::root_mode(root).ok(),
                git: serde_json::to_value(&mark).map_err(|e| e.to_string())?,
            })
            .map_err(|e| e.to_string())?;
        }
        "git" => {
            let target: TargetGit =
                serde_json::from_value(plan["git"].clone()).map_err(|e| e.to_string())?;
            // Refused before anything is packed or briefed: a branch there
            // that this Mac's HEAD does not hold.
            if let Some(src) = &source_git {
                zetty_model::moves::git_landing(&target, src, |tip| git::has_ancestor(root, tip))?;
            }
            let scratch = Scratch::new(ask.state_root, ask.id)?;
            let pack = git::pack(root, ask.id, &target.refs, &scratch.0)?;
            let size = std::fs::metadata(&pack.bundle)
                .map_err(|e| e.to_string())?
                .len();
            room(size)?;
            if ask.plan_only {
                return Ok(Done::Planned(json!({
                    "mode": mode, "path": path, "bytes": size, "free": free,
                    "landing": plan["landing"], "link": ask.link,
                })));
            }
            let info = git::PackInfo {
                branch: pack.branch.clone(),
                head: pack.head.clone(),
                worktree: pack.worktree.clone(),
                index: pack.index.clone(),
                roots: source_git
                    .as_ref()
                    .map(|g| g.roots.clone())
                    .unwrap_or_default(),
                refs: pack.refs.clone(),
            };
            link.send(Msg::MoveBundle {
                size,
                info: serde_json::to_value(&info).map_err(|e| e.to_string())?,
            })
            .map_err(|e| e.to_string())?;
            let mut f = std::fs::File::open(&pack.bundle).map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; CHUNK];
            let mut sent = 0u64;
            loop {
                let n = f.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                wire += link.send_bytes(&buf[..n]).map_err(|e| e.to_string())? as u64;
                sent += n as u64;
                if !progress(sent, size, 0) {
                    return Err(APP_GONE.to_owned());
                }
            }
            if sent != size {
                return Err("the bundle changed while it was sent".to_owned());
            }
            mark = Some(GitMark {
                head: pack.head,
                branch: pack.branch,
                worktree: pack.worktree,
            });
            link.send(Msg::MoveLand {
                manifest: ask.manifest,
                root_mode: None,
                git: Value::Null,
            })
            .map_err(|e| e.to_string())?;
        }
        other => {
            return Err(format!(
                "{} offered an unknown kind of move {other:?}",
                ask.peer
            ));
        }
    }
    let (path, landed) = match link
        .recv()
        .map_err(|e| format!("no answer from {} after the files were sent: {e}", ask.peer))?
    {
        Msg::MoveLanded { path, summary } => (path, summary),
        Msg::Error { message, .. } => return Err(message),
        other => return Err(format!("{} answered {other:?}", ask.peer)),
    };
    if let Some(m) = landed.as_object() {
        for (k, v) in m {
            summary[k] = v.clone();
        }
    }
    summary["wire_bytes"] = json!(wire);
    summary["seconds"] = json!(started.elapsed().as_secs_f64());
    records::save(
        ask.state_root,
        &Record {
            key,
            direction: Direction::HandedAway,
            at: super::now(),
            peer: ask.peer.to_owned(),
            manifest: handed,
            git: mark,
        },
    )
    .map_err(|e| {
        format!(
            "the move landed on {} but this Mac's record was not kept: {e}",
            ask.peer
        )
    })?;
    Ok(Done::Moved { path, summary })
}

/// `<state>/moves/outgoing/<id>`, removed however the move ends.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(state_root: &Path, id: &str) -> Result<Scratch, String> {
        let dir = records::private_dir(state_root, "outgoing")
            .map_err(|e| e.to_string())?
            .join(id);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::process::Command;

    // Security review 2026-12-29: a target that answers `git` for a folder
    // with no repository of its own would have the source pack the parent
    // repository; the source refuses a probe that does not fit its offer.
    #[test]
    fn a_probe_that_does_not_fit_the_source_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let parent = t.path().join("parent");
        std::fs::create_dir_all(parent.join("sub")).unwrap();
        std::fs::write(parent.join("sub/f.txt"), "f").unwrap();
        let ok = Command::new("git")
            .args(["init", "-q"])
            .arg(&parent)
            .status()
            .unwrap();
        assert!(ok.success());
        let (mine, theirs) = UnixStream::pair().unwrap();
        let target = std::thread::spawn(move || {
            let mut l = Link::new(theirs).unwrap();
            assert!(matches!(l.recv().unwrap(), Msg::MoveIn { .. }));
            let git = json!({"branch": null, "head": null, "dirty": false, "busy": null,
                             "refs": {}, "roots": []});
            l.send(Msg::MoveProbe {
                plan: json!({"mode": "git", "path": "/x", "free": u64::MAX, "git": git}),
            })
            .unwrap();
            // Whatever comes next: nothing, if the source refused.
            l.recv().ok()
        });
        let mut link = Link::new(mine).unwrap();
        let state = t.path().join("state");
        let ask = Ask {
            id: "m1",
            root: &parent.join("sub"),
            home: t.path(),
            state_root: &state,
            me: "one",
            peer: "two",
            manifest: Value::Null,
            plan_only: false,
            link: None,
        };
        let err = match run(&mut link, ask, &mut |_, _, _| true) {
            Err(e) => e,
            Ok(_) => panic!("a git probe for a plain folder was followed"),
        };
        assert!(err.contains("does not fit"), "{err}");
        drop(link);
        assert_eq!(target.join().unwrap(), None);
    }
}
