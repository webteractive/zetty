//! Moving a project's work to another Mac (`zetty move`): where it lands,
//! what a folder holds, what was handed away or received, and Glen's rule
//! for landing git work on a copy that already exists. Pure.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where a project at `source_root` on a Mac whose home is `source_home`
/// lands on one whose home is `target_home`: the same path relative to the
/// home folder; outside it, the same absolute path.
pub fn target_path(source_home: &Path, source_root: &Path, target_home: &Path) -> PathBuf {
    match source_root.strip_prefix(source_home) {
        Ok(rel) if !rel.as_os_str().is_empty() => target_home.join(rel),
        _ => source_root.to_path_buf(),
    }
}

/// The key a project's move records are kept under: `~/AI/x`, or the
/// absolute path outside the home folder. The same on both Macs.
pub fn home_key(home: &Path, root: &Path) -> String {
    match root.strip_prefix(home) {
        Ok(rel) if !rel.as_os_str().is_empty() => format!("~/{}", rel.display()),
        _ => root.display().to_string(),
    }
}

/// A path a peer named, inside the project folder: relative, with only
/// plain components (no `..`, `.`, root or NUL).
pub fn safe_relative(p: &str) -> Result<PathBuf, String> {
    if p.is_empty() || p.contains('\0') {
        return Err(format!("{p:?} is not a path inside the project"));
    }
    let path = Path::new(p);
    if path.is_absolute() || p.split('/').any(|c| c.is_empty() || c == "." || c == "..") {
        return Err(format!("{p:?} is not a path inside the project"));
    }
    if !path.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("{p:?} is not a path inside the project"));
    }
    Ok(path.to_path_buf())
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
}

/// One thing in a project folder, as rsync's quick check sees it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    /// Relative to the project folder, `/`-separated.
    pub path: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime_ns: i128,
    pub mode: u32,
    /// A symlink's target, as written.
    #[serde(default)]
    pub link: Option<String>,
}

impl Entry {
    /// Whether `other` is the same thing by the quick check: a folder by
    /// kind and mode (its size and time follow its contents).
    fn same(&self, other: &Entry) -> bool {
        self.kind == other.kind
            && self.mode == other.mode
            && self.link == other.link
            && (self.kind == EntryKind::Dir
                || (self.size == other.size && self.mtime_ns == other.mtime_ns))
    }
}

/// Everything in a project folder, sorted by path.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct Manifest {
    pub entries: Vec<Entry>,
}

impl Manifest {
    fn by_path(&self) -> BTreeMap<&str, &Entry> {
        self.entries.iter().map(|e| (e.path.as_str(), e)).collect()
    }
}

/// What a sync sends and what it removes on the target.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct SyncPlan {
    pub send: Vec<String>,
    /// Children before their folders.
    pub delete: Vec<String>,
}

/// A non-git folder's sync: what the target lacks or has differently by
/// the quick check is sent; what only the target has is deleted.
pub fn plan_sync(source: &Manifest, target: &Manifest) -> SyncPlan {
    let there = target.by_path();
    let here = source.by_path();
    let send = source
        .entries
        .iter()
        .filter(|e| there.get(e.path.as_str()).is_none_or(|t| !e.same(t)))
        .map(|e| e.path.clone())
        .collect();
    let mut delete: Vec<String> = target
        .entries
        .iter()
        .filter(|e| !here.contains_key(e.path.as_str()))
        .map(|e| e.path.clone())
        .collect();
    // A folder's children sort after it: reversed, they come first.
    delete.sort_by(|a, b| b.cmp(a));
    SyncPlan { send, delete }
}

/// The paths that differ between a record and the folder now (changed,
/// added or gone); empty when it still matches.
pub fn changed_since(record: &Manifest, now: &Manifest) -> Vec<String> {
    let (was, is) = (record.by_path(), now.by_path());
    let paths: BTreeSet<&str> = was.keys().chain(is.keys()).copied().collect();
    paths
        .into_iter()
        .filter(|p| match (was.get(p), is.get(p)) {
            (Some(a), Some(b)) => !a.same(b),
            _ => true,
        })
        .map(str::to_owned)
        .collect()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    HandedAway,
    Received,
}

