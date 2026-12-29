//! A git project's move after the first copy: the source packs its commits
//! and its uncommitted work into a bundle; the target lands it by Glen's
//! branch rule (`zetty_model::moves::git_landing`), never throwing work away.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub use zetty_model::moves::PackInfo;
use zetty_model::moves::{GitLanding, SourceGit, TargetGit, git_landing};

/// git in `root`, never asking for a password; stdout, or stderr as the error.
fn git_env(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(env.iter().copied())
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        let mut why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        if why.is_empty() {
            why = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        }
        Err(format!("git {}: {why}", args.first().unwrap_or(&"")))
    }
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    git_env(root, args, &[])
}

/// A `-z` listing as raw names: never trimmed, never decoded.
fn git_names(root: &Path, args: &[&str]) -> Result<Vec<std::ffi::OsString>, String> {
    use std::os::unix::ffi::OsStrExt;
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out
        .stdout
        .split(|b| *b == 0)
        .filter(|n| !n.is_empty())
        .map(|n| std::ffi::OsStr::from_bytes(n).to_owned())
        .collect())
}

/// What is at `rel` in `root`, by inode; `None` when nothing is there.
/// Any other failure to look is an error: a guard never skips a path.
fn inode(root: &Path, rel: &std::ffi::OsStr) -> Result<Option<(u64, u64)>, String> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(root.join(rel)) {
        Ok(m) => Ok(Some((m.dev(), m.ino()))),
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                || e.raw_os_error() == Some(libc::ENOTDIR) =>
        {
            Ok(None)
        }
        Err(e) => Err(format!(
            "could not look at {}: {e}",
            Path::new(rel).display()
        )),
    }
}

/// `rel`'s folders, nearest last: `a/b/c` → `a`, `a/b`.
fn folders_of(rel: &std::ffi::OsStr) -> Vec<std::ffi::OsString> {
    use std::os::unix::ffi::OsStrExt;
    let b = rel.as_bytes();
    b.iter()
        .enumerate()
        .filter(|(_, c)| **c == b'/')
        .map(|(i, _)| std::ffi::OsStr::from_bytes(&b[..i]).to_owned())
        .collect()
}

/// The commits Zetty makes for itself (never on a branch) carry this name,
/// so a Mac with no git identity can still pack.
const ZETTY_IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "Zetty"),
    ("GIT_AUTHOR_EMAIL", "zetty@localhost"),
    ("GIT_COMMITTER_NAME", "Zetty"),
    ("GIT_COMMITTER_EMAIL", "zetty@localhost"),
];

pub fn is_repo_root(root: &Path) -> bool {
    std::fs::symlink_metadata(root.join(".git")).is_ok()
}

fn git_dir(root: &Path) -> Result<PathBuf, String> {
    git(root, &["rev-parse", "--absolute-git-dir"]).map(PathBuf::from)
}

/// Why this repository cannot be moved from here, if it can't.
pub fn refusal(root: &Path) -> Option<String> {
    if Command::new("git").arg("--version").output().is_err() {
        return Some("git is not installed on this Mac".to_owned());
    }
    match std::fs::symlink_metadata(root.join(".git")) {
        Ok(m) if m.is_file() => {
            return Some(
                "it is a linked worktree (or a submodule's checkout): move its main repository"
                    .to_owned(),
            );
        }
        Ok(_) => {}
        Err(_) => return Some("its folder is not the top of a git repository".to_owned()),
    }
    let has_modules = root.join(".gitmodules").exists()
        || git(root, &["submodule", "status"]).is_ok_and(|s| !s.is_empty());
    if has_modules {
        return Some("it has submodules, which moves do not carry yet".to_owned());
    }
    if git(root, &["symbolic-ref", "-q", "HEAD"]).is_err() {
        return Some("its HEAD is detached: check out a branch first".to_owned());
    }
    None
}

