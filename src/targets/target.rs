//! What a target (a tool `init` can set up) is, as data: its name, how its agents are woken, where its MCP entry
//! goes, what its agent files look like and which hub tools it may call. Nothing here writes: `agent_files` and
//! `mcp_entry` return plans, so a dry run and a real install share one source and the install units that follow
//! decide when to write. opencode and Claude Code wrap the code they already use; VS Code is a stub of plans only.
// Wired by the install units that follow; until then only the tests use it.
#![allow(dead_code)]
use super::Id;
use super::allow::{Format, exact_ids};
use crate::doctor::{Check, Env};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// How a target's agents are told there is work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// A server API of the tool's own (opencode).
    ServerApi,
    /// One headless process per turn (Claude Code today).
    Headless,
    AcpStdio,
    /// Nobody wakes the agent: it polls the hub inbox.
    PollOnly,
    None,
}

/// Where an MCP entry belongs, relative to the home folder or the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpPlace {
    UserFile(&'static str),
    WorkspaceFile(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpEntry {
    pub place: McpPlace,
    /// A setting the user must turn on for this place to be read, when there is one.
    pub requires_setting: Option<&'static str>,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpPlan {
    /// The key under the file's server map (`mcpServers`, or opencode's `mcp.servers`).
    pub server_key: &'static str,
    pub primary: McpEntry,
    pub alternative: Option<McpEntry>,
}

/// One agent template as shipped (`agents/<name>.md`, opencode format).
pub struct Template<'a> {
    pub name: &'a str,
    pub raw: &'a str,
}

/// A file an install would write, relative to the target's root. Never written by this module.
#[derive(Debug, Clone, PartialEq)]
pub struct FileChange {
    pub rel: PathBuf,
    pub contents: String,
}

/// Where per-turn token usage can be read from; no target has one yet (the token meter is opencode-only).
pub enum UsageSource {}

pub trait Target {
    fn id(&self) -> Id;
    fn label(&self) -> &'static str;
    fn coming_soon(&self) -> bool;
    fn agent_files(&self, templates: &[Template]) -> Vec<FileChange>;
    fn mcp_entry(&self, exe: &Path) -> McpPlan;
    fn instructions_file(&self) -> &'static str;
    fn wake(&self) -> Wake;
    /// Exact hub tool ids this target may call, in its own spelling.
    fn allow(&self) -> Vec<String>;
    fn usage(&self) -> Option<UsageSource> {
        None
    }
    fn doctor(&self, _env: &Env) -> Vec<Check> {
        Vec::new()
    }
}

pub struct OpencodeTarget;
pub struct ClaudeTarget;
pub struct VscodeTarget;

fn plan(primary: McpEntry) -> McpPlan {
    McpPlan {
        server_key: "a2a",
        primary,
        alternative: None,
    }
}

impl Target for OpencodeTarget {
    fn id(&self) -> Id {
        Id::Opencode
    }

    fn label(&self) -> &'static str {
        "opencode"
    }

    fn coming_soon(&self) -> bool {
        false
    }

    fn agent_files(&self, templates: &[Template]) -> Vec<FileChange> {
        templates
            .iter()
            .map(|t| FileChange {
                rel: PathBuf::from(format!("agents/{}.md", t.name)),
                contents: t.raw.to_string(),
            })
            .collect()
    }

    fn mcp_entry(&self, exe: &Path) -> McpPlan {
        plan(McpEntry {
            place: McpPlace::UserFile(".config/opencode/opencode.jsonc"),
            requires_setting: None,
            value: json!({ "type": "local", "command": [exe.display().to_string(), "hub"] }),
        })
    }

    fn instructions_file(&self) -> &'static str {
        "AGENTS.md"
    }

    fn wake(&self) -> Wake {
        Wake::ServerApi
    }

    fn allow(&self) -> Vec<String> {
        exact_ids(Format::Opencode)
    }
}

impl Target for ClaudeTarget {
    fn id(&self) -> Id {
        Id::Claude
    }

    fn label(&self) -> &'static str {
        "Claude Code"
    }

    fn coming_soon(&self) -> bool {
        false
    }

    fn agent_files(&self, templates: &[Template]) -> Vec<FileChange> {
        templates
            .iter()
            .filter_map(|t| {
                let contents = super::convert::agent(t.name, t.raw, None).ok()?;
                Some(FileChange {
                    rel: PathBuf::from(format!("agents/{}.md", t.name)),
                    contents,
                })
            })
            .collect()
    }

    fn mcp_entry(&self, exe: &Path) -> McpPlan {
        plan(McpEntry {
            place: McpPlace::UserFile(".claude.json"),
            requires_setting: None,
            value: super::claude::a2a_server(exe),
        })
    }

    fn instructions_file(&self) -> &'static str {
        "CLAUDE.md"
    }

    fn wake(&self) -> Wake {
        Wake::Headless
    }

    fn allow(&self) -> Vec<String> {
        exact_ids(Format::Claude)
    }
}

impl Target for VscodeTarget {
    fn id(&self) -> Id {
        Id::Vscode
    }

    fn label(&self) -> &'static str {
        "VS Code (Copilot Chat)"
    }

    fn coming_soon(&self) -> bool {
        false
    }

    /// `.github/agents/<name>.agent.md` from `vscode_agents`; a template that cannot be mapped is skipped.
    fn agent_files(&self, templates: &[Template]) -> Vec<FileChange> {
        templates
            .iter()
            .filter_map(|t| super::vscode_agents::agent_file(t.name, t.raw))
            .collect()
    }

    /// The user file `~/.copilot/mcp-config.json` is the default. The workspace-root `.mcp.json` is read only when the
    /// experimental setting `chat.mcp.workspaceRootConfig.enabled` is on. UNVERIFIED: whether VS Code asks the user to
    /// trust an entry written by another program.
    fn mcp_entry(&self, exe: &Path) -> McpPlan {
        let value = json!({
            "type": "stdio",
            "command": exe.display().to_string(),
            "args": ["hub"],
            "tools": self.allow(),
        });
        McpPlan {
            server_key: "a2a",
            primary: McpEntry {
                place: McpPlace::UserFile(".copilot/mcp-config.json"),
                requires_setting: None,
                value: value.clone(),
            },
            alternative: Some(McpEntry {
                place: McpPlace::WorkspaceFile(".mcp.json"),
                requires_setting: Some("chat.mcp.workspaceRootConfig.enabled"),
                value,
            }),
        }
    }

    fn instructions_file(&self) -> &'static str {
        ".github/copilot-instructions.md"
    }

    fn wake(&self) -> Wake {
        Wake::PollOnly
    }

    fn allow(&self) -> Vec<String> {
        exact_ids(Format::Vscode)
    }

    fn doctor(&self, env: &Env) -> Vec<Check> {
        crate::doctor::vscode_checks(env)
    }
}
