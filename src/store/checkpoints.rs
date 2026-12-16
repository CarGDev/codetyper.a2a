//! What an execution leaves behind so the next one does not start from nothing: checkpoints (steps done, steps
//! left, the evidence for them), context summaries, and the decisions already taken in the context. All of it is an
//! agent's own account, kept next to the authoritative brief and requirements, never instead of them.
use super::StoreError;
use crate::hub::db::now;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub struct NewCheckpoint<'a> {
    pub task_id: &'a str,
    pub context_id: &'a str,
    pub execution_id: &'a str,
    pub agent: &'a str,
    pub summary: &'a str,
    pub completed_steps: &'a Value,
    pub remaining_steps: &'a Value,
    pub evidence: &'a Value,
    pub token_count: Option<i64>,
}

/// Store a checkpoint and, with it, the context summary of the same moment. Returns `(checkpoint id, sequence)`.
pub fn save(conn: &Connection, new: &NewCheckpoint) -> Result<(String, i64), StoreError> {
    let sequence: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sequence), 0) + 1 FROM execution_checkpoints WHERE task_id = ?",
        [new.task_id],
        |r| r.get(0),
    )?;
    let id = Uuid::new_v4().to_string();
    let ts = now();
    conn.execute(
        "INSERT INTO execution_checkpoints (id, task_id, execution_id, agent, sequence, completed_steps, remaining_steps, evidence, summary, created_at)
         VALUES (?,?,?,?,?,?,?,?,?,?)",
        params![
            id, new.task_id, new.execution_id, new.agent, sequence, new.completed_steps.to_string(),
            new.remaining_steps.to_string(), new.evidence.to_string(), new.summary, ts
        ],
    )?;
    let (version, previous): (i64, Option<String>) = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) + 1, (SELECT id FROM context_summaries WHERE context_id = ?1 ORDER BY version DESC LIMIT 1)
         FROM context_summaries WHERE context_id = ?1",
        [new.context_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    conn.execute(
        "INSERT INTO context_summaries (id, context_id, task_id, execution_id, agent_id, previous_summary_id, version, through_event_id, summary, token_count, created_at)
         VALUES (?1, ?2, ?3, ?4, (SELECT id FROM agents WHERE name = ?5), ?6, ?7, (SELECT MAX(id) FROM events WHERE context_id = ?2), ?8, ?9, ?10)",
        params![Uuid::new_v4().to_string(), new.context_id, new.task_id, new.execution_id, new.agent, previous, version, new.summary, new.token_count, ts],
    )?;
    Ok((id, sequence))
}

/// The newest checkpoint of a task, by whichever execution wrote it: where a new attempt resumes from.
pub fn latest(conn: &Connection, task_id: &str) -> Result<Option<Value>, StoreError> {
    let found = conn
        .query_row(
            "SELECT sequence, execution_id, agent, completed_steps, remaining_steps, evidence, summary, created_at
             FROM execution_checkpoints WHERE task_id = ? ORDER BY sequence DESC LIMIT 1",
            [task_id],
            |r| {
                let list = |text: String| serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!([]));
                Ok(json!({
                    "sequence": r.get::<_, i64>(0)?, "executionId": r.get::<_, Option<String>>(1)?,
                    "by": r.get::<_, String>(2)?, "completedSteps": list(r.get(3)?), "remainingSteps": list(r.get(4)?),
                    "evidence": list(r.get(5)?), "summary": r.get::<_, String>(6)?, "createdAt": r.get::<_, String>(7)?,
                    "note": "the agent's own account of its progress; verify what matters before building on it",
                }))
            },
        )
        .optional()?;
    Ok(found)
}

/// What was decided in a context for a requester's tasks: the answers given to their questions, newest first.
pub fn decisions(
    conn: &Connection,
    context_id: &str,
    requester: &str,
) -> Result<Vec<Value>, StoreError> {
    let mut st = conn.prepare(
        "SELECT d.title, d.description, d.task_id, d.created_at FROM decisions d JOIN tasks t ON t.id = d.task_id
         WHERE d.context_id = ?1 AND d.status = 'active' AND t.from_agent = ?2 ORDER BY d.created_at DESC LIMIT 10",
    )?;
    let rows = st
        .query_map(params![context_id, requester], |r| {
            Ok(
                json!({ "question": r.get::<_, String>(0)?, "decision": r.get::<_, String>(1)?,
                       "taskId": r.get::<_, Option<String>>(2)?, "at": r.get::<_, String>(3)? }),
            )
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}
