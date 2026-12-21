//! What state is an installed `model-policy.json` in compared with this release's, and the merge that brings it up to
//! date. The policy is a security control, so the merge only ever moves toward what the user already has: a key the
//! guard does not read is added; an entry of `allow` / `agentDefaults` / `reviewBy` the user lacks (new, or deleted on
//! purpose: the two cannot be told apart) and an item of `denyPatterns` / `blocked` / `readOnlyAgents` the user lacks are
//! only LISTED, and added only when the user asks with an explicit flag. User values and user-only entries are never
//! changed, removed or reordered. Pure on text (plus one read for `read_state`); the command that writes lives in
//! `cli::policy`.
use crate::targets::mcp_merge::parse_strict;
use serde_json::{Map, Value};
use std::path::Path;

/// The release policy, as shipped.
pub const RELEASE: &str = include_str!("../model-policy.json");
/// Objects of model entries: never added without `--accept-new-models`.
const MODEL_GROUPS: [&str; 3] = ["allow", "agentDefaults", "reviewBy"];
/// Arrays that restrict: their missing release items are never added without `--accept-new-restrictions`.
const RESTRICTION_LISTS: [&str; 3] = ["denyPatterns", "blocked", "readOnlyAgents"];
/// Another key the guard reads that is never added by itself.
const DEFAULT_KEY: &str = "default";
/// The only top-level keys the migration adds by itself: keys the guard does not read. Any other new key is listed for
/// review and added only with `--accept-new-models`.
pub const AUTO_ADDED_KEYS: [&str; 1] = ["smallDefault"];
/// A printed item is cut to this many characters.
const MAX_ITEM_CHARS: usize = 80;
const FLAGS_BASE: &str = "init --policy-migrate --yes";

/// What the user asked the merge to add besides the keys the guard does not read.
#[derive(Debug, Clone, Copy, Default)]
pub struct Accept {
    pub models: bool,
    pub restrictions: bool,
}

/// What a comparison found, as display strings (cleaned, cut, never a value except the tier or model of an entry).
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Keys the guard does not read that the user's file lacks: added by the migration itself.
    pub auto_added: Vec<String>,
    /// `allow.<model> (tier)`, `agentDefaults.<agent> (model)`, `reviewBy.<model> (date)` the user's file lacks.
    pub new_models: Vec<String>,
    /// `<list>: <item>` the release has and the user's list lacks.
    pub restrictions: Vec<String>,
    /// Where the user's value differs from the release (the user's choice, kept).
    pub conflicts: Vec<String>,
}

impl Plan {
    /// The command that applies everything this plan lists.
    pub fn hint(&self) -> String {
        let mut command = FLAGS_BASE.to_string();
        if !self.new_models.is_empty() {
            command.push_str(" --accept-new-models");
        }
        if !self.restrictions.is_empty() {
            command.push_str(" --accept-new-restrictions");
        }
        command
    }
}

#[derive(Debug)]
pub enum PolicyState {
    Missing,
    /// Equal to the release in every key.
    Current,
    /// The release has keys or model entries the file lacks.
    PreRelease(Plan),
    /// The release has restrictions (deny patterns, blocked models, read-only agents) the file lacks: never a pass.
    MissingRestrictions(Plan),
    /// Nothing to add; some values differ from the release (the user's choice).
    Edited(Plan),
    Invalid,
    Unreadable,
}

/// A long item is cut first and escaped after, so a cut never lands inside an escape; control characters are made
/// visible so a printed pattern cannot drive the terminal.
fn clean(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().take(MAX_ITEM_CHARS) {
        if c.is_control() {
            out.push_str(&format!("\\x{:02x}", c as u32 & 0xff));
        } else {
            out.push(c);
        }
    }
    if text.chars().count() > MAX_ITEM_CHARS {
        out.push_str("...");
    }
    out
}

fn item_text(item: &Value) -> String {
    clean(
        &item
            .as_str()
            .map_or_else(|| item.to_string(), str::to_string),
    )
}

fn entry_text(group: &str, name: &str, value: &Value) -> String {
    let shown = value.as_str().map(clean);
    match shown {
        Some(v) => format!("{group}.{} ({v})", clean(name)),
        None => format!("{group}.{}", clean(name)),
    }
}

/// Compare one group of model entries; add the missing ones to `mine` when `accept`.
fn merge_group(
    group: &str,
    mine: &mut Map<String, Value>,
    theirs: &Map<String, Value>,
    accept: bool,
    plan: &mut Plan,
    applied: &mut bool,
) {
    for (name, value) in theirs {
        match mine.get(name) {
            None => {
                plan.new_models.push(entry_text(group, name, value));
                if accept {
                    mine.insert(name.clone(), value.clone());
                    *applied = true;
                }
            }
            Some(own) if own != value => plan.conflicts.push(format!("{group}.{}", clean(name))),
            Some(_) => {}
        }
    }
}

