//! The capability registry (`agent_capabilities`, schema v10): what the hub knows about what an agent can use, and
//! how sure it is. Three sources, never merged into one claim:
//!
//! - `declared` / `denied`: the `tools:` block of the agent's own file (`"playwright_*": false` is a denial). A
//!   denial is a permission, so it always wins: availability never overrides it.
//! - `reported`: the tool list a running session sent with `register_agent {availableTools}`. It is the session's
//!   own statement, not a probe by the hub, and it goes stale after `A2A_CAPABILITY_TTL_SECS`.
//!
//! What nobody declared, denied or reported is `unknown`, and is said so: the hub never guesses a capability.
use super::db::{iso_ago_ms, now};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

pub const TTL_VAR: &str = "A2A_CAPABILITY_TTL_SECS";
const DEFAULT_TTL_SECS: i64 = 24 * 3600;
/// `A2A_REQUIRE_VERIFIED_CAPABILITIES=1`: automatic routing only picks agents whose session reported every
/// required capability; a declaration alone is not enough.
pub const REQUIRE_VERIFIED_VAR: &str = "A2A_REQUIRE_VERIFIED_CAPABILITIES";
/// The marker of rows read from an agent file, so a re-read replaces exactly those.
const FILE_SOURCE: &str = "agent-file";
pub const MAX_CAPABILITIES: usize = 64;
pub const POLICIES: [&str; 3] = ["strict", "prefer", "auto"];

/// The verdict per required capability, in the order they were asked for.
pub type Checked = Vec<(String, Status)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    /// A fresh session report lists it.
    Verified,
    /// The agent's file allows it; no session confirmed it.
    Declared,
    /// Only a report older than the TTL lists it.
    Stale,
    /// Nothing is known either way.
    Unknown,
    /// A fresh session report exists and does not list it.
    Unavailable,
    /// The agent's file forbids it.
    Denied,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Verified => "verified",
            Status::Declared => "declared",
            Status::Stale => "stale",
            Status::Unknown => "unknown",
            Status::Unavailable => "unavailable",
            Status::Denied => "denied",
        }
    }

    /// Known not to work: the reason a strict assignment is refused.
    pub fn blocks(self) -> bool {
        matches!(self, Status::Unavailable | Status::Denied)
    }
}

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

fn ttl_secs() -> i64 {
    std::env::var(TTL_VAR)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_TTL_SECS)
}

pub fn require_verified() -> bool {
    std::env::var(REQUIRE_VERIFIED_VAR).as_deref() == Ok("1")
}

/// One spelling for a capability and a tool id: lower case, with the portable `browser.<action>` form mapped to the
/// tool ids the Playwright MCP server exposes (`playwright_browser_<action>`).
fn normal(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    let lower = lower.strip_prefix("tool:").unwrap_or(&lower);
    // Claude Code spells an MCP tool `mcp__<server>__<tool>`; opencode spells it `<server>_<tool>`
    let lower = match lower.strip_prefix("mcp__") {
        Some(rest) => rest.replace("__", "_"),
        None => lower.to_owned(),
    };
    match lower.strip_prefix("browser.") {
        Some(action) => format!("playwright_browser_{}", action.replace('.', "_")),
        None => lower.replace('.', "_"),
    }
}

/// Does the stored `entry` (an exact name or a `prefix*` pattern) cover `capability`?
pub fn covers(entry: &str, capability: &str) -> bool {
    let (entry, capability) = (normal(entry), normal(capability));
    match entry.strip_suffix('*') {
        Some(prefix) => capability.starts_with(prefix),
        None => entry == capability,
    }
}

/// The `tools:` block of an agent file's frontmatter as `(pattern, allowed)`.
pub fn declared_in(frontmatter: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in frontmatter.lines() {
        if !line.starts_with([' ', '\t']) {
            inside = line.trim_end() == "tools:";
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches(['"', '\'']);
        match value.trim() {
            "true" => out.push((key.to_owned(), true)),
            "false" => out.push((key.to_owned(), false)),
            _ => {}
        }
    }
    out
}

/// Replace what the agent's file says. Rows from a session's report are left alone.
pub fn store_declared(
    conn: &Connection,
    agent: &str,
    entries: &[(String, bool)],
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM agent_capabilities WHERE agent = ? AND backend = ? AND session_id = ''",
        params![agent, FILE_SOURCE],
    )
    .map_err(db_err)?;
    for (pattern, allowed) in entries.iter().take(MAX_CAPABILITIES) {
        conn.execute(
            "INSERT OR REPLACE INTO agent_capabilities (agent, capability, session_id, status, backend, updated_at)
             VALUES (?, ?, '', ?, ?, ?)",
            params![agent, pattern, if *allowed { "declared" } else { "denied" }, FILE_SOURCE, now()],
        )
        .map_err(db_err)?;
    }
    Ok(())
}

