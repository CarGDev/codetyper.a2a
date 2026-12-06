//! The meter's settings file `<runtime-home>/usage.json`: strict reading (size cap, no repeated or unknown keys, typed,
//! validated) and an atomic, private write that keeps a backup of the file it replaces. A missing file is the defaults
//! (the meter is off). Nothing here reads anything but that one file.
use super::config::{ConfigError, UsageConfig};
use crate::targets::atomic::{backup_stamped, write_atomic};
use crate::targets::mcp_merge::parse_strict;
use crate::targets::vscode_install::blocked;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// A settings file is a few lines; a bigger one is not ours.
pub const MAX_BYTES: u64 = 64 * 1024;
const KEYS: [&str; 6] = [
    "enabled",
    "provider",
    "budget_tokens",
    "reset_day",
    "warn_at",
    "alert_at",
];
const MAX_KEY_CHARS: usize = 40;
const FILE_MODE: u32 = 0o600;

#[derive(Debug)]
pub enum StoreError {
    Symlink,
    TooLarge,
    Unreadable,
    Syntax,
    RepeatedKey,
    NotObject,
    UnknownKey(String),
    WrongType(&'static str),
    Field(ConfigError),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Symlink => write!(
                f,
                "usage.json is a symlink; it is not read or written through"
            ),
            StoreError::TooLarge => {
                write!(f, "usage.json is too large (over {} KiB)", MAX_BYTES / 1024)
            }
            StoreError::Unreadable => write!(f, "usage.json cannot be read"),
            StoreError::Syntax => write!(f, "usage.json is not valid JSON"),
            StoreError::RepeatedKey => write!(f, "usage.json repeats a key"),
            StoreError::NotObject => write!(f, "usage.json is not a JSON object"),
            StoreError::UnknownKey(key) => write!(f, "usage.json has an unknown key `{key}`"),
            StoreError::WrongType(field) => write!(f, "usage.json: {field} has the wrong type"),
            StoreError::Field(e) => write!(f, "{e}"),
        }
    }
}

/// A key shown in a message: control characters made visible, cut short.
fn shown(key: &str) -> String {
    let mut out: String = key
        .chars()
        .take(MAX_KEY_CHARS)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    if key.chars().count() > MAX_KEY_CHARS {
        out.push_str("...");
    }
    out
}

fn parse(text: &str) -> Result<UsageConfig, StoreError> {
    let value = parse_strict(text).map_err(|why| {
        if why.contains("repeats a key") {
            StoreError::RepeatedKey
        } else {
            StoreError::Syntax
        }
    })?;
    let object = value.as_object().ok_or(StoreError::NotObject)?;
    if let Some(key) = object.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(StoreError::UnknownKey(shown(key)));
    }
    let mut cfg = UsageConfig::default();
    let field = |name: &'static str| object.get(name);
    if let Some(v) = field("enabled") {
        cfg.enabled = v.as_bool().ok_or(StoreError::WrongType("enabled"))?;
    }
    if let Some(v) = field("provider") {
        cfg.provider = v
            .as_str()
            .ok_or(StoreError::WrongType("provider"))?
            .to_string();
    }
    match field("budget_tokens") {
        None | Some(Value::Null) => {}
        Some(v) => {
            cfg.budget_tokens = Some(v.as_u64().ok_or(StoreError::WrongType("budget_tokens"))?)
        }
    }
    if let Some(v) = field("reset_day") {
        let day = v.as_u64().ok_or(StoreError::WrongType("reset_day"))?;
        // an absurd number is the same mistake as 31: out of range
        cfg.reset_day = u32::try_from(day).unwrap_or(u32::MAX);
    }
    if let Some(v) = field("warn_at") {
        cfg.warn_at = v.as_f64().ok_or(StoreError::WrongType("warn_at"))?;
    }
    if let Some(v) = field("alert_at") {
        cfg.alert_at = v.as_f64().ok_or(StoreError::WrongType("alert_at"))?;
    }
    cfg.validate().map_err(StoreError::Field)?;
    Ok(cfg)
}

/// The settings at `path`; the defaults when the file is missing.
pub fn load(path: &Path) -> Result<UsageConfig, StoreError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(UsageConfig::default()),
        Err(_) => return Err(StoreError::Unreadable),
    };
    if meta.file_type().is_symlink() {
        return Err(StoreError::Symlink);
    }
    if !meta.is_file() {
        return Err(StoreError::Unreadable);
    }
    if meta.len() > MAX_BYTES {
        return Err(StoreError::TooLarge);
    }
    let text = std::fs::read_to_string(path).map_err(|_| StoreError::Unreadable)?;
    parse(&text)
}

/// The file's text for `cfg`: the keys in a fixed order.
fn render(cfg: &UsageConfig) -> String {
    let mut object = Map::new();
    object.insert("enabled".into(), json!(cfg.enabled));
    object.insert("provider".into(), json!(cfg.provider));
    if let Some(budget) = cfg.budget_tokens {
        object.insert("budget_tokens".into(), json!(budget));
    }
    object.insert("reset_day".into(), json!(cfg.reset_day));
    object.insert("warn_at".into(), json!(cfg.warn_at));
    object.insert("alert_at".into(), json!(cfg.alert_at));
    serde_json::to_string_pretty(&Value::Object(object)).unwrap_or_default() + "\n"
}

/// Write `cfg` atomically (mode 0600), after a `usage.json.bak-<UTC>` copy of a different file already there. Nothing
/// is written through a symlink; a file that already holds exactly this is left alone. Returns the backup, if any.
pub fn save(path: &Path, cfg: &UsageConfig, now: DateTime<Utc>) -> Result<Option<PathBuf>, String> {
    cfg.validate().map_err(|e| e.to_string())?;
    let parent = path.parent().ok_or("usage.json has no folder")?;
    let root = parent.parent().unwrap_or(parent);
    if let Some(why) = blocked(root, path, true) {
        return Err(format!("refused ({why})"));
    }
    crate::paths::ensure_private_dir(parent)
        .map_err(|e| format!("cannot create the runtime folder: {}", e.kind()))?;
    let text = render(cfg);
    let backup = match std::fs::read(path) {
        Ok(old) if old == text.as_bytes() => return Ok(None),
        Ok(_) => Some(backup_stamped(
            path,
            &now.format("%Y%m%dT%H%M%SZ").to_string(),
        )?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cannot read the old file: {}", e.kind())),
    };
    write_atomic(path, text.as_bytes(), FILE_MODE, &|from, to| {
        std::fs::rename(from, to)
    })?;
    Ok(backup)
}
