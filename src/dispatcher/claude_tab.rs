//! The tmux window that follows a headless Claude turn. A dispatcher started outside tmux has no pane of its own, so
//! the window goes into the tmux session of a registered interactive pane that is live and working in the task's
//! project. A pane of any other project is never used, and a recorded id is only trusted if tmux lists it.
use super::dispatcher::log;
use crate::hub::project::{project_root, same_project};
use crate::sys::{self, Tab};
use std::collections::HashSet;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;

type Tmux<'a> = &'a dyn Fn(&[&str]) -> Result<String, String>;

pub(super) struct FollowWindow<'a> {
    pub runs: &'a Path,
    /// The dispatcher's own pane; it wins over a registered one when it is in the task's project.
    pub own_pane: Option<String>,
    /// The folder of the task.
    pub dir: &'a str,
    pub name: &'a str,
    pub cmd: &'a str,
}

impl FollowWindow<'_> {
    pub(super) fn open(self, tmux: Tmux) -> Result<Tab, String> {
        match project_pane(self.own_pane.as_deref(), self.runs, self.dir, tmux) {
            Some(pane) => {
                sys::ensure_window_beside(tmux, &pane, &window_name(self.name, self.dir), self.cmd)
            }
            None => Ok(Tab::NotInTmux),
        }
    }
}

/// The window name of an agent in one project. Projects can share a tmux session and a folder name, so the name
/// carries the folder and a short hash of the project root; one project never hides the window of another.
fn window_name(agent: &str, dir: &str) -> String {
    let root = project_root(dir).unwrap_or_default();
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    let tag = hasher.finish() as u16;
    format!("{agent}-{}-{tag:04x}", sys::dir_base(&root))
}

/// Log why a turn has no window; a turn runs the same without one.
pub(super) fn report(agent: &str, outcome: Result<Tab, String>) {
    match outcome {
        Ok(Tab::NotInTmux) => log(&format!(
            "no tmux window for {agent}: not in tmux and no live pane of this project is registered"
        )),
        Ok(_) => {}
        Err(err) => log(&format!(
            "could not open the tmux window for {agent}: {err}"
        )),
    }
}

/// Pane ids recorded for interactive sessions (`<session>.pane`, see `wake`).
fn registered_panes(runs: &Path) -> HashSet<String> {
    let Ok(entries) = std::fs::read_dir(runs) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "pane"))
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .map(|pane| pane.trim().to_string())
        .collect()
}

/// `dir` with symbolic links resolved, as tmux reports folders; unchanged if it cannot be resolved.
fn canonical(dir: &str) -> String {
    std::fs::canonicalize(dir)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| dir.to_string())
}

/// The dispatcher's own pane, else a registered one, as long as tmux lists it and its current folder belongs to the
/// project of `dir`. The dispatcher is shared by all projects, so its own pane may belong to another one. The folder
/// is asked of tmux because pane ids are reused after a server restart.
fn project_pane(own: Option<&str>, runs: &Path, dir: &str, tmux: Tmux) -> Option<String> {
    let registered = registered_panes(runs);
    if own.is_none() && registered.is_empty() {
        return None;
    }
    // `-u` and a printable separator: without a UTF-8 locale tmux rewrites control characters and non-ASCII text.
    // A pane id has no space, so everything after the first one is the path.
    let live = tmux(&[
        "-u",
        "list-panes",
        "-a",
        "-F",
        "#{pane_id} #{pane_current_path}",
    ])
    .ok()?;
    let task_dir = canonical(dir);
    let panes: Vec<&str> = live
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(_, path)| same_project(&task_dir, &canonical(path)))
        .map(|(pane, _)| pane)
        .collect();
    panes
        .iter()
        .find(|pane| own == Some(**pane))
        .or_else(|| panes.iter().find(|pane| registered.contains(**pane)))
        .map(|pane| pane.to_string())
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/claude_tab_tests.rs"]
mod tests;