/// Replace what `session` of `agent` reported about its own tools.
pub fn store_report(
    conn: &Connection,
    agent: &str,
    session: &str,
    backend: Option<&str>,
    tools: &[String],
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM agent_capabilities WHERE agent = ? AND session_id = ? AND status = 'reported'",
        params![agent, session],
    )
    .map_err(db_err)?;
    let ts = now();
    for tool in tools
        .iter()
        .filter(|t| !t.trim().is_empty())
        .take(MAX_CAPABILITIES * 4)
    {
        conn.execute(
            "INSERT OR REPLACE INTO agent_capabilities (agent, capability, session_id, status, backend, verified_at, updated_at)
             VALUES (?, ?, ?, 'reported', ?, ?, ?)",
            params![agent, tool.trim(), session, backend, ts, ts],
        )
        .map_err(db_err)?;
    }
    Ok(())
}

struct Known {
    capability: String,
    status: String,
    session: String,
    verified_at: Option<String>,
}

fn rows(conn: &Connection, agent: &str) -> Result<Vec<Known>, String> {
    let mut st = conn
        .prepare("SELECT capability, status, session_id, verified_at FROM agent_capabilities WHERE agent = ?")
        .map_err(db_err)?;
    let found = st
        .query_map([agent], |r| {
            Ok(Known {
                capability: r.get(0)?,
                status: r.get(1)?,
                session: r.get(2)?,
                verified_at: r.get(3)?,
            })
        })
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(found)
}

/// How sure the hub is, per required capability, that `agent` has it.
pub fn evaluate(
    conn: &Connection,
    agent: &str,
    required: &[String],
) -> Result<Vec<(String, Status)>, String> {
    let known = rows(conn, agent)?;
    let fresh_after = iso_ago_ms(ttl_secs() * 1000);
    // the newest report is the agent's current session: an older session's list says nothing about it
    let newest = known
        .iter()
        .filter(|k| k.status == "reported")
        .max_by(|a, b| a.verified_at.cmp(&b.verified_at))
        .map(|k| (k.session.clone(), k.verified_at.clone().unwrap_or_default()));
    let statuses = required
        .iter()
        .map(|capability| {
            let has = |status: &str, session: Option<&str>| {
                known.iter().any(|k| {
                    k.status == status
                        && session.is_none_or(|s| k.session == s)
                        && covers(&k.capability, capability)
                })
            };
            let status = if has("denied", None) {
                Status::Denied
            } else {
                match &newest {
                    Some((session, at)) if *at >= fresh_after => {
                        match has("reported", Some(session)) {
                            true => Status::Verified,
                            false => Status::Unavailable,
                        }
                    }
                    _ if has("declared", None) => Status::Declared,
                    Some((session, _)) if has("reported", Some(session)) => Status::Stale,
                    _ => Status::Unknown,
                }
            };
            (capability.clone(), status)
        })
        .collect();
    Ok(statuses)
}

pub fn to_json(statuses: &[(String, Status)]) -> Value {
    json!(
        statuses
            .iter()
            .map(
                |(capability, status)| json!({ "capability": capability, "status": status.label() })
            )
            .collect::<Vec<_>>()
    )
}

/// The capabilities that are known not to work, with why.
pub fn blocking(statuses: &[(String, Status)]) -> Vec<String> {
    statuses
        .iter()
        .filter(|(_, status)| status.blocks())
        .map(|(capability, status)| format!("{capability} ({})", status.label()))
        .collect()
}

/// Is every required capability positively known (not merely "not known to be missing")?
pub fn qualifies(statuses: &[(String, Status)], need_verified: bool) -> bool {
    statuses.iter().all(|(_, status)| match status {
        Status::Verified => true,
        Status::Declared => !need_verified,
        _ => false,
    })
}

/// Agents that positively have every required capability, best first: all verified before declared, then by name.
/// `excluded` are never offered (the failed assignee, the requester, the names that are not assignees).
pub fn candidates(
    conn: &Connection,
    required: &[String],
    excluded: &[&str],
) -> Result<Vec<(String, Checked)>, String> {
    let mut st = conn
        .prepare("SELECT name FROM agents WHERE status = 'active' ORDER BY name")
        .map_err(db_err)?;
    let names: Vec<String> = st
        .query_map([], |r| r.get(0))
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    let need_verified = require_verified();
    let mut found = Vec::new();
    for name in names
        .into_iter()
        .filter(|n| !excluded.contains(&n.as_str()))
    {
        let statuses = evaluate(conn, &name, required)?;
        if qualifies(&statuses, need_verified) {
            found.push((name, statuses));
        }
    }
    found.sort_by_key(|(name, statuses)| {
        let worst = statuses
            .iter()
            .map(|(_, s)| *s)
            .max()
            .unwrap_or(Status::Verified);
        (worst, name.clone())
    });
    Ok(found)
}

/// The list a requester gave, checked: strings only, bounded, no duplicates.
pub fn requested(value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value.filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or("requiredCapabilities must be a list of strings")?;
    if items.len() > MAX_CAPABILITIES {
        return Err(format!(
            "requiredCapabilities has more than {MAX_CAPABILITIES} entries"
        ));
    }
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let name = item
            .as_str()
            .map(str::trim)
            .filter(|n| !n.is_empty() && n.len() <= 128 && !n.chars().any(char::is_control))
            .ok_or("requiredCapabilities must be a list of short strings")?;
        if !out.iter().any(|seen| seen == name) {
            out.push(name.to_owned());
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "../../tests/unit/hub/capabilities_tests.rs"]
mod tests;
