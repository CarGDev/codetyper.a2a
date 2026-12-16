//! The task repository: the reads the orchestration needs and the one way a task's conversation and state change
//! together. A change is applied only against the version the caller read, so two writers cannot both win.
use super::StoreError;
use crate::hub::db::{self, TaskRow, now};
use crate::hub::server_deps::BLOCKED_SQL;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub fn find(conn: &Connection, id: &str) -> Result<TaskRow, StoreError> {
    db::task_by_id(conn, id)
        .map_err(StoreError::Internal)?
        .ok_or_else(|| StoreError::NotFound(format!("task {id}")))
}

/// Tasks an agent is the assignee of that are still open and not waiting for a dependency, the one being worked on
/// first.
pub fn open_for_agent(conn: &Connection, agent: &str) -> Result<Vec<TaskRow>, StoreError> {
    db::tasks(
        conn,
        &format!(
            "WHERE to_agent = ? AND state IN ('submitted','working','input-required','auth-required','verifying') AND NOT {BLOCKED_SQL}
             ORDER BY (state = 'working') DESC, updated_at DESC LIMIT 20"
        ),
        &[agent],
    )
    .map_err(StoreError::Internal)
}

/// Tasks an agent sent that it is not finished with: still open, or ended and not read yet.
pub fn delegated_by(conn: &Connection, agent: &str) -> Result<Vec<TaskRow>, StoreError> {
    db::tasks(
        conn,
        "WHERE from_agent = ? AND (state NOT IN ('completed','failed','canceled','rejected')
           OR requester_seen_at IS NULL OR requester_seen_at < updated_at) ORDER BY updated_at DESC LIMIT 20",
        &[agent],
    )
    .map_err(StoreError::Internal)
}

/// Every task a requester sent in a context, oldest first.
pub fn sent_in_context(
    conn: &Connection,
    context: &str,
    requester: &str,
) -> Result<Vec<TaskRow>, StoreError> {
    db::tasks(
        conn,
        "WHERE context_id = ? AND from_agent = ? ORDER BY created_at LIMIT 50",
        &[context, requester],
    )
    .map_err(StoreError::Internal)
}

pub fn parent_of(conn: &Connection, id: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row("SELECT parent_task_id FROM tasks WHERE id = ?", [id], |r| {
            r.get(0)
        })
        .optional()?
        .flatten())
}

/// What changes together with a new message on a task.
#[derive(Default)]
pub struct Change<'a> {
    /// The new state; `None` keeps the current one.
    pub state: Option<&'a str>,
    /// The whole artifact list, when it changed.
    pub artifacts: Option<&'a Value>,
    /// The agent that owns the task from now on, when nobody claimed it yet.
    pub claim_as: Option<&'a str>,
    /// The lease ends with this change (the task waits on somebody else, or is over).
    pub clear_lease: bool,
    /// The requester acted: the delivery budget starts again.
    pub reset_delivery_budget: bool,
}

const TERMINAL: [&str; 4] = ["completed", "failed", "canceled", "rejected"];

/// Append `message` to the task's conversation and apply `change`, only if the task is still the version `row` was
/// read at. The normalized message rows follow by trigger.
pub fn append(
    conn: &Connection,
    row: &TaskRow,
    message: &Value,
    change: &Change,
) -> Result<(), StoreError> {
    let mut history: Value = serde_json::from_str(&row.history).unwrap_or_else(|_| json!([]));
    if let Some(list) = history.as_array_mut() {
        list.push(message.clone());
    }
    let state = change.state.unwrap_or(&row.state);
    let ts = now();
    let ended = TERMINAL.contains(&state);
    let changed = conn.execute(
        "UPDATE tasks SET state = ?1, status_message = ?2, history = ?3, artifacts = COALESCE(?4, artifacts), updated_at = ?5,
           claimed_by = COALESCE(claimed_by, ?6), version = version + 1,
           completed_at = CASE WHEN ?7 THEN ?5 ELSE completed_at END,
           lease_expires_at = CASE WHEN ?8 THEN NULL ELSE lease_expires_at END,
           dispatch_attempts = CASE WHEN ?9 THEN 0 ELSE dispatch_attempts END
         WHERE id = ?10 AND version = ?11",
        params![
            state, message.to_string(), history.to_string(), change.artifacts.map(Value::to_string), ts,
            change.claim_as, ended, change.clear_lease || ended, change.reset_delivery_budget, row.id, row.version
        ],
    )?;
    match changed {
        1 => Ok(()),
        _ => Err(StoreError::Conflict {
            what: format!("task {}", row.id),
            expected: row.version,
        }),
    }
}

