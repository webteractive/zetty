//! Project clones on the server's machine: the app's `CloneRunner`. A
//! clone is a copy (copy-on-write where the disk can) of a project's
//! folder under the clones folder, on its own git branch; it can take its
//! source's latest, be merged back or pushed, and is removed only with its
//! unsaved work landed in the source (`--fetch`) or given up (`--discard`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use zetty_model::clone::{self, ClonePlan};
use zetty_model::{Edit, Id, Owner, Project};
use zetty_proto::{ErrorCode, Msg};

use crate::api::State;

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// `$ZETTY_CLONES_DIR`, else `~/.zetty/clones`: absolute, from zettyd's
/// working folder, and without `.` or `..`. A clone's path is made under
/// it and only a path strictly inside it may be deleted
/// (`is_safe_to_delete`, which refuses anything relative), so a relative
/// one made clones that could never be removed.
pub fn clones_root() -> String {
    clones_root_in(
        std::env::var("ZETTY_CLONES_DIR").ok(),
        &home(),
        std::env::current_dir().ok(),
    )
}

fn clones_root_in(var: Option<String>, home: &str, cwd: Option<PathBuf>) -> String {
    let dir = match var {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => Path::new(home).join(".zetty/clones"),
    };
    let dir = if dir.is_absolute() {
        dir
    } else {
        cwd.unwrap_or_else(|| PathBuf::from("/")).join(dir)
    };
    zetty_model::paths::normalize(&dir.to_string_lossy())
}

/// `git -C dir args…`: whether it succeeded, and what it printed. A path
/// among `args` goes after `--end-of-options`: a root from a raw edit may
/// be relative, and one named `--upload-pack=…` would run its command.
fn git(dir: &str, args: &[&str]) -> (bool, String) {
    match Command::new("git").arg("-C").arg(dir).args(args).output() {
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), text.trim().to_owned())
        }
        Err(e) => (false, format!("could not run git: {e}")),
    }
}

fn git_ok(dir: &str, args: &[&str]) -> Result<String, String> {
    match git(dir, args) {
        (true, out) => Ok(out),
        (false, out) => Err(out),
    }
}

fn is_work_tree(dir: &str) -> bool {
    git_ok(dir, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|o| o == "true")
}

fn is_dirty(dir: &str) -> bool {
    git_ok(dir, &["status", "--porcelain"]).is_ok_and(|o| !o.is_empty())
}

fn conflicts(dir: &str) -> Vec<String> {
    git_ok(dir, &["diff", "--name-only", "--diff-filter=U"])
        .map(|o| {
            o.lines()
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn first_line(s: &str, or: &str) -> String {
    s.lines()
        .next()
        .filter(|l| !l.is_empty())
        .unwrap_or(or)
        .to_owned()
}

/// `cp`, tolerating only sockets and fifos it cannot copy: a copy-on-write
/// copy first where the disk allows, then a plain one.
fn copy(source: &str, target: &str) -> Result<(), String> {
    let run = |args: &[&str]| -> Result<(), String> {
        let out = Command::new("cp")
            .args(args)
            .arg("--")
            .arg(source)
            .arg(target)
            .output()
            .map_err(|e| format!("could not run cp: {e}"))?;
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        if out.status.success() || clone::copy_errors_are_tolerable(&stderr) {
            Ok(())
        } else {
            Err(clone::summarize_copy_errors(&stderr, 12))
        }
    };
    let fast: &[&str] = if cfg!(target_os = "macos") {
        &["-Rc"]
    } else {
        &["-R", "--reflink=auto"]
    };
    if run(fast).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(target);
    run(&["-R"]).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(target);
    })
}

/// Copies the source and puts the copy on its own branch; a branch that
/// could not be made is a warning, the copy stands.
fn make(plan: &ClonePlan, root: &str) -> Result<Option<String>, Msg> {
    std::fs::create_dir_all(root)
        .map_err(|e| error(ErrorCode::Internal, format!("cannot create {root}: {e}")))?;
    if Path::new(&plan.target_path).symlink_metadata().is_ok() {
        return Err(error(
            ErrorCode::Exists,
            format!("target already exists: {}", plan.target_path),
        ));
    }
    copy(&plan.source_root, &plan.target_path).map_err(|e| error(ErrorCode::Internal, e))?;
    if Path::new(&plan.target_path).join(".git").exists()
        && let Err(e) = git_ok(&plan.target_path, &["switch", "-c", &plan.branch])
    {
        return Ok(Some(format!("the clone is not on its own branch: {e}")));
    }
    Ok(None)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, Msg> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| error(ErrorCode::Internal, e.to_string()))
}

