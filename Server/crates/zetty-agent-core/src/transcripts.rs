//! Where an agent keeps its conversation, and reading it without loading a
//! multi-gigabyte file: Claude's `projects/<slug>/<id>.jsonl`, Codex's
//! `sessions/**/rollout-<time>-<id>.jsonl`, in the default store or an
//! account's (`AgentTranscript` and `AgentSessionLookup` in the app).

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use zetty_model::accounts::Account;
use zetty_model::agents::{AgentInfo, Harness};

/// The most entries a walk of Codex's sessions looks at.
pub const WALK_LIMIT: usize = 20_000;

/// The harness's store: the login's folder, or `~/.claude` / `~/.codex`.
pub fn store(home: &Path, harness: &Harness, config: Option<&str>) -> PathBuf {
    match config.filter(|c| !c.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => home.join(match harness {
            Harness::Codex => ".codex",
            _ => ".claude",
        }),
    }
}

/// Claude's folder name for a working directory: every character that is
/// not an ASCII letter or digit becomes `-`.
pub fn slug(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The conversation's transcript, if it can be found.
pub fn find(home: &Path, agent: &AgentInfo) -> Option<PathBuf> {
    let root = store(home, &agent.harness, agent.config.as_deref());
    match agent.harness {
        Harness::Claude => {
            let file = format!("{}.jsonl", agent.session);
            if let Some(cwd) = &agent.cwd {
                let direct = root.join("projects").join(slug(cwd)).join(&file);
                if direct.is_file() {
                    return Some(direct);
                }
            }
            claude_scan(&root, &file).ok().flatten()
        }
        Harness::Codex => codex_walk(&root, &agent.session).ok().flatten(),
        Harness::Other(_) => None,
    }
}

/// `projects/*/<file>`. Err: the store could not be read.
fn claude_scan(root: &Path, file: &str) -> io::Result<Option<PathBuf>> {
    let projects = match std::fs::read_dir(root.join("projects")) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    for entry in projects {
        let candidate = entry?.path().join(file);
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// `sessions/**/rollout-*-<id>.jsonl`, newest names first, giving up after
/// `WALK_LIMIT` entries. Err: the store could not be read.
fn codex_walk(root: &Path, session: &str) -> io::Result<Option<PathBuf>> {
    let suffix = format!("-{session}.jsonl");
    let mut seen = 0;
    let mut stack = vec![root.join("sessions")];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        let read = match std::fs::read_dir(&dir) {
            Ok(d) => d,
            Err(e) if first && e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if first => return Err(e),
            Err(_) => continue,
        };
        first = false;
        let mut entries: Vec<_> = read.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        // Popped last-pushed first: push oldest first so newest is walked first.
        let mut subdirs = Vec::new();
        for entry in entries.iter().rev() {
            seen += 1;
            if seen > WALK_LIMIT {
                return Ok(None);
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                subdirs.push(entry.path());
            } else if name.starts_with("rollout-") && name.ends_with(&suffix) {
                return Ok(Some(entry.path()));
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }
    Ok(None)
}

/// Whether any store the harness could have used still has the
/// conversation: the default one, the pane's login and every account's. A
/// store that cannot be read counts as having it: waking fresh would throw
/// a conversation away that is only out of reach.
pub fn conversation_exists(home: &Path, agent: &AgentInfo, accounts: &[Account]) -> bool {
    let mut stores = vec![
        store(home, &agent.harness, None),
        store(home, &agent.harness, agent.config.as_deref()),
    ];
    stores.extend(
        accounts
            .iter()
            .filter(|a| a.harness == agent.harness)
            .map(|a| PathBuf::from(&a.config_dir)),
    );
    stores.dedup();
    stores.iter().any(|root| {
        let found = match agent.harness {
            Harness::Claude => claude_scan(root, &format!("{}.jsonl", agent.session)),
            Harness::Codex => codex_walk(root, &agent.session),
            Harness::Other(_) => Ok(None),
        };
        !matches!(found, Ok(None))
    })
}

/// The last `limit` bytes, from the first line start in them.
pub fn read_tail(path: &Path, limit: u64) -> io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let from = len.saturating_sub(limit);
    f.seek(SeekFrom::Start(from))?;
    let mut buf = Vec::new();
    f.take(limit).read_to_end(&mut buf)?;
    let start = if from == 0 {
        0
    } else {
        buf.iter()
            .position(|&b| b == b'\n')
            .map_or(buf.len(), |i| i + 1)
    };
    Ok(String::from_utf8_lossy(&buf[start..]).into_owned())
}

/// The first `limit` bytes: a file at least that long is a conversation.
pub fn read_head(path: &Path, limit: u64) -> io::Result<String> {
    let mut buf = Vec::new();
    std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// The whole lines written after `offset`, and the offset after them: a
/// line still being written is left for the next read.
pub fn read_from(path: &Path, offset: u64) -> io::Result<(String, u64)> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    if len <= offset {
        return Ok((String::new(), offset.min(len)));
    }
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    f.take(len - offset).read_to_end(&mut buf)?;
    let whole = buf.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    buf.truncate(whole);
    Ok((
        String::from_utf8_lossy(&buf).into_owned(),
        offset + whole as u64,
    ))
}