fn roots(root: &Path, of: &str) -> Vec<String> {
    git(root, &["rev-list", "--max-parents=0", of])
        .map(|s| s.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

pub fn source_state(root: &Path) -> Result<SourceGit, String> {
    Ok(SourceGit {
        branch: git(root, &["symbolic-ref", "--short", "HEAD"])?,
        head: git(root, &["rev-parse", "--verify", "HEAD"])?,
        roots: roots(root, "HEAD"),
    })
}

pub fn target_state(root: &Path) -> Result<TargetGit, String> {
    let dir = git_dir(root)?;
    let branch = git(root, &["symbolic-ref", "-q", "--short", "HEAD"]).ok();
    let head = git(root, &["rev-parse", "-q", "--verify", "HEAD"]).ok();
    let busy = if dir.join("MERGE_HEAD").exists() {
        Some("merge")
    } else if dir.join("rebase-merge").exists() || dir.join("rebase-apply").exists() {
        Some("rebase")
    } else if dir.join("CHERRY_PICK_HEAD").exists() {
        Some("cherry-pick")
    } else if dir.join("index.lock").exists() {
        Some("index.lock")
    } else if branch.is_none() {
        Some("detached")
    } else {
        None
    };
    let dirty = !git(root, &["status", "--porcelain"])?.is_empty();
    let refs = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/tags",
        ],
    )?
    .lines()
    .filter_map(|l| l.split_once(' '))
    .map(|(r, o)| (r.to_owned(), o.to_owned()))
    .collect();
    Ok(TargetGit {
        branch,
        head,
        dirty,
        busy: busy.map(str::to_owned),
        refs,
        roots: roots(root, "--all"),
    })
}

/// Whether `tip` is a commit here that HEAD contains.
pub fn has_ancestor(root: &Path, tip: &str) -> bool {
    contains(root, tip, "HEAD")
}

fn contains(root: &Path, tip: &str, of: &str) -> bool {
    git(root, &["cat-file", "-e", &format!("{tip}^{{commit}}")]).is_ok()
        && git(root, &["merge-base", "--is-ancestor", tip, of]).is_ok()
}

/// The source's work for one move: a bundle of what the target lacks, and
/// the commits of its working tree and index.
pub struct Pack {
    pub bundle: PathBuf,
    pub worktree: String,
    pub index: String,
    pub branch: String,
    pub head: String,
    /// Its branches and tags, for `PackInfo::refs`.
    pub refs: BTreeMap<String, String>,
}

/// The branches and tags at `root`, name → commit.
fn branches_and_tags(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let list = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads/",
            "refs/tags/",
        ],
    )?;
    Ok(list
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(n, s)| (n.to_owned(), s.to_owned()))
        .collect())
}

fn temp_ref(id: &str, name: &str) -> String {
    format!("refs/zetty-move/{id}/{name}")
}

fn drop_temp_refs(root: &Path, id: &str) {
    let prefix = format!("refs/zetty-move/{id}/");
    if let Ok(list) = git(root, &["for-each-ref", "--format=%(refname)", &prefix]) {
        for r in list.lines() {
            let _ = git(root, &["update-ref", "-d", r]);
        }
    }
}

