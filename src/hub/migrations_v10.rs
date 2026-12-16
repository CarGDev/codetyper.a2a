//! v9 -> v10: the persistence the orchestration engine needs so that operational state lives in the hub and not in
//! a model's memory. Additive only: no column or table is dropped, renamed or rebuilt, so a v9 binary reading the
//! file still finds everything it knows, and every existing task, question and nudge keeps its id and its rows.
//!
//! - `task_executions`: one row per attempt at a task. The task is the logical unit and keeps its id for its whole
//!   life; a retry or a reassignment opens a new attempt and the old one stays for auditing.
//!   `tasks.current_execution_id` names the attempt that may still change the task (the fence).
//! - `task_reports`: the typed result an assignee reports (`report_task_result`), one row per report.
//! - `instructions`: canonical requirements of a task or a context, apart from the conversation, so a requirement
//!   added later survives compaction, retries and reassignment.
//! - `agent_capabilities`: what an agent declares, is denied, or reported from a running session.
//! - `task_questions` gains the structured question (options, category, authority, mechanism) and its delivery.
//! - `nudges` gains acknowledgment and resolution, so "the prompt was sent" is no longer the end of a notification.
//! - `tasks.not_before` delays a retry; `tasks.required_capabilities` and `capability_policy` keep what the
//!   requester asked for, so a reassignment checks the same list.
//! - `events.execution_id` ties a lifecycle event to its attempt.
//!
//! The execution state follows the task state through a trigger, so every writer (the hub, the dispatcher's sweep,
//! a dispatcher message) keeps the two consistent without knowing about executions.
use super::migrations::has_column;
use super::migrations_v10_model as model;
use super::migrations_v10_sync as sync;
use rusqlite::Connection;

