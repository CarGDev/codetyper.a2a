//! MCP server entries, tool setups and registering the a2a server in config files.
use super::*;
/// The other MCP servers the setup expects next to `a2a` (opencode v2 shape). Only added when
/// missing; local commands are resolved on PATH so a Homebrew or cargo install both work.
pub(crate) fn default_mcp_servers() -> Vec<(&'static str, serde_json::Value)> {
    use serde_json::json;
    let bin = |name: &str| {
        which(name)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| name.to_string())
    };
    vec![
        (
            "codegraph",
            json!({ "type": "local", "command": ["codegraph", "serve", "--mcp"], "codemode": false }),
        ),
        (
            "context7",
            json!({ "type": "remote", "url": "https://mcp.context7.com/mcp" }),
        ),
        (
            "engram",
            json!({ "type": "local", "command": [bin("engram"), "mcp", "--tools=agent"] }),
        ),
        (
            "playwright",
            json!({ "type": "local", "command": ["npx", "-y", "@playwright/mcp@latest"] }),
        ),
    ]
}

/// Official opencode setup commands of the companion tools (from their READMEs):
/// engram: https://github.com/Gentleman-Programming/engram, codegraph: https://github.com/colbymchenry/codegraph
pub(super) const TOOL_SETUPS: [(&str, &[&str]); 2] = [
    ("engram", &["setup", "opencode"]),
    ("codegraph", &["install"]),
];

/// Run each installed tool's own setup (interactive, output shown). Opt-in via `--tools`.
pub(super) fn run_tool_setups() {
    for (bin, args) in TOOL_SETUPS {
        let Some(path) = which(bin) else {
            println!(
                "init: skipping `{bin} {}` ({bin} is not installed, see the steps below)",
                args.join(" ")
            );
            continue;
        };
        println!("init: running `{bin} {}`", args.join(" "));
        match std::process::Command::new(path).args(args).status() {
            Ok(st) if st.success() => {}
            Ok(st) => eprintln!("init: `{bin} {}` exited with {st}", args.join(" ")),
            Err(e) => eprintln!("init: cannot run {bin}: {e}"),
        }
    }
}

/// What is still left to do for the companion MCP servers, as exact commands.
pub(super) fn tool_next_steps() -> Vec<String> {
    let mut steps = Vec::new();
    if which("engram").is_none() {
        steps.push(
            "engram: brew install gentleman-programming/tap/engram && engram setup opencode"
                .to_string(),
        );
    }
    if which("codegraph").is_none() {
        steps.push("codegraph: curl -fsSL https://raw.githubusercontent.com/colbymchenry/codegraph/main/install.sh | sh   (or: npm i -g @colbymchenry/codegraph), then `codegraph install`".to_string());
    }
    steps.push("codegraph: run `codegraph init` once in each project you want indexed".to_string());
    steps.push(
        "context7: works as configured; for an API key + skill run `npx ctx7 setup --opencode`"
            .to_string(),
    );
    steps
}

/// If the a2a entry's `command[0]` is a path to a file that no longer exists, point `command` at
/// `[exe, "hub"]` (other keys kept). Returns the old path when it repaired something.
pub(super) fn repair_command(entry: &mut serde_json::Value, exe: &Path) -> Option<String> {
    let old = entry.get("command")?.get(0)?.as_str()?.to_string();
    if !old.contains('/') || Path::new(&old).is_file() {
        return None;
    }
    entry["command"] = serde_json::json!([exe.display().to_string(), "hub"]);
    Some(old)
}

/// Self-heal after a reinstall moved the binary: repair a stale a2a MCP command in
/// `opencode.jsonc` and a stale `a2a/codetypera2a.path`. Returns a message only when something
/// changed or a manual hint is needed; IO errors are swallowed (`None`).
pub fn heal(root: &Path, exe: &Path) -> Option<String> {
    let mut msgs = Vec::new();
    let cfg_path = root.join("opencode.jsonc");
    if let Ok(text) = std::fs::read_to_string(&cfg_path) {
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(mut cfg) => {
                let old = cfg
                    .pointer_mut("/mcp/servers/a2a")
                    .and_then(|s| repair_command(s, exe));
                if let Some(old) = old {
                    let bak = root.join("opencode.jsonc.bak-a2a");
                    let out = serde_json::to_string_pretty(&cfg).ok()?;
                    if std::fs::copy(&cfg_path, &bak).is_ok()
                        && std::fs::write(&cfg_path, out + "\n").is_ok()
                    {
                        msgs.push(format!(
                            "mcp server a2a path repaired ({old} -> {})",
                            exe.display()
                        ));
                    }
                }
            }
            Err(_) => {
                if has_stale_binary_path(&text) {
                    msgs.push(format!(
                        "{} has a stale a2a binary path; set mcp.servers.a2a.command to [\"{}\", \"hub\"]",
                        cfg_path.display(),
                        exe.display()
                    ));
                }
            }
        }
    }
    let path_file = root.join("a2a").join("codetypera2a.path");
    if let Ok(recorded) = std::fs::read_to_string(&path_file) {
        let recorded = recorded.trim();
        if !recorded.is_empty()
            && !Path::new(recorded).exists()
            && std::fs::write(&path_file, exe.display().to_string()).is_ok()
        {
            msgs.push(format!(
                "codetypera2a.path repaired ({recorded} -> {})",
                exe.display()
            ));
        }
    }
    if msgs.is_empty() {
        None
    } else {
        Some(msgs.join("; "))
    }
}

