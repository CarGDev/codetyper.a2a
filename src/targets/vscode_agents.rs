//! VS Code (Copilot Chat) agent files from the shared agent templates. Pure: text in, a planned file out.
//!
//! VERIFIED (code.visualstudio.com docs): agents live at `.github/agents/<name>.agent.md`; the front matter keys are
//! `name`, `description`, `tools`, `handoffs`, `user-invocable`, `disable-model-invocation`; `handoffs` only work in
//! the deprecated Local harness, so none is written.
//! UNVERIFIED (never relied on): the syntax of MCP tool names inside `tools` (`<server>/<tool>` is assumed), the names
//! of VS Code's built-in tool sets (`read`, `search`), and the `model` key, which is never written.
//!
//! The template body is carried over as it is, so the engineering-rules block, the one-token chat rule and the report
//! format stay exactly what `docs/rules-profiles.txt` prescribes (a test compares the blocks). Only a short note is put
//! in front: nobody wakes a VS Code agent, so it must poll the inbox and heartbeat its own lease, and the hub tools
//! are spelled `a2a/<tool>` there instead of `a2a_<tool>`.
//!
//! Companions (codegraph, engram, context7) are not mapped: `init --vscode` registers only the `a2a` server, so
//! listing tools of servers that are not registered would give the agent names that do not exist.
use super::allow::{Format, exact_ids};
use super::target::FileChange;
use std::path::PathBuf;

const POLL_ONLY_NOTE: &str = "> VS Code note: nobody wakes you. Call `a2a/inbox` when you start and after you delegate (a person can see the same list with `codetypera2a inbox --agent <your name>`), and call `a2a/heartbeat_task` about every 15 s while you work on a task. The hub tools are named `a2a/<tool>` here: read `a2a_update_task` (and every other `a2a_<tool>`) as `a2a/update_task`.\n\n";

/// Template tool key -> VS Code tool set. Only read-only tools: editing, the shell, the web and subagents stay off,
/// because the template's own limits (shell patterns, `edit: false`) cannot be expressed in this format.
const READ_ONLY_TOOLS: [(&str, &str); 3] =
    [("read", "read"), ("grep", "search"), ("glob", "search")];

/// A value of the template's front matter (`description`), and the body after it.
fn split_template(raw: &str) -> Option<(&str, &str)> {
    raw.strip_prefix("---\n")?.split_once("\n---\n")
}

fn description(front: &str) -> Option<&str> {
    front
        .lines()
        .find_map(|l| l.strip_prefix("description:"))
        .map(str::trim)
        .filter(|d| !d.is_empty())
}

/// The read-only tools the template switches on (`tools:` block, `key: true`), in a stable order, without repeats.
fn mapped_tools(front: &str) -> Vec<&'static str> {
    let enabled: Vec<&str> = front
        .lines()
        .skip_while(|l| l.trim_end() != "tools:")
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .filter_map(|l| l.trim().split_once(':'))
        .filter(|(_, v)| v.trim() == "true")
        .map(|(k, _)| k.trim_matches('"'))
        .collect();
    let mut out: Vec<&'static str> = Vec::new();
    for (key, mapped) in READ_ONLY_TOOLS {
        if enabled.contains(&key) && !out.contains(&mapped) {
            out.push(mapped);
        }
    }
    out
}

/// A name becomes a file name: letters, digits, `-` and `_` only, so no template can write outside the folder.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The planned `.github/agents/<name>.agent.md` for one template, or `None` for an unusable name or template.
pub fn agent_file(name: &str, raw: &str) -> Option<FileChange> {
    if !is_plain_name(name) {
        return None;
    }
    let (front, body) = split_template(raw)?;
    let description = description(front)?;
    let mut tools: Vec<String> = mapped_tools(front).iter().map(|t| t.to_string()).collect();
    tools.extend(exact_ids(Format::Vscode));
    Some(FileChange {
        rel: PathBuf::from(format!(".github/agents/{name}.agent.md")),
        contents: format!(
            "---\nname: {name}\ndescription: {description}\ntools: [{}]\n---\n{POLL_ONLY_NOTE}{body}",
            tools.join(", ")
        ),
    })
}

#[cfg(test)]
#[path = "../../tests/unit/targets/vscode_agents_tests.rs"]
mod tests;
