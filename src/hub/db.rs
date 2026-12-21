//! SQLite state shared by the hub, the dispatcher and `oc` (one WAL file, many processes).
use super::migrations::migrate;
use chrono::{SecondsFormat, Utc};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Row, params_from_iter, types::Value as Sql,
};
use std::path::Path;
use std::time::Duration;

pub const TERMINAL: [&str; 4] = ["completed", "failed", "canceled", "rejected"];
pub const STATES: [&str; 8] = [
    "submitted",
    "working",
    "input-required",
    "auth-required",
    "completed",
    "failed",
    "canceled",
    "rejected",
];

pub const TASK_COLS: &str = "id, context_id, from_agent, to_agent, state, status_message, history, artifacts, created_at, updated_at, requester_seen_at, directory, from_directory, from_session, version, claimed_by, priority, lease_expires_at";

#[derive(Debug, Clone)]
pub struct TaskRow {
    pub id: String,
    pub context_id: String,
    pub from_agent: String,
    pub to_agent: String,
    pub state: String,
    pub status_message: Option<String>,
    pub history: String,
    pub artifacts: String,
    pub created_at: String,
    pub updated_at: String,
    pub requester_seen_at: Option<String>,
    pub directory: Option<String>,
    pub from_directory: Option<String>,
    /// The opencode session the requester runs in; results are routed back to it.
    pub from_session: Option<String>,
    /// Compare-and-swap counter, bumped by every claim/update.
    pub version: i64,
    /// The agent that claimed the task (set by `claim_task`).
    pub claimed_by: Option<String>,
    pub priority: i64,
    /// When the claim's lease ends (ISO-8601 UTC); `None` until claimed. Renewed by `heartbeat_task`.
    pub lease_expires_at: Option<String>,
    /// Set by the dispatcher: the task named a folder itself (vs. one inferred later).
    pub explicit_dir: bool,
}

#[derive(Debug, Clone)]
pub struct SessionRow {
    pub agent: String,
    pub directory: String,
    pub session_id: String,
    pub tmux_target: Option<String>,
    pub status: String,
    pub created_at: String,
    /// The runtime that runs the session; `None` (NULL) is opencode.
    pub backend: Option<String>,
}

/// ISO-8601 UTC with milliseconds, like JS `toISOString()`.
pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn iso_ago_ms(ms: i64) -> String {
    (Utc::now() - chrono::Duration::milliseconds(ms)).to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn parse_ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

pub fn task_from_row(r: &Row) -> rusqlite::Result<TaskRow> {
    Ok(TaskRow {
        id: r.get(0)?,
        context_id: r.get(1)?,
        from_agent: r.get(2)?,
        to_agent: r.get(3)?,
        state: r.get(4)?,
        status_message: r.get(5)?,
        history: r.get(6)?,
        artifacts: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        requester_seen_at: r.get(10)?,
        directory: r.get(11)?,
        from_directory: r.get(12)?,
        from_session: r.get(13)?,
        version: r.get(14)?,
        claimed_by: r.get(15)?,
        priority: r.get(16)?,
        lease_expires_at: r.get(17)?,
        explicit_dir: false,
    })
}

pub fn session_from_row(r: &Row) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        agent: r.get(0)?,
        directory: r.get(1)?,
        session_id: r.get(2)?,
        tmux_target: r.get(3)?,
        status: r.get(4)?,
        created_at: r.get(5)?,
        backend: r.get(6)?,
    })
}

pub const SESSION_COLS: &str =
    "agent, directory, session_id, tmux_target, status, created_at, backend";

/// `SELECT <cols> FROM tasks <tail>` with positional text params.
pub fn tasks(conn: &Connection, tail: &str, params: &[&str]) -> Result<Vec<TaskRow>, String> {
    let sql = format!("SELECT {TASK_COLS} FROM tasks {tail}");
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = st
        .query_map(
            params_from_iter(params.iter().map(|p| Sql::Text(p.to_string()))),
            task_from_row,
        )
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

pub fn task_by_id(conn: &Connection, id: &str) -> Result<Option<TaskRow>, String> {
    Ok(tasks(conn, "WHERE id = ?", &[id])?.into_iter().next())
}

pub fn sessions(conn: &Connection, tail: &str, params: &[&str]) -> Result<Vec<SessionRow>, String> {
    let sql = format!("SELECT {SESSION_COLS} FROM sessions {tail}");
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = st
        .query_map(
            params_from_iter(params.iter().map(|p| Sql::Text(p.to_string()))),
            session_from_row,
        )
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Open (creating if needed) the shared database. `busy_timeout` is set BEFORE anything that
/// takes a lock, or two processes starting at once fail with "database is locked".
pub fn open(path: &Path) -> Result<Connection, String> {
    open_inner(path, true)
}

/// Open after a caller has already acquired the migration lock and handled legacy state.
pub fn open_after_migration(path: &Path) -> Result<Connection, String> {
    open_inner(path, false)
}

fn open_inner(path: &Path, migrate_legacy: bool) -> Result<Connection, String> {
    if migrate_legacy
        && std::env::var_os("A2A_DB").is_none()
        && path == crate::paths::runtime_home().join("hub.db")
    {
        crate::paths::migrate_legacy(&crate::paths::runtime_home(), &crate::paths::legacy_home())?;
    }
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        if path.starts_with(crate::paths::runtime_home()) {
            crate::paths::ensure_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        } else {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
    }
    let conn = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::paths::ensure_private_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    conn.busy_timeout(Duration::from_millis(8000))
        .map_err(|e| e.to_string())?;
    for attempt in 0.. {
        match conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0)) {
            Ok(_) => break,
            Err(e) if attempt >= 5 => return Err(e.to_string()),
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
    migrate(&conn, path)?;
    conn.execute_batch("PRAGMA foreign_keys = ON")
        .map_err(|e| e.to_string())?;
    Ok(conn)
}

pub fn open_read_compat(path: &Path) -> Result<(Connection, Option<String>), String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    conn.busy_timeout(Duration::from_millis(8000))
        .map_err(|e| e.to_string())?;
    Ok((conn, None))
}

/// Record an interactive session (one that lives in a tmux pane): older live rows of the same agent in
/// the same folder and runtime are retired so the newest session is the one results are sent to.
pub fn register_interactive(
    conn: &Connection,
    agent: &str,
    directory: &str,
    session: &str,
    pane: &str,
    backend: &str,
) -> rusqlite::Result<()> {
    ensure_agent(conn, agent)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE sessions SET status='stale' WHERE agent=? AND directory=? AND backend=? AND status='live'",
        rusqlite::params![agent, directory, backend],
    )?;
    let t = now();
    tx.execute(
        "INSERT INTO sessions (agent, directory, session_id, tmux_target, backend, created_at, last_seen_at) VALUES (?,?,?,?,?,?,?)",
        rusqlite::params![agent, directory, session, pane, backend, t, t],
    )?;
    tx.commit()
}

