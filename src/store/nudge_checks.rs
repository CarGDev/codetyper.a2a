//! What the dispatcher checks before it closes an agent's opencode tab.
use super::StoreError;
use rusqlite::Connection;

/// Does `agent` still have an open task in `directory`'s project? Sessions and tabs are one per agent per project, so
/// a task in another folder of the same git project keeps the tab as needed as one in `directory` itself.
pub fn has_pending_tasks_for(
    conn: &Connection,
    agent: &str,
    directory: &str,
) -> Result<bool, StoreError> {
    let mut st = conn.prepare(
        "SELECT DISTINCT directory FROM tasks WHERE to_agent = ? AND directory IS NOT NULL AND state NOT IN ('completed','failed','canceled','rejected')",
    )?;
    let dirs = st.query_map([agent], |r| r.get::<_, String>(0))?;
    for dir in dirs {
        if crate::hub::project::same_project(directory, &dir?) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn has_open_questions_for(conn: &Connection, agent: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM task_questions WHERE asked_by = ? AND state = 'open')",
        [agent],
        |r| r.get(0),
    )?)
}

#[cfg(test)]
#[path = "../../tests/unit/store/nudge_checks_tests.rs"]
mod tests;
