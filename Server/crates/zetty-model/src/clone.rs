//! Project clones, decided before anything touches the disk: the app's
//! `CloneSupport` (`Sources/ZettyCore/Clone/CloneSupport.swift`). The
//! clones folder is a parameter: `$ZETTY_CLONES_DIR`, else
//! `~/.zetty/clones`, is the server's to decide.

use std::fmt;
use std::path::{Component, Path};

/// Everything a clone needs, decided before the copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClonePlan {
    /// "fork-1"
    pub clone_name: String,
    /// "zetty/fork-1", the clone's project name.
    pub project_name: String,
    pub source_root: String,
    /// `<clones>/<slug(source name)>-<clone name>`
    pub target_path: String,
    /// The git branch the clone's work goes on: its name.
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloneError {
    InvalidName(String),
    NameTaken(String),
}

impl fmt::Display for CloneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CloneError::InvalidName(n) => write!(
                f,
                "invalid clone name \"{n}\" — use letters, digits, '.', '-', '_' (must start alphanumeric)"
            ),
            CloneError::NameTaken(n) => {
                write!(f, "clone name \"{n}\" is already in use for this project")
            }
        }
    }
}

/// Lowercased, runs of anything but ASCII letters and digits as one dash,
/// none at either end.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

/// "fork-1", "fork-2", … the first not in `existing`.
pub fn default_clone_name(existing: &[String]) -> String {
    (1..)
        .map(|n| format!("fork-{n}"))
        .find(|name| !existing.contains(name))
        .unwrap_or_default()
}

/// ASCII letters, digits, '.', '-' and '_', starting with a letter or
/// digit, at most 64.
pub fn is_valid_clone_name(name: &str) -> bool {
    name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// The clone of `source_name` (rooted at `source_root`) called `name`, or
/// the next free default, in the clones folder `root`.
pub fn plan(
    source_name: &str,
    source_root: &str,
    name: Option<&str>,
    taken: &[String],
    root: &str,
) -> Result<ClonePlan, CloneError> {
    let name = match name {
        Some(n) if !is_valid_clone_name(n) => return Err(CloneError::InvalidName(n.to_owned())),
        Some(n) if taken.iter().any(|t| t == n) => return Err(CloneError::NameTaken(n.to_owned())),
        Some(n) => n.to_owned(),
        None => default_clone_name(taken),
    };
    Ok(ClonePlan {
        project_name: format!("{source_name}/{name}"),
        source_root: source_root.to_owned(),
        target_path: Path::new(root)
            .join(format!("{}-{name}", slug(source_name)))
            .to_string_lossy()
            .into_owned(),
        branch: name.clone(),
        clone_name: name,
    })
}

fn trimmed(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => "/",
        p => p,
    }
}

/// Not `/`, not the home folder, not one of its ancestors: cloning those
/// copies the whole account.
pub fn is_cloneable_source(path: &str, home: &str) -> bool {
    let (p, h) = (crate::paths::normalize(path), crate::paths::normalize(home));
    let (p, h) = (p.as_str(), h.as_str());
    p != "/" && p != h && !h.starts_with(&format!("{p}/"))
}

/// Only paths strictly inside the clones folder `root` may be deleted: not
/// the folder itself, nothing relative, no `..`.
pub fn is_safe_to_delete(path: &str, root: &str) -> bool {
    let p = Path::new(path);
    if !p.is_absolute() || !Path::new(root).is_absolute() {
        return false;
    }
    if p.components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    let (p, root) = (trimmed(path), trimmed(root));
    p != root && p.starts_with(&format!("{root}/"))
}

/// `cp` fails on any entry it cannot copy; sockets and fifos never can and
/// are made again at run time, so a copy whose only errors are those still
/// succeeded. A failure with nothing said is never tolerable.
pub fn copy_errors_are_tolerable(stderr: &str) -> bool {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    !lines.is_empty()
        && lines.iter().all(|l| {
            l.ends_with("is a socket (not copied).") || l.ends_with("is a fifo (not copied).")
        })
}

