//! Claude Code `settings.json`: the footer status line and the SubagentStart / SubagentStop hooks that
//! feed it (`oc statusline`), the UserPromptSubmit hook that hands finished a2a results to the prompt and
//! the SessionStart hook that starts the dispatcher and the tmux status window, and the PermissionRequest hook that
//! records a permission request of a working session in the hub (it decides nothing). Only what is absent is added: a status line or hook the user has stays,
//! the file is backed up before its first change, and our own entries are found by their command.
use serde_json::{Value, json};
use std::path::Path;

const STATUSLINE_MARK: &str = "oc statusline";
const HOOK_MARK: &str = "oc statusline --hook";
/// (event, hook argument)
const HOOKS: [(&str, &str); 5] = [
    ("SubagentStart", "start"),
    ("SubagentStop", "stop"),
    ("UserPromptSubmit", "inbox"),
    ("SessionStart", "ensure"),
    ("PermissionRequest", "permission"),
];

/// `'...'` safe for `sh -c`; the settings command runs through a shell.
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

fn command_of(entry: &Value) -> &str {
    entry["command"].as_str().unwrap_or_default()
}

/// The executable a settings command starts with (`'/a b/x' oc ...` or `/x oc ...`).
fn exe_of(command: &str) -> &str {
    match command.strip_prefix('\'') {
        Some(rest) => rest.split('\'').next().unwrap_or_default(),
        None => command.split_whitespace().next().unwrap_or_default(),
    }
}

/// Our entry whose executable is gone (the binary moved) gets the current command; one whose binary still
/// exists, or any entry that is not ours, is left as it is. Returns whether it changed.
fn repair(entry: &mut Value, want: &str) -> bool {
    let old = command_of(entry);
    if old == want || Path::new(exe_of(old)).is_file() {
        return false;
    }
    entry["command"] = json!(want);
    true
}

/// Our hook entries of one event, mutable: found by their command, wherever the user put them.
fn ours(groups: &mut [Value]) -> Vec<&mut Value> {
    groups
        .iter_mut()
        .filter_map(|g| g["hooks"].as_array_mut())
        .flatten()
        .filter(|h| command_of(h).contains(HOOK_MARK))
        .collect()
}

/// Add the status line and hooks to `file` where absent. Returns the notes for the user; empty when
/// everything was already in place.
pub fn install(file: &Path, exe: &Path) -> Result<Vec<String>, String> {
    install_with(file, exe, false)
}

/// The agent Claude Code starts on when the user has not picked one (`"agent"` in settings.json).
const MAIN_AGENT: &str = "orchestrator";

/// `install`, plus `"agent": "orchestrator"` when `default_agent` and the user has no `agent` key. Another
/// agent the user chose is kept and reported.
pub fn install_with(file: &Path, exe: &Path, default_agent: bool) -> Result<Vec<String>, String> {
    let mut cfg: Value = match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| format!("{} is not valid JSON ({e}); left untouched", file.display()))?,
        Err(_) => json!({}),
    };
    let before = cfg.clone();
    let root = cfg
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", file.display()))?;
    let cmd = format!("{} {STATUSLINE_MARK}", shell_quote(exe));
    let mut notes = Vec::new();
    match root.get_mut("statusLine") {
        None => {
            root.insert(
                "statusLine".into(),
                json!({ "type": "command", "command": cmd, "refreshInterval": 5 }),
            );
        }
        Some(existing) if command_of(existing).contains(STATUSLINE_MARK) => {
            repair(existing, &cmd);
        }
        Some(_) => notes.push(format!(
            "{} already has a status line; left as is (the a2a one is `{cmd}`)",
            file.display()
        )),
    }
    match (default_agent, root.get("agent")) {
        (false, _) => {}
        (true, None) => {
            root.insert("agent".into(), json!(MAIN_AGENT));
        }
        (true, Some(v)) if v == MAIN_AGENT => {}
        (true, Some(v)) => notes.push(format!("{} sets agent {v}; the orchestrator is not the default (`claude --agent {MAIN_AGENT}` starts it, or set \"agent\": \"{MAIN_AGENT}\")", file.display())),
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("`hooks` in {} is not an object", file.display()))?;
    for (event, arg) in HOOKS {
        let groups = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("`hooks.{event}` in {} is not an array", file.display()))?;
        let want = format!("{cmd} --hook {arg}");
        let mut present = ours(groups);
        if !present.is_empty() {
            present.iter_mut().for_each(|h| {
                repair(h, &want);
            });
            continue;
        }
        groups.push(
            json!({ "hooks": [{ "type": "command", "command": format!("{cmd} --hook {arg}") }] }),
        );
    }
    if cfg == before {
        return Ok(notes);
    }
    if file.exists() {
        let mut bak = file.as_os_str().to_owned();
        bak.push(".bak-a2a");
        std::fs::copy(file, &bak).map_err(|e| format!("cannot back up {}: {e}", file.display()))?;
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    let out = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    std::fs::write(file, out + "\n")
        .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    notes.insert(0, format!("status line and hooks added to {} (disable: remove `statusLine` and the four `oc statusline` hooks)", file.display()));
    Ok(notes)
}

#[cfg(test)]
#[path = "../../tests/unit/targets/settings_tests.rs"]
mod tests;
