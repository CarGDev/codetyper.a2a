//! Schema creation and the stepwise upgrades of the hub database, one step per `user_version`.
use super::backup::{self, BackupOutcome, Publish, Snapshot};
use super::db::exists;
use super::migrations_v8::{self, upgrade_v7_to_v8};
use super::migrations_v9::{self, upgrade_v8_to_v9};
use super::migrations_v10::upgrade_v9_to_v10;
use rusqlite::Connection;
use std::path::Path;

pub(super) fn has_column(conn: &Connection, table: &str, col: &str) -> bool {
    let Ok(mut st) = conn.prepare(&format!("PRAGMA table_info({table})")) else {
        return false;
    };
    st.query_map([], |r| r.get::<_, String>(1))
        .map(|rows| rows.flatten().any(|c| c == col))
        .unwrap_or(false)
}

pub const SCHEMA_VERSION: i64 = 10;

/// The base schema of `a2a_hub.dbml`; `migrations_v8::OBJECTS`, `migrations_v9::OBJECTS` and
/// `migrations_v10::upgrade_v9_to_v10` complete it. Timestamps are fixed-width ISO-8601 UTC text, JSON columns are
/// checked with json_valid(). `events` carries no foreign keys on purpose: it is append-only
/// and best-effort, so tracing can never fail a call.
const SCHEMA: &str = "
CREATE TABLE agents (
  name TEXT PRIMARY KEY,
  card TEXT NOT NULL CHECK (json_valid(card)),
  status TEXT NOT NULL DEFAULT 'active',
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE contexts (
  id TEXT PRIMARY KEY,
  state TEXT NOT NULL DEFAULT 'active',
  root_task_id TEXT,
  metadata TEXT CHECK (metadata IS NULL OR json_valid(metadata)),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT
);
CREATE INDEX idx_contexts_state_updated ON contexts(state, updated_at);
CREATE TABLE tasks (
  id TEXT PRIMARY KEY,
  context_id TEXT NOT NULL REFERENCES contexts(id),
  parent_task_id TEXT REFERENCES tasks(id),
  from_agent TEXT NOT NULL REFERENCES agents(name),
  to_agent TEXT NOT NULL REFERENCES agents(name),
  state TEXT NOT NULL DEFAULT 'submitted',
  status_message TEXT,
  history TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(history)),
  artifacts TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(artifacts)),
  version INTEGER NOT NULL DEFAULT 0,
  priority INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT,
  requester_seen_at TEXT,
  directory TEXT,
  from_directory TEXT,
  from_session TEXT,
  from_session_key TEXT REFERENCES sessions(key),
  claimed_by TEXT,
  lease_expires_at TEXT,
  lease_retried INTEGER NOT NULL DEFAULT 0,
  dispatch_attempts INTEGER NOT NULL DEFAULT 0,
  released_at TEXT,
  size TEXT
);
CREATE INDEX idx_tasks_inbox ON tasks(to_agent, state, priority, created_at);
CREATE INDEX idx_tasks_from ON tasks(from_agent, updated_at);
CREATE INDEX idx_tasks_context ON tasks(context_id, created_at);
CREATE INDEX idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX idx_tasks_state_updated ON tasks(state, updated_at);
CREATE INDEX idx_tasks_lease ON tasks(state, lease_expires_at);
CREATE TABLE sessions (
  key TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(16)))),
  agent TEXT NOT NULL REFERENCES agents(name),
  directory TEXT NOT NULL,
  session_id TEXT NOT NULL,
  tmux_target TEXT,
  status TEXT NOT NULL DEFAULT 'live',
  created_at TEXT NOT NULL,
  last_seen_at TEXT,
  lease_expires_at TEXT,
  ended_at TEXT,
  backend TEXT
);
CREATE UNIQUE INDEX uq_sessions_runtime ON sessions(agent, directory, session_id);
CREATE INDEX idx_sessions_live ON sessions(agent, status, lease_expires_at);
CREATE TABLE nudges (
  key TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id),
  context_id TEXT NOT NULL REFERENCES contexts(id),
  target TEXT NOT NULL,
  kind TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending',
  attempts INTEGER NOT NULL DEFAULT 0,
  next_attempt_at TEXT,
  claimed_by TEXT,
  claim_expires_at TEXT,
  delivered_at TEXT,
  last_error TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  pending_since TEXT,
  reopen_attempts INTEGER NOT NULL DEFAULT 0,
  reason TEXT
);
CREATE INDEX idx_nudges_ready ON nudges(status, next_attempt_at, created_at);
CREATE INDEX idx_nudges_expired_claims ON nudges(status, claim_expires_at);
CREATE INDEX idx_nudges_task ON nudges(task_id, created_at);
CREATE INDEX idx_nudges_context ON nudges(context_id, created_at);
CREATE TABLE hop_allow (
  context_id TEXT PRIMARY KEY REFERENCES contexts(id),
  grants INTEGER NOT NULL DEFAULT 0,
  notified_level INTEGER NOT NULL DEFAULT 0,
  last_continue_msg TEXT,
  updated_at TEXT NOT NULL
);
CREATE TABLE events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT NOT NULL,
  task_id TEXT,
  context_id TEXT,
  kind TEXT NOT NULL,
  agent TEXT,
  session_key TEXT,
  correlation_id TEXT,
  causation_id TEXT,
  detail TEXT,
  tokens_in INTEGER,
  tokens_out INTEGER,
  cost_usd REAL,
  model TEXT,
  source TEXT,
  ref TEXT,
  tokens_cache_read INTEGER,
  tokens_cache_write INTEGER
);
CREATE INDEX idx_events_task ON events(task_id, id);
CREATE INDEX idx_events_context ON events(context_id, id);
CREATE INDEX idx_events_kind_ts ON events(kind, ts);
CREATE INDEX idx_events_correlation ON events(correlation_id, id);
CREATE INDEX idx_events_model ON events(kind, model);
CREATE INDEX idx_events_source_model ON events(kind, source, model);
CREATE UNIQUE INDEX idx_events_source_ref ON events(source, ref) WHERE ref IS NOT NULL;
CREATE TABLE ingest_offsets (
  source TEXT NOT NULL,
  path TEXT NOT NULL,
  byte_offset INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (source, path)
);
";

