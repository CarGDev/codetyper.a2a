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
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_panes_or_with_panes_that_are_gone_has_no_busy_session() {
        let dir = std::env::temp_dir().join(format!("a2a-wake-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(sessions(&dir).is_empty(), "no folder");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ses-1.pane"), "%999999999").unwrap();
        std::fs::write(dir.join("ses-2.pid"), "1").unwrap();
        assert!(
            sessions(&dir).is_empty(),
            "a pane that does not exist is not a running turn"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_screen_counts_as_busy_only_while_it_offers_to_interrupt() {
        assert!(busy("Thinking... (esc to interrupt)"));
        assert!(!busy("> \n  bypass permissions on"));
    }
}
