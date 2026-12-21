use super::deep::DeepList;
use super::tiers::{effective_tier, recommend, tier_for};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The opencode config, plus whether it is plain JSON (a JSONC file with comments is not rewritten).
pub fn load_config(root: &Path) -> Result<(Value, bool), String> {
    let path = root.join("opencode.jsonc");
    if !path.exists() {
        return Ok((
            json!({ "$schema": "https://opencode.ai/config.json" }),
            true,
        ));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    match serde_json::from_str(&text) {
        Ok(v) => Ok((v, true)),
        Err(_) => Ok((
            crate::model_guard::read_jsonc(&path).unwrap_or(Value::Null),
            false,
        )),
    }
}

/// `agents.<name>.model` strings (v2 key `agents`, v1 key `agent`).
pub fn current_models(cfg: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for key in ["agent", "agents"] {
        if let Some(map) = cfg.get(key).and_then(Value::as_object) {
            for (name, v) in map {
                if let Some(m) = v.get("model").and_then(Value::as_str) {
                    out.insert(name.clone(), m.to_string());
                }
            }
        }
    }
    out
}

/// Set (`Some`) or remove (`None`) each agent's model, keeping everything else in its entry.
pub fn apply_models(cfg: &mut Value, changes: &BTreeMap<String, Option<String>>) {
    let key = if cfg.get("agents").is_some_and(Value::is_object)
        || !cfg.get("agent").is_some_and(Value::is_object)
    {
        "agents"
    } else {
        "agent"
    };
    let Some(obj) = cfg.as_object_mut() else {
        return;
    };
    let table = obj.entry(key).or_insert_with(|| json!({}));
    let Some(table) = table.as_object_mut() else {
        return;
    };
    for (name, model) in changes {
        match model {
            Some(m) => {
                let entry = table.entry(name.clone()).or_insert_with(|| json!({}));
                if let Some(e) = entry.as_object_mut() {
                    e.insert("model".into(), json!(m));
                }
            }
            None => {
                let empty = table.get_mut(name).and_then(Value::as_object_mut).map(|e| {
                    e.remove("model");
                    e.is_empty()
                });
                if empty == Some(true) {
                    table.remove(name);
                }
            }
        }
    }
    if table.is_empty() {
        obj.remove(key);
    }
}

/// `text` with the frontmatter `model:` line set to `model` (variant dropped); `None` when the file
/// has no frontmatter model line or already names it.
fn set_frontmatter_model(text: &str, model: &str) -> Option<String> {
    let base = model.split('#').next().unwrap_or(model);
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    let (fm, tail) = rest.split_at(end);
    let line = fm.lines().find(|l| l.starts_with("model:"))?;
    let new = format!("model: {base}");
    if line.trim() == new {
        return None;
    }
    Some(format!("---\n{}{tail}", fm.replacen(line, &new, 1)))
}

/// `text` as `sync_agent_files` would leave it for `model`: the same text when it has no model line or names it.
pub fn with_saved_model(text: &str, model: &str) -> String {
    set_frontmatter_model(text, model).unwrap_or_else(|| text.to_string())
}

/// opencode takes an agent's model from its file before `opencode.jsonc`, so a model chosen here
/// (or kept across `init --force`) has to be written into the installed agent file as well.
/// Returns how many files changed.
pub fn sync_agent_files(root: &Path, models: &BTreeMap<String, String>) -> usize {
    models
        .iter()
        .filter_map(|(name, model)| {
            let path = root.join("agents").join(format!("{name}.md"));
            let text = std::fs::read_to_string(&path).ok()?;
            let updated = set_frontmatter_model(&text, model)?;
            std::fs::write(&path, updated).ok()
        })
        .count()
}

/// `text` without its frontmatter `model:` line; `None` when there is no such line.
pub(super) fn clear_frontmatter_model(text: &str) -> Option<String> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    let (front, tail) = rest.split_at(end);
    let mut lines = front.lines().collect::<Vec<_>>();
    let at = lines.iter().position(|l| l.starts_with("model:"))?;
    lines.remove(at);
    Some(format!("---\n{}{tail}", lines.join("\n")))
}

/// Agent file names follow `^[a-z0-9][a-z0-9-]{0,62}$`.
pub(super) fn is_agent_name(name: &str) -> bool {
    let mut chars = name.chars();
    let starts_well = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    starts_well
        && name.len() <= MAX_AGENT_NAME_LEN
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

const MAX_AGENT_NAME_LEN: usize = 63;

/// The model `name`'s file should carry given what is installed: the recommendation, or none.
fn repaired_model(name: &str, available: &[String], deep: &DeepList) -> Option<String> {
    effective_tier(name, deep).and_then(|tier| recommend(tier, available))
}

/// `agent (model)` for each override in `opencode.jsonc` that names a model this opencode does not have.
pub fn stale_overrides(overrides: &BTreeMap<String, String>, available: &[String]) -> Vec<String> {
    overrides
        .iter()
        .filter(|(_, model)| {
            let base = model.split('#').next().unwrap_or(model);
            !available.iter().any(|m| m == base)
        })
        .map(|(agent, model)| format!("{agent} ({model})"))
        .collect()
}

/// Rewrites the installed agent files of shipped agents whose model this opencode does not have:
/// to the recommendation for the agent's tier, or the model line is removed when nothing fits.
/// A model the user chose in `opencode.jsonc` (`overrides`) is left alone while it is installed.
/// Only regular `<root>/agents/<name>.md` files with a valid name are touched; `opencode.jsonc` is
/// never written here. Returns one `name: old -> new|default` line per rewritten file.
pub fn repair_unavailable(
    root: &Path,
    available: &[String],
    overrides: &BTreeMap<String, String>,
    deep: &DeepList,
) -> Vec<String> {
    let is_installed = |model: &str| {
        let base = model.split('#').next().unwrap_or(model);
        available.iter().any(|m| m == base)
    };
    let Ok(entries) = std::fs::read_dir(root.join("agents")) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let name = file_name.strip_suffix(".md").filter(|n| is_agent_name(n))?;
            tier_for(name)?;
            let path = entry.path();
            if !std::fs::symlink_metadata(&path).ok()?.is_file() {
                return None;
            }
            let current = frontmatter_model(&path)?;
            let keeps_override = overrides.get(name).is_some_and(|m| is_installed(m));
            if keeps_override || is_installed(&current) {
                return None;
            }
            let text = std::fs::read_to_string(&path).ok()?;
            let replacement = repaired_model(name, available, deep);
            let updated = match &replacement {
                Some(model) => set_frontmatter_model(&text, model)?,
                None => clear_frontmatter_model(&text)?,
            };
            std::fs::write(&path, updated).ok()?;
            Some(format!(
                "{name}: {current} -> {}",
                replacement.as_deref().unwrap_or("default")
            ))
        })
        .collect();
    lines.sort();
    lines
}

pub(super) fn save_config(root: &Path, cfg: &Value) -> Result<PathBuf, String> {
    let path = root.join("opencode.jsonc");
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    if path.exists() {
        std::fs::copy(&path, root.join("opencode.jsonc.bak-a2a-models"))
            .map_err(|e| format!("cannot back up {}: {e}", path.display()))?;
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&path, text + "\n")
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// The `model:` line of an agent file's frontmatter.
pub(super) fn frontmatter_model(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let fm = text.split("---\n").nth(1)?;
    fm.lines()
        .find_map(|l| l.strip_prefix("model:"))
        .map(|m| m.trim().trim_matches('"').to_string())
        .filter(|m| !m.is_empty())
}

#[cfg(test)]
#[path = "../../tests/unit/models/config_tests.rs"]
mod tests;