/// v1 (the original schema, `user_version` 0) -> v2: every table is renamed, recreated from
/// SCHEMA and refilled, with the placeholder agents/contexts the foreign keys need.
const UPGRADE_V1_TO_V2: &str = "
DROP INDEX IF EXISTS idx_tasks_to;
DROP INDEX IF EXISTS idx_tasks_from;
DROP INDEX IF EXISTS idx_tasks_ctx;
DROP INDEX IF EXISTS idx_events_task;
ALTER TABLE agents RENAME TO agents_v1;
ALTER TABLE tasks RENAME TO tasks_v1;
ALTER TABLE sessions RENAME TO sessions_v1;
ALTER TABLE nudges RENAME TO nudges_v1;
ALTER TABLE hop_allow RENAME TO hop_allow_v1;
ALTER TABLE events RENAME TO events_v1;
";

const COPY_V1_TO_V2: &str = "
INSERT INTO agents (name, card, status, created_at, updated_at)
  SELECT name, CASE WHEN json_valid(card) THEN card ELSE '{}' END, 'active', updated_at, updated_at FROM agents_v1;
INSERT OR IGNORE INTO agents (name, card, status, created_at, updated_at)
  SELECT n, '{}', 'active', strftime('%Y-%m-%dT%H:%M:%fZ','now'), strftime('%Y-%m-%dT%H:%M:%fZ','now') FROM (
    SELECT from_agent AS n FROM tasks_v1 UNION SELECT to_agent FROM tasks_v1
    UNION SELECT agent FROM sessions_v1 UNION SELECT 'any');
