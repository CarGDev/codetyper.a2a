//! The write engine of the VS Code install: what would change (`plan`) and, only when asked, changing it (`apply`).
//! Library only; the command comes later. Rules, all enforced here and tested:
//!  - a dry run (`yes` false) writes nothing
//!  - files are written to a temp file in the same folder, synced, then renamed over the target (a failure leaves the old
//!    file and removes the temp file); modes are 0644 for agent files and the workspace `.mcp.json`, 0600 for the user's
//!    `~/.copilot/mcp-config.json`
//!  - nothing is written through or over a symlink, and no folder is created below one; targets are only inside the
//!    workspace or `<home>/.copilot`
//!  - an agent file the user edited is kept (stale/edited rule of `stale.rs` against the manifest); `force` replaces it
//!    after a `<name>.bak-<UTC>` backup that never overwrites an older one
//!  - what was written is recorded in `<workspace>/.github/.a2a-manifest.json` (the Claude manifest type)
use super::atomic::{Rename, backup, write_atomic};
use super::claude::{MANIFEST, Manifest, hash};
use super::target::{FileChange, Target, Template, VscodeTarget};
use crate::stale::{FileState, classify};
use std::path::{Component, Path, PathBuf};

const GITHUB_DIR: &str = ".github";
const AGENT_MODE: u32 = 0o644;
const USER_MCP_MODE: u32 = 0o600;
/// The only user-level folder this module may create or write in.
const USER_DIR: &str = ".copilot";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpTarget {
    /// `<home>/.copilot/mcp-config.json`: always read by the Copilot harness.
    User,
    /// `<workspace>/.mcp.json`: read only with the experimental `chat.mcp.workspaceRootConfig.enabled` setting.
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Create,
    Update,
    Unchanged,
    /// Edited by the user: kept unless `force`. The text says so in one line.
    KeepEdited(String),
    Refused(String),
}

#[derive(Debug, Clone)]
pub struct Planned {
    pub path: PathBuf,
    pub kind: Kind,
    pub action: Action,
    pub outside_workspace: bool,
    contents: String,
    mode: u32,
    /// The folder this file must stay inside.
    root: PathBuf,
    /// Hash of the file as the plan saw it (`None`: it was not there). `apply` refuses the item if it changed since.
    before: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub workspace: PathBuf,
    pub items: Vec<Planned>,
    pub notes: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub written: usize,
    pub kept: usize,
    pub refused: usize,
    pub backups: Vec<PathBuf>,
    /// Existing user MCP files whose mode was wider than 0600 and was tightened (the content is not rewritten).
    pub tightened: usize,
}

/// An install that stopped part-way: what happened until then is in `partial` and the manifest records it.
#[derive(Debug)]
pub struct ApplyError {
    pub message: String,
    pub partial: Report,
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// True when no component of `rel` can leave its folder.
fn is_inside(rel: &Path) -> bool {
    rel.components().all(|c| matches!(c, Component::Normal(_)))
}

/// Why `path` (below `root`) may not be written: a symlink or a non-folder on the way, or a non-file at the end. A path
/// that is not inside `root` is blocked too (fail closed).
pub(crate) fn blocked(root: &Path, path: &Path, is_file: bool) -> Option<String> {
    let Some(rel) = path.strip_prefix(root).ok().filter(|r| is_inside(r)) else {
        return Some("the target is outside the allowed folder".to_string());
    };
    if rel.as_os_str().is_empty() {
        return Some("the target is the allowed folder itself, not a file in it".to_string());
    }
    let mut here = root.to_path_buf();
    for part in rel.components() {
        here.push(part);
        let Ok(meta) = std::fs::symlink_metadata(&here) else {
            return None;
        };
        if meta.file_type().is_symlink() {
            return Some("a symlink is in the way; nothing is written through it".to_string());
        }
        let must_be_file = is_file && here == path;
        if (must_be_file && !meta.is_file()) || (!must_be_file && !meta.is_dir()) {
            return Some(
                "something that is not a regular file or folder is in the way".to_string(),
            );
        }
    }
    None
}

fn outside_path_reason(root: &Path, path: &Path) -> Option<String> {
    let inside = path.strip_prefix(root).ok().is_some_and(is_inside);
    (!inside).then(|| "the target is outside the allowed folder".to_string())
}

fn agent_item(ws: &Path, change: &FileChange, manifest: &Manifest) -> Planned {
    let damaged = manifest.is_corrupt();
    let path = ws.join(&change.rel);
    let mut item = Planned {
        path: path.clone(),
        kind: Kind::Agent,
        action: Action::Create,
        outside_workspace: false,
        contents: change.contents.clone(),
        mode: AGENT_MODE,
        root: ws.to_path_buf(),
        before: snapshot(&path),
    };
    if let Some(why) = outside_path_reason(ws, &path).or_else(|| blocked(ws, &path, true)) {
        item.action = Action::Refused(why);
        return item;
    }
    let github = ws.join(GITHUB_DIR);
    let rel = path
        .strip_prefix(&github)
        .map(|r| r.to_string_lossy().into_owned());
    item.action = match rel {
        Err(_) => Action::Refused("an agent file must live under .github".to_string()),
        Ok(rel) => match classify(&github, &rel, change.contents.as_bytes(), manifest) {
            FileState::Missing => Action::Create,
            FileState::Current => Action::Unchanged,
            FileState::Stale => Action::Update,
            FileState::Unreadable => Action::Refused(
                "the existing file cannot be read; it is left alone".to_string(),
            ),
            FileState::Edited if damaged => Action::KeepEdited(
                "kept: the manifest is damaged, so it cannot be told from your edits (--force replaces it after a backup)"
                    .to_string(),
            ),
            FileState::Edited => Action::KeepEdited(
                "edited by you, kept (--force replaces it after a backup)".to_string(),
            ),
        },
    };
    item
}

/// What `apply` compares with right before it writes: the hash of the file's bytes, `None` when it is not there. A file
/// that cannot be read gets a hash no real content has, so it never matches a later read.
fn snapshot(path: &Path) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => Some(hash(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some("unreadable".to_string()),
    }
}

/// The text of an existing file. Only "not there" is `None`: a file that cannot be read (permissions, not UTF-8, a
/// folder) is refused, never planned as new, so it can never be replaced without a backup.
fn read_existing(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("the existing file cannot be read as text; it is left alone".to_string()),
    }
}

