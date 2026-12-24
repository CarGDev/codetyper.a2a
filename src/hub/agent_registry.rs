//! Versions of an agent's configuration (`agent_versions`) and the skills a version declares (`skills`,
//! `agent_skills`). A new version is recorded when the agent's file (or its registered card) changes; an execution
//! and a session keep the version they ran under, so a result can be traced to the configuration that produced it.
use super::db::now;
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

pub struct Configuration<'a> {
    pub description: &'a str,
    /// The agent's instructions: the body of its file. `None` for an agent that only registered a card.
    pub system_prompt: Option<&'a str>,
    pub model: Option<&'a str>,
    pub source_path: Option<&'a str>,
    pub checksum: &'a str,
    pub skills: &'a [String],
}

/// Record `config` as the agent's current version unless it already is. Returns the current version's id.
pub fn record(conn: &Connection, agent: &str, config: &Configuration) -> Result<String, String> {
    let agent_id: Option<String> = conn
        .query_row("SELECT id FROM agents WHERE name = ?", [agent], |r| {
            r.get(0)
        })
        .optional()
        .map_err(db_err)?
        .flatten();
    let Some(agent_id) = agent_id else {
        return Err(format!("agent '{agent}' has no id yet"));
    };
    let current: Option<(String, Option<String>, i64)> = conn
        .query_row(
            "SELECT id, checksum, version FROM agent_versions WHERE agent_id = ? ORDER BY version DESC LIMIT 1",
            [&agent_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(db_err)?;
    if let Some((id, checksum, _)) = &current
        && checksum.as_deref() == Some(config.checksum)
    {
        conn.execute("UPDATE agents SET current_version_id = ? WHERE name = ? AND current_version_id IS NOT ?1", params![id, agent])
            .map_err(db_err)?;
        return Ok(id.clone());
    }
    let id = Uuid::new_v4().to_string();
    let ts = now();
    conn.execute(
        "INSERT INTO agent_versions (id, agent_id, version, description, system_prompt, model, source_path, checksum, created_at)
         VALUES (?,?,?,?,?,?,?,?,?)",
        params![id, agent_id, current.map_or(1, |(_, _, version)| version + 1), config.description, config.system_prompt,
                config.model, config.source_path, config.checksum, ts],
    )
    .map_err(db_err)?;
    for skill in config
        .skills
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        conn.execute(
            "INSERT OR IGNORE INTO skills (id, name, created_at, updated_at) VALUES (?,?,?,?)",
            params![Uuid::new_v4().to_string(), skill, ts, ts],
        )
        .map_err(db_err)?;
        conn.execute(
            "INSERT OR IGNORE INTO agent_skills (agent_version_id, skill_id, created_at) SELECT ?, id, ? FROM skills WHERE name = ?",
            params![id, ts, skill],
        )
        .map_err(db_err)?;
    }
    conn.execute(
        "UPDATE agents SET current_version_id = ? WHERE name = ?",
        params![id, agent],
    )
    .map_err(db_err)?;
    Ok(id)
}

/// Follow the agent file in a card seeded from it: an older release stored such cards without skills.
pub fn set_file_card_skills(
    conn: &Connection,
    agent: &str,
    skills: &[String],
) -> Result<(), String> {
    conn.execute(
        "UPDATE agents SET card = json_set(card, '$.skills', json(?)) WHERE name = ? AND json_extract(card, '$.source') = 'agent-file'",
        params![serde_json::json!(skills).to_string(), agent],
    )
    .map(|_| ())
    .map_err(db_err)
}