/// Compare one restriction list; append the release items the user lacks when `accept`.
fn merge_list(
    key: &str,
    mine: &mut Vec<Value>,
    theirs: &[Value],
    accept: bool,
    plan: &mut Plan,
    applied: &mut bool,
) {
    let missing: Vec<&Value> = theirs.iter().filter(|i| !mine.contains(i)).collect();
    for item in missing {
        plan.restrictions
            .push(format!("{key}: {}", item_text(item)));
        if accept {
            mine.push(item.clone());
            *applied = true;
        }
    }
    if mine.iter().any(|i| !theirs.contains(i)) {
        plan.conflicts.push(format!(
            "{key} (your list has entries the release does not)"
        ));
    }
}

/// Merge `release` into `user`. The user's text comes back byte for byte when nothing is applied; otherwise the result
/// is the user's keys in the user's order with the applied ones appended. Invalid JSON, a repeated key and a root that
/// is not an object are refused.
pub fn merge(user: &str, release: &str, accept: Accept) -> Result<(String, Plan), String> {
    let mut root =
        parse_strict(user).map_err(|_| "not valid JSON, or it repeats a key".to_string())?;
    let release: Value = serde_json::from_str(release).map_err(|e| e.to_string())?;
    let (Some(mine), Some(theirs)) = (root.as_object_mut(), release.as_object()) else {
        return Err("the policy is not a JSON object".to_string());
    };
    let (mut plan, mut applied) = (Plan::default(), false);
    for (key, new) in theirs {
        let key = key.as_str();
        if MODEL_GROUPS.contains(&key) {
            let Some(group) = new.as_object() else {
                continue;
            };
            match mine.get_mut(key) {
                None => {
                    let mut fresh = Map::new();
                    merge_group(
                        key,
                        &mut fresh,
                        group,
                        accept.models,
                        &mut plan,
                        &mut applied,
                    );
                    if accept.models && !fresh.is_empty() {
                        mine.insert(key.to_string(), Value::Object(fresh));
                    }
                }
                Some(Value::Object(own)) => {
                    merge_group(key, own, group, accept.models, &mut plan, &mut applied)
                }
                Some(_) => plan.conflicts.push(key.to_string()),
            }
        } else if RESTRICTION_LISTS.contains(&key) {
            let Some(items) = new.as_array() else {
                continue;
            };
            match mine.get_mut(key) {
                None => {
                    let mut fresh = Vec::new();
                    merge_list(
                        key,
                        &mut fresh,
                        items,
                        accept.restrictions,
                        &mut plan,
                        &mut applied,
                    );
                    if accept.restrictions && !fresh.is_empty() {
                        mine.insert(key.to_string(), Value::Array(fresh));
                    }
                }
                Some(Value::Array(own)) => merge_list(
                    key,
                    own,
                    items,
                    accept.restrictions,
                    &mut plan,
                    &mut applied,
                ),
                Some(_) => plan.conflicts.push(key.to_string()),
            }
        } else if key == DEFAULT_KEY {
            match mine.get(key) {
                None => plan.conflicts.push(format!("{key} (missing in yours)")),
                Some(own) if own != new => plan.conflicts.push(key.to_string()),
                Some(_) => {}
            }
        } else {
            match mine.get(key) {
                None if AUTO_ADDED_KEYS.contains(&key) => {
                    mine.insert(key.to_string(), new.clone());
                    plan.auto_added.push(clean(key));
                    applied = true;
                }
                None => {
                    plan.new_models
                        .push(format!("{} (needs review)", clean(key)));
                    if accept.models {
                        mine.insert(key.to_string(), new.clone());
                        applied = true;
                    }
                }
                Some(own) if own != new => plan.conflicts.push(clean(key)),
                Some(_) => {}
            }
        }
    }
    if !applied {
        return Ok((user.to_string(), plan));
    }
    let text = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())? + "\n";
    Ok((text, plan))
}

/// The state of the user's policy text against the release's.
pub fn classify_text(user: &str, release: &str) -> PolicyState {
    let Ok((_, plan)) = merge(user, release, Accept::default()) else {
        return PolicyState::Invalid;
    };
    if !plan.restrictions.is_empty() {
        PolicyState::MissingRestrictions(plan)
    } else if !plan.auto_added.is_empty() || !plan.new_models.is_empty() {
        PolicyState::PreRelease(plan)
    } else if plan.conflicts.is_empty() {
        PolicyState::Current
    } else {
        PolicyState::Edited(plan)
    }
}

/// `classify_text` for the file at `path` against this release.
pub fn read_state(path: &Path) -> PolicyState {
    match std::fs::read_to_string(path) {
        Ok(text) => classify_text(&text, RELEASE),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PolicyState::Missing,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => PolicyState::Invalid,
        Err(_) => PolicyState::Unreadable,
    }
}

#[cfg(test)]
#[path = "../tests/unit/policy_migrate_tests.rs"]
mod tests;
