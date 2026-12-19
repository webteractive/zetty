//! `zetty-rs status`: the server's workspace as the app's `zetty status`
//! prints it (`ControlCLI.statusLines`).

use serde_json::Value;

use crate::output::printable;

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn b(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// The tree, one line each: projects, their tabs, and each pane's short
/// id, liveness, program, agent state, account, title, cwd and focus.
pub fn lines(status: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let mut space: Option<Option<&str>> = Some(None);
    for project in list(status, "projects") {
        let this = s(project, "space");
        if space != Some(this) {
            if let Some(name) = this {
                lines.push(format!("{name}  [space]"));
            }
            space = Some(this);
        }
        let hibernated = b(project, "hibernated");
        let glyph = if hibernated {
            "☾"
        } else if b(project, "isActive") {
            "●"
        } else {
            "○"
        };
        let name = s(project, "name").unwrap_or("");
        lines.push(format!(
            "{glyph} {name}{}",
            if hibernated { "  (hibernated)" } else { "" }
        ));
        for tab in list(project, "tabs") {
            let mark = if b(tab, "isActive") { "▸" } else { " " };
            lines.push(format!("  {mark} {}", s(tab, "title").unwrap_or("")));
            for pane in list(tab, "panes") {
                let mut fields = vec![s(pane, "id").unwrap_or("").to_owned()];
                if !b(pane, "live") {
                    fields.push("-".into());
                }
                if let Some(tool) = s(pane, "tool") {
                    fields.push(format!("[{tool}]"));
                }
                if let Some(st) = s(pane, "agentStatus") {
                    fields.push(format!("({st})"));
                }
                if let Some(account) = s(pane, "account") {
                    fields.push(format!("·{account}·"));
                }
                if let Some(place) = s(pane, "elsewhere") {
                    fields.push(format!("‹{place}›"));
                }
                if let Some(handoff) = s(pane, "handoff") {
                    fields.push(format!("‹handoff: {handoff}›"));
                }
                if let Some(title) = s(pane, "title").filter(|t| !t.is_empty()) {
                    fields.push(title.to_owned());
                }
                if let Some(cwd) = s(pane, "cwd") {
                    fields.push(format!("— {cwd}"));
                }
                if b(pane, "isFocused") {
                    fields.push("*".into());
                }
                lines.push(format!("      {}", fields.join("  ")));
            }
        }
    }
    let claimed: Vec<&str> = list(status, "projects")
        .iter()
        .filter_map(|p| s(p, "space"))
        .collect();
    for sp in list(status, "spaces") {
        if let Some(name) = s(sp, "name").filter(|n| !claimed.contains(n)) {
            lines.push(format!("{name}  [space, empty]"));
        }
    }
    lines.into_iter().map(|l| printable(&l)).collect()
}