/// Crude scan of commented JSONC: any quoted absolute path ending in `codetypera2a` that is gone.
pub(super) fn has_stale_binary_path(text: &str) -> bool {
    text.match_indices("codetypera2a\"").any(|(i, _)| {
        let head = &text[..i + "codetypera2a".len()];
        head.rfind('"').is_some_and(|q| {
            let p = &head[q + 1..];
            p.starts_with('/') && !Path::new(p).is_file()
        })
    })
}

/// Register the hub as an MCP server in `opencode.jsonc` (opencode v2: `mcp.servers.<name>`,
/// `codemode: false` so agents call `a2a_*` tools directly). Returns a status line.
pub(super) fn register_mcp(root: &Path, exe: &Path, force: bool) -> Result<String, String> {
    use serde_json::{Value, json};
    let path = root.join("opencode.jsonc");
    let entry = json!({
        "type": "local",
        "command": [exe.display().to_string(), "hub"],
        "codemode": false,
    });
    let mut cfg: Value = if path.exists() {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => {
                return Ok(format!(
                    "{} has comments or trailing commas, left untouched; add this under mcp.servers.a2a:\n{}",
                    path.display(),
                    serde_json::to_string_pretty(&entry).unwrap_or_default()
                ));
            }
        }
    } else {
        json!({ "$schema": "https://opencode.ai/config.json" })
    };
    let before = cfg.clone();
    let notes = merge_registration(&mut cfg, &path, exe, force)?;
    let unchanged = cfg == before;
    if !unchanged {
        if path.exists() {
            crate::targets::atomic::backup(&path)?;
        }
        let out = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
        std::fs::write(&path, out + "\n")
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(notes.join("; "))
}

/// The registration of `register_mcp` applied to `cfg` in memory, returning the status notes. Pure (it reads only
/// PATH lookups), so `init --diff` previews exactly what `init` would change.
pub(super) fn merge_registration(
    cfg: &mut serde_json::Value,
    path: &Path,
    exe: &Path,
    force: bool,
) -> Result<Vec<String>, String> {
    use serde_json::{Value, json};
    let entry = json!({
        "type": "local",
        "command": [exe.display().to_string(), "hub"],
        "codemode": false,
    });
    let obj = cfg
        .as_object_mut()
        .ok_or("opencode.jsonc is not a JSON object")?;
    // v1-style entries directly under `mcp` count as already configured.
    let legacy: Vec<String> = obj
        .get("mcp")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let servers = obj
        .entry("mcp")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("`mcp` in opencode.jsonc is not an object")?
        .entry("servers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("`mcp.servers` in opencode.jsonc is not an object")?;
    let mut notes = Vec::new();
    if servers.contains_key("a2a") && !force {
        match servers.get_mut("a2a").and_then(|s| repair_command(s, exe)) {
            Some(old) => notes.push(format!(
                "mcp server a2a path repaired ({old} -> {})",
                exe.display()
            )),
            None => {
                notes.push("mcp server a2a already registered (use --force to replace)".to_string())
            }
        }
    } else {
        notes.push(match servers.get("a2a") {
            Some(old) if *old == entry => "mcp server a2a up to date".to_string(),
            Some(_) => format!("mcp server a2a replaced in {}", path.display()),
            None => format!("mcp server a2a registered in {}", path.display()),
        });
        servers.insert("a2a".into(), entry);
    }
    let mut added = Vec::new();
    let mut missing_bins = Vec::new();
    for (name, entry) in default_mcp_servers() {
        if servers.contains_key(name) || legacy.iter().any(|k| k == name) {
            continue;
        }
        if let Some(cmd) = entry["command"][0].as_str() {
            if which(cmd).is_none() && !Path::new(cmd).is_file() {
                missing_bins.push(cmd.to_string());
            }
        }
        servers.insert(name.into(), entry);
        added.push(name);
    }
    if !added.is_empty() {
        notes.push(format!("mcp servers added: {}", added.join(", ")));
    }
    if !missing_bins.is_empty() {
        notes.push(format!(
            "not found on PATH (install them to connect): {}",
            missing_bins.join(", ")
        ));
    }
    // The orchestrator is the agent you talk to, so opencode opens on it.
    let prev = obj
        .get("default_agent")
        .and_then(Value::as_str)
        .map(String::from);
    if prev.as_deref() != Some("orchestrator") {
        obj.insert("default_agent".into(), json!("orchestrator"));
        notes.push(match prev {
            Some(p) => format!("default_agent set to orchestrator (was {p})"),
            None => "default_agent set to orchestrator".to_string(),
        });
    }
    Ok(notes)
}