INSERT INTO contexts (id, state, created_at, updated_at, completed_at)
  SELECT c, CASE WHEN SUM(open) > 0 THEN 'active' ELSE 'completed' END, MIN(ca), MAX(ua),
         CASE WHEN SUM(open) > 0 THEN NULL ELSE MAX(ua) END
  FROM (
    SELECT context_id AS c, CASE WHEN state IN ('completed','failed','canceled','rejected') THEN 0 ELSE 1 END AS open,
           created_at AS ca, updated_at AS ua FROM tasks_v1
    UNION ALL SELECT context_id, 0, strftime('%Y-%m-%dT%H:%M:%fZ','now'), strftime('%Y-%m-%dT%H:%M:%fZ','now')
      FROM hop_allow_v1
    UNION ALL SELECT context_id, 0, created_at, created_at FROM nudges_v1 WHERE context_id IS NOT NULL
  ) GROUP BY c;
INSERT INTO tasks (id, context_id, from_agent, to_agent, state, status_message, history, artifacts, created_at,
                   updated_at, completed_at, requester_seen_at, directory, from_directory, from_session)
  SELECT id, context_id, from_agent, to_agent, state, status_message,
         CASE WHEN json_valid(history) THEN history ELSE '[]' END,
         CASE WHEN json_valid(artifacts) THEN artifacts ELSE '[]' END,
         created_at, updated_at,
         CASE WHEN state IN ('completed','failed','canceled','rejected') THEN updated_at END,
         requester_seen_at, directory, from_directory, from_session FROM tasks_v1;
INSERT INTO sessions (agent, directory, session_id, tmux_target, status, created_at, last_seen_at)
  SELECT agent, directory, session_id, tmux_target, status, created_at, created_at FROM sessions_v1;
INSERT INTO nudges (key, task_id, context_id, target, kind, status, attempts, delivered_at, created_at, updated_at)
  SELECT key, task_id, context_id, target, kind,
         CASE WHEN kind IN ('no-agent','no-session') THEN 'dead' ELSE 'delivered' END, 0,
         CASE WHEN kind IN ('no-agent','no-session') THEN NULL ELSE created_at END, created_at, created_at
  FROM nudges_v1 WHERE context_id IS NOT NULL AND task_id IN (SELECT id FROM tasks);
INSERT INTO hop_allow (context_id, grants, notified_level, last_continue_msg, updated_at)
  SELECT context_id, grants, notified_level, last_continue_msg, strftime('%Y-%m-%dT%H:%M:%fZ','now') FROM hop_allow_v1;
INSERT INTO events (id, ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out, cost_usd)
  SELECT id, ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out, cost_usd FROM events_v1;
DROP TABLE agents_v1; DROP TABLE tasks_v1; DROP TABLE sessions_v1; DROP TABLE nudges_v1;
DROP TABLE hop_allow_v1; DROP TABLE events_v1;
";

/// v2 -> v3: `events.model`, filled from the `$.model` of the usage events written before the column existed.
const UPGRADE_V2_TO_V3: &str = "
ALTER TABLE events ADD COLUMN model TEXT;
CREATE INDEX idx_events_model ON events(kind, model);
";

/// Idempotent: only usage rows without a model whose `detail` is JSON with a non-empty text model are touched.
/// v3 -> v4: `events.source` (NULL reads as opencode), `events.ref` (the tool's own id, unique per source) and the
/// per-file read positions of the transcript ingester.
const UPGRADE_V3_TO_V4: &str = "
ALTER TABLE events ADD COLUMN source TEXT;
ALTER TABLE events ADD COLUMN ref TEXT;
CREATE INDEX idx_events_source_model ON events(kind, source, model);
CREATE UNIQUE INDEX idx_events_source_ref ON events(source, ref) WHERE ref IS NOT NULL;
CREATE TABLE ingest_offsets (
  source TEXT NOT NULL,
  path TEXT NOT NULL,
  byte_offset INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (source, path)
);
";