/// Run identically on a fresh database and by the upgrade, so the two can never drift apart.
const OBJECTS: &str = "
CREATE TABLE IF NOT EXISTS task_executions (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  attempt INTEGER NOT NULL,
  agent TEXT NOT NULL,
  session_id TEXT,
  backend TEXT,
  state TEXT NOT NULL DEFAULT 'queued' CHECK (state IN
    ('queued','running','waiting_for_input','completed','failed','expired','canceled','released')),
  reason TEXT NOT NULL DEFAULT 'initial',
  previous_execution_id TEXT,
  failure_code TEXT,
  failure_reason TEXT,
  agent_checksum TEXT,
  created_at TEXT NOT NULL,
  started_at TEXT,
  completed_at TEXT,
  UNIQUE (task_id, attempt)
);
CREATE INDEX IF NOT EXISTS idx_executions_session ON task_executions(session_id, state);
CREATE INDEX IF NOT EXISTS idx_executions_agent ON task_executions(agent, state);
CREATE TABLE IF NOT EXISTS task_reports (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  execution_id TEXT,
  agent TEXT NOT NULL,
  outcome TEXT NOT NULL,
  summary TEXT NOT NULL,
  failure_code TEXT,
  recoverable INTEGER,
  side_effects TEXT NOT NULL DEFAULT 'unknown',
  payload TEXT NOT NULL CHECK (json_valid(payload)),
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_reports_task ON task_reports(task_id, created_at);
CREATE TABLE IF NOT EXISTS instructions (
  id TEXT PRIMARY KEY,
  workspace_id TEXT,
  context_id TEXT,
  task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
  agent_id TEXT,
  scope TEXT NOT NULL CHECK (scope IN ('task','context','workspace','agent')),
  directory TEXT,
  key TEXT,
  value TEXT,
  content TEXT NOT NULL,
  created_by TEXT NOT NULL,
  source_message_id TEXT,
  supersedes_id TEXT,
  priority INTEGER NOT NULL DEFAULT 0,
  active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  expires_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_instructions_task ON instructions(task_id, active);
CREATE INDEX IF NOT EXISTS idx_instructions_context ON instructions(context_id, active);
CREATE INDEX IF NOT EXISTS idx_instructions_directory ON instructions(scope, directory, active);
CREATE TABLE IF NOT EXISTS agent_capabilities (
  agent TEXT NOT NULL,
  capability TEXT NOT NULL,
  session_id TEXT NOT NULL DEFAULT '',
  status TEXT NOT NULL CHECK (status IN ('declared','denied','reported')),
  backend TEXT,
  verified_at TEXT,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (agent, capability, session_id)
);
CREATE TRIGGER IF NOT EXISTS trg_task_state_to_execution
AFTER UPDATE OF state ON tasks
WHEN NEW.current_execution_id IS NOT NULL AND NEW.state != OLD.state
BEGIN
  UPDATE task_executions SET
    state = CASE NEW.state
      WHEN 'submitted' THEN 'queued'
      WHEN 'working' THEN 'running'
      WHEN 'input-required' THEN 'waiting_for_input'
      WHEN 'auth-required' THEN 'waiting_for_input'
      WHEN 'verifying' THEN 'waiting_for_input'
      WHEN 'completed' THEN 'completed'
      WHEN 'failed' THEN 'failed'
      ELSE 'canceled' END,
    started_at = CASE WHEN NEW.state = 'working' THEN COALESCE(started_at, NEW.updated_at) ELSE started_at END,
    completed_at = CASE WHEN NEW.state IN ('completed','failed','canceled','rejected') THEN NEW.updated_at END
  WHERE id = NEW.current_execution_id
    AND state NOT IN ('completed','failed','expired','canceled','released');
END;
";

/// Columns added to existing tables, as `(table, column, definition)`.
const NEW_COLUMNS: [(&str, &str, &str); 20] = [
    ("tasks", "current_execution_id", "TEXT"),
    ("tasks", "not_before", "TEXT"),
    ("tasks", "required_capabilities", "TEXT"),
    ("tasks", "capability_policy", "TEXT"),
    ("task_questions", "execution_id", "TEXT"),
    ("task_questions", "category", "TEXT"),
    ("task_questions", "authority", "TEXT"),
    ("task_questions", "options", "TEXT"),
    ("task_questions", "recommended", "TEXT"),
    ("task_questions", "context", "TEXT"),
    ("task_questions", "mechanism", "TEXT NOT NULL DEFAULT 'a2a'"),
    ("task_questions", "native_id", "TEXT"),
    ("task_questions", "dedup_key", "TEXT"),
    ("task_questions", "resolution", "TEXT"),
    ("task_questions", "delivered_at", "TEXT"),
    ("nudges", "acknowledged_at", "TEXT"),
    ("nudges", "resolved_at", "TEXT"),
    ("nudges", "resolution", "TEXT"),
    ("nudges", "reminders", "INTEGER NOT NULL DEFAULT 0"),
    ("events", "execution_id", "TEXT"),
];

const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS idx_questions_dedup ON task_questions(task_id, dedup_key);
CREATE INDEX IF NOT EXISTS idx_nudges_unacknowledged ON nudges(kind, status, acknowledged_at);
CREATE INDEX IF NOT EXISTS idx_events_execution ON events(execution_id, id);
";

fn add_columns(conn: &Connection, columns: &[(&str, &str, &str)]) -> Result<(), String> {
    for (table, column, definition) in columns {
        if !has_column(conn, table, column) {
            conn.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {definition}"
            ))
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Adds only what is missing, so running it again (or on a file that already has part of it) changes nothing.
pub(super) fn upgrade_v9_to_v10(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(OBJECTS).map_err(|e| e.to_string())?;
    add_columns(conn, &NEW_COLUMNS)?;
    conn.execute_batch(INDEXES).map_err(|e| e.to_string())?;
    model::create_tables(conn)?;
    add_columns(conn, &model::COLUMNS)?;
    conn.execute_batch(model::INDEXES)
        .map_err(|e| e.to_string())?;
    sync::install(conn)
}

/// Takes every v10 object away again, so a test can build the file an older binary left behind.
#[cfg(test)]
pub(super) fn strip_for_tests(conn: &Connection) {
    let drop_all = |kind: &str, names: &[&str]| {
        for name in names {
            conn.execute_batch(&format!("DROP {kind} IF EXISTS {name}"))
                .unwrap();
        }
    };
    drop_all("TRIGGER", &sync::TRIGGER_NAMES);
    drop_all(
        "TRIGGER",
        &[sync::DECISION_TRIGGER_NAME, "trg_task_state_to_execution"],
    );
    drop_all("INDEX", &model::INDEX_NAMES);
    drop_all(
        "INDEX",
        &[
            "idx_questions_dedup",
            "idx_nudges_unacknowledged",
            "idx_events_execution",
        ],
    );
    drop_all("TABLE", &model::TABLE_NAMES);
    drop_all(
        "TABLE",
        &[
            "task_executions",
            "task_reports",
            "instructions",
            "agent_capabilities",
        ],
    );
    for (table, column, _) in model::COLUMNS.iter().chain(NEW_COLUMNS.iter()) {
        if super::migrations::table_exists(conn, table) && has_column(conn, table, column) {
            conn.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {column}"))
                .unwrap();
        }
    }
}
