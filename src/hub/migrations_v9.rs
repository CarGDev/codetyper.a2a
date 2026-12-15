//! v8 -> v9: what the harness needs to ask the user less and to spend less on small work. Additive only: one column
//! and one table, so a v8 binary reading the file still finds everything it knows.
//!
//! - `tasks.size` is the requester's own estimate (`trivial`, `small`, `medium`, `large`; NULL = not said). The
//!   dispatcher words the assignee's prompt by it, so a one-line change is not sent through plan, design and tasks.
//! - `task_questions` is the ledger of blocking questions: one row each time an assignee moves its task to
//!   `input-required`, closed by the requester's reply. It bounds how often one task may ask and lets a requester
//!   reuse an answer the user already gave in the same context instead of asking again.
use super::migrations::has_column;
use rusqlite::Connection;

/// Objects created identically on a fresh database and by the upgrade, so they cannot drift apart.
pub(super) const OBJECTS: &str = "
CREATE TABLE IF NOT EXISTS task_questions (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  context_id TEXT NOT NULL,
  asked_by TEXT NOT NULL,
  question TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'open' CHECK (state IN ('open','answered','closed')),
  answer TEXT,
  answered_by TEXT,
  asked_at TEXT NOT NULL,
  answered_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_questions_task ON task_questions(task_id, state);
CREATE INDEX IF NOT EXISTS idx_questions_context ON task_questions(context_id, state, id);
";

/// Adds only what is missing, so a file that already has some of it (a downgraded test fixture) is safe.
pub(super) fn upgrade_v8_to_v9(conn: &Connection) -> Result<(), String> {
    if !has_column(conn, "tasks", "size") {
        conn.execute_batch("ALTER TABLE tasks ADD COLUMN size TEXT")
            .map_err(|e| e.to_string())?;
    }
    conn.execute_batch(OBJECTS).map_err(|e| e.to_string())
}
