//! `config` with no Zetty app attached: the settings the server keeps for
//! the agent features it runs (`hibernate-after`,
//! `zetty-hibernate-handoffs`, `preserve-sessions`). Every other key, and
//! `--project`, is the app's.

use std::collections::BTreeMap;

use serde_json::json;
use zetty_proto::Msg;

use crate::client::{self, CliError, EXIT_ERROR, request, unexpected};
use crate::output::printable;

const NO_APP: &str = "no Zetty app is attached to this server";

/// The keys kept, with the default each shows.
const KEYS: [(&str, &str); 3] = [
    ("hibernate-after", "off"),
    ("zetty-hibernate-handoffs", "true"),
    ("preserve-sessions", "true"),
];

fn refused() -> CliError {
    CliError::new(
        EXIT_ERROR,
        format!(
            "{NO_APP}: only hibernate-after, zetty-hibernate-handoffs and preserve-sessions can be set without it"
        ),
    )
}

/// The server's settings, and whether an app is attached.
pub type Kept = (BTreeMap<String, String>, bool);

/// What the server keeps; `None` from a server too old to keep any.
pub fn settings() -> Result<Option<Kept>, CliError> {
    let mut sup = client::supervisor()?;
    match request(&mut sup, Msg::GetSettings) {
        Ok(Msg::Settings { values, app, .. }) => Ok(Some((values, app))),
        _ => Ok(None),
    }
}

/// Runs `config` against the server's own settings.
pub fn run(args: &[String], values: BTreeMap<String, String>) -> Result<String, CliError> {
    let json = args.iter().any(|a| a == "--json");
    if args
        .iter()
        .any(|a| a == "--project" || a == "--all" || a == "--add")
    {
        return Err(refused());
    }
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| *a != "--json")
        .collect();
    let known = |k: &str| KEYS.iter().find(|(key, _)| *key == k).copied();
    match words.as_slice() {
        ["list"] | [] => Ok(report(&values, None, json)),
        ["get", key] => {
            let (key, _) = known(key).ok_or_else(refused)?;
            Ok(report(&values, Some(key), json))
        }
        ["set", key, value @ ..] if !value.is_empty() => {
            let (key, _) = known(key).ok_or_else(refused)?;
            let value = value.join(" ");
            set(key, &value)?;
            Ok(if json {
                format!(
                    "{}\n",
                    json!({"scope": "server", "key": key, "value": value})
                )
            } else {
                format!(
                    "{key} = {} (kept by the server until a Zetty app attaches)\n",
                    printable(&value)
                )
            })
        }
        ["unset", key] => {
            let (key, default) = known(key).ok_or_else(refused)?;
            set(key, default)?;
            Ok(if json {
                format!(
                    "{}\n",
                    json!({"scope": "server", "key": key, "value": default})
                )
            } else {
                format!("{key} is back to its default, {default}\n")
            })
        }
        _ => Err(refused()),
    }
}

fn set(key: &str, value: &str) -> Result<(), CliError> {
    let mut sup = client::supervisor()?;
    let values = BTreeMap::from([(key.to_owned(), value.to_owned())]);
    match request(&mut sup, Msg::SetSettings { values })? {
        Msg::Edited { .. } => Ok(()),
        other => Err(unexpected(&other)),
    }
}

/// Every kept key, or one: aligned rows for people, a stable shape for
/// scripts (`scope`, then `key`/`value`/`default` for one, `settings` for
/// all).
fn report(values: &BTreeMap<String, String>, only: Option<&str>, json: bool) -> String {
    let rows: Vec<(&str, String, bool)> = KEYS
        .iter()
        .filter(|(k, _)| only.is_none_or(|o| o == *k))
        .map(|(k, default)| match values.get(*k) {
            Some(v) => (*k, v.clone(), false),
            None => (*k, (*default).to_owned(), true),
        })
        .collect();
    if json {
        let entry = |(k, v, d): &(&str, String, bool)| json!({"key": k, "value": v, "default": d});
        let shape = match only {
            Some(_) => {
                let mut one = entry(&rows[0]);
                one["scope"] = json!("server");
                one
            }
            None => {
                json!({"scope": "server", "settings": rows.iter().map(entry).collect::<Vec<_>>()})
            }
        };
        return format!("{shape}\n");
    }
    let width = rows.iter().map(|(k, _, _)| k.len()).max().unwrap_or(0) + 2;
    let mut out = String::from("Server settings (no Zetty app attached)\n");
    for (k, v, default) in &rows {
        out.push_str(&format!(
            "  {k:<width$}{}{}\n",
            printable(v),
            if *default { "  (default)" } else { "" }
        ));
    }
    out.push_str(&match only {
        Some(k) => format!("\nFor agents and scripts: zetty config get --json {k}\n"),
        None => "\nFor agents and scripts: zetty config list --json\n".to_owned(),
    });
    out
}
