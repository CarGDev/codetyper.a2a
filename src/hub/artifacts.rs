//! Versioned artifacts (`artifacts`, `artifact_versions`, `artifact_parts`). An artifact is a deliverable of a task,
//! identified by its name within the task; publishing the same name again adds a version and never overwrites one.
//! Every version keeps its own parts and a checksum of them, so an earlier version stays readable after later ones.
//!
//! `tasks.artifacts` (the JSON list every older reader uses) stays the list of what was published, in order;
//! `sync` brings the versioned tables in step with it and is safe to run again.
use super::db::now;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Who and what produced the versions a sync adds.
#[derive(Default, Clone, Copy)]
pub struct Origin<'a> {
    pub agent: Option<&'a str>,
    pub execution_id: Option<&'a str>,
    pub message_id: Option<&'a str>,
    pub change_summary: Option<&'a str>,
}

/// One entry of the JSON list becomes one version; its id there (`artifactId`) is the version's id.
fn add_version(
    conn: &Connection,
    task_id: &str,
    entry: &Value,
    position: usize,
    origin: &Origin,
) -> Result<bool, String> {
    let version_id = entry["artifactId"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("{task_id}:{position}"));
    if super::db::exists(
        conn,
        "SELECT 1 FROM artifact_versions WHERE id = ?",
        &[&version_id],
    ) {
        return Ok(false);
    }
    let name = entry["name"]
        .as_str()
        .filter(|n| !n.is_empty())
        .unwrap_or("result");
    let created = entry["createdAt"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(now);
    let artifact: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT id, current_version_id FROM artifacts WHERE task_id = ? AND name = ?",
            params![task_id, name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    let (artifact_id, previous) = match artifact {
        Some(found) => found,
        None => {
            let id = uuid::Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO artifacts (id, task_id, name, description, kind, created_at, updated_at) VALUES (?,?,?,?,?,?,?)",
                params![id, task_id, name, entry["description"].as_str(), entry["kind"].as_str(), created, created],
            )
            .map_err(db_err)?;
            (id, None)
        }
    };
    let number: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM artifact_versions WHERE artifact_id = ?",
            [&artifact_id],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    let parts = entry["parts"].as_array().cloned().unwrap_or_default();
    conn.execute(
        "INSERT INTO artifact_versions (id, artifact_id, execution_id, message_id, previous_version_id, created_by_agent_id, version, checksum, change_summary, created_at)
         VALUES (?,?,?,?,?,(SELECT id FROM agents WHERE name = ?),?,?,?,?)",
        params![version_id, artifact_id, origin.execution_id, origin.message_id, previous, origin.agent, number,
                checksum(json!(parts).to_string().as_bytes()), origin.change_summary, created],
    )
    .map_err(db_err)?;
    for (at, part) in parts.iter().enumerate() {
        let text = part["text"].as_str();
        // a part that is not plain text keeps its whole JSON, so nothing about it is lost
        let content = text.is_none().then(|| part.to_string());
        let bytes = text
            .map(str::as_bytes)
            .or(content.as_deref().map(str::as_bytes))
            .unwrap_or_default();
        let kind = match (
            text.is_some(),
            part.get("data").is_some(),
            part.get("url").is_some(),
        ) {
            (true, _, _) => "text",
            (_, true, _) => "data",
            (_, _, true) => "file",
            _ => "other",
        };
        conn.execute(
            "INSERT OR IGNORE INTO artifact_parts (artifact_version_id, position, kind, text, uri, mime_type, content, checksum, size_bytes)
             VALUES (?,?,?,?,?,?,?,?,?)",
            params![version_id, at as i64, kind, text, part["url"].as_str(), part["mediaType"].as_str(), content,
                    checksum(bytes), bytes.len() as i64],
        )
        .map_err(db_err)?;
    }
    conn.execute(
        "UPDATE artifacts SET current_version_id = ?, updated_at = ?, description = COALESCE(?, description) WHERE id = ?",
        params![version_id, created, entry["description"].as_str().filter(|d| !d.is_empty()), artifact_id],
    )
    .map_err(db_err)?;
    Ok(true)
}

/// Bring the versioned tables in step with the task's JSON list. Returns how many versions were added.
pub fn sync(conn: &Connection, task_id: &str, origin: &Origin) -> Result<usize, String> {
    let stored: Option<String> = conn
        .query_row("SELECT artifacts FROM tasks WHERE id = ?", [task_id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(db_err)?;
    let list: Value = stored
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let mut added = 0;
    for (position, entry) in list.as_array().into_iter().flatten().enumerate() {
        if entry.is_object() && add_version(conn, task_id, entry, position, origin)? {
            added += 1;
        }
    }
    Ok(added)
}

/// Every task that has artifacts and no versions yet: the one-time fill after an upgrade.
pub fn sync_all(conn: &Connection) -> Result<usize, String> {
    let mut st = conn
        .prepare("SELECT id FROM tasks WHERE artifacts != '[]' AND NOT EXISTS (SELECT 1 FROM artifacts a WHERE a.task_id = tasks.id)")
        .map_err(db_err)?;
    let ids: Vec<String> = st
        .query_map([], |r| r.get(0))
        .map_err(db_err)?
        .flatten()
        .collect();
    drop(st);
    let mut added = 0;
    for id in ids {
        added += sync(conn, &id, &Origin::default())?;
    }
    Ok(added)
}

/// The artifacts of a task with their version numbers; no content.
pub fn list(conn: &Connection, task_id: &str) -> Result<Vec<Value>, String> {
    let mut st = conn
        .prepare(
            "SELECT a.id, a.name, a.description, a.current_version_id, a.updated_at,
                    (SELECT MAX(version) FROM artifact_versions v WHERE v.artifact_id = a.id)
             FROM artifacts a WHERE a.task_id = ? ORDER BY a.created_at, a.rowid",
        )
        .map_err(db_err)?;
    let rows = st
        .query_map([task_id], |r| {
            Ok(json!({
                "artifactId": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
                "description": r.get::<_, Option<String>>(2)?, "currentVersionId": r.get::<_, Option<String>>(3)?,
                "updatedAt": r.get::<_, String>(4)?, "versions": r.get::<_, Option<i64>>(5)?,
            }))
        })
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(rows)
}

/// One version of an artifact, whole, with the history of its versions. `version` `None` is the current one.
pub fn get(
    conn: &Connection,
    task_id: &str,
    name: &str,
    version: Option<i64>,
) -> Result<Option<Value>, String> {
    let found: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT id, description FROM artifacts WHERE task_id = ? AND name = ?",
            params![task_id, name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    let Some((artifact_id, description)) = found else {
        return Ok(None);
    };
    let mut st = conn
        .prepare("SELECT id, version, checksum, change_summary, execution_id, created_at, previous_version_id FROM artifact_versions WHERE artifact_id = ? ORDER BY version")
        .map_err(db_err)?;
    let versions: Vec<Value> = st
        .query_map([&artifact_id], |r| {
            Ok(json!({
                "versionId": r.get::<_, String>(0)?, "version": r.get::<_, i64>(1)?,
                "checksum": r.get::<_, Option<String>>(2)?, "changeSummary": r.get::<_, Option<String>>(3)?,
                "executionId": r.get::<_, Option<String>>(4)?, "createdAt": r.get::<_, String>(5)?,
                "previousVersionId": r.get::<_, Option<String>>(6)?,
            }))
        })
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    drop(st);
    let wanted = match version {
        Some(number) => versions.iter().find(|v| v["version"] == json!(number)),
        None => versions.last(),
    };
    let Some(wanted) = wanted.cloned() else {
        return Ok(None);
    };
    let mut st = conn
        .prepare("SELECT kind, text, uri, mime_type, content FROM artifact_parts WHERE artifact_version_id = ? ORDER BY position")
        .map_err(db_err)?;
    let parts: Vec<Value> = st
        .query_map([wanted["versionId"].as_str().unwrap_or_default()], |r| {
            let text: Option<String> = r.get(1)?;
            let content: Option<String> = r.get(4)?;
            Ok(match (text, content.and_then(|c| serde_json::from_str::<Value>(&c).ok())) {
                (Some(text), _) => json!({ "text": text }),
                (None, Some(original)) => original,
                (None, None) => json!({ "kind": r.get::<_, String>(0)?, "url": r.get::<_, Option<String>>(2)?, "mediaType": r.get::<_, Option<String>>(3)? }),
            })
        })
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(Some(json!({
        "artifactId": artifact_id, "taskId": task_id, "name": name, "description": description,
        "version": wanted, "parts": parts, "versions": versions,
    })))
}

#[cfg(test)]
#[path = "../../tests/unit/hub/artifacts_tests.rs"]
mod tests;