fn mcp_item(ws: &Path, home: &Path, exe: &Path, which: McpTarget) -> Planned {
    let (root, path, mode, outside) = match which {
        McpTarget::User => (
            // the root is the home folder, so every check (plan and write time) also sees a symlinked ~/.copilot
            home.to_path_buf(),
            home.join(USER_DIR).join("mcp-config.json"),
            USER_MCP_MODE,
            true,
        ),
        McpTarget::Workspace => (ws.to_path_buf(), ws.join(".mcp.json"), AGENT_MODE, false),
    };
    let mut item = Planned {
        path: path.clone(),
        kind: Kind::Mcp,
        action: Action::Create,
        outside_workspace: outside,
        contents: String::new(),
        mode,
        root: root.clone(),
        before: snapshot(&path),
    };
    if let Some(why) = blocked(&root, &path, true) {
        item.action = Action::Refused(why);
        return item;
    }
    let existing = match read_existing(&path) {
        Ok(text) => text,
        Err(why) => {
            item.action = Action::Refused(why);
            return item;
        }
    };
    match super::mcp_merge::merge(existing.as_deref(), exe.to_str().unwrap_or_default()) {
        Err(why) => item.action = Action::Refused(why),
        Ok(text) => {
            item.action = match existing {
                None => Action::Create,
                Some(old) if old == text => Action::Unchanged,
                Some(_) => Action::Update,
            };
            item.contents = text;
        }
    }
    item
}

/// What an install of `templates` plus the hub entry would do. Reads only. The workspace and the home must be existing
/// folders; `exe` must be absolute (the caller checks it exists).
pub fn plan(
    workspace: &Path,
    home: &Path,
    exe: &Path,
    which: McpTarget,
    templates: &[Template],
) -> Result<Plan, String> {
    let ws = workspace
        .canonicalize()
        .ok()
        .filter(|p| p.is_dir())
        .ok_or("the workspace is not an existing folder")?;
    let home = home
        .canonicalize()
        .ok()
        .filter(|p| p.is_dir())
        .ok_or("the home folder is not an existing folder")?;
    if !exe.is_absolute() || exe.to_str().is_none() {
        return Err("the hub command must be an absolute UTF-8 path".to_string());
    }
    let manifest = Manifest::load(&ws.join(GITHUB_DIR));
    let mut items: Vec<Planned> = VscodeTarget
        .agent_files(templates)
        .iter()
        .map(|change| agent_item(&ws, change, &manifest))
        .collect();
    items.push(mcp_item(&ws, &home, exe, which));
    let mut notes = Vec::new();
    if manifest.is_corrupt() {
        notes.push("the manifest .github/.a2a-manifest.json is damaged: existing agent files that differ are kept, and the manifest is left as it is unless you use --force".to_string());
    }
    if which == McpTarget::Workspace {
        notes.push("VS Code reads .mcp.json only when the experimental setting chat.mcp.workspaceRootConfig.enabled is on; turn it on yourself, this tool never edits VS Code settings".to_string());
    }
    Ok(Plan {
        workspace: ws,
        items,
        notes,
    })
}

/// Create `dir` and its missing parents, never below a symlink, never above `root`.
fn ensure_dir(root: &Path, dir: &Path) -> Result<(), String> {
    let rel = dir
        .strip_prefix(root)
        .ok()
        .filter(|r| is_inside(r))
        .ok_or("folder outside the allowed root")?;
    if std::fs::symlink_metadata(root).is_err() {
        std::fs::create_dir(root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    }
    let mut here = root.to_path_buf();
    for part in rel.components() {
        here.push(part);
        match std::fs::symlink_metadata(&here) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(format!("{} is not a plain folder", here.display())),
            Err(_) => std::fs::create_dir(&here)
                .map_err(|e| format!("cannot create {}: {e}", here.display()))?,
        }
    }
    Ok(())
}