/// Packs the repository at `root` for a target holding `target_refs`:
/// W = its working tree (untracked files included, ignored ones not),
/// I = its index, both as commits on HEAD; the bundle holds every branch
/// and tag and both, less what the target already has.
pub fn pack(
    root: &Path,
    id: &str,
    target_refs: &BTreeMap<String, String>,
    scratch: &Path,
) -> Result<Pack, String> {
    let top = git(root, &["rev-parse", "--show-toplevel"])?;
    let same = std::fs::canonicalize(&top).ok() == std::fs::canonicalize(root).ok();
    if !same {
        return Err(format!(
            "{} is not the top of its repository",
            root.display()
        ));
    }
    let src = source_state(root)?;
    let index_file = scratch.join(format!("index-{id}"));
    let index_path = index_file.to_str().ok_or("the scratch path is not UTF-8")?;
    let mut temp_env: Vec<(&str, &str)> = ZETTY_IDENTITY.to_vec();
    temp_env.push(("GIT_INDEX_FILE", index_path));
    git_env(root, &["read-tree", "HEAD"], &temp_env)?;
    git_env(root, &["add", "-A"], &temp_env)?;
    let w_tree = git_env(root, &["write-tree"], &temp_env)?;
    let _ = std::fs::remove_file(&index_file);
    let worktree = git_env(
        root,
        &[
            "commit-tree",
            &w_tree,
            "-p",
            "HEAD",
            "-m",
            "zetty move: working tree",
        ],
        &ZETTY_IDENTITY,
    )?;
    let i_tree = git(root, &["write-tree"])?;
    let index = git_env(
        root,
        &[
            "commit-tree",
            &i_tree,
            "-p",
            "HEAD",
            "-m",
            "zetty move: index",
        ],
        &ZETTY_IDENTITY,
    )?;
    let (w_ref, i_ref) = (temp_ref(id, "worktree"), temp_ref(id, "index"));
    git(root, &["update-ref", &w_ref, &worktree])?;
    git(root, &["update-ref", &i_ref, &index])?;
    let bundle = scratch.join(format!("{id}.bundle"));
    let bundle_path = bundle
        .to_str()
        .ok_or("the scratch path is not UTF-8")?
        .to_owned();
    let mut args: Vec<String> = [
        "bundle",
        "create",
        "-q",
        &bundle_path,
        "--branches",
        "--tags",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    args.push(w_ref.clone());
    args.push(i_ref.clone());
    for sha in target_refs.values() {
        if git(root, &["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_ok() {
            args.push(format!("^{sha}"));
        }
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let made = git(root, &argv);
    drop_temp_refs(root, id);
    made?;
    Ok(Pack {
        bundle,
        worktree,
        index,
        branch: src.branch,
        head: src.head,
        refs: branches_and_tags(root)?,
    })
}

/// How a move landed on the target.
#[derive(Debug, Clone, PartialEq)]
pub struct Landed {
    pub landing: GitLanding,
    /// The commit that saved the target's changes, or the stash's label.
    pub saved: Option<String>,
    /// Branches and tags left as they were here (they had moved on).
    pub not_updated: Vec<String>,
}

/// "2026-12-29T09:41:00Z", for a commit message.
fn rfc3339_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// What the tree `worktree` would write over that this copy keeps
/// untracked: its ignored files and folders (`.env`, a build folder, a
/// nested repository). Matched by inode, so the disk itself says whether
/// `.ENV` is `.env` (case, Unicode); a folder holding kept files is kept
/// too where the tree has a file instead. Names are read as bytes.
fn would_overwrite_kept(root: &Path, worktree: &str) -> Result<Vec<String>, String> {
    use std::collections::{HashMap, HashSet};
    let listed = git_names(
        root,
        &[
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
    )?;
    // true: kept itself; false: a folder that holds something kept.
    let mut kept: HashMap<(u64, u64), bool> = HashMap::new();
    for p in &listed {
        let p = trim_slash(p);
        match inode(root, &p)? {
            Some(i) => {
                kept.insert(i, true);
            }
            None => {
                return Err(format!(
                    "{} is listed but not there",
                    Path::new(&p).display()
                ));
            }
        }
        for folder in folders_of(&p) {
            if let Some(i) = inode(root, &folder)? {
                kept.entry(i).or_insert(false);
            }
        }
    }
    if kept.is_empty() {
        return Ok(Vec::new());
    }
    let mut over = Vec::new();
    let mut seen: HashSet<std::ffi::OsString> = HashSet::new();
    for t in git_names(root, &["ls-tree", "-r", "-z", "--name-only", worktree])? {
        let mut hit = false;
        for folder in folders_of(&t) {
            if seen.insert(folder.clone())
                && inode(root, &folder)?.and_then(|i| kept.get(&i).copied()) == Some(true)
            {
                over.push(Path::new(&folder).display().to_string());
                hit = true;
                break;
            }
        }
        if !hit && inode(root, &t)?.is_some_and(|i| kept.contains_key(&i)) {
            over.push(Path::new(&t).display().to_string());
        }
    }
    Ok(over)
}

/// The last check before the tree is written in, the copy's changes saved:
/// a path the tree adds that the index lacks must have nothing on disk
/// (whatever is there is untracked, so it would be lost), unless the disk
/// folds it onto a tracked path (`README` for `readme`).
fn nothing_in_the_way(root: &Path, worktree: &str) -> Result<(), String> {
    use std::collections::HashSet;
    let tracked: HashSet<std::ffi::OsString> =
        git_names(root, &["ls-files", "-z"])?.into_iter().collect();
    let mut tracked_inodes: Option<HashSet<(u64, u64)>> = None;
    for t in git_names(root, &["ls-tree", "-r", "-z", "--name-only", worktree])? {
        if tracked.contains(&t) {
            continue;
        }
        let Some(i) = inode(root, &t)? else { continue };
        if tracked_inodes.is_none() {
            let mut set = HashSet::new();
            for p in &tracked {
                if let Some(i) = inode(root, p)? {
                    set.insert(i);
                }
            }
            tracked_inodes = Some(set);
        }
        if !tracked_inodes.as_ref().is_some_and(|s| s.contains(&i)) {
            return Err(format!(
                "{} is in the way here and untracked: move it, then move again (this copy's changes are saved)",
                Path::new(&t).display()
            ));
        }
    }
    Ok(())
}

fn trim_slash(p: &std::ffi::OsStr) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStrExt;
    let mut b = p.as_bytes();
    while let [rest @ .., b'/'] = b {
        b = rest;
    }
    std::ffi::OsStr::from_bytes(b).to_owned()
}

fn is_object_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Lands a bundle in the repository at `root`, from the Mac called `mac`.
/// The bundle is fetched into private refs first (nothing anyone sees
/// changes); then Glen's rule decides, or the move refuses with nothing
/// changed; then the target's changes are saved, branches and tags it
/// lacks or that only moved forward are updated, and the source's branch,
/// working tree and index are put in place. Ignored files are never touched.
pub fn land(
    root: &Path,
    id: &str,
    mac: &str,
    bundle: &Path,
    pack: &PackInfo,
) -> Result<Landed, String> {
    land_when(root, id, mac, bundle, pack, &|| Ok(()))
}

/// `land`, with `begin` claiming the landing (`Link::begin_landing`) after
/// every check and before the first change.
pub fn land_when(
    root: &Path,
    id: &str,
    mac: &str,
    bundle: &Path,
    pack: &PackInfo,
    begin: &dyn Fn() -> Result<(), String>,
) -> Result<Landed, String> {
    let result = land_inner(root, id, mac, bundle, pack, begin);
    drop_temp_refs(root, id);
    result
}

fn land_inner(
    root: &Path,
    id: &str,
    mac: &str,
    bundle: &Path,
    pack: &PackInfo,
    begin: &dyn Fn() -> Result<(), String>,
) -> Result<Landed, String> {
    for (what, id) in [
        ("head", &pack.head),
        ("worktree", &pack.worktree),
        ("index", &pack.index),
    ] {
        if !is_object_id(id) {
            return Err(format!("the incoming {what} is not a full object id"));
        }
    }
    let branch_ref = format!("refs/heads/{}", pack.branch);
    git(root, &["check-ref-format", &branch_ref])
        .map_err(|_| format!("the incoming branch name {:?} is not valid", pack.branch))?;
    let target = target_state(root)?;
    let source = SourceGit {
        branch: pack.branch.clone(),
        head: pack.head.clone(),
        roots: pack.roots.clone(),
    };
    // Refused here, nothing has been fetched.
    git_landing(&target, &source, |_| true)?;
    let bundle_path = bundle.to_str().ok_or("the bundle path is not UTF-8")?;
    let heads = format!("+refs/heads/*:refs/zetty-move/{id}/heads/*");
    let tags = format!("+refs/tags/*:refs/zetty-move/{id}/tags/*");
    let own = format!("+refs/zetty-move/{id}/*:refs/zetty-move/{id}/*");
    git(
        root,
        &[
            "fetch",
            "-q",
            "--no-tags",
            "--end-of-options",
            bundle_path,
            &heads,
            &tags,
            &own,
        ],
    )?;
    let landing = git_landing(&target, &source, |tip| contains(root, tip, &pack.head))?;
    let over = would_overwrite_kept(root, &pack.worktree)?;
    if !over.is_empty() {
        let shown: Vec<&str> = over.iter().take(5).map(String::as_str).collect();
        return Err(format!(
            "the incoming work would write over what this copy ignores and keeps ({}{}): \
             move or delete it here first",
            shown.join(", "),
            if over.len() > 5 { ", …" } else { "" }
        ));
    }
    begin()?;
    let saved = match landing {
        GitLanding::CommitThenCheckOut => {
            git(root, &["add", "-A"])?;
            let message = format!("saved by zetty move from {mac} at {}", rfc3339_now());
            git(root, &["commit", "-q", "-m", &message])
                .map_err(|e| format!("this copy's changes could not be committed: {e}"))?;
            Some(git(root, &["rev-parse", "HEAD"])?)
        }
        GitLanding::Stash => {
            let label = format!("zetty move {id} from {mac}");
            git(root, &["stash", "push", "-q", "-u", "-m", &label])
                .map_err(|e| format!("this copy's changes could not be stashed: {e}"))?;
            Some(label)
        }
        GitLanding::CheckOut | GitLanding::Apply => None,
    };
    // The copy is clean now (its changes saved) but for what it keeps
    // untracked, which the checks above guard: git's own merge would not.
    // The base is the index as it is, before any branch moves.
    nothing_in_the_way(root, &pack.worktree)?;
    let base = git(root, &["write-tree"])?;
    git(root, &["read-tree", "-m", "-u", &base, &pack.worktree])?;
    // The refs as they are now: the save above may have moved one.
    let have_now = branches_and_tags(root)?;
    let mut incoming: BTreeMap<String, String> = BTreeMap::new();
    let fetched = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            &format!("refs/zetty-move/{id}/heads/"),
            &format!("refs/zetty-move/{id}/tags/"),
        ],
    )?;
    let prefix = format!("refs/zetty-move/{id}/");
    for line in fetched.lines() {
        if let Some((name, sha)) = line.split_once(' ')
            && let Some(rest) = name.strip_prefix(&prefix)
        {
            incoming.insert(format!("refs/{rest}"), sha.to_owned());
        }
    }
    // A bundle leaves out every ref whose tip is here already: the
    // source's own list says where they go, and its branch is at its head.
    for (name, sha) in &pack.refs {
        let wanted = name.starts_with("refs/heads/") || name.starts_with("refs/tags/");
        if wanted && is_object_id(sha) && git(root, &["check-ref-format", name]).is_ok() {
            incoming.entry(name.clone()).or_insert_with(|| sha.clone());
        }
    }
    incoming.insert(branch_ref.clone(), pack.head.clone());
    // The files have changed by now: a ref that cannot be set is reported,
    // never a failure halfway through.
    let mut not_updated = Vec::new();
    for (local, sha) in &incoming {
        let rest = local.strip_prefix("refs/").unwrap_or(local).to_owned();
        if git(root, &["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_err() {
            not_updated.push(rest);
            continue;
        }
        let set = match have_now.get(local) {
            None => git(root, &["update-ref", local, sha, ""]).is_ok(),
            Some(have) if have == sha => true,
            Some(have) if rest.starts_with("heads/") && contains(root, have, sha) => {
                git(root, &["update-ref", local, sha, have]).is_ok()
            }
            Some(_) => false,
        };
        if !set {
            not_updated.push(rest);
        }
    }
    if git(root, &["rev-parse", "-q", "--verify", &branch_ref]).ok() != Some(pack.head.clone()) {
        return Err(format!(
            "branch {} could not be set to the incoming commit here; the files have changed: \
             check out {} by hand",
            pack.branch, pack.head
        ));
    }
    git(root, &["symbolic-ref", "HEAD", &branch_ref])?;
    git(root, &["read-tree", &pack.index])?;
    Ok(Landed {
        landing,
        saved,
        not_updated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_owned()
    }

    fn identity(dir: &Path) {
        sh(dir, &["config", "user.name", "Test"]);
        sh(dir, &["config", "user.email", "test@example.com"]);
        sh(dir, &["config", "commit.gpgsign", "false"]);
    }

    /// A repository on `main` with one commit, ignoring `.env`.
    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        sh(dir, &["init", "-q", "-b", "main"]);
        identity(dir);
        std::fs::write(dir.join(".gitignore"), ".env\n").unwrap();
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        std::fs::write(dir.join("gone.txt"), "g\n").unwrap();
        sh(dir, &["add", "-A"]);
        sh(dir, &["commit", "-q", "-m", "one"]);
    }

    fn clone_of(src: &Path, dst: &Path) {
        let o = Command::new("git")
            .args(["clone", "-q"])
            .arg(src)
            .arg(dst)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(o.status.success());
        identity(dst);
    }

    fn info(p: &Pack, roots: Vec<String>) -> PackInfo {
        PackInfo {
            branch: p.branch.clone(),
            head: p.head.clone(),
            worktree: p.worktree.clone(),
            index: p.index.clone(),
            roots,
            refs: p.refs.clone(),
        }
    }

    /// Packs `src` for `dst` and lands it there.
    fn move_over(src: &Path, dst: &Path, id: &str) -> Result<Landed, String> {
        let scratch = tempfile::tempdir().unwrap();
        let refs = target_state(dst)?.refs;
        let p = pack(src, id, &refs, scratch.path())?;
        let roots = source_state(src)?.roots;
        land(dst, id, "mini", &p.bundle, &info(&p, roots))
    }

    #[test]
    fn pack_and_land_reproduce_staged_unstaged_and_untracked() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(src.join("a.txt"), "a staged\n").unwrap();
        sh(&src, &["add", "a.txt"]);
        std::fs::write(src.join("b.txt"), "b unstaged\n").unwrap();
        std::fs::write(src.join("new.txt"), "new\n").unwrap();
        std::fs::remove_file(src.join("gone.txt")).unwrap();
        let landed = move_over(&src, &dst, "m1").unwrap();
        assert_eq!(landed.landing, GitLanding::Apply);
        assert_eq!(
            sh(&dst, &["status", "--porcelain"]),
            sh(&src, &["status", "--porcelain"])
        );
        for f in ["a.txt", "b.txt", "new.txt"] {
            assert_eq!(
                std::fs::read_to_string(dst.join(f)).unwrap(),
                std::fs::read_to_string(src.join(f)).unwrap(),
                "{f}"
            );
        }
        assert!(!dst.join("gone.txt").exists());
        assert_eq!(
            std::fs::read_to_string(dst.join(".env")).unwrap(),
            "SECRET=1\n"
        );
        assert_eq!(sh(&dst, &["for-each-ref", "refs/zetty-move/"]), "");
        assert_eq!(sh(&src, &["for-each-ref", "refs/zetty-move/"]), "");
    }

    #[test]
    fn different_branch_dirty_commits_then_checks_out() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        sh(&dst, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(dst.join("a.txt"), "edited there\n").unwrap();
        let landed = move_over(&src, &dst, "m2").unwrap();
        assert_eq!(landed.landing, GitLanding::CommitThenCheckOut);
        assert!(
            sh(&dst, &["log", "-1", "--format=%s", "feature"])
                .starts_with("saved by zetty move from mini"),
        );
        assert_eq!(sh(&dst, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert_eq!(sh(&dst, &["status", "--porcelain"]), "");
    }

    #[test]
    fn same_branch_dirty_stashes() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join("b.txt"), "edited there\n").unwrap();
        std::fs::write(dst.join("there.txt"), "untracked there\n").unwrap();
        let landed = move_over(&src, &dst, "m3").unwrap();
        assert_eq!(landed.landing, GitLanding::Stash);
        assert!(sh(&dst, &["stash", "list"]).contains("zetty move m3 from mini"));
        assert!(!dst.join("there.txt").exists());
        assert_eq!(std::fs::read_to_string(dst.join("b.txt")).unwrap(), "b\n");
    }

    #[test]
    fn new_commits_and_branches_travel() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        for n in ["two", "three"] {
            std::fs::write(src.join("a.txt"), format!("{n}\n")).unwrap();
            sh(&src, &["commit", "-q", "-am", n]);
        }
        sh(&src, &["branch", "spike"]);
        move_over(&src, &dst, "m4").unwrap();
        assert_eq!(
            sh(&dst, &["rev-parse", "main"]),
            sh(&src, &["rev-parse", "main"])
        );
        assert_eq!(
            sh(&dst, &["rev-parse", "spike"]),
            sh(&src, &["rev-parse", "spike"])
        );
        assert_eq!(sh(&dst, &["log", "-1", "--format=%s"]), "three");
        // Security review 2026-12-29: the files follow the moved branch.
        assert_eq!(
            std::fs::read_to_string(dst.join("a.txt")).unwrap(),
            "three\n"
        );
        assert_eq!(sh(&dst, &["status", "--porcelain"]), "");
    }

    #[test]
    fn diverged_source_branch_refuses_before_any_change() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join("a.txt"), "only there\n").unwrap();
        sh(&dst, &["commit", "-q", "-am", "only there"]);
        std::fs::write(dst.join("b.txt"), "dirty there\n").unwrap();
        let before = (
            sh(&dst, &["log", "--format=%H"]),
            sh(&dst, &["status", "--porcelain"]),
        );
        let err = move_over(&src, &dst, "m5").unwrap_err();
        assert!(err.contains("main"), "{err}");
        assert_eq!(sh(&dst, &["stash", "list"]), "");
        assert_eq!(
            (
                sh(&dst, &["log", "--format=%H"]),
                sh(&dst, &["status", "--porcelain"])
            ),
            before
        );
        assert_eq!(sh(&dst, &["for-each-ref", "refs/zetty-move/"]), "");
    }

    #[test]
    fn target_in_progress_operation_refuses() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join("b.txt"), "dirty there\n").unwrap();
        let head = sh(&dst, &["rev-parse", "HEAD"]);
        std::fs::write(dst.join(".git/MERGE_HEAD"), format!("{head}\n")).unwrap();
        let err = move_over(&src, &dst, "m6").unwrap_err();
        assert!(err.contains("merge"), "{err}");
        assert_eq!(sh(&dst, &["stash", "list"]), "");
        assert_eq!(sh(&dst, &["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn source_refusals() {
        let t = tempfile::tempdir().unwrap();
        let main = t.path().join("main");
        repo(&main);
        assert_eq!(refusal(&main), None);
        let linked = t.path().join("linked");
        sh(&main, &["worktree", "add", "-q", linked.to_str().unwrap()]);
        assert!(refusal(&linked).unwrap().contains("worktree"));
        let sub = t.path().join("sub");
        repo(&sub);
        std::fs::write(sub.join(".gitmodules"), "").unwrap();
        assert!(refusal(&sub).unwrap().contains("submodule"));
        let detached = t.path().join("detached");
        repo(&detached);
        sh(&detached, &["checkout", "-q", "--detach"]);
        assert!(refusal(&detached).unwrap().contains("detached"));
    }

    // Security review 2026-12-29: a file the source now tracks at a path
    // this copy ignores (its own `.env`, a build folder) is never written
    // over; the move refuses before saving anything.
    #[test]
    fn a_tracked_path_over_an_ignored_one_refuses() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join(".env"), "MINE=1\n").unwrap();
        std::fs::write(dst.join("b.txt"), "dirty there\n").unwrap();
        std::fs::write(src.join(".gitignore"), "").unwrap();
        std::fs::write(src.join(".env"), "THEIRS=1\n").unwrap();
        sh(&src, &["add", "-A"]);
        sh(&src, &["commit", "-q", "-m", "track env"]);
        let err = move_over(&src, &dst, "m7").unwrap_err();
        assert!(err.contains(".env"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dst.join(".env")).unwrap(),
            "MINE=1\n"
        );
        assert_eq!(
            std::fs::read_to_string(dst.join("b.txt")).unwrap(),
            "dirty there\n"
        );
        assert_eq!(sh(&dst, &["stash", "list"]), "");
    }

    // Security review 2026-12-29: on a case-insensitive disk `.ENV` is the
    // copy's ignored `.env`; it is never written over.
    #[test]
    fn a_tracked_path_differing_only_in_case_never_writes_over_an_ignored_one() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join(".env"), "MINE=1\n").unwrap();
        std::fs::write(src.join(".ENV"), "THEIRS=1\n").unwrap();
        sh(&src, &["add", "-f", ".ENV"]);
        sh(&src, &["commit", "-q", "-m", "track ENV"]);
        let _ = move_over(&src, &dst, "m8");
        assert_eq!(
            std::fs::read_to_string(dst.join(".env")).unwrap(),
            "MINE=1\n"
        );
    }

    // Security review 2026-12-29: an ignored nested repository (listed by
    // git as `vendor/`) is not written into.
    #[test]
    fn an_ignored_nested_repository_is_never_written_into() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        std::fs::write(src.join(".gitignore"), ".env\nvendor/\n").unwrap();
        sh(&src, &["commit", "-q", "-am", "ignore vendor"]);
        clone_of(&src, &dst);
        let nested = dst.join("vendor");
        std::fs::create_dir(&nested).unwrap();
        sh(&nested, &["init", "-q"]);
        std::fs::write(nested.join("lib.txt"), "mine\n").unwrap();
        std::fs::write(src.join(".gitignore"), ".env\n").unwrap();
        std::fs::create_dir(src.join("vendor")).unwrap();
        std::fs::write(src.join("vendor/lib.txt"), "theirs\n").unwrap();
        sh(&src, &["add", "-A"]);
        sh(&src, &["commit", "-q", "-m", "vendor it"]);
        let err = move_over(&src, &dst, "m9").unwrap_err();
        assert!(err.contains("vendor"), "{err}");
        assert_eq!(
            std::fs::read_to_string(nested.join("lib.txt")).unwrap(),
            "mine\n"
        );
    }

    // Security review 2026-12-29: the commits a peer names are full object
    // ids, never a name git would resolve here.
    #[test]
    fn a_revision_that_is_not_a_full_id_refuses() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        let scratch = tempfile::tempdir().unwrap();
        let refs = target_state(&dst).unwrap().refs;
        let p = pack(&src, "m10", &refs, scratch.path()).unwrap();
        let mut i = info(&p, source_state(&src).unwrap().roots);
        i.worktree = "HEAD".into();
        let err = land(&dst, "m10", "mini", &p.bundle, &i).unwrap_err();
        assert!(err.contains("object id"), "{err}");
        let mut i = info(&p, source_state(&src).unwrap().roots);
        i.branch = "../x".into();
        assert!(land(&dst, "m10", "mini", &p.bundle, &i).is_err());
    }

    // Security review 2026-12-29: names are read as bytes, never trimmed or
    // decoded lossily, so an ignored ` lead.env` is still seen as kept.
    #[test]
    fn an_ignored_name_with_a_leading_space_is_never_written_over() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join(".git/info/exclude"), "*lead.env\n").unwrap();
        std::fs::write(dst.join(" lead.env"), "MINE=1\n").unwrap();
        std::fs::write(src.join(" lead.env"), "THEIRS=1\n").unwrap();
        sh(&src, &["add", "-A"]);
        sh(&src, &["commit", "-q", "-m", "lead"]);
        assert!(move_over(&src, &dst, "m11").is_err());
        assert_eq!(
            std::fs::read_to_string(dst.join(" lead.env")).unwrap(),
            "MINE=1\n"
        );
    }

    // Security review 2026-12-29: a move stopped before it lands changes
    // nothing here: no save, no branch, no files.
    #[test]
    fn a_stopped_landing_changes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        std::fs::write(dst.join("b.txt"), "edited there\n").unwrap();
        std::fs::write(src.join("a.txt"), "from the source\n").unwrap();
        let before = sh(&dst, &["status", "--porcelain"]);
        let scratch = tempfile::tempdir().unwrap();
        let refs = target_state(&dst).unwrap().refs;
        let p = pack(&src, "m9", &refs, scratch.path()).unwrap();
        let roots = source_state(&src).unwrap().roots;
        let err = land_when(&dst, "m9", "mini", &p.bundle, &info(&p, roots), &|| {
            Err("stopped".to_owned())
        })
        .unwrap_err();
        assert_eq!(err, "stopped");
        assert_eq!(sh(&dst, &["status", "--porcelain"]), before);
        assert_eq!(sh(&dst, &["stash", "list"]), "");
        assert_eq!(
            std::fs::read_to_string(dst.join("b.txt")).unwrap(),
            "edited there\n"
        );
    }

    // Final review 2026-12-29: a branch made at a commit the target has is
    // left out of the bundle by git; the target must still end on it.
    #[test]
    fn a_new_branch_at_a_shared_commit_lands_checked_out() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        clone_of(&src, &dst);
        sh(&src, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(src.join("a.txt"), "on feature\n").unwrap();
        move_over(&src, &dst, "m12").unwrap();
        assert_eq!(sh(&dst, &["symbolic-ref", "--short", "HEAD"]), "feature");
        assert_eq!(
            sh(&dst, &["rev-parse", "HEAD"]),
            sh(&src, &["rev-parse", "HEAD"])
        );
        assert_eq!(
            std::fs::read_to_string(dst.join("a.txt")).unwrap(),
            "on feature\n"
        );
        assert_eq!(sh(&dst, &["status", "--porcelain"]), "M a.txt");
    }

    // Final review 2026-12-29: main moved up to a commit another branch
    // there already holds; git leaves main out of the bundle.
    #[test]
    fn a_branch_fast_forwarded_to_a_tip_the_target_holds_follows() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        sh(&src, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(src.join("a.txt"), "two\n").unwrap();
        sh(&src, &["commit", "-q", "-am", "two"]);
        sh(&src, &["checkout", "-q", "main"]);
        clone_of(&src, &dst);
        sh(&dst, &["branch", "feature", "origin/feature"]);
        sh(&src, &["merge", "-q", "--ff-only", "feature"]);
        move_over(&src, &dst, "m13").unwrap();
        assert_eq!(
            sh(&dst, &["rev-parse", "main"]),
            sh(&src, &["rev-parse", "main"])
        );
        assert_eq!(sh(&dst, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert_eq!(sh(&dst, &["status", "--porcelain"]), "");
    }

    // Final review 2026-12-29: the branch this copy's changes were just
    // committed on has moved since it was read; it is left, not a failure
    // halfway through the landing.
    #[test]
    fn a_branch_the_save_moved_is_left_as_it_is() {
        let t = tempfile::tempdir().unwrap();
        let (src, dst) = (t.path().join("src"), t.path().join("dst"));
        repo(&src);
        sh(&src, &["branch", "feature"]);
        clone_of(&src, &dst);
        sh(&dst, &["checkout", "-q", "-b", "feature", "origin/feature"]);
        std::fs::write(dst.join("b.txt"), "dirty there\n").unwrap();
        sh(&src, &["checkout", "-q", "feature"]);
        std::fs::write(src.join("a.txt"), "ahead\n").unwrap();
        sh(&src, &["commit", "-q", "-am", "ahead"]);
        sh(&src, &["checkout", "-q", "main"]);
        let landed = move_over(&src, &dst, "m14").unwrap();
        assert_eq!(landed.landing, GitLanding::CommitThenCheckOut);
        assert!(landed.not_updated.contains(&"heads/feature".to_owned()));
        assert_eq!(sh(&dst, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert_eq!(
            sh(&dst, &["rev-parse", "feature"]),
            landed.saved.clone().unwrap()
        );
        assert_eq!(sh(&dst, &["status", "--porcelain"]), "");
    }
}
