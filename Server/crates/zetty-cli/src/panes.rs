//! Naming a pane the way `zetty` does: `--pane <prefix of its 8-hex short
//! id>`, `--cwd <path>`, or by default the pane the command runs in
//! (`$ZETTY_PANE`, set in every server pane).

use zetty_model::Workspace;

use crate::client::{CliError, EXIT_ERROR, EXIT_NO_SESSION};

/// A pane, found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneRef {
    /// 32 hex digits.
    pub id: String,
    /// The first 8, as `status` shows it.
    pub short: String,
    /// Its holder's session name.
    pub session: String,
    /// Its project's name.
    pub project: String,
    /// Its project's id.
    pub project_id: String,
    /// Its tab's id.
    pub tab_id: String,
    /// Whether its project is hibernated (its session is not running).
    pub hibernated: bool,
    pub cwd: String,
    /// Whether the server keeps an agent's conversation for it.
    pub agent: bool,
    /// Where it lives until it moves here, when not on this server.
    pub elsewhere: Option<zetty_model::Elsewhere>,
}

impl PaneRef {
    /// Refused, with where it lives, for a pane in zmx or the app: the
    /// server has no session of it to type into, read or attach.
    pub fn reachable(&self) -> Result<(), CliError> {
        let place = match &self.elsewhere {
            None => return Ok(()),
            Some(zetty_model::Elsewhere::Zmx { session, .. }) => {
                format!("in zmx (session {session})")
            }
            Some(zetty_model::Elsewhere::App) => "in the app".to_owned(),
        };
        Err(CliError::new(
            EXIT_ERROR,
            format!(
                "pane {} lives {place} until it next restarts or hibernates: reach it with the app's zetty",
                self.short
            ),
        ))
    }
}

/// The 8-hex short id `zetty` shows for a pane.
pub fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

fn trim_slash(path: &str) -> &str {
    match path.trim_end_matches('/') {
        "" => "/",
        p => p,
    }
}

/// The pane `pane` (a prefix of its id) or `cwd` names, else `here`
/// (`$ZETTY_PANE`). A name that fits several is an error listing them all,
/// never the first.
pub fn resolve(
    ws: &Workspace,
    pane: Option<&str>,
    cwd: Option<&str>,
    here: Option<&str>,
) -> Result<PaneRef, CliError> {
    let all: Vec<PaneRef> = ws
        .panes()
        .map(|(project, tab, p)| {
            let id = p.id.to_string();
            PaneRef {
                short: short(&id).to_owned(),
                id,
                session: p.session.clone(),
                project: project.name.clone(),
                project_id: project.id.to_string(),
                tab_id: tab.id.to_string(),
                hibernated: project.hibernated,
                cwd: p.cwd.clone(),
                agent: p.agent.is_some(),
                elsewhere: p.elsewhere.clone(),
            }
        })
        .collect();
    let (what, found): (String, Vec<&PaneRef>) = match (pane, cwd, here) {
        (Some(prefix), _, _) => {
            let prefix = prefix.trim().to_lowercase();
            if prefix.is_empty() {
                return Err(CliError::new(EXIT_ERROR, "--pane needs an id"));
            }
            let found = all.iter().filter(|p| p.id.starts_with(&prefix)).collect();
            (format!("--pane {prefix}"), found)
        }
        (None, Some(cwd), _) => {
            let found = all
                .iter()
                .filter(|p| trim_slash(&p.cwd) == trim_slash(cwd))
                .collect();
            (format!("--cwd {cwd}"), found)
        }
        (None, None, Some(here)) => {
            let found = all.iter().filter(|p| p.id == here).collect();
            ("this pane ($ZETTY_PANE)".to_owned(), found)
        }
        (None, None, None) => {
            return Err(CliError::new(
                EXIT_ERROR,
                "name a pane with --pane <id> or --cwd <path> (or run this in a Zetty pane)",
            ));
        }
    };
    match found.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(CliError::new(
            EXIT_NO_SESSION,
            format!("no pane matches {what}"),
        )),
        many => {
            let list: Vec<String> = many
                .iter()
                .map(|p| format!("{} ({}, {})", p.short, p.project, p.cwd))
                .collect();
            Err(CliError::new(
                EXIT_ERROR,
                format!("{what} matches {} panes: {}", many.len(), list.join(", ")),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workspace with two projects; pane ids are given.
    fn ws(panes: &[(&str, &str, &str)]) -> Workspace {
        let projects: Vec<serde_json::Value> = panes
            .iter()
            .map(|(project, id, cwd)| {
                serde_json::json!({"id": format!("{:0>32}", project.len()), "name": project, "root": "/r",
                    "tabs": [{"id": format!("{:f>32}", id.len()), "title": "t",
                        "root": {"pane": {"id": id, "cwd": cwd, "session": format!("p-{}", &id[..12])}}}]})
            })
            .collect();
        serde_json::from_value(serde_json::json!({"version": 1, "seq": 1, "projects": projects}))
            .unwrap()
    }

    const A: &str = "abcd1234000000000000000000000001";
    const B: &str = "abce5678000000000000000000000002";

    #[test]
    fn a_unique_prefix_names_one_pane() {
        let w = ws(&[("one", A, "/a"), ("two", B, "/b")]);
        let p = resolve(&w, Some("abcd"), None, None).unwrap();
        assert_eq!(
            (p.id.as_str(), p.short.as_str(), p.project.as_str()),
            (A, "abcd1234", "one")
        );
        assert_eq!(p.session, format!("p-{}", &A[..12]));
    }

    #[test]
    fn an_ambiguous_prefix_lists_both() {
        let w = ws(&[("one", A, "/a"), ("two", B, "/b")]);
        let e = resolve(&w, Some("abc"), None, None).err().unwrap();
        assert!(
            e.message.contains("abcd1234") && e.message.contains("abce5678"),
            "{}",
            e.message
        );
    }

    #[test]
    fn an_unknown_pane_is_no_such_pane() {
        let w = ws(&[("one", A, "/a")]);
        assert_eq!(resolve(&w, Some("ffff"), None, None).err().unwrap().code, 2);
    }

    #[test]
    fn a_cwd_names_its_single_pane() {
        let w = ws(&[("one", A, "/a"), ("two", B, "/b/")]);
        assert_eq!(resolve(&w, None, Some("/b"), None).unwrap().id, B);
        let w = ws(&[("one", A, "/same"), ("two", B, "/same")]);
        let e = resolve(&w, None, Some("/same"), None).err().unwrap();
        assert!(
            e.message.contains("abcd1234") && e.message.contains("abce5678"),
            "{}",
            e.message
        );
    }

    #[test]
    fn zetty_pane_is_the_default() {
        let w = ws(&[("one", A, "/a"), ("two", B, "/b")]);
        assert_eq!(resolve(&w, None, None, Some(B)).unwrap().id, B);
    }

    #[test]
    fn no_pane_named_says_which_flags() {
        let w = ws(&[("one", A, "/a")]);
        let e = resolve(&w, None, None, None).err().unwrap();
        assert!(
            e.message.contains("--pane") && e.message.contains("--cwd"),
            "{}",
            e.message
        );
    }
}
