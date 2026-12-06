//! The MCP config part of `init --diff`: which keys `init` would add or change, found by running the install's own merge
//! functions on a copy in memory. Only key names are returned, never values.
use super::diff::{Act, Body, Item};
use super::diff_text::key_changes;
use crate::targets::claude;
use serde_json::{Value, json};
use std::path::Path;

/// Why `path` (below `root`) is refused as a symlink: only the class of its target, never a name.
pub(super) fn symlink_reason(path: &Path, root: &Path) -> Option<String> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return None;
    }
    let inside = std::fs::canonicalize(path)
        .ok()
        .zip(std::fs::canonicalize(root).ok())
        .is_some_and(|(target, base)| target.starts_with(base));
    let place = if inside { "inside" } else { "outside" };
    Some(format!(
        "a symlink to a file {place} the config folder; init --diff refuses it (plain init would write through it)"
    ))
}

pub(super) enum Host {
    Opencode,
    Claude,
}

/// The MCP config: only the names of the keys init would add or change.
pub(super) fn config_item(path: &Path, host: Host, exe: &Path, force: bool) -> Item {
    let item = |act, body| Item {
        path: path.to_path_buf(),
        act,
        body,
    };
    let refuse = |why: &str| item(Act::Refuse(why.into()), Body::Nothing);
    if let Some(why) = symlink_reason(path, path.parent().unwrap_or(path)) {
        return refuse(&why);
    }
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return refuse("cannot be read"),
    };
    let before: Value = match (&existing, &host) {
        (Some(text), _) => match serde_json::from_str(text) {
            Ok(v) => v,
            Err(_) => {
                return refuse(
                    "is not plain JSON (comments or a syntax error); init leaves it untouched",
                );
            }
        },
        (None, Host::Opencode) => json!({ "$schema": "https://opencode.ai/config.json" }),
        (None, Host::Claude) => json!({}),
    };
    let mut after = before.clone();
    let merged = match host {
        Host::Opencode => super::mcp::merge_registration(&mut after, path, exe, force),
        Host::Claude => claude::merge_servers(&mut after, path, exe, force),
    };
    if merged.is_err() {
        return refuse("has a shape init cannot merge into");
    }
    let keys = key_changes(&before, &after);
    match (&existing, before == after) {
        (_, true) => item(Act::Unchanged, Body::Nothing),
        (Some(_), false) => item(Act::Update, Body::Lines(keys)),
        (None, false) => item(Act::Create, Body::Lines(keys)),
    }
}
