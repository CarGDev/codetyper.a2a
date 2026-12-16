//! v10, third part: the triggers that keep the normalized model in step with what every writer already writes, and
//! the one-time fill for rows that existed before. A trigger never reads text an agent could shape into SQL (values
//! are only copied), guards every `json_extract` on a column without a JSON check, and only ever adds rows or fills
//! its own columns, so a writer that knows nothing about the model cannot be broken by it.
use rusqlite::Connection;

const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ','now')";
const NEW_ID: &str = "lower(hex(randomblob(16)))";

/// `history` of the changed task as rows of `messages` and `message_parts`. A message that is already there is left
/// alone (history only grows), so this is safe to run on every change.
const MESSAGES_FROM_HISTORY: &str = "
  INSERT OR IGNORE INTO messages (id, task_id, execution_id, sender_agent_id, role, sender_name, kind, sequence, metadata, created_at)
    SELECT COALESCE(json_extract(h.value, '$.messageId'), NEW.id || ':' || h.key), NEW.id, NEW.current_execution_id,
           (SELECT id FROM agents WHERE name = json_extract(h.value, '$.from')),
           COALESCE(json_extract(h.value, '$.role'), 'agent'), json_extract(h.value, '$.from'),
           CASE WHEN json_extract(h.value, '$.from') IN ('dispatcher', 'hub') THEN 'system'
                WHEN json_extract(h.value, '$.questionId') IS NOT NULL THEN 'answer'
                ELSE 'message' END,
           h.key, json_remove(h.value, '$.parts'),
           COALESCE(json_extract(h.value, '$.timestamp'), NEW.updated_at)
    FROM json_each(NEW.history) h WHERE json_type(h.value) = 'object';
  INSERT OR IGNORE INTO message_parts (message_id, position, kind, text, uri, mime_type, content)
    SELECT COALESCE(json_extract(h.value, '$.messageId'), NEW.id || ':' || h.key), p.key,
           CASE WHEN json_type(p.value, '$.text') IS NOT NULL THEN 'text'
                WHEN json_type(p.value, '$.data') IS NOT NULL THEN 'data'
                WHEN json_type(p.value, '$.url') IS NOT NULL THEN 'file'
                ELSE 'other' END,
           json_extract(p.value, '$.text'), json_extract(p.value, '$.url'), json_extract(p.value, '$.mediaType'),
           CASE WHEN json_type(p.value, '$.text') IS NULL OR json_type(p.value) != 'object' THEN p.value END
    FROM json_each(NEW.history) h, json_each(h.value, '$.parts') p
    WHERE json_type(h.value) = 'object' AND json_type(h.value, '$.parts') = 'array';
";

/// The last path segment of a directory, as the workspace's name.
const BASENAME: &str =
    "replace(rtrim(D, '/'), rtrim(rtrim(D, '/'), replace(rtrim(D, '/'), '/', '')), '')";

fn workspace_for(directory: &str) -> String {
    let name = BASENAME.replace('D', directory);
    format!(
        "INSERT OR IGNORE INTO workspaces (id, name, directory, created_at, updated_at)
           SELECT {NEW_ID}, CASE WHEN {name} = '' THEN {directory} ELSE {name} END, {directory}, {NOW}, {NOW}
           WHERE {directory} IS NOT NULL AND {directory} != '';"
    )
}

pub(super) const TRIGGER_NAMES: [&str; 18] = [
    "trg_agents_ai",
    "trg_agents_card",
    "trg_sessions_ai",
    "trg_tasks_ai",
    "trg_tasks_history",
    "trg_tasks_status_message",
    "trg_tasks_canceled",
    "trg_tasks_lease",
    "trg_executions_ai",
    "trg_executions_released",
    "trg_executions_session",
    "trg_contexts_metadata",
    "trg_events_ai",
    "trg_events_usage",
    "trg_nudges_ai",
    "trg_nudges_attempt",
    "trg_nudges_receipt",
    "trg_reports_ai",
];

