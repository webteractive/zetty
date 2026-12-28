//! The settings zettyd keeps for the agent features it runs itself, in
//! `<state>/settings.json`: `hibernate-after`, `zetty-hibernate-handoffs`
//! and `preserve-sessions`, as the config file writes them. An attached app
//! pushes its values at attach and on every change; with no app,
//! `zetty-rs config` sets them here. Nothing else is kept: every other key
//! is the app's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use zetty_proto::{ErrorCode, Msg};

use crate::durable;

pub const HIBERNATE_AFTER: &str = "hibernate-after";
pub const HANDOFFS: &str = "zetty-hibernate-handoffs";
pub const PRESERVE: &str = "preserve-sessions";
/// The keys kept, in the order they are named.
pub const KEYS: [&str; 3] = [HIBERNATE_AFTER, HANDOFFS, PRESERVE];

/// What a refused key is told.
pub fn only_these() -> String {
    format!(
        "only {}, {} and {} are kept by the server",
        KEYS[0], KEYS[1], KEYS[2]
    )
}

pub struct Settings {
    path: PathBuf,
    values: Mutex<BTreeMap<String, String>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn error(code: ErrorCode, message: impl Into<String>) -> Msg {
    Msg::Error {
        code,
        message: message.into(),
    }
}

/// The app's `AppConfig.parseDuration`: "90" is 90 s, "60m" an hour,
/// "2h" two; "off", "false", blank or anything else unreadable is 0 (off).
pub fn parse_duration(raw: &str) -> f64 {
    let s = raw.trim().to_lowercase();
    if s.is_empty() || s == "off" || s == "false" {
        return 0.0;
    }
    let (number, unit) = match s.char_indices().last() {
        Some((i, u @ ('h' | 'm' | 's'))) => (&s[..i], u),
        _ => (s.as_str(), 's'),
    };
    match number.parse::<f64>() {
        Ok(v) if v >= 0.0 && v.is_finite() => match unit {
            'h' => v * 3600.0,
            'm' => v * 60.0,
            _ => v,
        },
        _ => 0.0,
    }
}

/// The app's `SettingCheck.parseBool`.
pub fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// Whether `raw` is a value `key` takes, as the app's Settings would.
fn valid(key: &str, raw: &str) -> bool {
    match key {
        HIBERNATE_AFTER => {
            let s = raw.trim().to_lowercase();
            s.is_empty() || s == "off" || s == "false" || s == "0" || parse_duration(&s) > 0.0
        }
        _ => parse_bool(raw).is_some(),
    }
}

impl Settings {
    /// The saved settings; none (every default) when there are none, or
    /// they cannot be read (said once on stderr).
    pub fn load(root: &Path) -> Settings {
        let path = root.join("settings.json");
        let values = match durable::read_with_fallback(&path, |b| {
            serde_json::from_slice::<BTreeMap<String, String>>(b).ok()
        }) {
            Ok(Some((v, _))) => v
                .into_iter()
                .filter(|(k, _)| KEYS.contains(&k.as_str()))
                .collect(),
            Ok(None) => BTreeMap::new(),
            Err(e) => {
                eprintln!("zettyd: settings not read, every default in force: {e}");
                BTreeMap::new()
            }
        };
        Settings {
            path,
            values: Mutex::new(values),
        }
    }

    pub fn values(&self) -> BTreeMap<String, String> {
        lock(&self.values).clone()
    }

    /// Sets `values` over the ones kept and saves them, all or nothing.
    /// Blocks on the write: call it off the async threads.
    pub fn set(&self, values: BTreeMap<String, String>) -> Result<(), Msg> {
        if let Some(k) = values.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(error(
                ErrorCode::Unsupported,
                format!("{k} is not kept here: {}", only_these()),
            ));
        }
        if let Some((k, v)) = values.iter().find(|(k, v)| !valid(k, v)) {
            return Err(error(
                ErrorCode::BadName,
                format!("{v:?} is not a value {k} takes"),
            ));
        }
        let mut kept = lock(&self.values);
        let mut next = kept.clone();
        next.extend(values);
        let bytes = serde_json::to_vec_pretty(&next).unwrap_or_default();
        durable::write(&self.path, &bytes).map_err(|e| {
            error(
                ErrorCode::Internal,
                format!("the settings could not be saved: {e}"),
            )
        })?;
        *kept = next;
        Ok(())
    }

    /// `hibernate-after`, in seconds; 0 is off (the default).
    pub fn hibernate_after(&self) -> f64 {
        lock(&self.values)
            .get(HIBERNATE_AFTER)
            .map_or(0.0, |v| parse_duration(v))
    }

    /// Whether a hibernate writes handoffs: `zetty-hibernate-handoffs`,
    /// which needs `preserve-sessions` (both on by default).
    pub fn handoffs(&self) -> bool {
        let values = lock(&self.values);
        let on = |k: &str| values.get(k).and_then(|v| parse_bool(v)).unwrap_or(true);
        on(HANDOFFS) && on(PRESERVE)
    }
}
