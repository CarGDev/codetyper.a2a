//! Is Claude Code work still going when an opencode exits? The shutdown of the last opencode must not
//! take the dispatcher or the `a2a-status` window down while a Claude turn is running or a task is open
//! for an agent that runs on the Claude backend.
use crate::{hub::db, sys};
use rusqlite::Connection;
use std::path::Path;

const OPEN_TASK_ON_CLAUDE: &str = "SELECT 1 FROM tasks t JOIN sessions s ON s.agent = t.to_agent \
     WHERE t.state IN ('submitted','working','input-required','auth-required') \
     AND s.backend = 'claude' AND s.status = 'live' LIMIT 1";

/// A `<session>.pid` file in `runs` whose process is alive. Stale files are ignored, never deleted here.
fn live_turn_in(runs: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(runs) else {
        return false;
    };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pid"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| t.trim().parse::<u32>().ok())
        .any(sys::pid_alive)
}

fn open_task_on_claude(conn: &Connection) -> bool {
    conn.query_row(OPEN_TASK_ON_CLAUDE, [], |_| Ok(())).is_ok()
}

/// True when a Claude turn is alive in `runs` or `conn` has an open task for a live Claude-backend session.
pub fn claude_work_live_in(conn: Option<&Connection>, runs: &Path) -> bool {
    live_turn_in(runs) || conn.is_some_and(open_task_on_claude)
}

/// [`claude_work_live_in`] over this setup's hub database and runs folder.
pub fn claude_work_live() -> bool {
    let conn = db::open(&crate::paths::db_path()).ok();
    claude_work_live_in(conn.as_ref(), &crate::paths::claude_runs_dir())
}

#[cfg(test)]
#[path = "../../tests/unit/launcher/live_work_tests.rs"]
mod tests;