/// A git copy's state when it was handed away or received.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct GitMark {
    pub head: String,
    pub branch: String,
    /// The commit of the working tree as it was (untracked included).
    pub worktree: String,
}

/// What a Mac kept when it handed a project away or received it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Record {
    pub key: String,
    pub direction: Direction,
    pub at: f64,
    /// The other Mac.
    pub peer: String,
    #[serde(default)]
    pub manifest: Option<Manifest>,
    #[serde(default)]
    pub git: Option<GitMark>,
}

/// A git copy already on the target.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct TargetGit {
    /// `None`: HEAD is detached.
    pub branch: Option<String>,
    pub head: Option<String>,
    pub dirty: bool,
    /// An operation that must end first: "merge", "rebase", "index.lock",
    /// "detached".
    pub busy: Option<String>,
    /// Its refs: name → commit.
    pub refs: BTreeMap<String, String>,
    /// Its root commits.
    pub roots: Vec<String>,
}

/// The repository being moved.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct SourceGit {
    pub branch: String,
    pub head: String,
    pub roots: Vec<String>,
}

/// What a target needs beside the bundle to land a git move.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub struct PackInfo {
    pub branch: String,
    pub head: String,
    /// The commit of the source's working tree.
    pub worktree: String,
    /// The commit of the source's index.
    pub index: String,
    /// The source's root commits: the same repository or not.
    pub roots: Vec<String>,
    /// The source's branches and tags (`refs/heads/x` → commit). A bundle
    /// leaves out any whose tip the target already has, so the target
    /// sets them from here. Empty from a source before 2026-12-29.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub refs: BTreeMap<String, String>,
}

/// How incoming git work lands on a copy that exists (Glen, 2026-12-28).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum GitLanding {
    /// Another branch, clean: check out the source's branch.
    CheckOut,
    /// Another branch, dirty: commit its changes there, then check out.
    CommitThenCheckOut,
    /// The same branch, dirty: stash, then apply.
    Stash,
    /// The same branch, clean: apply.
    Apply,
}

