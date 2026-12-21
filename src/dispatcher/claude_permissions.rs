//! Why a headless Claude turn "has no permission", and what the dispatcher does about it.
//!
//! A headless turn (`claude -p`) cannot ask for approval: a tool that is not in `--allowedTools` is refused
//! without a prompt and the model then says it has "no permission". Two defences live here:
//!
//!  - the installed agent file is compared with what the current release would install. Its `tools:` line must
//!    carry the hub (`mcp__a2a__*`) and the `Agent(...)` subagent list the template defines. A file we wrote
//!    and the user never edited is refreshed; any other is kept, a warning is logged, and the missing entries are
//!    still added to `--allowedTools` (nothing is written to the user's settings)
//!  - a refusal that does happen is read back from the stream and named, so the requester is told which tool was
//!    refused instead of "no permission"
//!
//! UNVERIFIED against a live Claude Code (it is never run by the tests): the exact field names of a denial in the
//! stream (`permission_denials[].tool_name` and the wording of a refused `tool_result`) and whether the agent
//! file's `tools:` line narrows `--allowedTools` further. The readers below accept several spellings and ignore
//! what they do not know.
use super::claude_backend::split_tools;
use serde_json::Value;
use std::path::Path;

const HUB_TOOLS: &str = "mcp__a2a__*";
const SUBAGENT_PREFIX: &str = "Agent(";

/// The `tools:` line of an agent file's front matter, split into tools.
pub fn tools_of(agent_file: &str) -> Vec<String> {
    let front = agent_file
        .strip_prefix("---")
        .and_then(|t| t.split("\n---").next());
    front
        .and_then(|f| f.lines().find_map(|l| l.strip_prefix("tools:")))
        .map(split_tools)
        .unwrap_or_default()
}

/// Entries the current release's tools line has and the installed one lacks, limited to the hub and the
/// `Agent(...)` subagent list: the ones whose absence makes an agent useless or blind to its helpers.
pub fn missing_required(installed: &str, current: &str) -> Vec<String> {
    let have = tools_of(installed);
    tools_of(current)
        .into_iter()
        .filter(|t| t == HUB_TOOLS || t.starts_with(SUBAGENT_PREFIX))
        .filter(|t| !have.contains(t))
        .collect()
}

/// What `check_agent_file` did, so the caller can log it.
#[derive(Debug, PartialEq)]
pub enum Check {
    /// Nothing missing, or no template to compare with.
    Fine,
    /// A file we wrote and nobody edited was replaced by the current release's.
    Refreshed(Vec<String>),
    /// Edited, from a project, or unknown to the manifest: kept; these entries go on the allow list instead.
    Kept(Vec<String>),
}

/// Compare the installed agent file with `current` (the converted current template). `root` is the Claude config
/// folder whose manifest records what `init` wrote there.
pub fn check_agent_file(
    root: &Path,
    name: &str,
    installed_at: &Path,
    current: Option<&str>,
) -> Check {
    use crate::targets::claude::{Manifest, hash};
    let (Some(current), Ok(installed)) = (current, std::fs::read_to_string(installed_at)) else {
        return Check::Fine;
    };
    let missing = missing_required(&installed, current);
    if missing.is_empty() {
        return Check::Fine;
    }
    let rel = format!("agents/{name}.md");
    let mut manifest = Manifest::load(root);
    let ours = installed_at == root.join(&rel)
        && manifest.recorded(&rel) == Some(hash(installed.as_bytes()).as_str());
    if !ours {
        return Check::Kept(missing);
    }
    let written = std::fs::write(installed_at, current).is_ok();
    manifest.record(&rel, hash(current.as_bytes()));
    if written && manifest.save(root).is_ok() {
        Check::Refreshed(missing)
    } else {
        Check::Kept(missing)
    }
}

/// `--allowedTools` entries to add so an agent keeps its hub and subagents even from a stale file.
pub fn extend_allowed(tools: &mut Vec<String>, extra: &[String]) {
    for entry in extra {
        if !tools.contains(entry) {
            tools.push(entry.clone());
        }
    }
}

/// Words a refused tool call carries in its error text (Claude Code's wording is not pinned down).
const REFUSAL_WORDS: [&str; 4] = ["permission", "not allowed", "denied", "haven't granted"];

fn push_unique(out: &mut Vec<String>, tool: &str) {
    if !tool.is_empty() && !out.iter().any(|t| t == tool) {
        out.push(tool.to_string());
    }
}

fn denial_name(entry: &Value) -> Option<&str> {
    entry.as_str().or_else(|| {
        ["tool_name", "toolName", "name"]
            .iter()
            .find_map(|k| entry[*k].as_str())
    })
}

fn error_text(block: &Value) -> String {
    match &block["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// The tools a turn was refused, from its stream-json output: the `permission_denials` of the result event and
/// every errored `tool_result` whose text reads like a refusal (matched to its tool through `tool_use_id`).
pub fn denied_tools(stream: &str) -> Vec<String> {
    let (mut used, mut denied) = (Vec::<(String, String)>::new(), Vec::<String>::new());
    for event in stream
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
    {
        for entry in event["permission_denials"].as_array().into_iter().flatten() {
            denial_name(entry)
                .into_iter()
                .for_each(|t| push_unique(&mut denied, t));
        }
        for block in event["message"]["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") => {
                    if let (Some(id), Some(name)) = (block["id"].as_str(), block["name"].as_str()) {
                        used.push((id.to_string(), name.to_string()));
                    }
                }
                Some("tool_result") if block["is_error"].as_bool() == Some(true) => {
                    let text = error_text(block).to_lowercase();
                    let id = block["tool_use_id"].as_str().unwrap_or("");
                    let name = used.iter().find(|(i, _)| i == id).map(|(_, n)| n.as_str());
                    if let (Some(name), true) =
                        (name, REFUSAL_WORDS.iter().any(|w| text.contains(w)))
                    {
                        push_unique(&mut denied, name);
                    }
                }
                _ => {}
            }
        }
    }
    denied
}

/// The one-line report of refused tools, for the requester.
pub fn denial_message(tools: &[String]) -> String {
    format!(
        "tool(s) refused: {}. A headless Claude run cannot ask for permission; add the tool to the agent's `tools:` line",
        tools.join(", ")
    )
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/claude_permissions_tests.rs"]
mod tests;
