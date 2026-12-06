//! The database steps of the lease sweep, kept apart from the dispatcher so they are plain SQL on a
//! connection. Every change is a compare-and-swap on `version` and only touches a task that is still
//! `submitted` or `working`, so a late `update_task` and the sweep can never both win.
use super::db::{iso_ago_ms, now};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

/// `DISPATCH_LEASE_SECS`: how long a lease lasts, for the dispatcher and for every hub process alike.
///
/// Invariants: a lease is ALWAYS stored, with the same length wherever it is set (claim, update, hand-over,
/// grandfathering, heartbeat), so the hub and the dispatcher can never disagree about whether a task has one. The
/// value `0` does not mean "no lease": it only switches the dispatcher's sweep off (see [`sweep_enabled_from`]).
pub const LEASE_SECS_VAR: &str = "DISPATCH_LEASE_SECS";

/// A week: more is a typo, and keeps the arithmetic far from overflow.
const MAX_LEASE_SECS: u64 = 7 * 24 * 3600;

/// `DISPATCH_LEASE_SECS` from its text: a positive number of seconds, else the default `lease::LEASE_SECS` (60 s: agents
/// heartbeat about every `lease::HEARTBEAT_SECS`, and an assignee whose session is mid-turn is kept alive by the
/// dispatcher). `0`, negative and unreadable values all give the default. Every place that sets a lease (claim, update,
/// hand-over, grandfathering, heartbeat) goes through this one function.
pub fn lease_secs_from(value: Option<&str>) -> u64 {
    positive_secs(value).map_or(super::lease::LEASE_SECS, |n| n.min(MAX_LEASE_SECS))
}

fn positive_secs(value: Option<&str>) -> Option<u64> {
    value
        .map(str::trim)
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| *n > 0)
}

pub fn lease_secs() -> u64 {
    lease_secs_from(std::env::var(LEASE_SECS_VAR).ok().as_deref())
}

/// Is the dispatcher's sweep on? Only `DISPATCH_LEASE_SECS=0` turns it off; leases are stored either way.
pub fn sweep_enabled_from(value: Option<&str>) -> bool {
    value.map(str::trim).and_then(|v| v.parse::<u64>().ok()) != Some(0)
}

pub fn sweep_enabled() -> bool {
    sweep_enabled_from(std::env::var(LEASE_SECS_VAR).ok().as_deref())
}

/// Optional cap on how long a session may keep one task's lease alive just by being mid-turn, in seconds.
pub const MAX_AGE_VAR: &str = "DISPATCH_LEASE_MAX_AGE_SECS";

/// How many lease lengths a session may keep a task alive by being mid-turn before the task counts as stalled.
pub const MAX_AGE_LEASES: u64 = 6;

/// The cap never defaults below this: with the 60 s lease, 6 lease lengths would stop one long build or test run
/// at 6 minutes, and a session that is genuinely mid-turn on the task is exactly the case the cap must not hurt.
pub const MIN_DEFAULT_MAX_AGE_SECS: u64 = 3600;

/// `DISPATCH_LEASE_MAX_AGE_SECS` from its text; unset, `0` or unreadable means `MAX_AGE_LEASES` lease lengths, but at
/// least `MIN_DEFAULT_MAX_AGE_SECS`. An explicit value is honoured as given (up to a week).
pub fn max_age_secs_from(value: Option<&str>, lease_secs: u64) -> u64 {
    positive_secs(value).map_or(
        lease_secs
            .saturating_mul(MAX_AGE_LEASES)
            .max(MIN_DEFAULT_MAX_AGE_SECS),
        |n| n.min(MAX_LEASE_SECS),
    )
}

/// When a lease of `secs` that starts now ends, in the hub's timestamp format.
pub fn lease_deadline_for(secs: u64) -> String {
    // Capped before the conversion: a length that does not fit an i64 of milliseconds can neither
    // overflow nor wrap into the past.
    iso_ago_ms(-(secs.min(MAX_LEASE_SECS) as i64) * 1000)
}

pub fn lease_deadline() -> String {
    lease_deadline_for(lease_secs())
}