fn find(state: &Arc<State>, project: &str) -> Result<Project, Msg> {
    let id = Id::parse(project)
        .ok_or_else(|| error(ErrorCode::BadName, format!("not a project id: {project}")))?;
    state
        .workspace
        .workspace()
        .projects
        .iter()
        .find(|p| p.id == id)
        .cloned()
        .ok_or_else(|| error(ErrorCode::NotFound, format!("no project {project}")))
}

/// `Clone`: a clone of `project` called `name` (or the next free fork-N).
pub async fn clone(state: &Arc<State>, project: &str, name: Option<String>) -> Msg {
    let mut source = match find(state, project) {
        Ok(p) => p,
        Err(e) => return e,
    };
    // A root saved before roots were normalized.
    source.root = zetty_model::paths::normalize(&source.root);
    if source.clone_source.is_some() {
        return error(
            ErrorCode::Unsupported,
            format!("{} is a clone; clone its source instead", source.name),
        );
    }
    if !clone::is_cloneable_source(&source.root, &home()) {
        return error(
            ErrorCode::Unsupported,
            format!(
                "{} is your home folder or holds it; it cannot be cloned",
                source.root
            ),
        );
    }
    let ws = state.workspace.workspace();
    let prefix = format!("{}/", source.name);
    let taken: Vec<String> = ws
        .projects
        .iter()
        .filter(|p| p.clone_source.as_deref() == Some(source.root.as_str()))
        .filter_map(|p| p.name.strip_prefix(&prefix).map(str::to_owned))
        .collect();
    let root = clones_root();
    let plan = match clone::plan(&source.name, &source.root, name.as_deref(), &taken, &root) {
        Ok(p) => p,
        Err(e @ clone::CloneError::InvalidName(_)) => {
            return error(ErrorCode::BadName, e.to_string());
        }
        Err(e) => return error(ErrorCode::Exists, e.to_string()),
    };
    let made = {
        let plan = plan.clone();
        blocking(move || make(&plan, &root)).await
    };
    let warning = match made {
        Ok(Ok(w)) => w,
        Ok(Err(e)) | Err(e) => return e,
    };
    let edit = |e| state.workspace.edit(&state.registry, &state.holder_exe, e);
    let new = edit(Edit::NewProject {
        name: plan.project_name.clone(),
        root: plan.target_path.clone(),
        preserve: source.preserve,
        clone_source: Some(source.root.clone()),
    })
    .await;
    let id = match new {
        Ok((_, applied)) => applied.project,
        Err(e) => return e,
    };
    let Some(id) = id else {
        return error(ErrorCode::Internal, "the clone's project has no id");
    };
    let tab = Edit::NewTab {
        project: id,
        cwd: plan.target_path.clone(),
        owner: Owner::Server,
        account: None,
    };
    match edit(tab).await {
        Ok((_, applied)) => Msg::Cloned {
            project: id.to_string(),
            pane: applied
                .created
                .first()
                .map(|p| p.id.to_string())
                .unwrap_or_default(),
            path: plan.target_path,
            warning,
        },
        Err(e) => e,
    }
}

/// A clone and the root of its source, or why `project` is not a clone.
fn clone_and_source(state: &Arc<State>, project: &str) -> Result<(Project, String), Msg> {
    let p = find(state, project)?;
    match p.clone_source.clone() {
        Some(source) => Ok((p, source)),
        None => Err(error(
            ErrorCode::Unsupported,
            format!("{} is not a clone", p.name),
        )),
    }
}

enum Update {
    Updated(String),
    UpToDate,
}