/// Foreign keys need the rows a task points at; create placeholders (`INSERT OR IGNORE`, so a real
/// card or context is never overwritten).
pub fn ensure_agent(conn: &Connection, name: &str) -> rusqlite::Result<()> {
    let t = now();
    conn.execute(
        "INSERT OR IGNORE INTO agents (name, card, status, created_at, updated_at) VALUES (?, '{}', 'active', ?, ?)",
        rusqlite::params![name, t, t],
    )
    .map(|_| ())
}

pub fn ensure_context(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    let t = now();
    conn.execute(
        "INSERT OR IGNORE INTO contexts (id, state, created_at, updated_at) VALUES (?, 'active', ?, ?)",
        rusqlite::params![id, t, t],
    )
    .map(|_| ())
}

/// Best-effort trace event: its own errors are ignored so tracing can never break a tick or a tool
/// call. Tokens and cost are only set by `record_usage`. The event is tied to the task's current execution
/// attempt, so a task's history can be read per attempt.
pub fn record_event(
    conn: &Connection,
    task_id: Option<&str>,
    context_id: Option<&str>,
    kind: &str,
    agent: Option<&str>,
    detail: Option<&str>,
) {
    let _ = conn.execute(
        "INSERT INTO events (ts, task_id, context_id, kind, agent, detail, execution_id)
         VALUES (?1,?2,?3,?4,?5,?6,(SELECT current_execution_id FROM tasks WHERE id = ?2))",
        rusqlite::params![now(), task_id, context_id, kind, agent, detail],
    );
}

/// A usage event: tokens in/out, cost and model for one task, with the details (cache, reasoning,
/// cumulative session totals) as JSON in `detail`. Best effort like `record_event`.
#[allow(clippy::too_many_arguments)]
pub fn record_usage(
    conn: &Connection,
    task_id: &str,
    context_id: &str,
    agent: &str,
    tokens_in: i64,
    tokens_out: i64,
    cost_usd: Option<f64>,
    model: Option<&str>,
    detail: &str,
) {
    let _ = conn.execute(
        "INSERT INTO events (ts, task_id, context_id, kind, agent, detail, tokens_in, tokens_out, cost_usd, model) VALUES (?,?,?,'usage',?,?,?,?,?,?)",
        rusqlite::params![now(), task_id, context_id, agent, detail, tokens_in, tokens_out, cost_usd, model],
    );
}

/// One usage event read from another tool's own log (not written by the dispatcher).
pub struct SourcedUsage<'a> {
    pub source: &'a str,
    /// The tool's own id for the turn; (source, reference) is unique, so a rerun inserts nothing.
    pub reference: &'a str,
    pub ts: &'a str,
    pub session: &'a str,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    pub cost_usd: Option<f64>,
    pub model: &'a str,
    pub detail: &'a str,
}

/// Insert a usage event of another source; false when that (source, reference) is already stored.
pub fn record_usage_from(conn: &Connection, u: &SourcedUsage) -> bool {
    let agent: Option<String> = conn
        .query_row(
            "SELECT CASE WHEN COUNT(DISTINCT NULLIF(agent, '')) = 1 THEN MAX(NULLIF(agent, '')) END
             FROM sessions
             WHERE session_id = ? AND backend = 'claude'",
            [u.session],
            |row| row.get(0),
        )
        .ok()
        .flatten();
    conn.execute(
        "INSERT OR IGNORE INTO events (ts, task_id, kind, agent, detail, tokens_in, tokens_out, tokens_cache_read, tokens_cache_write, cost_usd, model, source, ref) VALUES (?,?,'usage',?,?,?,?,?,?,?,?,?,?)",
        rusqlite::params![u.ts, u.session, agent, u.detail, u.tokens_in, u.tokens_out, u.cache_read, u.cache_write, u.cost_usd, u.model, u.source, u.reference],
    )
    .is_ok_and(|n| n > 0)
}

pub fn exists(conn: &Connection, sql: &str, params: &[&str]) -> bool {
    conn.query_row(
        sql,
        params_from_iter(params.iter().map(|p| Sql::Text(p.to_string()))),
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

#[cfg(test)]
#[path = "../../tests/unit/hub/db_tests.rs"]
mod tests;
