//! Reading a task's conversation from the normalized `messages` and `message_parts` tables. The rows are written by
//! triggers from `tasks.history` (see `migrations_v10_sync`), so they hold every message of every writer; reading
//! them here is real paging in the database instead of loading a whole history to cut a slice out of it.
use rusqlite::{Connection, params};
use serde_json::{Value, json};

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

fn parts(conn: &Connection, message_id: &str) -> Result<Vec<Value>, String> {
    let mut st = conn
        .prepare("SELECT kind, text, uri, mime_type, content FROM message_parts WHERE message_id = ? ORDER BY position")
        .map_err(db_err)?;
    let rows = st
        .query_map([message_id], |r| {
            let text: Option<String> = r.get(1)?;
            let content: Option<String> = r.get(4)?;
            Ok(match (text, content.and_then(|c| serde_json::from_str::<Value>(&c).ok())) {
                (Some(text), _) => json!({ "text": text }),
                // a part that is not text is given back exactly as it was written
                (None, Some(original)) => original,
                (None, None) => json!({ "kind": r.get::<_, String>(0)?, "url": r.get::<_, Option<String>>(2)?,
                                        "mediaType": r.get::<_, Option<String>>(3)? }),
            })
        })
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(rows)
}

const COLUMNS: &str = "id, sequence, role, sender_name, kind, execution_id, metadata, created_at";

type Row = (
    String,
    i64,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    String,
);

/// A stored row as the message it was written as: its own fields first, then the model's.
fn message(conn: &Connection, r: Row) -> Result<Value, String> {
    let (id, sequence, role, sender, kind, execution, metadata, created) = r;
    let mut out = metadata
        .and_then(|m| serde_json::from_str::<Value>(&m).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    out["messageId"] = json!(id);
    out["role"] = json!(role);
    out["from"] = json!(sender);
    out["timestamp"] = json!(created);
    out["sequence"] = json!(sequence);
    out["kind"] = json!(kind);
    out["executionId"] = json!(execution);
    out["parts"] = json!(parts(conn, &id)?);
    Ok(out)
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
    ))
}

pub fn count(conn: &Connection, task_id: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE task_id = ?",
        [task_id],
        |r| r.get(0),
    )
    .map_err(db_err)
}

/// Messages of a task from `sequence >= from`, oldest first, at most `limit`, each whole.
pub fn page(conn: &Connection, task_id: &str, from: i64, limit: i64) -> Result<Vec<Value>, String> {
    let mut st = conn
        .prepare(&format!("SELECT {COLUMNS} FROM messages WHERE task_id = ? AND sequence >= ? ORDER BY sequence LIMIT ?"))
        .map_err(db_err)?;
    let rows: Vec<Row> = st
        .query_map(params![task_id, from, limit], row)
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    rows.into_iter().map(|r| message(conn, r)).collect()
}

/// One message of a task, whole, by its id.
pub fn get(conn: &Connection, task_id: &str, message_id: &str) -> Result<Option<Value>, String> {
    let mut st = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM messages WHERE task_id = ? AND id = ?"
        ))
        .map_err(db_err)?;
    let found: Vec<Row> = st
        .query_map(params![task_id, message_id], row)
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    found
        .into_iter()
        .next()
        .map(|r| message(conn, r))
        .transpose()
}