/// Merges the source's latest into the clone, leaving conflicts in the
/// clone to resolve.
fn update_from_source(clone_root: &str, source_root: &str) -> Result<Update, String> {
    if !is_work_tree(clone_root) || !is_work_tree(source_root) {
        return Err("clone or source is not a git repository — nothing to update".into());
    }
    if is_dirty(clone_root) {
        return Err("clone has uncommitted changes — commit them first, then update".into());
    }
    git_ok(
        clone_root,
        &["fetch", "--end-of-options", source_root, "HEAD"],
    )
    .map_err(|e| format!("fetch from source failed — nothing changed: {e}"))?;
    if git(
        clone_root,
        &["merge-base", "--is-ancestor", "FETCH_HEAD", "HEAD"],
    )
    .0
    {
        return Ok(Update::UpToDate);
    }
    match git(clone_root, &["merge", "--no-edit", "FETCH_HEAD"]) {
        (true, out) => Ok(Update::Updated(first_line(&out, "updated"))),
        (false, out) => {
            let files = conflicts(clone_root);
            if !files.is_empty() {
                return Err(format!(
                    "conflicts left in the clone to resolve: {}",
                    files.join(", ")
                ));
            }
            let _ = git(clone_root, &["merge", "--abort"]);
            Err(format!("update failed and was aborted: {out}"))
        }
    }
}

fn merge_into_source(clone_root: &str, source_root: &str) -> Result<String, String> {
    update_from_source(clone_root, source_root)?;
    if is_dirty(source_root) {
        return Err("the source has uncommitted changes — commit or stash them first".into());
    }
    git_ok(
        source_root,
        &["fetch", "--end-of-options", clone_root, "HEAD"],
    )
    .map_err(|e| format!("fetching the clone into the source failed — nothing changed: {e}"))?;
    match git(source_root, &["merge", "--no-edit", "FETCH_HEAD"]) {
        (true, out) => Ok(first_line(&out, "merged")),
        (false, out) => {
            let files = conflicts(source_root);
            let _ = git(source_root, &["merge", "--abort"]);
            Err(if files.is_empty() {
                format!("merging into the source failed and was aborted: {out}")
            } else {
                format!(
                    "merging into the source conflicted in {}; it was aborted and the source left as it was",
                    files.join(", ")
                )
            })
        }
    }
}

