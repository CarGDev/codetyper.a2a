use rusqlite::Connection;
use super::StoreError;

pub fn has_pending_tasks_for(conn: &Connection, agent: &str, directory: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM tasks WHERE to_agent = ? AND directory = ? AND state NOT IN ('completed','failed','canceled','rejected'))",
        [agent, directory],
        |r| r.get(0),
    )?)
}

pub fn has_open_questions_for(conn: &Connection, agent: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM task_questions WHERE asked_by = ? AND state = 'open')",
        [agent],
        |r| r.get(0),
    )?)
}