/// Replace the artifact list without touching the conversation or the version (publishing is not a state change).
pub fn set_artifacts(conn: &Connection, id: &str, artifacts: &Value) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE tasks SET artifacts = ? WHERE id = ?",
        params![artifacts.to_string(), id],
    )?;
    Ok(())
}

fn related(conn: &Connection, sql: &str, id: &str) -> Result<Vec<Value>, StoreError> {
    let mut st = conn.prepare(sql)?;
    let rows = st
        .query_map([id], |r| {
            let mut entry = json!({ "id": r.get::<_, String>(0)?, "state": r.get::<_, String>(1)?, "to": r.get::<_, String>(2)? });
            if let Some(kind) = r.get::<_, Option<String>>(3)? {
                entry["type"] = json!(kind);
            }
            Ok(entry)
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// The tasks this one waits for, with the kind of each dependency.
pub fn blocked_by(conn: &Connection, id: &str) -> Result<Vec<Value>, StoreError> {
    related(
        conn,
        "SELECT t.id, t.state, t.to_agent, d.dependency_type FROM task_deps d JOIN tasks t ON t.id = d.depends_on WHERE d.task_id = ? ORDER BY t.created_at",
        id,
    )
}

pub fn dependents(conn: &Connection, id: &str) -> Result<Vec<Value>, StoreError> {
    related(
        conn,
        "SELECT t.id, t.state, t.to_agent, d.dependency_type FROM task_deps d JOIN tasks t ON t.id = d.task_id WHERE d.depends_on = ? ORDER BY t.created_at",
        id,
    )
}

pub fn children(conn: &Connection, id: &str) -> Result<Vec<Value>, StoreError> {
    related(
        conn,
        "SELECT id, state, to_agent, NULL FROM tasks WHERE parent_task_id = ? ORDER BY created_at",
        id,
    )
}

/// Every task of a context as a tree: who sent what to whom, under which parent, in which state.
pub fn context_tree(conn: &Connection, context: &str) -> Result<Vec<Value>, StoreError> {
    let mut st = conn.prepare(
        "SELECT t.id, t.parent_task_id, t.from_agent, t.to_agent, t.state, t.title, t.created_at, t.updated_at,
                (SELECT COUNT(*) FROM task_executions e WHERE e.task_id = t.id),
                (SELECT COUNT(*) FROM task_questions q WHERE q.task_id = t.id AND q.state = 'open')
         FROM tasks t WHERE t.context_id = ? ORDER BY t.created_at LIMIT 500",
    )?;
    let flat: Vec<Value> = st
        .query_map([context], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?, "parentTaskId": r.get::<_, Option<String>>(1)?,
                "from": r.get::<_, String>(2)?, "to": r.get::<_, String>(3)?, "state": r.get::<_, String>(4)?,
                "title": r.get::<_, Option<String>>(5)?, "createdAt": r.get::<_, String>(6)?,
                "updatedAt": r.get::<_, String>(7)?, "attempts": r.get::<_, i64>(8)?,
                "openQuestions": r.get::<_, i64>(9)?, "children": [],
            }))
        })?
        .collect::<Result<_, _>>()?;
    Ok(nest(flat))
}

/// Hang every task under its parent; a task whose parent is not in the list is a root.
fn nest(flat: Vec<Value>) -> Vec<Value> {
    let ids: Vec<String> = flat
        .iter()
        .filter_map(|t| t["id"].as_str().map(String::from))
        .collect();
    fn build(parent: Option<&str>, flat: &[Value], ids: &[String], depth: usize) -> Vec<Value> {
        if depth > 64 {
            return Vec::new();
        }
        flat.iter()
            .filter(|t| match (parent, t["parentTaskId"].as_str()) {
                (None, None) => true,
                (None, Some(p)) => !ids.iter().any(|id| id == p),
                (Some(want), Some(p)) => want == p,
                (Some(_), None) => false,
            })
            .map(|t| {
                let mut node = t.clone();
                node["children"] = json!(build(t["id"].as_str(), flat, ids, depth + 1));
                node
            })
            .collect()
    }
    build(None, &flat, &ids, 0)
}
