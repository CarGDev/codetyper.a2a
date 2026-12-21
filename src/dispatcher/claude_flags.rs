//! The extra flags of a headless Claude turn: `--max-turns` and where the strict MCP flags go; and how a turn that hit
//! the turn limit is told apart. Pure; the backend decides when to use them.
use super::{claude_mcp, dispatcher::log};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Turns a headless run may take before Claude Code stops it. 0 = no flag (Claude's own default).
pub(super) const DEFAULT_MAX_TURNS: u32 = 100;
pub(super) const MAX_TURNS_VAR: &str = "DISPATCH_CLAUDE_MAX_TURNS";

/// `DISPATCH_CLAUDE_MAX_TURNS`: a number (0 = no flag); anything else is the default.
pub(super) fn max_turns_from(value: Option<&str>) -> u32 {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(DEFAULT_MAX_TURNS)
}

/// The turn limit of one send: the task's own value when it has one, else the environment's (`0` = no flag).
pub(super) fn effective_max_turns(task_limit: Option<u32>, env_value: Option<&str>) -> u32 {
    task_limit.unwrap_or_else(|| max_turns_from(env_value))
}

pub(super) fn turn_flags(max_turns: u32) -> Vec<String> {
    match max_turns {
        0 => Vec::new(),
        n => vec!["--max-turns".to_string(), n.to_string()],
    }
}

/// Put `extra` before the variadic `--allowedTools` list, which must stay last so it cannot swallow a flag.
pub(super) fn insert_before_tools(mut args: Vec<String>, extra: Vec<String>) -> Vec<String> {
    let at = args
        .iter()
        .position(|a| a == "--allowedTools")
        .unwrap_or(args.len());
    args.splice(at..at, extra);
    args
}

/// The flags added to every headless turn of `agent` (before its `--allowedTools` list): the minimal MCP config
/// (`DISPATCH_CLAUDE_STRICT_MCP=0` turns it off; if it cannot be built the turn runs as it always did, the failure is
/// logged once) and `--max-turns`.
pub(super) fn extra_flags(
    runs: &Path,
    agent: &str,
    tools: &[String],
    task_limit: Option<u32>,
) -> Vec<String> {
    static FAILURE_LOGGED: AtomicBool = AtomicBool::new(false);
    let mut extra = Vec::new();
    if claude_mcp::strict_enabled_from(std::env::var(claude_mcp::STRICT_VAR).ok().as_deref()) {
        let dir = runs.parent().unwrap_or(runs).join("claude-mcp");
        match claude_mcp::strict_flags(&dir, agent, tools, &crate::cli::stable_exe()) {
            Ok(flags) => extra.extend(flags),
            Err(err) if !FAILURE_LOGGED.swap(true, Ordering::Relaxed) => log(&format!(
                "could not build the minimal MCP config ({err}); turns run with every registered MCP server"
            )),
            Err(_) => {}
        }
    }
    extra.extend(turn_flags(effective_max_turns(
        task_limit,
        std::env::var(MAX_TURNS_VAR).ok().as_deref(),
    )));
    extra
}

/// Agent names reach `--agent <name>` as one argv element: no empty name, leading `-`, control character or more than
/// 64 characters.
pub(super) fn check_agent_name(agent: &str) -> Result<(), String> {
    let bad = agent.is_empty()
        || agent.starts_with('-')
        || agent.chars().any(char::is_control)
        || agent.chars().count() > 64;
    match bad {
        true => Err("the agent name cannot be passed to claude (empty, starts with '-', has a control character or is longer than 64 characters)".to_string()),
        false => Ok(()),
    }
}

/// A message naming the limit when the run ended because it was reached; `None` otherwise.
///
/// Claude Code's exact wording is UNVERIFIED, so both the result `subtype` and a `stop_reason` / `terminal_reason`
/// are accepted when they name `max_turns`; ordinary text never counts.
pub(super) fn turn_limit_message(stdout: &str, configured: u32) -> Option<String> {
    let result = stdout
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .find(|v| v["type"] == "result")?;
    let names_limit = ["subtype", "stop_reason", "terminal_reason"]
        .iter()
        .filter_map(|k| result[*k].as_str())
        .any(|v| v.contains("max_turns"));
    if !names_limit {
        return None;
    }
    Some(match configured {
        0 => "the run stopped at Claude Code's own turn limit; set DISPATCH_CLAUDE_MAX_TURNS to choose one, or split the task".to_string(),
        n => format!(
            "the run stopped at the turn limit ({n} turns, --max-turns); raise DISPATCH_CLAUDE_MAX_TURNS or split the task"
        ),
    })
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/claude_flags_tests.rs"]
mod tests;