/// v4 -> v5: `sessions.backend` names the runtime that runs the session (NULL reads as opencode), so the
/// dispatcher looks an agent's live session up in the right backend.
const UPGRADE_V4_TO_V5: &str = "
ALTER TABLE sessions ADD COLUMN backend TEXT;
";

/// v5 -> v6: prompt-cache token counts in their own columns (NULL where the source has none). Claude Code rows of
/// v4/v5 summed cache into `tokens_in`; they are derived from the transcripts, so they and their read positions are
/// dropped and the next ingest rebuilds them exactly. Rows of other sources are untouched.
const UPGRADE_V5_TO_V6: &str = "
ALTER TABLE events ADD COLUMN tokens_cache_read INTEGER;
ALTER TABLE events ADD COLUMN tokens_cache_write INTEGER;
DELETE FROM events WHERE source = 'claude-code';
DELETE FROM ingest_offsets WHERE source = 'claude-code';
";

/// v6 -> v7: a lease on claimed tasks. `lease_expires_at` is fixed-width ISO-8601 UTC text like every other timestamp
/// (NULL = no lease); `lease_retried` counts the one re-dispatch an expired lease gets. The columns are added by
/// `upgrade_v6_to_v7` only when missing, so a file that already has them (a downgraded test fixture) is safe.
const UPGRADE_V6_TO_V7_INDEX: &str = "
CREATE INDEX IF NOT EXISTS idx_tasks_lease ON tasks(state, lease_expires_at);
";

/// Tasks already `working` at upgrade get one lease of the configured length (the same as a claim gets) instead of
/// being failed at once. Only rows without a lease are touched, so running it again changes nothing.
fn grandfather_working() -> String {
    format!(
        "UPDATE tasks SET lease_expires_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '+{} seconds') \
         WHERE state = 'working' AND lease_expires_at IS NULL",
        super::lease_ops::lease_secs()
    )
}

const BACKFILL_MODEL: &str = "
UPDATE events SET model = json_extract(detail, '$.model')
WHERE kind = 'usage' AND model IS NULL AND json_valid(detail)
  AND json_type(detail, '$.model') = 'text' AND json_extract(detail, '$.model') != '';
";

pub(super) fn user_version(conn: &Connection) -> Result<i64, String> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| e.to_string())
}

pub(super) fn table_exists(conn: &Connection, name: &str) -> bool {
    exists(
        conn,
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name = ?",
        &[name],
    )
}

