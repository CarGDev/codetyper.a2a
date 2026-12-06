//! Which tools a headless turn of an agent may use, from the installed agent file (see `claude_permissions`), and
//! where that file is. Methods of `ClaudeBackend`, kept apart so `claude_backend.rs` stays small.
use super::claude_backend::{ClaudeBackend, allowed_tools};
use super::dispatcher::log;
use crate::paths;
use std::path::{Path, PathBuf};

impl ClaudeBackend {
    /// The allow list of one turn: the installed agent file's tools, the hub, and whatever the current release's
    /// file has (hub, `Agent(...)` list) that a stale installed one lacks. A file we wrote and nobody edited is
    /// refreshed on the way; any other is kept with a warning, once.
    pub(super) fn allowed_for(&self, agent: &str, dir: Option<&str>) -> Vec<String> {
        self.allowed_in(&paths::claude_dir(), agent, dir)
    }

    /// `allowed_for` with the Claude config folder (and its manifest) given.
    pub(super) fn allowed_in(&self, root: &Path, agent: &str, dir: Option<&str>) -> Vec<String> {
        use super::claude_permissions::{Check, check_agent_file, extend_allowed};
        let installed_at = self.agent_file(agent, dir);
        let text = installed_at
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok());
        let mut tools = allowed_tools(text.as_deref());
        let Some(path) = installed_at else {
            return tools;
        };
        let current = crate::targets::claude::current_agent_file(agent);
        let (missing, verdict) = match check_agent_file(root, agent, &path, current.as_deref()) {
            Check::Fine => return tools,
            Check::Refreshed(m) => (m, "refreshed from the current release"),
            Check::Kept(m) => (
                m,
                "kept (edited, from a project, or not installed by init): add the entries to its `tools:` line or run `init --claude --force`",
            ),
        };
        extend_allowed(&mut tools, &missing);
        let note = format!(
            "claude agent file {} lacks {}; {verdict}; the turn is still allowed them",
            path.display(),
            missing.join(", ")
        );
        if self.warned.lock().unwrap().insert(note.clone()) {
            log(&note);
        }
        tools
    }

    /// The agent file Claude Code will use: the project's first, then the user's.
    pub(super) fn agent_file(&self, name: &str, dir: Option<&str>) -> Option<PathBuf> {
        let project = dir.map(|d| {
            Path::new(d)
                .join(".claude")
                .join("agents")
                .join(format!("{name}.md"))
        });
        let user = paths::claude_dir()
            .join("agents")
            .join(format!("{name}.md"));
        project.into_iter().chain([user]).find(|p| p.is_file())
    }
}