/// The newest hand-over of a task to `session`: which task it was and when (epoch ms). The dispatcher records one
/// `handover` event per delivery of an assignee prompt, with the session id as its detail.
pub fn latest_handover(conn: &Connection, session: &str) -> Result<Option<(String, i64)>, String> {
    let row: Option<(Option<String>, String)> = conn
        .query_row(
            "SELECT task_id, ts FROM events WHERE kind = 'handover' AND detail = ? ORDER BY id DESC LIMIT 1",
            [session],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(db_err)?;
    Ok(row.and_then(|(task, ts)| Some((task?, parse_lease_ms(&ts)?))))
}

/// When the task was first handed to any session (epoch ms): the start of its stall clock.
pub fn first_handover(conn: &Connection, task_id: &str) -> Result<Option<i64>, String> {
    let ts: Option<String> = conn
        .query_row(
            "SELECT ts FROM events WHERE kind = 'handover' AND task_id = ? ORDER BY id ASC LIMIT 1",
            [task_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    Ok(ts.and_then(|t| parse_lease_ms(&t)))
}

/// A stored lease time as epoch milliseconds, `None` when the text is not a timestamp (so it is never read as
/// "expired long ago").
pub fn parse_lease_ms(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// The columns the sweep decides on.
#[derive(Debug, Clone)]
pub struct LeasedTask {
    pub id: String,
    pub context_id: String,
    pub to_agent: String,
    pub state: String,
    pub lease_expires_at: Option<String>,
    pub retried: bool,
    pub version: i64,
    pub history: String,
    /// Units of the shared dispatch budget the task has used (deliveries and lease re-dispatches).
    pub dispatch_attempts: i64,
}

const LEASED_COLUMNS: &str = "id, context_id, to_agent, state, lease_expires_at, lease_retried, version, history, dispatch_attempts";

fn leased_from_row(r: &rusqlite::Row) -> rusqlite::Result<LeasedTask> {
    Ok(LeasedTask {
        id: r.get(0)?,
        context_id: r.get(1)?,
        to_agent: r.get(2)?,
        state: r.get(3)?,
        lease_expires_at: r.get(4)?,
        retried: r.get::<_, i64>(5)? != 0,
        version: r.get(6)?,
        history: r.get(7)?,
        dispatch_attempts: r.get(8)?,
    })
}

fn db_err(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Ids of the tasks that hold a lease: `submitted` or `working` with a lease set.
pub fn leased_ids(conn: &Connection) -> Result<Vec<String>, String> {
    let mut st = conn
        .prepare("SELECT id FROM tasks WHERE state IN ('submitted', 'working') AND lease_expires_at IS NOT NULL")
        .map_err(db_err)?;
    let ids = st
        .query_map([], |r| r.get(0))
        .map_err(db_err)?
        .collect::<Result<_, _>>()
        .map_err(db_err)?;
    Ok(ids)
}

pub fn leased_task(conn: &Connection, id: &str) -> Result<Option<LeasedTask>, String> {
    conn.query_row(
        &format!("SELECT {LEASED_COLUMNS} FROM tasks WHERE id = ?"),
        [id],
        leased_from_row,
    )
    .optional()
    .map_err(db_err)
}

/// The history with `message` appended, as the JSON text the column holds.
fn history_with(history: &str, message: &Value) -> Result<String, String> {
    let mut all: Value = serde_json::from_str(history).map_err(|e| e.to_string())?;
    if let Some(list) = all.as_array_mut() {
        list.push(message.clone());
    }
    Ok(all.to_string())
}

/// `lease_retried` is set once and never reset (not even by a requester reply, which renews only the delivery budget):
/// a task gets ONE lease retry in its lifetime, so after a reply its next lease expiry fails at once.
///
/// Give the task back to its assignee: `submitted` again, claimable, no lease until it is handed over, one
/// retry used. It spends NO unit of the dispatch budget (a unit is one claimed delivery, and the delivery that follows
/// is the one that counts), but it is only allowed while a unit is left for that delivery. `false` when the task
/// changed since it was read or no unit was left.
pub fn redispatch(conn: &Connection, task: &LeasedTask, message: &Value) -> Result<bool, String> {
    let (ts, history) = (now(), history_with(&task.history, message)?);
    let n = conn
        .execute(
            "UPDATE tasks SET state='submitted', claimed_by=NULL, lease_expires_at=NULL, lease_retried=1, status_message=?, history=?, updated_at=?, version=version+1
             WHERE id=? AND version=? AND state IN ('submitted','working') AND dispatch_attempts < ?",
            params![message.to_string(), history, ts, task.id, task.version, crate::dispatcher::retry::MAX_DISPATCH_ATTEMPTS],
        )
        .map_err(db_err)?;
    Ok(n == 1)
}

/// End the task as `failed` with `message`. `false` when the task changed since it was read.
pub fn fail(conn: &Connection, task: &LeasedTask, message: &Value) -> Result<bool, String> {
    let (ts, history) = (now(), history_with(&task.history, message)?);
    let n = conn
        .execute(
            "UPDATE tasks SET state='failed', lease_expires_at=NULL, status_message=?, history=?, updated_at=?, completed_at=?, version=version+1
             WHERE id=? AND version=? AND state IN ('submitted','working')",
            params![message.to_string(), history, ts, ts, task.id, task.version],
        )
        .map_err(db_err)?;
    Ok(n == 1)
}

/// Push the lease out to `deadline` because the assignee is demonstrably busy (its session is mid-turn). Same
/// guards as a change (version and open state) but no version bump, like a heartbeat. `false` when the task changed.
pub fn renew(conn: &Connection, task: &LeasedTask, deadline: &str) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE tasks SET lease_expires_at=? WHERE id=? AND version=? AND state IN ('submitted','working')",
            params![deadline, task.id, task.version],
        )
        .map_err(db_err)?;
    Ok(n == 1)
}

/// Start a lease on a task that has none (a hand-over to an agent that has not claimed or updated it yet).
/// Never replaces a lease. Does not touch `version`, like a heartbeat.
pub fn start_if_missing(conn: &Connection, id: &str, deadline: &str) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE tasks SET lease_expires_at=? WHERE id=? AND lease_expires_at IS NULL AND state IN ('submitted','working')",
            params![deadline, id],
        )
        .map_err(db_err)?;
    Ok(n == 1)
}

#[cfg(test)]
mod overflow_tests {
    use super::*;

    #[test]
    fn a_huge_lease_length_is_capped_and_never_overflows_or_lands_in_the_past() {
        let capped = lease_deadline_for(u64::MAX);
        let past_the_cap = lease_deadline_for(1 << 63);
        let now = crate::hub::db::now();
        assert!(
            capped > now && past_the_cap > now,
            "{capped} {past_the_cap} {now}"
        );
        assert_eq!(&capped[..10], &lease_deadline_for(MAX_LEASE_SECS)[..10]);
    }
}