fn current_branch(dir: &str) -> Option<String> {
    git_ok(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .ok()
        .filter(|b| !b.is_empty() && b != "HEAD")
}

fn push(clone_root: &str, source_root: &str) -> Result<String, String> {
    update_from_source(clone_root, source_root)?;
    let branch = current_branch(clone_root)
        .ok_or("the clone has no current branch (detached HEAD?) — can't push")?;
    git_ok(clone_root, &["push", "-u", "origin", &branch])
        .map(|out| out.lines().last().unwrap_or("pushed").to_owned())
        .map_err(|e| format!("push failed: {e}"))
}

/// `UpdateClone`, `MergeClone` and `PushClone`.
pub async fn sync(state: &Arc<State>, project: &str, how: &'static str) -> Msg {
    let (p, source) = match clone_and_source(state, project) {
        Ok(x) => x,
        Err(e) => return e,
    };
    let (clone_root, name) = (p.root.clone(), p.name.clone());
    let done = blocking(move || match how {
        "update" => update_from_source(&clone_root, &source).map(|u| match u {
            Update::Updated(summary) => format!("Updated {name} from its source: {summary}"),
            Update::UpToDate => format!("{name} is already up to date with its source."),
        }),
        "merge" => merge_into_source(&clone_root, &source)
            .map(|s| format!("Merged {name} into its source: {s}")),
        _ => push(&clone_root, &source).map(|s| format!("Pushed {name}: {s}")),
    })
    .await;
    match done {
        Ok(Ok(message)) => Msg::CloneDone { message },
        Ok(Err(why)) => error(ErrorCode::Refused, why),
        Err(e) => e,
    }
}

/// Whether removing the clone would lose work: uncommitted changes, or a
/// tip the source does not have. A clone that is not a repository (no
/// `.git`, as `make` decides) has no git work to lose; one git cannot read
/// (git missing, a safe.directory refusal, a broken index) is `Err` with
/// git's words: it cannot tell, which is not nothing to lose.
fn unsaved(clone_root: &str, source_root: &str) -> Result<bool, String> {
    if Path::new(clone_root)
        .join(".git")
        .symlink_metadata()
        .is_err()
    {
        return Ok(false);
    }
    let status = git_ok(clone_root, &["status", "--porcelain"])?;
    let unfetched = git_ok(clone_root, &["rev-parse", "HEAD"])
        .ok()
        .filter(|sha| !sha.is_empty() && sha.chars().all(|c| c.is_ascii_hexdigit()))
        .is_some_and(|sha| {
            !git(
                source_root,
                &["cat-file", "-e", &format!("{sha}^{{commit}}")],
            )
            .0
        });
    Ok(!status.is_empty() || unfetched)
}

/// `RemoveClone`: refused with unsaved work unless `fetch` (land its branch
/// in the source first; a failed fetch deletes nothing) or `discard`.
pub async fn remove(state: &Arc<State>, project: &str, fetch: bool, discard: bool) -> Msg {
    let (p, source) = match clone_and_source(state, project) {
        Ok(x) => x,
        Err(e) => return e,
    };
    let root = clones_root();
    if !clone::is_safe_to_delete(&p.root, &root) {
        return error(
            ErrorCode::Refused,
            format!("refusing to delete {}: it is not inside {root}", p.root),
        );
    }
    let clone_root = p.root.clone();
    let checked = blocking(move || -> Result<(), String> {
        // A folder already deleted holds nothing to land or to lose.
        if Path::new(&clone_root)
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(());
        }
        if !fetch && !discard {
            match unsaved(&clone_root, &source) {
                Ok(false) => {}
                Ok(true) => return Err("clone has unsaved work — pass --fetch to land its branch in the original first (commit any changes before), or --discard to delete anyway".into()),
                Err(why) => return Err(format!(
                    "cannot tell whether the clone has unsaved work: git says {} — pass --discard to delete it anyway",
                    first_line(&why, "nothing")
                )),
            }
        }
        // Fetching lands commits only: deleting the folder afterwards would
        // lose the rest without a word.
        if fetch && !discard && is_dirty(&clone_root) {
            return Err("the clone has uncommitted changes, which --fetch does not land — commit them first, or pass --discard to delete them".into());
        }
        if fetch {
            let branch = current_branch(&clone_root).ok_or(
                "fetch-back failed — the clone has no current branch (detached HEAD?); nothing was deleted",
            )?;
            git_ok(
                &source,
                &["fetch", "--end-of-options", &clone_root, &format!("{branch}:{branch}")],
            )
                .map_err(|e| format!("fetch-back failed — nothing was deleted: {e}"))?;
        }
        Ok(())
    })
    .await;
    match checked {
        Ok(Ok(())) => {}
        Ok(Err(why)) => return error(ErrorCode::Refused, why),
        Err(e) => return e,
    }
    if let Err(e) = state
        .workspace
        .edit(
            &state.registry,
            &state.holder_exe,
            Edit::RemoveProject { project: p.id },
        )
        .await
    {
        return e;
    }
    let dir = PathBuf::from(&p.root);
    match blocking(move || std::fs::remove_dir_all(&dir)).await {
        Ok(Ok(())) => Msg::CloneDone {
            message: format!("Removed {} and deleted {}.", p.name, p.root),
        },
        // Deleted by hand before: what was asked for is done.
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Msg::CloneDone {
            message: format!("Removed {}; {} was already gone.", p.name, p.root),
        },
        Ok(Err(e)) => error(
            ErrorCode::Internal,
            format!("removed {} but could not delete {}: {e}", p.name, p.root),
        ),
        Err(e) => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_clones_folder_is_made_absolute() {
        let cwd = Some(PathBuf::from("/srv/work"));
        for (var, want) in [
            (Some("clones"), "/srv/work/clones"),
            (Some("./a/../clones/"), "/srv/work/clones"),
            (Some("/x/./y/../clones"), "/x/clones"),
            (None, "/Users/me/.zetty/clones"),
            (Some(""), "/Users/me/.zetty/clones"),
        ] {
            let root = clones_root_in(var.map(str::to_owned), "/Users/me", cwd.clone());
            assert_eq!(root, want, "{var:?}");
            // So a clone made under it can be removed again.
            assert!(clone::is_safe_to_delete(
                &format!("{root}/web-app-fix"),
                &root
            ));
        }
    }
}
