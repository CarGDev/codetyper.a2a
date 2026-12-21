//! `help` and `init` commands.
use include_dir::{Dir, include_dir};
use std::path::{Path, PathBuf};

/// Agent templates, embedded at build time so install does not depend on the repo path.
pub(crate) static AGENTS: Dir = include_dir!("$CARGO_MANIFEST_DIR/agents");
pub(crate) static COMMANDS: Dir = include_dir!("$CARGO_MANIFEST_DIR/commands");
/// Skills installed next to the agents (`<config>/skills/<name>/SKILL.md`), one folder per skill.
pub(crate) static SKILLS: Dir = include_dir!("$CARGO_MANIFEST_DIR/templates/skills");
/// Every file under `plugins/` at compile time, including any local `node_modules` (see `plugin_embed`).
static PLUGINS: Dir = include_dir!("$CARGO_MANIFEST_DIR/plugins");
/// The Claude Code pane mod (lives under `plugins/` but belongs to Claude Code, never to opencode).
pub(crate) static CLAUDE_MOD: Dir = include_dir!("$CARGO_MANIFEST_DIR/plugins/claude-a2a");
pub(crate) const CLAUDE_MOD_DIR: &str = "claude-a2a";
static POLICY: &str = include_str!("../../model-policy.json");
static PROTOCOL: &str = include_str!("../../a2a/PROTOCOL.md");

mod diff;
mod diff_config;
#[cfg(test)]
#[path = "../../tests/unit/cli/diff_tests.rs"]
mod diff_tests;
mod diff_text;
mod help;
mod init;
mod mcp;
mod plugin_deps;
mod plugin_embed;
mod plugin_register;
mod policy;
mod policy_backups;
mod refresh;
#[cfg(test)]
#[path = "../../tests/unit/cli/tests.rs"]
mod tests;
mod vscode;
mod vscode_common;
mod vscode_uninstall;

pub use help::*;
pub use init::*;
pub use mcp::*;
pub use vscode_uninstall::uninstall_vscode;

pub(super) fn config_dir(args: &[String]) -> Result<PathBuf, String> {
    match args.iter().position(|a| a == "--dir") {
        Some(i) => args
            .get(i + 1)
            .map(PathBuf::from)
            .ok_or_else(|| "--dir needs a path".to_string()),
        None => Ok(crate::paths::config_dir()),
    }
}

/// Every embedded file under `dir`, with its path relative to the embedded root.
pub(super) fn embedded_files<'a>(dir: &'a Dir<'a>, out: &mut Vec<(PathBuf, &'a [u8])>) {
    out.extend(dir.files().map(|f| (f.path().to_path_buf(), f.contents())));
    for sub in dir.dirs() {
        embedded_files(sub, out);
    }
}

/// Write `contents` to `target` unless it exists (and `force` is off). Returns whether it wrote.
pub(crate) fn install(target: &Path, contents: &[u8], force: bool) -> Result<bool, String> {
    if target.exists() && !force {
        return Ok(false);
    }
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(target, contents)
        .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    Ok(true)
}

/// The path to register in opencode.jsonc: the one the user invoked (e.g. /opt/homebrew/bin/...),
/// not the resolved target, so it survives `brew upgrade` (which replaces the versioned Cellar dir).
pub(crate) fn stable_exe() -> PathBuf {
    let invoked = std::env::args_os().next().map(PathBuf::from);
    let abs = invoked.and_then(|p| {
        if p.components().count() > 1 {
            if p.is_absolute() {
                Some(p)
            } else {
                std::env::current_dir().ok().map(|d| d.join(p))
            }
        } else {
            which(&p.to_string_lossy())
        }
    });
    abs.filter(|p| p.is_file())
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from("codetypera2a"))
}

/// First `name` found on PATH.
pub(crate) fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}