fn triggers() -> String {
    let task_dir = "COALESCE(NEW.directory, NEW.from_directory)";
    format!(
        "
CREATE TRIGGER IF NOT EXISTS trg_agents_ai AFTER INSERT ON agents BEGIN
  UPDATE agents SET id = COALESCE(id, {NEW_ID}), description = json_extract(card, '$.description'),
    mode = json_extract(card, '$.mode'), source = json_extract(card, '$.source') WHERE name = NEW.name;
END;
CREATE TRIGGER IF NOT EXISTS trg_agents_card AFTER UPDATE OF card ON agents BEGIN
  UPDATE agents SET id = COALESCE(id, {NEW_ID}), description = json_extract(card, '$.description'),
    mode = json_extract(card, '$.mode'), source = json_extract(card, '$.source') WHERE name = NEW.name;
END;
CREATE TRIGGER IF NOT EXISTS trg_sessions_ai AFTER INSERT ON sessions BEGIN
  {session_workspace}
  UPDATE sessions SET
    workspace_id = (SELECT id FROM workspaces WHERE directory = NEW.directory),
    agent_version_id = (SELECT current_version_id FROM agents WHERE name = NEW.agent),
    previous_session_id = (SELECT key FROM sessions WHERE agent = NEW.agent AND directory = NEW.directory
                             AND key != NEW.key ORDER BY created_at DESC LIMIT 1)
  WHERE key = NEW.key;
END;
CREATE TRIGGER IF NOT EXISTS trg_tasks_ai AFTER INSERT ON tasks BEGIN
  {task_workspace}
  UPDATE contexts SET
    workspace_id = COALESCE(workspace_id, (SELECT id FROM workspaces WHERE directory = {task_dir})),
    owner_agent_id = COALESCE(owner_agent_id, (SELECT id FROM agents WHERE name = NEW.from_agent)),
    root_task_id = COALESCE(root_task_id, NEW.id)
  WHERE id = NEW.context_id;
  UPDATE tasks SET
    request_message_id = json_extract(NEW.history, '$[0].messageId'),
    status_message_id = CASE WHEN json_valid(NEW.status_message) THEN json_extract(NEW.status_message, '$.messageId') END,
    title = COALESCE(title, substr(json_extract(NEW.history, '$[0].parts[0].text'), 1, 120))
  WHERE id = NEW.id;
  {MESSAGES_FROM_HISTORY}
  INSERT OR IGNORE INTO task_subscriptions (id, task_id, subscriber_agent_id, preferred_session_id, event_kind, created_at)
    SELECT {NEW_ID}, NEW.id, a.id, NEW.from_session, 'lifecycle', {NOW} FROM agents a WHERE a.name = NEW.from_agent;
  INSERT OR IGNORE INTO context_sessions (context_id, session_id, role, joined_at)
    SELECT NEW.context_id, NEW.from_session, 'requester', {NOW} WHERE NEW.from_session IS NOT NULL;
END;
CREATE TRIGGER IF NOT EXISTS trg_tasks_history AFTER UPDATE OF history ON tasks BEGIN
  {MESSAGES_FROM_HISTORY}
END;
CREATE TRIGGER IF NOT EXISTS trg_tasks_status_message AFTER UPDATE OF status_message ON tasks BEGIN
  UPDATE tasks SET status_message_id =
    CASE WHEN json_valid(NEW.status_message) THEN json_extract(NEW.status_message, '$.messageId') END
  WHERE id = NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS trg_tasks_canceled AFTER UPDATE OF state ON tasks
WHEN NEW.state = 'canceled' AND OLD.state != 'canceled' BEGIN
  UPDATE tasks SET canceled_at = NEW.updated_at WHERE id = NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS trg_tasks_lease AFTER UPDATE OF lease_expires_at, claimed_by, dispatch_attempts ON tasks
WHEN NEW.current_execution_id IS NOT NULL BEGIN
  UPDATE task_executions SET
    lease_expires_at = NEW.lease_expires_at, claimed_by = NEW.claimed_by, dispatch_attempts = NEW.dispatch_attempts,
    heartbeat_at = CASE WHEN NEW.lease_expires_at IS NOT NULL AND NEW.lease_expires_at IS NOT OLD.lease_expires_at
                        THEN {NOW} ELSE heartbeat_at END,
    claimed_at = CASE WHEN NEW.claimed_by IS NOT NULL THEN COALESCE(claimed_at, {NOW}) ELSE claimed_at END
  WHERE id = NEW.current_execution_id AND state NOT IN ('completed','failed','expired','canceled','released');
END;
CREATE TRIGGER IF NOT EXISTS trg_executions_ai AFTER INSERT ON task_executions BEGIN
  UPDATE task_executions SET lease_token = lower(hex(randomblob(8))),
    agent_version_id = (SELECT current_version_id FROM agents WHERE name = NEW.agent)
  WHERE id = NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS trg_executions_released AFTER UPDATE OF state ON task_executions
WHEN NEW.state IN ('released', 'expired') AND OLD.state != NEW.state BEGIN
  UPDATE task_executions SET released_at = COALESCE(released_at, {NOW}),
    release_reason = COALESCE(release_reason, CASE NEW.state WHEN 'expired' THEN 'lease expired' ELSE 'superseded' END)
  WHERE id = NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS trg_executions_session AFTER UPDATE OF session_id ON task_executions
WHEN NEW.session_id IS NOT NULL BEGIN
  INSERT OR IGNORE INTO context_sessions (context_id, session_id, role, joined_at)
    SELECT context_id, NEW.session_id, 'assignee', {NOW} FROM tasks WHERE id = NEW.task_id;
END;
CREATE TRIGGER IF NOT EXISTS trg_contexts_metadata AFTER UPDATE OF metadata ON contexts
WHEN json_valid(NEW.metadata) BEGIN
  UPDATE contexts SET routing_backend = json_extract(NEW.metadata, '$.routing.backend'),
    routing_source = json_extract(NEW.metadata, '$.routing.source'),
    routing_diagnostic = json_extract(NEW.metadata, '$.routing.diagnostic')
  WHERE id = NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS trg_events_ai AFTER INSERT ON events BEGIN
  UPDATE events SET event_uuid = COALESCE(event_uuid, {NEW_ID}), recorded_at = COALESCE(recorded_at, {NOW}),
    correlation_id = COALESCE(correlation_id, context_id),
    causation_event_id = COALESCE(causation_event_id,
      (SELECT MAX(id) FROM events WHERE task_id = NEW.task_id AND id < NEW.id AND kind != 'usage'))
  WHERE id = NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS trg_events_usage AFTER INSERT ON events
WHEN NEW.kind = 'usage' AND NEW.model IS NOT NULL BEGIN
  INSERT OR IGNORE INTO model_usage (execution_id, session_id, event_id, provider, model, request_id, tokens_in,
      tokens_out, tokens_cache_read, tokens_cache_write, estimated_cost_microusd, actual_cost_microusd, created_at)
    SELECT NEW.execution_id, CASE WHEN json_valid(NEW.detail) THEN json_extract(NEW.detail, '$.session') END, NEW.id,
      NEW.source, NEW.model, NEW.ref, NEW.tokens_in, NEW.tokens_out, NEW.tokens_cache_read, NEW.tokens_cache_write,
      CASE WHEN json_valid(NEW.detail) AND json_extract(NEW.detail, '$.cost_source') = 'opencode' THEN NULL
           ELSE CAST(NEW.cost_usd * 1000000 AS INTEGER) END,
      CASE WHEN json_valid(NEW.detail) AND json_extract(NEW.detail, '$.cost_source') = 'opencode'
           THEN CAST(NEW.cost_usd * 1000000 AS INTEGER) END,
      NEW.ts;
END;
CREATE TRIGGER IF NOT EXISTS trg_nudges_ai AFTER INSERT ON nudges BEGIN
  UPDATE nudges SET id = COALESCE(id, {NEW_ID}),
    message_id = (SELECT status_message_id FROM tasks WHERE id = NEW.task_id),
    event_id = (SELECT MAX(id) FROM events WHERE task_id = NEW.task_id AND kind != 'usage'),
    target_agent_id = (SELECT id FROM agents WHERE name = NEW.target),
    subscription_id = (SELECT id FROM task_subscriptions WHERE task_id = NEW.task_id AND event_kind = 'lifecycle' LIMIT 1)
  WHERE key = NEW.key;
END;
CREATE TRIGGER IF NOT EXISTS trg_nudges_attempt AFTER UPDATE OF status ON nudges
WHEN OLD.status = 'claimed' AND NEW.status != 'claimed' BEGIN
  INSERT OR IGNORE INTO delivery_attempts (nudge_id, attempt, status, error_code, error_message, started_at, completed_at)
    VALUES (NEW.key, (SELECT COUNT(*) + 1 FROM delivery_attempts WHERE nudge_id = NEW.key),
      CASE NEW.status WHEN 'delivered' THEN 'delivered' WHEN 'dead' THEN 'dead' ELSE 'released' END,
      NEW.last_error, NEW.last_error, OLD.updated_at, NEW.updated_at);
END;
CREATE TRIGGER IF NOT EXISTS trg_nudges_receipt AFTER UPDATE OF acknowledged_at, resolved_at ON nudges
WHEN NEW.acknowledged_at IS NOT NULL BEGIN
  INSERT OR IGNORE INTO message_receipts (nudge_id, session_id, received_at, acknowledged_at)
    VALUES (NEW.key, (SELECT target_session_id FROM delivery_attempts WHERE nudge_id = NEW.key ORDER BY id DESC LIMIT 1),
      COALESCE(NEW.delivered_at, NEW.acknowledged_at), NEW.acknowledged_at);
  UPDATE message_receipts SET processed_at = COALESCE(processed_at, NEW.resolved_at) WHERE nudge_id = NEW.key;
END;
CREATE TRIGGER IF NOT EXISTS trg_reports_ai AFTER INSERT ON task_reports BEGIN
  INSERT INTO task_report_files (report_id, path, line_start, line_end, change_type)
    SELECT NEW.id, json_extract(f.value, '$.path'), json_extract(f.value, '$.lineStart'),
           json_extract(f.value, '$.lineEnd'), json_extract(f.value, '$.operation')
    FROM json_each(NEW.payload, '$.files') f WHERE json_extract(f.value, '$.path') IS NOT NULL;
  INSERT INTO task_report_evidence (report_id, kind, description, passed, verified)
    SELECT NEW.id, COALESCE(json_extract(e.value, '$.type'), 'note'), json_extract(e.value, '$.description'),
           json_extract(e.value, '$.passed'), 0
    FROM json_each(NEW.payload, '$.evidence') e WHERE json_extract(e.value, '$.description') IS NOT NULL;
  INSERT INTO task_report_blockers (report_id, code, category, description, recoverable, requires_user_decision, missing_capabilities)
    SELECT NEW.id, json_extract(b.value, '$.code'), json_extract(b.value, '$.category'),
           json_extract(b.value, '$.description'), json_extract(b.value, '$.recoverable'),
           json_extract(b.value, '$.requiresUserDecision'), json_extract(b.value, '$.missingCapabilities')
    FROM json_each(NEW.payload, '$.blockers') b WHERE json_extract(b.value, '$.description') IS NOT NULL;
END;
",
        session_workspace = workspace_for("NEW.directory"),
        task_workspace = workspace_for(task_dir),
    )
}

