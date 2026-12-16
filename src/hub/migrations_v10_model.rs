//! v10, second part: the normalized model of the target schema (workspaces, agent versions and skills, messages and
//! their parts, subscriptions, delivery attempts and receipts, versioned artifacts, report rows, decisions, context
//! summaries, model usage, tool executions) next to the tables that already existed.
//!
//! The JSON columns of `tasks` (`history`, `status_message`, `artifacts`) stay the write path of every existing
//! writer and reader. The normalized rows are kept in step by triggers, so the hub, the dispatcher and any other
//! writer feed them without knowing about them, and neither side can drift. Nothing is dropped: a message's fields
//! that have no column of their own are kept in `messages.metadata`, a part that is not text keeps its whole JSON in
//! `message_parts.content`.
use rusqlite::Connection;

pub(super) const TABLES: &str = "
CREATE TABLE IF NOT EXISTS workspaces (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  directory TEXT NOT NULL UNIQUE,
  description TEXT,
  state TEXT NOT NULL DEFAULT 'active',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS agent_versions (
  id TEXT PRIMARY KEY,
  agent_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  description TEXT,
  system_prompt TEXT,
  backend TEXT,
  model TEXT,
  source_path TEXT,
  checksum TEXT,
  created_at TEXT NOT NULL,
  UNIQUE (agent_id, version)
);
CREATE TABLE IF NOT EXISTS skills (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  description TEXT,
  source_path TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS agent_skills (
  agent_version_id TEXT NOT NULL REFERENCES agent_versions(id) ON DELETE CASCADE,
  skill_id TEXT NOT NULL REFERENCES skills(id),
  created_at TEXT NOT NULL,
  PRIMARY KEY (agent_version_id, skill_id)
);
CREATE TABLE IF NOT EXISTS context_sessions (
  context_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  role TEXT NOT NULL,
  joined_at TEXT NOT NULL,
  left_at TEXT,
  PRIMARY KEY (context_id, session_id)
);
CREATE INDEX IF NOT EXISTS idx_context_sessions_session ON context_sessions(session_id);
CREATE TABLE IF NOT EXISTS messages (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  execution_id TEXT,
  sender_agent_id TEXT,
  sender_session_id TEXT,
  parent_message_id TEXT,
  role TEXT NOT NULL,
  sender_name TEXT,
  kind TEXT NOT NULL DEFAULT 'message',
  sequence INTEGER NOT NULL,
  idempotency_key TEXT UNIQUE,
  metadata TEXT,
  created_at TEXT NOT NULL,
  UNIQUE (task_id, sequence)
);
CREATE INDEX IF NOT EXISTS idx_messages_kind ON messages(task_id, kind);
CREATE TABLE IF NOT EXISTS message_parts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  kind TEXT NOT NULL DEFAULT 'text',
  text TEXT,
  uri TEXT,
  mime_type TEXT,
  content BLOB,
  UNIQUE (message_id, position)
);
CREATE TABLE IF NOT EXISTS task_subscriptions (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  subscriber_agent_id TEXT NOT NULL,
  preferred_session_id TEXT,
  event_kind TEXT NOT NULL,
  active INTEGER NOT NULL DEFAULT 1,
  created_at TEXT NOT NULL,
  deactivated_at TEXT,
  UNIQUE (task_id, subscriber_agent_id, event_kind)
);
CREATE INDEX IF NOT EXISTS idx_subscriptions_agent ON task_subscriptions(subscriber_agent_id, active);
CREATE TABLE IF NOT EXISTS delivery_attempts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  nudge_id TEXT NOT NULL,
  target_session_id TEXT,
  attempt INTEGER NOT NULL,
  status TEXT NOT NULL,
  transport TEXT,
  error_code TEXT,
  error_message TEXT,
  started_at TEXT NOT NULL,
  completed_at TEXT,
  UNIQUE (nudge_id, attempt)
);
CREATE TABLE IF NOT EXISTS message_receipts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  nudge_id TEXT NOT NULL UNIQUE,
  session_id TEXT,
  received_at TEXT NOT NULL,
  acknowledged_at TEXT,
  processed_at TEXT
);
CREATE TABLE IF NOT EXISTS artifacts (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  current_version_id TEXT,
  name TEXT NOT NULL,
  description TEXT,
  kind TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE (task_id, name)
);
CREATE TABLE IF NOT EXISTS artifact_versions (
  id TEXT PRIMARY KEY,
  artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
  execution_id TEXT,
  message_id TEXT,
  previous_version_id TEXT,
  created_by_agent_id TEXT,
  version INTEGER NOT NULL,
  checksum TEXT,
  change_summary TEXT,
  created_at TEXT NOT NULL,
  UNIQUE (artifact_id, version)
);
CREATE TABLE IF NOT EXISTS artifact_parts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  artifact_version_id TEXT NOT NULL REFERENCES artifact_versions(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  kind TEXT NOT NULL DEFAULT 'text',
  text TEXT,
  uri TEXT,
  mime_type TEXT,
  content BLOB,
  checksum TEXT,
  size_bytes INTEGER,
  UNIQUE (artifact_version_id, position)
);
CREATE TABLE IF NOT EXISTS task_report_files (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  report_id TEXT NOT NULL REFERENCES task_reports(id) ON DELETE CASCADE,
  artifact_version_id TEXT,
  path TEXT NOT NULL,
  line_start INTEGER,
  line_end INTEGER,
  change_type TEXT
);
CREATE INDEX IF NOT EXISTS idx_report_files ON task_report_files(report_id);
CREATE INDEX IF NOT EXISTS idx_report_files_path ON task_report_files(path);
CREATE TABLE IF NOT EXISTS task_report_evidence (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  report_id TEXT NOT NULL REFERENCES task_reports(id) ON DELETE CASCADE,
  report_file_id INTEGER,
  kind TEXT NOT NULL,
  description TEXT NOT NULL,
  passed INTEGER,
  confidence REAL,
  verified INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_report_evidence ON task_report_evidence(report_id);
CREATE TABLE IF NOT EXISTS task_report_blockers (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  report_id TEXT NOT NULL REFERENCES task_reports(id) ON DELETE CASCADE,
  blocking_task_id TEXT,
  code TEXT,
  category TEXT,
  description TEXT NOT NULL,
  severity TEXT,
  recoverable INTEGER,
  requires_user_decision INTEGER,
  missing_capabilities TEXT,
  resolved_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_report_blockers ON task_report_blockers(report_id);
CREATE TABLE IF NOT EXISTS decisions (
  id TEXT PRIMARY KEY,
  context_id TEXT NOT NULL,
  task_id TEXT,
  execution_id TEXT,
  agent_id TEXT,
  source_message_id TEXT,
  supersedes_id TEXT,
  question_id INTEGER,
  title TEXT NOT NULL,
  description TEXT NOT NULL,
  rationale TEXT,
  status TEXT NOT NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_decisions_context ON decisions(context_id, status);
CREATE INDEX IF NOT EXISTS idx_decisions_task ON decisions(task_id);
CREATE TABLE IF NOT EXISTS context_summaries (
  id TEXT PRIMARY KEY,
  context_id TEXT NOT NULL,
  task_id TEXT,
  execution_id TEXT,
  agent_id TEXT,
  previous_summary_id TEXT,
  version INTEGER NOT NULL,
  through_event_id INTEGER,
  summary TEXT NOT NULL,
  token_count INTEGER,
  created_at TEXT NOT NULL,
  UNIQUE (context_id, version)
);
CREATE TABLE IF NOT EXISTS model_usage (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  execution_id TEXT,
  session_id TEXT,
  event_id INTEGER NOT NULL UNIQUE,
  provider TEXT,
  model TEXT NOT NULL,
  request_id TEXT,
  idempotency_key TEXT UNIQUE,
  tokens_in INTEGER,
  tokens_out INTEGER,
  tokens_cache_read INTEGER,
  tokens_cache_write INTEGER,
  estimated_cost_microusd INTEGER,
  actual_cost_microusd INTEGER,
  duration_ms INTEGER,
  created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_model_usage_execution ON model_usage(execution_id, created_at);
CREATE INDEX IF NOT EXISTS idx_model_usage_model ON model_usage(model, created_at);
CREATE TABLE IF NOT EXISTS tool_executions (
  id TEXT PRIMARY KEY,
  execution_id TEXT,
  session_id TEXT,
  parent_tool_execution_id TEXT,
  message_id TEXT,
  external_tool_call_id TEXT,
  task_id TEXT,
  agent TEXT,
  tool_name TEXT NOT NULL,
  state TEXT NOT NULL,
  arguments TEXT,
  result TEXT,
  error TEXT,
  started_at TEXT NOT NULL,
  completed_at TEXT,
  duration_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_tool_executions_execution ON tool_executions(execution_id);
CREATE INDEX IF NOT EXISTS idx_tool_executions_tool ON tool_executions(tool_name, state);
CREATE TABLE IF NOT EXISTS execution_checkpoints (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  execution_id TEXT,
  agent TEXT NOT NULL,
  sequence INTEGER NOT NULL,
  completed_steps TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(completed_steps)),
  remaining_steps TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(remaining_steps)),
  evidence TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(evidence)),
  summary TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE (task_id, sequence)
);
CREATE TABLE IF NOT EXISTS task_criteria (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('acceptance','deliverable','constraint')),
  text TEXT NOT NULL,
  check_command TEXT,
  status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','passed','failed','waived')),
  evidence TEXT,
  verified_by TEXT,
  verified_how TEXT,
  verified_at TEXT,
  created_at TEXT NOT NULL,
  UNIQUE (task_id, position)
);
CREATE INDEX IF NOT EXISTS idx_criteria_status ON task_criteria(task_id, status);
CREATE UNIQUE INDEX IF NOT EXISTS uq_tool_executions_external ON tool_executions(session_id, external_tool_call_id)
  WHERE external_tool_call_id IS NOT NULL;
";

/// Columns the target model adds to tables that already existed, as `(table, column, definition)`.
pub(super) const COLUMNS: [(&str, &str, &str); 50] = [
    ("agents", "id", "TEXT"),
    ("agents", "description", "TEXT"),
    ("agents", "mode", "TEXT"),
    ("agents", "source", "TEXT"),
    ("agents", "current_version_id", "TEXT"),
    ("contexts", "workspace_id", "TEXT"),
    ("contexts", "owner_agent_id", "TEXT"),
    ("contexts", "routing_backend", "TEXT"),
    ("contexts", "routing_source", "TEXT"),
    ("contexts", "routing_diagnostic", "TEXT"),
    ("sessions", "agent_version_id", "TEXT"),
    ("sessions", "workspace_id", "TEXT"),
    ("sessions", "previous_session_id", "TEXT"),
    ("sessions", "model", "TEXT"),
    ("tasks", "request_message_id", "TEXT"),
    ("tasks", "status_message_id", "TEXT"),
    ("tasks", "title", "TEXT"),
    ("tasks", "idempotency_key", "TEXT"),
    ("tasks", "deadline_at", "TEXT"),
    ("tasks", "canceled_at", "TEXT"),
    ("tasks", "repairs", "INTEGER NOT NULL DEFAULT 0"),
    ("task_executions", "agent_version_id", "TEXT"),
    ("task_executions", "model", "TEXT"),
    ("task_executions", "claimed_by", "TEXT"),
    ("task_executions", "lease_token", "TEXT"),
    ("task_executions", "lease_expires_at", "TEXT"),
    ("task_executions", "heartbeat_at", "TEXT"),
    (
        "task_executions",
        "dispatch_attempts",
        "INTEGER NOT NULL DEFAULT 0",
    ),
    ("task_executions", "exit_code", "INTEGER"),
    ("task_executions", "release_reason", "TEXT"),
    ("task_executions", "claimed_at", "TEXT"),
    ("task_executions", "released_at", "TEXT"),
    (
        "task_deps",
        "dependency_type",
        "TEXT NOT NULL DEFAULT 'required'",
    ),
    ("task_questions", "question_message_id", "TEXT"),
    ("task_questions", "answer_message_id", "TEXT"),
    ("task_questions", "expires_at", "TEXT"),
    ("task_questions", "escalated_at", "TEXT"),
    ("nudges", "id", "TEXT"),
    ("nudges", "event_id", "INTEGER"),
    ("nudges", "message_id", "TEXT"),
    ("nudges", "subscription_id", "TEXT"),
    ("nudges", "target_agent_id", "TEXT"),
    ("nudges", "priority", "INTEGER NOT NULL DEFAULT 0"),
    ("events", "event_uuid", "TEXT"),
    ("events", "causation_event_id", "INTEGER"),
    ("events", "idempotency_key", "TEXT"),
    ("events", "schema_version", "INTEGER NOT NULL DEFAULT 1"),
    ("events", "recorded_at", "TEXT"),
    ("hop_allow", "last_continue_message_id", "TEXT"),
    ("ingest_offsets", "session_id", "TEXT"),
];

pub(super) const INDEXES: &str = "
CREATE UNIQUE INDEX IF NOT EXISTS uq_agents_id ON agents(id) WHERE id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_tasks_idempotency ON tasks(from_agent, idempotency_key) WHERE idempotency_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_tasks_deadline ON tasks(deadline_at) WHERE deadline_at IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_events_uuid ON events(event_uuid) WHERE event_uuid IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS uq_events_idempotency ON events(idempotency_key) WHERE idempotency_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_events_causation ON events(causation_event_id);
CREATE UNIQUE INDEX IF NOT EXISTS uq_nudges_id ON nudges(id) WHERE id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_questions_expiry ON task_questions(state, expires_at);
";

pub(super) const INDEX_NAMES: [&str; 8] = [
    "uq_agents_id",
    "uq_tasks_idempotency",
    "idx_tasks_deadline",
    "uq_events_uuid",
    "uq_events_idempotency",
    "idx_events_causation",
    "uq_nudges_id",
    "idx_questions_expiry",
];

pub(super) const TABLE_NAMES: [&str; 22] = [
    "agent_skills",
    "skills",
    "agent_versions",
    "workspaces",
    "context_sessions",
    "message_parts",
    "messages",
    "task_subscriptions",
    "delivery_attempts",
    "message_receipts",
    "artifact_parts",
    "artifact_versions",
    "artifacts",
    "task_report_files",
    "task_report_evidence",
    "task_report_blockers",
    "decisions",
    "context_summaries",
    "model_usage",
    "tool_executions",
    "execution_checkpoints",
    "task_criteria",
];

pub(super) fn create_tables(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(TABLES).map_err(|e| e.to_string())
}
