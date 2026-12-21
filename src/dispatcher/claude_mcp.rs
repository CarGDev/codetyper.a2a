//! A minimal MCP config per agent, so a headless turn loads only the servers that agent uses.
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const HUB: &str = "a2a";

pub(super) const STRICT_VAR: &str = "DISPATCH_CLAUDE_STRICT_MCP";

/// `DISPATCH_CLAUDE_STRICT_MCP=0` is the only value that turns the minimal config off.
pub(super) fn strict_enabled_from(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("0")
}

/// The MCP servers an allowed-tools list names (`mcp__<server>__...`), sorted, without duplicates.
pub(super) fn server_names(tools: &[String]) -> Vec<String> {
    let names: BTreeSet<String> = tools
        .iter()
        .filter_map(|t| t.strip_prefix("mcp__"))
        .filter_map(|rest| rest.split("__").next())
        .filter(|name| !name.is_empty())
        .map(String::from)
        .collect();
    names.into_iter().collect()
}

/// The config of one agent: the hub always, plus the listed servers this product knows how to start. The second
/// value names the servers that were listed but unknown. Definitions come only from this product's own list, never
/// from the user's Claude config.
pub(super) fn build_config(
    tools: &[String],
    a2a: &Value,
    known: &[(&str, Value)],
) -> (Value, Vec<String>) {
    let mut servers = serde_json::Map::new();
    servers.insert(HUB.to_string(), a2a.clone());
    let mut unknown = Vec::new();
    for name in server_names(tools).into_iter().filter(|n| n != HUB) {
        match known.iter().find(|(k, _)| *k == name) {
            Some((_, definition)) => {
                servers.insert(name, definition.clone());
            }
            None => unknown.push(name),
        }
    }
    (json!({ "mcpServers": servers }), unknown)
}

/// An agent name as a file name: plain characters only, so it cannot name another folder, and a short hash of the FULL
/// name, so `a.b` and `a_b` (which spell the same plain characters) never share a stem.
fn file_stem(agent: &str) -> String {
    let plain: String = agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let plain = if plain.is_empty() {
        "agent".to_string()
    } else {
        plain
    };
    format!("{plain}-{}", &content_hash(agent)[..8])
}

/// FNV-1a 64 of the config text: a short stable name for its content (not a security hash).
fn content_hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Write the config under `dir` (0600, atomically), one file per agent and content hash; older files of the agent
/// are removed. Returns the path. The content is never logged.
pub(super) fn write_config(dir: &Path, agent: &str, config: &Value) -> Result<PathBuf, String> {
    let text = serde_json::to_string(config).map_err(|e| e.to_string())?;
    let stem = file_stem(agent);
    let name = format!("{stem}-{}.json", content_hash(&text));
    crate::paths::ensure_private_dir(dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(&name);
    if !path.is_file() {
        let tmp = dir.join(format!("{name}.tmp{}", std::process::id()));
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(err) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("cannot write {}: {err}", path.display()));
        }
    }
    remove_older(dir, &stem, &name);
    remove_stale_temps(dir);
    Ok(path)
}

/// How old a `.tmp` file must be before it is taken for the leftover of a crashed write.
const STALE_TEMP_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Delete `.tmp` files of a write that never finished; a fresh one may belong to a write in progress.
fn remove_stale_temps(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry.file_name().to_string_lossy().contains(".json.tmp")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > STALE_TEMP_AGE));
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A config file this young may still be about to be read by a claude process another wake just started.
const IN_USE_GRACE: std::time::Duration = std::time::Duration::from_secs(600);

/// Delete the other `<stem>-<hash>.json` files of this agent (a changed tools line leaves one behind) once they are
/// older than `IN_USE_GRACE`; a younger one may belong to a concurrent wake.
fn remove_older(dir: &Path, stem: &str, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{stem}-");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let hash_part = name
            .strip_prefix(&prefix)
            .and_then(|r| r.strip_suffix(".json"));
        let is_hash =
            hash_part.is_some_and(|h| h.len() == 16 && h.chars().all(|c| c.is_ascii_hexdigit()));
        let aged = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > IN_USE_GRACE));
        if name != keep && is_hash && aged {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `--strict-mcp-config --mcp-config <file>` for one turn of `agent`, or why it could not be built. `exe` is the
/// binary the hub entry starts.
pub(super) fn strict_flags(
    dir: &Path,
    agent: &str,
    tools: &[String],
    exe: &Path,
) -> Result<Vec<String>, String> {
    let known: Vec<(&str, Value)> = crate::cli::default_mcp_servers()
        .into_iter()
        .map(|(name, entry)| (name, crate::targets::claude::claude_server(&entry)))
        .collect();
    let (config, unknown) = build_config(tools, &crate::targets::claude::a2a_server(exe), &known);
    if !unknown.is_empty() {
        crate::dispatcher::dispatcher::log(&format!(
            "claude agent {agent} lists MCP servers this product cannot start ({}); they are not loaded in its turns",
            unknown.join(", ")
        ));
    }
    let path = write_config(dir, agent, &config)?;
    Ok(vec![
        "--strict-mcp-config".to_string(),
        "--mcp-config".to_string(),
        path.display().to_string(),
    ])
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/claude_mcp_tests.rs"]
mod tests;