/// Glen's rule for the target's copy, or why the move must refuse before
/// changing anything. `source_has_tip` says whether a commit is the
/// source's HEAD or one of its ancestors.
pub fn git_landing(
    target: &TargetGit,
    source: &SourceGit,
    source_has_tip: impl Fn(&str) -> bool,
) -> Result<GitLanding, String> {
    if let Some(busy) = &target.busy {
        return Err(format!(
            "the copy there is in the middle of a {busy}: finish or abort it there first"
        ));
    }
    if !target.roots.iter().any(|r| source.roots.contains(r)) {
        return Err("the folder there holds a different repository".to_owned());
    }
    let branch_ref = format!("refs/heads/{}", source.branch);
    if let Some(tip) = target.refs.get(&branch_ref)
        && *tip != source.head
        && !source_has_tip(tip)
    {
        return Err(format!(
            "branch {} there has commits this Mac lacks (at {tip}): moving it would lose them",
            source.branch
        ));
    }
    let same = target.branch.as_deref() == Some(source.branch.as_str());
    Ok(match (same, target.dirty) {
        (false, false) => GitLanding::CheckOut,
        (false, true) => GitLanding::CommitThenCheckOut,
        (true, true) => GitLanding::Stash,
        (true, false) => GitLanding::Apply,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn entry(path: &str, size: u64, mtime_ns: i128) -> Entry {
        Entry {
            path: path.into(),
            kind: EntryKind::File,
            size,
            mtime_ns,
            mode: 0o644,
            link: None,
        }
    }

    fn manifest(entries: Vec<Entry>) -> Manifest {
        Manifest { entries }
    }

    #[test]
    fn maps_home_relative_paths() {
        let (me, you) = (Path::new("/Users/me"), Path::new("/Users/you"));
        assert_eq!(
            target_path(me, Path::new("/Users/me/AI/x"), you),
            Path::new("/Users/you/AI/x")
        );
        assert_eq!(
            target_path(me, Path::new("/opt/x"), you),
            Path::new("/opt/x")
        );
        assert_eq!(home_key(me, Path::new("/Users/me/AI/x")), "~/AI/x");
        assert_eq!(home_key(me, Path::new("/opt/x")), "/opt/x");
    }

    #[test]
    fn safe_relative_refuses_escapes() {
        for bad in ["../a", "a/../../b", "/etc/passwd", "", "a/./b", "a\0b"] {
            assert!(safe_relative(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            safe_relative("src/main.rs").unwrap(),
            Path::new("src/main.rs")
        );
    }

    #[test]
    fn plan_sync_sends_changed_and_deletes_missing() {
        let source = manifest(vec![entry("same", 1, 10), entry("touched", 1, 20)]);
        let mut a = entry("a", 0, 1);
        a.kind = EntryKind::Dir;
        let target = manifest(vec![
            a,
            entry("a/b", 1, 1),
            entry("same", 1, 10),
            entry("touched", 1, 21),
        ]);
        let plan = plan_sync(&source, &target);
        assert_eq!(plan.send, vec!["touched".to_owned()]);
        assert_eq!(plan.delete, vec!["a/b".to_owned(), "a".to_owned()]);
    }

    #[test]
    fn changed_since_names_edits() {
        let record = manifest(vec![entry("a", 1, 10), entry("b", 2, 10)]);
        let now = manifest(vec![entry("a", 1, 10), entry("b", 3, 10), entry("c", 1, 1)]);
        assert_eq!(
            changed_since(&record, &now),
            vec!["b".to_owned(), "c".to_owned()]
        );
        assert!(changed_since(&record, &record).is_empty());
    }

    fn target(branch: &str, dirty: bool) -> TargetGit {
        TargetGit {
            branch: Some(branch.into()),
            head: Some("aaa".into()),
            dirty,
            busy: None,
            refs: BTreeMap::new(),
            roots: vec!["root".into()],
        }
    }

    fn source() -> SourceGit {
        SourceGit {
            branch: "main".into(),
            head: "ccc".into(),
            roots: vec!["root".into()],
        }
    }

    #[test]
    fn git_landing_follows_glens_rule() {
        let any = |_: &str| true;
        assert_eq!(
            git_landing(&target("feature", false), &source(), any),
            Ok(GitLanding::CheckOut)
        );
        assert_eq!(
            git_landing(&target("feature", true), &source(), any),
            Ok(GitLanding::CommitThenCheckOut)
        );
        assert_eq!(
            git_landing(&target("main", true), &source(), any),
            Ok(GitLanding::Stash)
        );
        assert_eq!(
            git_landing(&target("main", false), &source(), any),
            Ok(GitLanding::Apply)
        );
    }

    #[test]
    fn git_landing_refuses_divergence() {
        let mut t = target("feature", false);
        t.refs.insert("refs/heads/main".into(), "bbb".into());
        let err = git_landing(&t, &source(), |_| false).unwrap_err();
        assert!(err.contains("main") && err.contains("bbb"), "{err}");
        assert!(git_landing(&t, &source(), |tip| tip == "bbb").is_ok());
    }

    #[test]
    fn git_landing_refuses_busy_or_foreign() {
        let mut t = target("main", false);
        t.busy = Some("rebase".into());
        assert!(
            git_landing(&t, &source(), |_| true)
                .unwrap_err()
                .contains("rebase")
        );
        let mut t = target("main", false);
        t.roots = vec!["other".into()];
        assert!(
            git_landing(&t, &source(), |_| true)
                .unwrap_err()
                .contains("a different repository")
        );
    }
}
