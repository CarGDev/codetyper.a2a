//! The VS Code checks, run through the target's `doctor` hook. Without `--workspace` there is nothing to look at and the
//! check says so; with one it reads `<workspace>/.github/agents`, its manifest and the `a2a` MCP entries. Everything is
//! read-only, and an entry is only compared with what `init --vscode` would write, never printed.
use super::checks_files::Counts;
use super::checks_hosts::{CONFIG_MAX_BYTES, ReadFail, read_text};
use super::{Check, Env, Status};
use crate::cli::AGENTS;
use crate::stale::classify;
use crate::targets::claude::Manifest;
use crate::targets::mcp_merge::parse_strict;
use crate::targets::target::{Target, Template, VscodeTarget};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const AGENTS_ID: &str = "vscode-agents";
const AGENTS_NAME: &str = "VS Code agent files";
const MCP_ID: &str = "vscode-mcp";
const MCP_NAME: &str = "VS Code MCP entry";
/// The widest mode the user MCP file may have: owner read/write only.
const USER_MCP_MODE: u32 = 0o600;
const SERVER_POINTER: &str = "/mcpServers/a2a";

pub fn run(env: &Env) -> Vec<Check> {
    let Some(given) = &env.host.workspace else {
        return vec![Check::new(
            "vscode",
            "VS Code",
            Status::Pass,
            "skipped: pass --workspace <dir> to check VS Code",
        )];
    };
    let Some(ws) = given.canonicalize().ok().filter(|p| p.is_dir()) else {
        return vec![Check::new(
            AGENTS_ID,
            AGENTS_NAME,
            Status::Warn,
            "the workspace is not an existing folder",
        )];
    };
    vec![agents(&ws), mcp(env, &ws)]
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn agents(ws: &Path) -> Check {
    let github = ws.join(".github");
    let linked = is_symlink(&github) || is_symlink(&github.join("agents"));
    let link_note = if linked {
        "; .github or .github/agents is a symlink (an install writes nothing through it)"
    } else {
        ""
    };
    if !github.join("agents").is_dir() {
        let detail = format!(
            "not installed (run `codetypera2a init --vscode --workspace <dir> --yes`){link_note}"
        );
        return Check::new(AGENTS_ID, AGENTS_NAME, Status::Warn, detail);
    }
    let templates: Vec<Template> = AGENTS
        .files()
        .filter_map(|f| {
            Some(Template {
                name: f.path().file_stem()?.to_str()?,
                raw: f.contents_utf8()?,
            })
        })
        .collect();
    let manifest = Manifest::load(&github);
    let mut counts = Counts::default();
    for change in VscodeTarget.agent_files(&templates) {
        let Ok(rel) = change.rel.strip_prefix(".github") else {
            continue;
        };
        counts.add(classify(
            &github,
            &rel.to_string_lossy(),
            change.contents.as_bytes(),
            &manifest,
        ));
    }
    let damaged = manifest.is_corrupt();
    let manifest_note = if damaged {
        "; the manifest is damaged, so stale files cannot be told from edited ones"
    } else {
        ""
    };
    let clean = counts.all_current() && !damaged && !linked;
    let status = if clean { Status::Pass } else { Status::Warn };
    Check::new(
        AGENTS_ID,
        AGENTS_NAME,
        status,
        format!("{}{manifest_note}{link_note}", counts.line()),
    )
}

/// What one MCP file holds for the `a2a` server, compared with what `init` would write.
enum Entry {
    Equal,
    Differs,
    Absent,
    File(ReadFail),
}

impl Entry {
    fn text(&self) -> &'static str {
        match self {
            Entry::Equal => "a2a entry equals what init writes",
            Entry::Differs => {
                "a2a entry differs from what init writes (run `codetypera2a init --vscode`)"
            }
            Entry::Absent => "no a2a entry",
            Entry::File(fail) => fail.reason(),
        }
    }

    fn is_problem(&self) -> bool {
        matches!(
            self,
            Entry::Differs
                | Entry::File(ReadFail::Unreadable | ReadFail::TooLarge | ReadFail::Invalid)
        )
    }
}

fn entry_of(file: &Path, want: &Value) -> Entry {
    let text = match read_text(file, CONFIG_MAX_BYTES) {
        Ok(text) => text,
        Err(fail) => return Entry::File(fail),
    };
    let Ok(value) = parse_strict(&text) else {
        return Entry::File(ReadFail::Invalid);
    };
    match value.pointer(SERVER_POINTER) {
        Some(found) if found == want => Entry::Equal,
        Some(_) => Entry::Differs,
        None => Entry::Absent,
    }
}

/// A note when the user MCP file is a symlink or has a mode wider than 0600 (it can hold tokens of other servers).
fn mode_note(file: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(file).ok()?;
    if meta.file_type().is_symlink() {
        return Some("the user MCP file is a symlink".to_string());
    }
    let mode = meta.permissions().mode() & 0o777;
    (mode & !USER_MCP_MODE != 0)
        .then(|| format!("the user MCP file has mode {mode:04o}, wider than 0600"))
}

fn mcp(env: &Env, ws: &Path) -> Check {
    let want = VscodeTarget.mcp_entry(&env.host.exe).primary.value;
    let user_dir = env.host.home.join(".copilot");
    let user_file = user_dir.join("mcp-config.json");
    let user = entry_of(&user_file, &want);
    let workspace = entry_of(&ws.join(".mcp.json"), &want);
    let mut notes = Vec::new();
    if is_symlink(&user_dir) {
        notes.push("~/.copilot is a symlink".to_string());
    }
    notes.extend(mode_note(&user_file));
    let works = matches!(user, Entry::Equal) || matches!(workspace, Entry::Equal);
    let clean = works && notes.is_empty() && !user.is_problem() && !workspace.is_problem();
    let mut parts = vec![
        format!("~/.copilot/mcp-config.json: {}", user.text()),
        format!("<workspace>/.mcp.json: {}", workspace.text()),
    ];
    parts.extend(notes);
    parts.push("doctor cannot check chat.mcp.workspaceRootConfig.enabled, which VS Code needs for .mcp.json".to_string());
    let status = if clean { Status::Pass } else { Status::Warn };
    Check::new(MCP_ID, MCP_NAME, status, parts.join("; "))
}