/// At most `max` lines of a copy's errors, and how many more there were.
pub fn summarize_copy_errors(stderr: &str, max: usize) -> String {
    let lines: Vec<&str> = stderr.lines().filter(|l| !l.is_empty()).collect();
    if lines.len() <= max {
        return stderr.trim().to_owned();
    }
    format!(
        "{}\n… and {} more errors",
        lines[..max].join("\n"),
        lines.len() - max
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/Users/g/.zetty/clones";

    #[test]
    fn slugs_like_the_app() {
        assert_eq!(slug("My Cool App"), "my-cool-app");
        assert_eq!(slug("zetty"), "zetty");
        assert_eq!(slug("a__b!!c"), "a-b-c");
        assert_eq!(slug("--edgy--"), "edgy");
        assert_eq!(default_clone_name(&[]), "fork-1");
        assert_eq!(default_clone_name(&["fork-1".into()]), "fork-2");
        assert_eq!(
            default_clone_name(&["fork-1".into(), "fork-3".into()]),
            "fork-2"
        );
    }

    #[test]
    fn clone_plan_matches_the_app() {
        let p = plan("zetty", "/Users/g/AI/zetty", Some("fix-auth"), &[], ROOT).unwrap();
        assert_eq!(p.clone_name, "fix-auth");
        assert_eq!(p.project_name, "zetty/fix-auth");
        assert_eq!(p.source_root, "/Users/g/AI/zetty");
        assert_eq!(p.target_path, "/Users/g/.zetty/clones/zetty-fix-auth");
        assert_eq!(p.branch, "fix-auth");
        let p = plan("zetty", "/Users/g/AI/zetty", None, &["fork-1".into()], ROOT).unwrap();
        assert_eq!(p.clone_name, "fork-2");
        assert_eq!(p.target_path, "/Users/g/.zetty/clones/zetty-fork-2");
        for bad in ["has space", "", "-x"] {
            assert_eq!(
                plan("z", "/s", Some(bad), &[], "/h"),
                Err(CloneError::InvalidName(bad.into()))
            );
        }
        assert_eq!(
            plan("z", "/s", Some("fork-1"), &["fork-1".into()], "/h"),
            Err(CloneError::NameTaken("fork-1".into()))
        );
        assert_eq!(
            CloneError::InvalidName("a b".into()).to_string(),
            "invalid clone name \"a b\" — use letters, digits, '.', '-', '_' (must start alphanumeric)"
        );
    }

    #[test]
    fn unsafe_deletes_are_refused() {
        assert!(is_safe_to_delete("/Users/g/.zetty/clones/z-f1", ROOT));
        assert!(!is_safe_to_delete("/Users/g/.zetty/clones", ROOT));
        assert!(!is_safe_to_delete("/Users/g/.zetty/clones/", ROOT));
        assert!(!is_safe_to_delete("/Users/g/AI/zetty", ROOT));
        assert!(!is_safe_to_delete("/Users/g/.zetty/clones/../hooks", ROOT));
        assert!(!is_safe_to_delete(
            "/Users/g/.zetty/clones/z/../../hooks",
            ROOT
        ));
        assert!(!is_safe_to_delete("/Users/g/.zetty/clonesX/z", ROOT));
        assert!(!is_safe_to_delete("relative/clones/z", "relative/clones"));
    }

    #[test]
    fn home_and_its_ancestors_cannot_be_cloned() {
        let home = "/Users/regine";
        for no in [
            "/Users/regine",
            "/Users/regine/",
            "/Users",
            "/",
            "/Users/regine/.",
            "/Users/regine/work/..",
            "/Users/./regine",
        ] {
            assert!(!is_cloneable_source(no, home), "{no}");
        }
        assert!(!is_cloneable_source(
            "/Users/regine",
            "/Users/regine/work/../."
        ));
        for yes in [
            "/Users/regine/work/api",
            "/Users/regineX",
            "/Users/regine/work/./api",
        ] {
            assert!(is_cloneable_source(yes, home), "{yes}");
        }
    }

    #[test]
    fn only_socket_and_fifo_copy_noise_is_tolerable() {
        assert!(copy_errors_are_tolerable(
            "cp: /src/.cursor/projects/worker.sock is a socket (not copied).\ncp: /src/x/herd84.sock is a socket (not copied).\n"
        ));
        assert!(copy_errors_are_tolerable(
            "cp: /src/tmp/pipe is a fifo (not copied)."
        ));
        assert!(!copy_errors_are_tolerable(
            "cp: /src/a.sock is a socket (not copied).\ncp: /src/Library: unable to copy extended attributes: Operation not permitted"
        ));
        assert!(!copy_errors_are_tolerable(""));
        assert!(!copy_errors_are_tolerable("  \n \n"));
    }
}
