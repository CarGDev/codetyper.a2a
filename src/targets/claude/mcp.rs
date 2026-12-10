//! The a2a and companion MCP servers in Claude Code's user-scope config.
use super::*;
/// An opencode MCP entry (`type: local|remote`) as a Claude Code one (`type: stdio|http`).
pub(crate) fn claude_server(entry: &Value) -> Value {
    let remote = entry["type"] == "remote";
    if remote {
        return json!({ "type": "http", "url": entry["url"] });
    }
    let cmd: Vec<&str> = entry["command"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    json!({ "type": "stdio", "command": cmd.first().copied().unwrap_or_default(), "args": cmd.get(1..).unwrap_or_default(), "env": {} })
}

pub(crate) fn a2a_server(exe: &Path) -> Value {
    json!({ "type": "stdio", "command": exe.display().to_string(), "args": ["hub"], "env": { "A2A_RUNTIME": "claude" } })
}

pub(super) fn ensure_runtime_marker(entry: &mut Value) -> Result<bool, String> {
    let env = entry
        .as_object_mut()
        .ok_or("A2A MCP entry is not an object")?
        .entry("env")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("A2A MCP env is not an object")?;
    match env.get("A2A_RUNTIME") {
        Some(Value::String(value)) if value == "claude" => Ok(false),
        Some(_) => Err("A2A MCP runtime marker conflicts with Claude".into()),
        None => {
            env.insert("A2A_RUNTIME".into(), json!("claude"));
            Ok(true)
        }
    }
}

/// If the entry's `command` is a path to a file that is gone, point it at the current binary
/// (other keys kept). Returns the old path when it repaired something.
pub(super) fn repair(entry: &mut Value, exe: &Path) -> Option<String> {
    let old = entry.get("command")?.as_str()?.to_string();
    if !old.contains('/') || Path::new(&old).is_file() || Path::new(&old) == exe {
        return None;
    }
    entry["command"] = json!(exe.display().to_string());
    entry["args"] = json!(["hub"]);
    Some(old)
}

/// Register `a2a` and the companion servers under `mcpServers`, never replacing an entry that exists
/// (`force` replaces `a2a`; a dead binary path is repaired). The file is backed up before its first change.
pub fn register_mcp(file: &Path, exe: &Path, force: bool) -> Result<String, String> {
    let mut cfg: Value = match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            format!(
                "{} is not valid JSON ({e}); left untouched, add the servers with `claude mcp add`",
                file.display()
            )
        })?,
        Err(_) => json!({}),
    };
    let before = cfg.clone();
    let notes = merge_servers(&mut cfg, file, exe, force)?;
    if cfg == before {
        return Ok(notes.join("; "));
    }
    if file.exists() {
        crate::targets::atomic::backup(file)?;
    }
    let out = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(file, out + "\n")
        .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(notes.join("; "))
}

/// The registration of `register_mcp` applied to `cfg` in memory, returning the status notes (`init --diff` shares it).
pub(crate) fn merge_servers(
    cfg: &mut Value,
    file: &Path,
    exe: &Path,
    force: bool,
) -> Result<Vec<String>, String> {
    let servers = cfg
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", file.display()))?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("`mcpServers` in {} is not an object", file.display()))?;
    let mut notes = Vec::new();
    match servers.get_mut("a2a") {
        Some(existing) if !force => {
            match repair(existing, exe) {
                Some(old) => notes.push(format!(
                    "mcp server a2a path repaired ({old} -> {})",
                    exe.display()
                )),
                None => notes
                    .push("mcp server a2a already registered (use --force to replace)".to_string()),
            }
            if ensure_runtime_marker(existing)? {
                notes.push("mcp server a2a runtime marker added".into());
            }
        }
        existing => {
            let release = a2a_server(exe);
            notes.push(match existing {
                Some(old) if *old == release => "mcp server a2a up to date".to_string(),
                Some(_) => format!("mcp server a2a replaced in {}", file.display()),
                None => format!("mcp server a2a registered in {}", file.display()),
            });
            servers.insert("a2a".into(), release);
        }
    }
    let (mut added, mut missing) = (Vec::new(), Vec::new());
    let absent: Vec<_> = default_mcp_servers()
        .into_iter()
        .filter(|(n, _)| !servers.contains_key(*n))
        .collect();
    for (name, entry) in absent {
        let server = claude_server(&entry);
        let cmd = server["command"].as_str().unwrap_or_default();
        if !cmd.is_empty() && which(cmd).is_none() && !Path::new(cmd).is_file() {
            missing.push(cmd.to_string());
        }
        servers.insert(name.into(), server);
        added.push(name);
    }
    if !added.is_empty() {
        notes.push(format!("mcp servers added: {}", added.join(", ")));
    }
    if !missing.is_empty() {
        notes.push(format!(
            "not found on PATH (install them to connect): {}",
            missing.join(", ")
        ));
    }
    Ok(notes)
}
