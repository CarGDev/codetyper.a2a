//! Canonical requirements (`instructions`): what a task must satisfy, kept apart from the conversation. The
//! original brief stays the first message of the task; everything the requester adds later is a row here, so it
//! survives context compaction, a retry and a reassignment, and is never rebuilt from a summary. Only the requester
//! writes them: a worker's message can never add, change or override one.
//!
//! Four scopes, from widest to narrowest: `workspace` (every task of the requester in a project folder), `context`
//! (every task of a context), `agent` (every task the requester gives one agent) and `task`. Where two conflict the
//! narrower scope wins, then the higher `priority`, then the later one. An expired or superseded row is kept and
//! no longer applies.
use super::db::now;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub const SCOPES: [&str; 4] = ["workspace", "context", "agent", "task"];

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

#[derive(Default)]
pub struct NewRequirement<'a> {
    pub scope: &'a str,
    pub context_id: Option<&'a str>,
    pub task_id: Option<&'a str>,
    /// `workspace` scope: the project folder it holds for.
    pub directory: Option<&'a str>,
    /// `agent` scope: the assignee it holds for.
    pub agent: Option<&'a str>,
    pub content: &'a str,
    pub created_by: &'a str,
    pub source_message_id: Option<&'a str>,
    /// The requirement this one replaces; it is kept, marked inactive.
    pub supersedes: Option<&'a str>,
    pub priority: i64,
    pub expires_at: Option<&'a str>,
}

pub fn add(conn: &Connection, new: &NewRequirement) -> Result<String, String> {
    let content = new.content.trim();
    if content.is_empty() {
        return Err("a requirement needs text".into());
    }
    let missing = match new.scope {
        "task" => new.task_id.is_none().then_some("taskId"),
        "context" => new.context_id.is_none().then_some("contextId"),
        "workspace" => new.directory.is_none().then_some("directory"),
        "agent" => new.agent.is_none().then_some("to"),
        other => {
            return Err(format!(
                "unknown requirement scope '{other}'; use one of {}",
                SCOPES.join(", ")
            ));
        }
    };
    if let Some(field) = missing {
        return Err(format!("a {} requirement needs '{field}'", new.scope));
    }
    let ts = now();
    if let Some(old) = new.supersedes {
        let author: Option<String> = conn
            .query_row(
                "SELECT created_by FROM instructions WHERE id = ?",
                [old],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if author.as_deref() != Some(new.created_by) {
            return Err(format!("supersedes: '{old}' is not a requirement of yours"));
        }
        conn.execute(
            "UPDATE instructions SET active = 0, updated_at = ? WHERE id = ?",
            params![ts, old],
        )
        .map_err(db_err)?;
    }
    let id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO instructions (id, workspace_id, context_id, task_id, agent_id, scope, directory, content, created_by,
           source_message_id, supersedes_id, priority, created_at, updated_at, expires_at)
         VALUES (?1, (SELECT id FROM workspaces WHERE directory = ?2), ?3, ?4, (SELECT id FROM agents WHERE name = ?5), ?6, ?2,
           ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13)",
        params![
            id, new.directory, new.context_id, new.task_id, new.agent, new.scope, content, new.created_by,
            new.source_message_id, new.supersedes, new.priority, ts, new.expires_at
        ],
    )
    .map_err(db_err)?;
    Ok(id)
}

/// The task the requirements are collected for.
pub struct For<'a> {
    pub task_id: &'a str,
    pub context_id: &'a str,
    pub requester: &'a str,
    pub assignee: &'a str,
    pub directory: Option<&'a str>,
}

/// The requirements that hold for a task, in the order they apply (the last one outranks the ones before it). With
/// `include_inactive` the superseded and expired ones are listed too, marked.
pub fn for_task(
    conn: &Connection,
    task: &For,
    include_inactive: bool,
) -> Result<Vec<Value>, String> {
    let mut st = conn
        .prepare(
            "SELECT i.id, i.scope, i.content, i.active, i.supersedes_id, i.source_message_id, i.created_at, i.priority,
                    i.expires_at, (i.expires_at IS NOT NULL AND i.expires_at <= ?6) AS expired
             FROM instructions i
             WHERE i.created_by = ?3 AND (
                    (i.scope = 'task' AND i.task_id = ?1)
                 OR (i.scope = 'context' AND i.context_id = ?2)
                 OR (i.scope = 'agent' AND i.agent_id = (SELECT id FROM agents WHERE name = ?4))
                 OR (i.scope = 'workspace' AND ?5 IS NOT NULL AND i.directory = ?5))
               AND (?7 OR (i.active = 1 AND (i.expires_at IS NULL OR i.expires_at > ?6)))
             ORDER BY CASE i.scope WHEN 'workspace' THEN 0 WHEN 'context' THEN 1 WHEN 'agent' THEN 2 ELSE 3 END,
                      i.priority, i.created_at, i.rowid",
        )
        .map_err(db_err)?;
    let rows = st
        .query_map(
            params![task.task_id, task.context_id, task.requester, task.assignee, task.directory, now(), include_inactive],
            |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?, "scope": r.get::<_, String>(1)?,
                    "text": r.get::<_, String>(2)?,
                    "active": r.get::<_, i64>(3)? != 0 && r.get::<_, i64>(9)? == 0,
                    "supersedes": r.get::<_, Option<String>>(4)?,
                    "sourceMessageId": r.get::<_, Option<String>>(5)?, "createdAt": r.get::<_, String>(6)?,
                    "priority": r.get::<_, i64>(7)?, "expiresAt": r.get::<_, Option<String>>(8)?,
                }))
            },
        )
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(rows)
}
