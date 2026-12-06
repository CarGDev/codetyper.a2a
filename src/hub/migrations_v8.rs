//! v7 -> v8: everything the pending-requester, retry and dependency features need, added in one step. Additive only:
//! no column or table is dropped or renamed, so a v7 binary reading the file would still find what it knows. Nothing
//! reads the new objects yet; later units wire them.
use super::migrations::has_column;
use rusqlite::Connection;

/// Objects created identically on a fresh database and by the upgrade, so they cannot drift apart.
pub(super) const OBJECTS: &str = "
CREATE TABLE IF NOT EXISTS task_deps (
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  depends_on TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  created_at TEXT,
  PRIMARY KEY (task_id, depends_on)
);
CREATE INDEX IF NOT EXISTS idx_deps_dep ON task_deps(depends_on);
CREATE INDEX IF NOT EXISTS idx_tasks_release ON tasks(state, released_at);
CREATE INDEX IF NOT EXISTS idx_nudges_pending ON nudges(pending_since) WHERE pending_since IS NOT NULL;
";

/// Columns added to existing tables, as `(table, column, definition)`. Fresh databases declare the same columns, in
/// this order, at the end of their tables.
const NEW_COLUMNS: [(&str, &str, &str); 5] = [
    ("tasks", "dispatch_attempts", "INTEGER NOT NULL DEFAULT 0"),
    ("tasks", "released_at", "TEXT"),
    ("nudges", "pending_since", "TEXT"),
    ("nudges", "reopen_attempts", "INTEGER NOT NULL DEFAULT 0"),
    ("nudges", "reason", "TEXT"),
];

/// A task that already used its one lease retry has used two of the shared budget of attempts; every existing task
/// counts as released so the release sweep never sends it again. Both statements only touch rows still at the column
/// default, so running them again changes nothing, and neither depends on configuration.
const BACKFILL: &str = "
UPDATE tasks SET dispatch_attempts = 2 WHERE lease_retried = 1 AND dispatch_attempts = 0;
UPDATE tasks SET released_at = created_at WHERE released_at IS NULL;
";

pub(super) fn backfill(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(BACKFILL).map_err(|e| e.to_string())
}

/// Adds only what is missing, so a file that already has some of it (a downgraded test fixture) is safe.
pub(super) fn upgrade_v7_to_v8(conn: &Connection) -> Result<(), String> {
    for (table, column, definition) in NEW_COLUMNS {
        if !has_column(conn, table, column) {
            conn.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {definition}"
            ))
            .map_err(|e| e.to_string())?;
        }
    }
    conn.execute_batch(OBJECTS).map_err(|e| e.to_string())?;
    backfill(conn)
}
