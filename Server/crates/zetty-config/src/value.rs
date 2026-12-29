//! What a setting is and what it accepts, as `zetty config` shows it.

use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use crate::text::{holdable, split_unit, swift_number, swift_trim};

/// A setting's value. JSON is the bare value; a whole number is written
/// without a point, as Swift's `JSONEncoder` writes it.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    String(String),
    Bool(bool),
    Number(f64),
    List(Vec<String>),
    Null,
}

/// Whole numbers JSON writes as integers: Swift's limit, 2^53.
const WHOLE_LIMIT: f64 = 9_007_199_254_740_992.0;

impl SettingValue {
    /// How a person reads it: no trailing `.0`, lists joined with ", ",
    /// nothing as "-". Past 1e15 a number is Rust's own form (P5).
    pub fn display(&self) -> String {
        match self {
            SettingValue::String(s) => s.clone(),
            SettingValue::Bool(b) => b.to_string(),
            SettingValue::Number(n) if *n == n.round() && n.abs() < 1e15 => (*n as i64).to_string(),
            SettingValue::Number(n) => n.to_string(),
            SettingValue::List(items) => items.join(", "),
            SettingValue::Null => "-".into(),
        }
    }
}

impl Serialize for SettingValue {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            SettingValue::String(v) => s.serialize_str(v),
            SettingValue::Bool(b) => s.serialize_bool(*b),
            SettingValue::Number(n) if *n == n.round() && n.abs() <= WHOLE_LIMIT => {
                s.serialize_i64(*n as i64)
            }
            SettingValue::Number(n) => s.serialize_f64(*n),
            SettingValue::List(items) => items.serialize(s),
            SettingValue::Null => s.serialize_unit(),
        }
    }
}

impl<'de> Deserialize<'de> for SettingValue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::Null => Ok(SettingValue::Null),
            serde_json::Value::Bool(b) => Ok(SettingValue::Bool(b)),
            serde_json::Value::Number(n) => n
                .as_f64()
                .map(SettingValue::Number)
                .ok_or_else(|| de::Error::custom("not a number")),
            serde_json::Value::String(s) => Ok(SettingValue::String(s)),
            serde_json::Value::Array(items) => items
                .into_iter()
                .map(|v| match v {
                    serde_json::Value::String(s) => Ok(s),
                    _ => Err(de::Error::custom("a list holds strings")),
                })
                .collect::<Result<Vec<_>, _>>()
                .map(SettingValue::List),
            serde_json::Value::Object(_) => Err(de::Error::custom("not a setting value")),
        }
    }
}

/// What a setting accepts.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingKind {
    Bool,
    Choice(Vec<String>),
    Scheme,
    Duration,
    PositiveNumber,
    Path,
    Text,
    List,
    /// A key that may appear on several lines (`bind`, `ghostty.keybind`).
    Repeatable,
}

impl SettingKind {
    pub fn name(&self) -> &'static str {
        match self {
            SettingKind::Bool => "bool",
            SettingKind::Choice(_) => "choice",
            SettingKind::Scheme => "scheme",
            SettingKind::Duration => "duration",
            SettingKind::PositiveNumber => "number",
            SettingKind::Path => "path",
            SettingKind::Text => "text",
            SettingKind::List => "list",
            SettingKind::Repeatable => "repeatable",
        }
    }

    pub fn choices(&self) -> Option<&[String]> {
        match self {
            SettingKind::Choice(c) => Some(c),
            _ => None,
        }
    }
}

/// When a change takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SettingApplies {
    #[serde(rename = "now")]
    Now,
    #[serde(rename = "new-panes")]
    NewPanes,
}

/// Why a `zetty config` change was not made: one line naming the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingRefusal(pub String);

impl SettingRefusal {
    pub fn new(message: impl Into<String>) -> SettingRefusal {
        SettingRefusal(message.into())
    }
}

impl std::fmt::Display for SettingRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SettingRefusal {}

/// `SettingKind.parseBool`: true/false, on/off, yes/no, 1/0, any case;
/// nothing else.
pub fn parse_bool(raw: &str) -> Option<bool> {
    match swift_trim(raw).to_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

/// `SettingKind.parseDuration`: `off`, `<n>`, `<n>s`, `<n>m` or `<n>h` in
/// seconds; nothing else, where the file would quietly read 0. A count the
/// file cannot hold is refused too (P2).
pub fn parse_duration(raw: &str) -> Option<f64> {
    let text = swift_trim(raw).to_lowercase();
    if text == "off" {
        return Some(0.0);
    }
    let (number, scale) = split_unit(&text);
    swift_number(number)
        .filter(|v| *v >= 0.0)
        .and_then(|v| holdable(v * scale))
}
