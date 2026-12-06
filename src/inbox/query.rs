//! The read-only queries behind `inbox`. Parameters are bound; the only text taken from a task is its status message,
//! reduced here to a one-line title and a count of numbered options.
use super::Role;
use crate::hub::db::{now, parse_ms};
use crate::hub::server_deps::BLOCKED_SQL;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::path::Path;

const TITLE_CHARS: usize = 80;
/// Most rows read before the folder filter, so a huge hub cannot make the command slow.
const SCAN_LIMIT: i64 = 5000;
/// A task that spent this many deliveries and has a `dead_letter` event is dead-lettered (the dispatcher's budget).
const DELIVERY_BUDGET: i64 = 3;

pub struct Row {
    pub id: String,
    pub context_id: String,
    pub from: String,
    pub to: String,
    pub state: String,
    pub age_secs: i64,
    pub lease_secs: Option<i64>,
    pub title: String,
    pub directory: Option<String>,
    pub options: usize,
    pub dead_letter: bool,
}

pub struct Found {
    pub rows: Vec<Row>,
    /// How many matched in total, before the limit.
    pub total: usize,
}

/// `text` without terminal escape sequences (`ESC [ ... final byte`); a lone ESC is dropped later with the other
/// control characters.
fn strip_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
        }
    }
    out
}

/// One line, no escape sequences or control characters, at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let plain = strip_escapes(text);
    let first = plain
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    first
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

fn message_text(message: Option<&str>) -> String {
    message
        .and_then(|m| serde_json::from_str::<Value>(m).ok())
        .and_then(|m| m["parts"].as_array().cloned())
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// Lines that start like `1.` or `2)`: the numbered options of a blocking question.
fn count_options(text: &str) -> usize {
    text.lines()
        .filter(|l| {
            let l = l.trim_start();
            let digits = l.chars().take_while(char::is_ascii_digit).count();
            digits > 0 && digits <= 3 && l[digits..].starts_with(['.', ')'])
        })
        .count()
}

fn age(iso: &str) -> i64 {
    ((parse_ms(&now()) - parse_ms(iso)) / 1000).max(0)
}

fn in_folder(task_dir: Option<&str>, folder: &Path) -> bool {
    let Some(dir) = task_dir.filter(|d| !d.is_empty()) else {
        return false;
    };
    let path = Path::new(dir);
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    real.starts_with(folder)
}

/// The one agent with a live session in `folder` (or below it), if there is exactly one.
pub fn infer_agent(conn: &Connection, folder: &Path) -> Result<Option<String>, String> {
    let mut stmt = conn
        .prepare("SELECT DISTINCT agent, directory FROM sessions WHERE status = 'live'")
        .map_err(|_| "the sessions table cannot be read".to_string())?;
    let found: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|_| "the sessions table cannot be read".to_string())?
        .flatten()
        .collect();
    let mut agents: Vec<String> = found
        .into_iter()
        .filter(|(_, dir)| in_folder(Some(dir), folder))
        .map(|(a, _)| a)
        .collect();
    agents.sort();
    agents.dedup();
    Ok(if agents.len() == 1 {
        agents.pop()
    } else {
        None
    })
}

const COLUMNS: &str = "id, context_id, from_agent, to_agent, state, status_message, created_at, updated_at, lease_expires_at, directory, from_directory,
    (state = 'input-required' AND dispatch_attempts >= ?2 AND EXISTS (SELECT 1 FROM events e WHERE e.task_id = tasks.id AND e.kind = 'dead_letter'))";

pub fn waiting(
    conn: &Connection,
    agent: &str,
    role: Role,
    folder: &Path,
    limit: usize,
) -> Result<Found, String> {
    let sql = match role {
        Role::Assignee => format!(
            "SELECT {COLUMNS} FROM tasks
             WHERE ((to_agent = ?1 AND state IN ('submitted','working')) OR (to_agent = 'any' AND state = 'submitted'))
               AND (claimed_by IS NULL OR claimed_by = ?1) AND NOT {BLOCKED_SQL}
             ORDER BY priority DESC, created_at LIMIT {SCAN_LIMIT}"
        ),
        Role::Requester => format!(
            "SELECT {COLUMNS} FROM tasks
             WHERE from_agent = ?1 AND state IN ('input-required','auth-required','completed','failed','rejected')
               AND (requester_seen_at IS NULL OR updated_at > requester_seen_at)
             ORDER BY updated_at LIMIT {SCAN_LIMIT}"
        ),
    };
    let unreadable = |_| "the tasks table cannot be read".to_string();
    let mut stmt = conn.prepare(&sql).map_err(unreadable)?;
    let mapped = stmt
        .query_map(params![agent, DELIVERY_BUDGET], |r| {
            let own = r.get::<_, Option<String>>(10)?;
            let dir = r.get::<_, Option<String>>(9)?;
            let folder_of = if role == Role::Requester {
                own.or_else(|| dir.clone())
            } else {
                dir.clone()
            };
            let text = message_text(r.get::<_, Option<String>>(5)?.as_deref());
            let state: String = r.get(4)?;
            let since: String = r.get(if role == Role::Assignee { 6 } else { 7 })?;
            let lease: Option<String> = r.get(8)?;
            let row = Row {
                id: r.get(0)?,
                context_id: clean(&r.get::<_, String>(1)?, 64),
                from: clean(&r.get::<_, String>(2)?, 64),
                to: clean(&r.get::<_, String>(3)?, 64),
                age_secs: age(&since),
                lease_secs: lease
                    .filter(|l| !l.is_empty())
                    .map(|l| (parse_ms(&l) - parse_ms(&now())) / 1000),
                title: clean(&text, TITLE_CHARS),
                directory: dir.map(|d| d.chars().filter(|c| !c.is_control()).collect()),
                options: if state == "input-required" {
                    count_options(&text)
                } else {
                    0
                },
                dead_letter: r.get::<_, bool>(11)?,
                state,
            };
            Ok((row, folder_of))
        })
        .map_err(unreadable)?;
    let all: Vec<Row> = mapped
        .flatten()
        .filter(|(_, dir)| in_folder(dir.as_deref(), folder))
        .map(|(row, _)| row)
        .collect();
    let total = all.len();
    Ok(Found {
        rows: all.into_iter().take(limit).collect(),
        total,
    })
}