/// The stepwise upgrades of a file that is already v2 or newer; `migrate` has already kept `<db>.bak-v<from>`.
fn upgrade_from(conn: &Connection, from: i64) -> Result<(), String> {
    let run = |sql: &str| conn.execute_batch(sql).map_err(|e| e.to_string());
    if from == 2 {
        run(UPGRADE_V2_TO_V3)?;
        run(BACKFILL_MODEL)?;
    }
    if from <= 3 {
        run(UPGRADE_V3_TO_V4)?;
    }
    if from <= 4 {
        run(UPGRADE_V4_TO_V5)?;
    }
    if from <= 5 {
        run(UPGRADE_V5_TO_V6)?;
    }
    upgrade_v6_to_v7(conn)?;
    upgrade_v7_to_v8(conn)?;
    upgrade_v8_to_v9(conn)?;
    upgrade_v9_to_v10(conn)?;
    run(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
}

fn upgrade_v6_to_v7(conn: &Connection) -> Result<(), String> {
    let run = |sql: &str| conn.execute_batch(sql).map_err(|e| e.to_string());
    if !has_column(conn, "tasks", "lease_expires_at") {
        run("ALTER TABLE tasks ADD COLUMN lease_expires_at TEXT")?;
    }
    if !has_column(conn, "tasks", "lease_retried") {
        run("ALTER TABLE tasks ADD COLUMN lease_retried INTEGER NOT NULL DEFAULT 0")?;
    }
    run(UPGRADE_V6_TO_V7_INDEX)?;
    run(&grandfather_working())
}

/// Bring the file to SCHEMA_VERSION, one step per version. Safe with several processes starting at
/// once: the file is first snapshotted to `<db>.bak-v<version>` (v1 legacy, v2 ... v6) outside any transaction, then
/// the version is re-read inside the write transaction, so only one of them migrates. Foreign keys are off while
/// tables are rebuilt.
pub(super) fn migrate(conn: &Connection, path: &Path) -> Result<(), String> {
    migrate_with(conn, path, &backup::snapshot_into)
}

pub(super) fn migrate_with(
    conn: &Connection,
    path: &Path,
    snapshot: &Snapshot,
) -> Result<(), String> {
    migrate_full(conn, path, snapshot, &backup::publish)
}

/// `migrate` with both the snapshot and the publish step injectable, so their failures can be tested.
pub(super) fn migrate_full(
    conn: &Connection,
    path: &Path,
    snapshot: &Snapshot,
    publisher: &Publish,
) -> Result<(), String> {
    let seen = user_version(conn)?;
    if seen > SCHEMA_VERSION {
        return Err(format!(
            "{} was written by a newer a2a (schema v{seen}; this one knows v{SCHEMA_VERSION}); upgrade codetypera2a instead of opening it with this one",
            path.display()
        ));
    }
    if seen == SCHEMA_VERSION {
        return Ok(());
    }
    backup::sweep_stale_temps(path);
    let label = if seen >= 2 {
        Some(seen)
    } else {
        table_exists(conn, "tasks").then_some(1)
    };
    if let Some(label) = label {
        let outcome = backup::backup(conn, path, label, seen, snapshot, publisher)?;
        if outcome == BackupOutcome::AlreadyThere {
            eprintln!(
                "a2a: keeping the existing {} as is; it is not refreshed",
                backup::backup_path(path, label).display()
            );
        }
    }
    conn.execute_batch("PRAGMA foreign_keys = OFF")
        .map_err(|e| e.to_string())?;
    conn.execute_batch("BEGIN IMMEDIATE")
        .map_err(|e| e.to_string())?;
    let run = || -> Result<(), String> {
        let v = user_version(conn)?;
        if v >= SCHEMA_VERSION {
            return Ok(());
        }
        if v >= 2 {
            return upgrade_from(conn, v);
        }
        let legacy = table_exists(conn, "tasks");
        if legacy {
            conn.execute_batch(UPGRADE_V1_TO_V2)
                .map_err(|e| e.to_string())?;
        }
        conn.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        conn.execute_batch(migrations_v8::OBJECTS)
            .map_err(|e| e.to_string())?;
        conn.execute_batch(migrations_v9::OBJECTS)
            .map_err(|e| e.to_string())?;
        upgrade_v9_to_v10(conn)?;
        if legacy {
            conn.execute_batch(COPY_V1_TO_V2)
                .map_err(|e| e.to_string())?;
            conn.execute_batch(BACKFILL_MODEL)
                .map_err(|e| e.to_string())?;
            conn.execute_batch(&grandfather_working())
                .map_err(|e| e.to_string())?;
            migrations_v8::backfill(conn)?;
        }
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))
            .map_err(|e| e.to_string())
    };
    match run() {
        Ok(()) => conn.execute_batch("COMMIT").map_err(|e| e.to_string()),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(format!("database migration failed: {e}"))
        }
    }
}

/// For tests outside this module that build the file an older binary left behind.
#[cfg(test)]
pub(super) fn strip_v10_for_tests(conn: &Connection) {
    super::migrations_v10::strip_for_tests(conn);
}

#[cfg(test)]
#[path = "../../tests/unit/hub/migrations_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "../../tests/unit/hub/migrations_v10_tests.rs"]
mod v10_tests;
#[cfg(test)]
#[path = "../../tests/unit/hub/migrations_v8_tests.rs"]
mod v8_tests;
#[cfg(test)]
#[path = "../../tests/unit/hub/migrations_v9_tests.rs"]
mod v9_tests;