/// Rows that existed before the model did. Every statement only fills what is still missing, so running it again
/// changes nothing. `UPDATE ... SET x = x` is how a row is put through its trigger.
fn backfill() -> String {
    format!(
        "
UPDATE agents SET card = card WHERE id IS NULL;
INSERT OR IGNORE INTO workspaces (id, name, directory, created_at, updated_at)
  SELECT {NEW_ID}, d, d, {NOW}, {NOW} FROM (
    SELECT directory AS d FROM sessions UNION SELECT directory FROM tasks UNION SELECT from_directory FROM tasks
  ) WHERE d IS NOT NULL AND d != '';
UPDATE workspaces SET name = CASE WHEN {basename} = '' THEN directory ELSE {basename} END WHERE name = directory;
UPDATE sessions SET workspace_id = (SELECT id FROM workspaces WHERE directory = sessions.directory) WHERE workspace_id IS NULL;
UPDATE contexts SET
  workspace_id = COALESCE(workspace_id, (SELECT w.id FROM tasks t JOIN workspaces w ON w.directory = COALESCE(t.directory, t.from_directory)
                                         WHERE t.context_id = contexts.id ORDER BY t.created_at LIMIT 1)),
  owner_agent_id = COALESCE(owner_agent_id, (SELECT a.id FROM tasks t JOIN agents a ON a.name = t.from_agent
                                             WHERE t.context_id = contexts.id ORDER BY t.created_at LIMIT 1)),
  root_task_id = COALESCE(root_task_id, (SELECT id FROM tasks t WHERE t.context_id = contexts.id ORDER BY t.created_at LIMIT 1))
WHERE workspace_id IS NULL OR owner_agent_id IS NULL OR root_task_id IS NULL;
UPDATE contexts SET metadata = metadata WHERE routing_backend IS NULL AND metadata IS NOT NULL;
UPDATE tasks SET
  request_message_id = json_extract(history, '$[0].messageId'),
  status_message_id = CASE WHEN json_valid(status_message) THEN json_extract(status_message, '$.messageId') END,
  title = COALESCE(title, substr(json_extract(history, '$[0].parts[0].text'), 1, 120))
WHERE request_message_id IS NULL AND status_message_id IS NULL;
UPDATE tasks SET canceled_at = COALESCE(completed_at, updated_at) WHERE state = 'canceled' AND canceled_at IS NULL;
UPDATE tasks SET history = history
  WHERE history != '[]' AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.task_id = tasks.id);
INSERT OR IGNORE INTO task_subscriptions (id, task_id, subscriber_agent_id, preferred_session_id, event_kind, created_at)
  SELECT {NEW_ID}, t.id, a.id, t.from_session, 'lifecycle', t.created_at FROM tasks t JOIN agents a ON a.name = t.from_agent;
INSERT OR IGNORE INTO context_sessions (context_id, session_id, role, joined_at)
  SELECT context_id, from_session, 'requester', MIN(created_at) FROM tasks WHERE from_session IS NOT NULL
  GROUP BY context_id, from_session;
UPDATE events SET event_uuid = {NEW_ID}, recorded_at = COALESCE(recorded_at, ts),
  correlation_id = COALESCE(correlation_id, context_id) WHERE event_uuid IS NULL;
INSERT OR IGNORE INTO model_usage (execution_id, session_id, event_id, provider, model, request_id, tokens_in,
    tokens_out, tokens_cache_read, tokens_cache_write, estimated_cost_microusd, actual_cost_microusd, created_at)
  SELECT execution_id, CASE WHEN json_valid(detail) THEN json_extract(detail, '$.session') END, id, source, model, ref,
    tokens_in, tokens_out, tokens_cache_read, tokens_cache_write,
    CASE WHEN json_valid(detail) AND json_extract(detail, '$.cost_source') = 'opencode' THEN NULL
         ELSE CAST(cost_usd * 1000000 AS INTEGER) END,
    CASE WHEN json_valid(detail) AND json_extract(detail, '$.cost_source') = 'opencode'
         THEN CAST(cost_usd * 1000000 AS INTEGER) END,
    ts
  FROM events WHERE kind = 'usage' AND model IS NOT NULL;
UPDATE nudges SET id = {NEW_ID},
  message_id = (SELECT status_message_id FROM tasks WHERE id = nudges.task_id),
  target_agent_id = (SELECT id FROM agents WHERE name = nudges.target),
  subscription_id = (SELECT id FROM task_subscriptions WHERE task_id = nudges.task_id AND event_kind = 'lifecycle' LIMIT 1)
WHERE id IS NULL;
INSERT OR IGNORE INTO delivery_attempts (nudge_id, attempt, status, error_message, started_at, completed_at)
  SELECT key, 1, CASE status WHEN 'delivered' THEN 'delivered' ELSE 'dead' END, last_error, created_at,
         COALESCE(delivered_at, updated_at)
  FROM nudges WHERE status IN ('delivered', 'dead');
INSERT OR IGNORE INTO decisions (id, context_id, task_id, execution_id, agent_id, question_id, title, description, status, created_at, updated_at)
  SELECT {NEW_ID}, q.context_id, q.task_id, q.execution_id, (SELECT id FROM agents WHERE name = q.answered_by), q.id,
         substr(q.question, 1, 200), COALESCE(q.answer, ''), 'active', COALESCE(q.answered_at, q.asked_at),
         COALESCE(q.answered_at, q.asked_at)
  FROM task_questions q WHERE q.answer IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM decisions d WHERE d.question_id = q.id);
