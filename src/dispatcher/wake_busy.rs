//! Which interactive Claude Code sessions are in the middle of a turn. A headless turn has a pid file; a session
//! that lives in a tmux pane has none, so its screen is the only sign: Claude Code shows that a turn can be
//! interrupted while one runs. Without this a long turn in a pane looks like silence and its task's lease expires.
use super::wake::{busy, pane_for, screen_of};
use std::collections::HashSet;
use std::path::Path;

/// Sessions with a recorded pane that still exists and shows a running turn. A pane that cannot be read counts as
/// idle: a task is never kept alive on a guess.
pub(super) fn sessions(runs: &Path) -> HashSet<String> {
    let Ok(entries) = std::fs::read_dir(runs) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()?
                .strip_suffix(".pane")
                .map(String::from)
        })
        .filter(|session| {
            pane_for(runs, session)
                .and_then(|pane| screen_of(&pane).ok())
                .is_some_and(|screen| busy(&screen))
        })
        .collect()
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/wake_busy_tests.rs"]
mod tests;