pub fn apply(plan: &Plan, yes: bool, force: bool) -> Result<Report, ApplyError> {
    apply_with(plan, yes, force, &|from, to| std::fs::rename(from, to))
}

/// `apply` with the rename step given, so a test can make it fail. A failure part-way still saves the manifest for
/// what was written and returns that report inside the error.
pub fn apply_with(
    plan: &Plan,
    yes: bool,
    force: bool,
    rename: Rename,
) -> Result<Report, ApplyError> {
    let mut report = Report::default();
    if !yes {
        return Ok(report);
    }
    let github = plan.workspace.join(GITHUB_DIR);
    let manifest_path = github.join(MANIFEST);
    let preflight = Manifest::check_writable(&github)
        .and_then(|()| blocked(&plan.workspace, &manifest_path, true).map_or(Ok(()), Err));
    if let Err(message) = preflight {
        return Err(ApplyError {
            message,
            partial: report,
        });
    }
    let mut manifest = Manifest::load(&github);
    // a damaged manifest is only replaced on purpose
    let may_save = !manifest.is_corrupt() || force;
    let mut changed = false;
    let outcome = write_items(
        plan,
        force,
        rename,
        &mut report,
        &mut manifest,
        &mut changed,
    );
    let saved = if changed && may_save {
        manifest.save(&github)
    } else {
        Ok(())
    };
    match (outcome, saved) {
        (Ok(()), Ok(())) => Ok(report),
        (Err(message), _) | (Ok(()), Err(message)) => Err(ApplyError {
            message,
            partial: report,
        }),
    }
}

/// Mode of a user MCP file we found unchanged: only ever tightened, never widened, content untouched.
fn tighten(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.permissions().mode() & 0o077 == 0 {
        return false;
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(USER_MCP_MODE)).is_ok()
}

fn write_items(
    plan: &Plan,
    force: bool,
    rename: Rename,
    report: &mut Report,
    manifest: &mut Manifest,
    changed: &mut bool,
) -> Result<(), String> {
    let github = plan.workspace.join(GITHUB_DIR);
    for item in &plan.items {
        let replace_edited = force && matches!(item.action, Action::KeepEdited(_));
        match &item.action {
            Action::Refused(_) => report.refused += 1,
            Action::KeepEdited(_) if !force => report.kept += 1,
            Action::Unchanged => {
                if item.kind == Kind::Agent && record(manifest, &github, item) {
                    *changed = true;
                }
                let user_file = item.kind == Kind::Mcp && item.mode == USER_MCP_MODE;
                if user_file
                    && blocked(&item.root, &item.path, true).is_none()
                    && tighten(&item.path)
                {
                    report.tightened += 1;
                }
            }
            Action::Create | Action::Update | Action::KeepEdited(_) => {
                // refuse what moved on since the plan: the user may have edited it, or it may have become unreadable
                let unchanged_since_plan = snapshot(&item.path) == item.before;
                if blocked(&item.root, &item.path, true).is_some() || !unchanged_since_plan {
                    report.refused += 1;
                    continue;
                }
                if replace_edited {
                    report.backups.push(backup(&item.path)?);
                }
                let parent = item.path.parent().ok_or("target has no folder")?;
                ensure_dir(&item.root, parent)?;
                write_atomic(&item.path, item.contents.as_bytes(), item.mode, rename)?;
                report.written += 1;
                if item.kind == Kind::Agent && record(manifest, &github, item) {
                    *changed = true;
                }
            }
        }
    }
    Ok(())
}

/// Remember the hash of the content we wrote (or found current). True when the manifest changed.
fn record(manifest: &mut Manifest, github: &Path, item: &Planned) -> bool {
    let Ok(rel) = item.path.strip_prefix(github) else {
        return false;
    };
    let rel = rel.to_string_lossy().into_owned();
    let new = hash(item.contents.as_bytes());
    if manifest.recorded(&rel) == Some(new.as_str()) {
        return false;
    }
    manifest.record(&rel, new);
    true
}

/// The recorded agent files that are still exactly what we wrote: the ones an uninstall may delete. Edited, missing
/// and symlinked files are never listed.
pub fn removable(workspace: &Path) -> Vec<PathBuf> {
    let github = workspace.join(GITHUB_DIR);
    let manifest = Manifest::load(&github);
    manifest
        .paths()
        .filter(|rel| {
            rel.starts_with("agents/") && rel.ends_with(".agent.md") && is_inside(Path::new(rel))
        })
        .filter_map(|rel| {
            let path = github.join(rel);
            // no symlink anywhere below the workspace, and a regular file at the end
            blocked(workspace, &path, true).is_none().then_some(())?;
            std::fs::symlink_metadata(&path)
                .ok()
                .filter(|m| m.is_file())?;
            let bytes = std::fs::read(&path).ok()?;
            (manifest.recorded(rel) == Some(hash(&bytes).as_str())).then_some(path)
        })
        .collect()
}

#[cfg(test)]
#[path = "../../tests/unit/targets/vscode_install_safety_tests.rs"]
mod safety_tests;
#[cfg(test)]
#[path = "../../tests/unit/targets/vscode_install_tests.rs"]
mod tests;