",
        basename = BASENAME.replace('D', "directory"),
    )
}

/// The decision a question's answer is, written when the answer is. Separate from `triggers()` because it reads
/// `task_questions` columns the first part of v10 adds.
const DECISION_TRIGGER: &str = "
CREATE TRIGGER IF NOT EXISTS trg_questions_answered AFTER UPDATE OF state ON task_questions
WHEN NEW.state = 'answered' AND OLD.state = 'open' BEGIN
  INSERT INTO decisions (id, context_id, task_id, execution_id, agent_id, question_id, title, description, status, created_at, updated_at)
    VALUES (lower(hex(randomblob(16))), NEW.context_id, NEW.task_id, NEW.execution_id,
      (SELECT id FROM agents WHERE name = NEW.answered_by), NEW.id, substr(NEW.question, 1, 200),
      COALESCE(NEW.answer, ''), 'active', COALESCE(NEW.answered_at, NEW.asked_at), COALESCE(NEW.answered_at, NEW.asked_at));
END;
";

pub(super) const DECISION_TRIGGER_NAME: &str = "trg_questions_answered";

pub(super) fn install(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(&triggers()).map_err(|e| e.to_string())?;
    conn.execute_batch(DECISION_TRIGGER)
        .map_err(|e| e.to_string())?;
    conn.execute_batch(&backfill()).map_err(|e| e.to_string())?;
    super::artifacts::sync_all(conn).map(|_| ())
}
