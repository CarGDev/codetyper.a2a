//! The Claude Code target: the agents and commands `init` embeds, converted to Claude Code's format
//! (see `convert`), and the MCP servers in the user-scope config. Nothing here touches opencode.
use super::convert;
use crate::cli::{AGENTS, CLAUDE_MOD, COMMANDS, default_mcp_servers, install, which};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Where Claude Code keeps its files: the config dir (agents, commands) and the JSON that holds the
/// user-scope MCP servers. That file is `<dir>/.claude.json` when `CLAUDE_CONFIG_DIR` is set and
/// `~/.claude.json` otherwise (checked against `claude mcp add --scope user`).
#[derive(Debug, PartialEq)]
pub struct Dirs {
    pub root: PathBuf,
    pub mcp_file: PathBuf,
}

pub struct Opts {
    pub force: bool,
    /// `update`: refresh the markdown only, leave the MCP config alone.
    pub md_only: bool,
    /// Make the orchestrator Claude Code's main agent (`init --no-default-agent` turns it off).
    pub default_agent: bool,
}

/// `--claude-dir` beats `CLAUDE_CONFIG_DIR`, which beats `~/.claude`.
pub fn resolve_dirs(flag: Option<PathBuf>, env: Option<PathBuf>, home: &Path) -> Dirs {
    let default = home.join(".claude");
    let env_set = env.is_some();
    let root = flag.or(env).unwrap_or_else(|| default.clone());
    let mcp_file = if root == default && !env_set {
        home.join(".claude.json")
    } else {
        root.join(".claude.json")
    };
    Dirs { root, mcp_file }
}

pub fn dirs_from(args: &[String]) -> Result<Dirs, String> {
    let flag = match args.iter().position(|a| a == "--claude-dir") {
        Some(i) => Some(
            args.get(i + 1)
                .map(PathBuf::from)
                .ok_or("--claude-dir needs a path")?,
        ),
        None => None,
    };
    let env = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or("HOME is not set")?;
    Ok(resolve_dirs(flag, env, &home))
}

mod manifest;
mod mcp;
mod plugin;
#[cfg(test)]
#[path = "../../../tests/unit/targets/claude/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "../../../tests/unit/targets/claude/tests_run.rs"]
mod tests_run;

pub use manifest::*;
pub use mcp::*;
pub use plugin::*;

fn sync_line(what: &str, s: &Synced, place: &Path) -> String {
    format!(
        "{what}: {} written, {} up to date, {} kept -> {}",
        s.written,
        s.current,
        s.kept.len(),
        place.display()
    )
}

/// The whole Claude Code install; the returned lines are for the user. Files we wrote before are
/// refreshed when a release changes them; files the user edited are kept (`force` replaces them).
pub fn run(dirs: &Dirs, exe: &Path, opts: &Opts, claude: Runner) -> Result<Vec<String>, String> {
    let mut manifest = Manifest::load(&dirs.root);
    let mut lines = Vec::new();
    if manifest.is_corrupt() {
        // behaviour is unchanged on purpose: without a readable manifest an edited file counts as a legacy install
        lines.push(
            "warning: the install manifest is damaged; edited files are treated as legacy"
                .to_string(),
        );
    }
    let md = install_markdown(&dirs.root, &mut manifest, opts.force)?;
    lines.push(sync_line("agents and commands", &md, &dirs.root));
    lines.extend(super::guarded::sync_all(
        &dirs.root,
        &mut manifest,
        opts.force,
    ));
    let mut kept = md.kept;
    let mut replaced = md.replaced;
    if opts.md_only {
        manifest.save(&dirs.root)?;
        lines.push("--md-only: only markdown refreshed".into());
        lines.extend(kept_line(&kept));
        lines.extend(replaced.iter().map(|r| format!("replaced {r}")));
        return Ok(lines);
    }
    let pane = install_pane(dirs, &mut manifest, opts.force)?;
    lines.push(sync_line("a2a pane mod", &pane, &marketplace_dir(dirs)));
    kept.extend(pane.kept);
    replaced.extend(pane.replaced);
    manifest.save(&dirs.root)?;
    lines.extend(kept_line(&kept));
    lines.push(register_mcp(&dirs.mcp_file, exe, opts.force)?);
    let default_agent = opts.default_agent && dirs.root.join("agents/orchestrator.md").is_file();
    lines.extend(super::settings::install_with(
        &dirs.root.join("settings.json"),
        exe,
        default_agent,
    )?);
    lines.extend(setup_plugin(dirs, exe, claude));
    lines.extend(replaced.iter().map(|r| format!("replaced {r}")));
    Ok(lines)
}

fn kept_line(kept: &[String]) -> Option<String> {
    (!kept.is_empty()).then(|| format!("kept {} file(s) that differ from this release (edited, or installed before updates were tracked); `init --claude --force` replaces them: {}", kept.len(), kept.join(", ")))
}
