//! The PENDING part of `oc status`: results that wait for an orchestrator session. Read-only, bound parameters,
//! counts and dispatcher-written reasons only: never task text.
use crate::hub::db;
use rusqlite::Connection;
use serde_json::{Value, json};

/// The events of the last day that tell what became of waiting results; their names are all `oc status` shows of them.
const EVENTS: [&str; 6] = [
    "pending_gave_up",
    "pending_expired",
    "pending_superseded",
    "reopen",
    "reopen_failed",
    "message_dropped",
];

/// Hints for at most this many hop-capped contexts, so the output stays a few lines.
const HINT_LIMIT: i64 = 3;

/// A context id is printed in a command to copy, so only plain identifier characters are allowed through.
fn printable(context: &str) -> bool {
    !context.is_empty()
        && context.len() <= 64
        && context
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The reasons the dispatcher writes into a pending row (`pending_flow`, `pending`, `reopen`). Anything else read from
/// the database is shown as `other`, so a reason can never carry text from anywhere else.
pub(crate) const KNOWN_REASONS: [&str; 17] = [
    "no open session",
    "reopening orchestrator session",
    "two requester sessions",
    "hop cap",
    "reopen cap",
    "reopen disabled",
    "reopen is only for the orchestrator",
    "reopen did not produce a session",
    "could not record the reopen",
    "folder cannot be used",
    "no folder to reopen",
    "project folder unavailable",
    "could not reopen a session",
    "a session appeared",
    "superseded by a newer result",
    "the task no longer exists",
    "unknown",
];

/// `reopen not available for <backend>` where the backend is a plain word.
pub(crate) fn is_known_reason(reason: &str) -> bool {
    KNOWN_REASONS.contains(&reason)
        || reason
            .strip_prefix("reopen not available for ")
            .is_some_and(|b| {
                !b.is_empty() && b.len() <= 20 && b.chars().all(|c| c.is_ascii_alphanumeric())
            })
}

fn shown_reason(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    match is_known_reason(&clean) && clean == raw {
        true => clean,
        false => "other".to_string(),
    }
}

fn reasons(d: &Connection) -> Vec<(String, i64)> {
    let Ok(mut st) = d.prepare(
        "SELECT COALESCE(reason, 'unknown'), COUNT(*) FROM nudges WHERE kind = 'requester' AND status = 'pending'
         AND pending_since IS NOT NULL GROUP BY 1 ORDER BY 2 DESC, 1",
    ) else {
        return Vec::new();
    };
    let rows: Vec<(String, i64)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default();
    let mut merged: Vec<(String, i64)> = Vec::new();
    for (raw, n) in rows {
        let shown = shown_reason(&raw);
        match merged.iter_mut().find(|(r, _)| *r == shown) {
            Some(entry) => entry.1 += n,
            None => merged.push((shown, n)),
        }
    }
    merged.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    merged
}

fn oldest_age_secs(d: &Connection) -> Option<i64> {
    let Ok(mut st) = d.prepare(
        "SELECT pending_since FROM nudges WHERE kind = 'requester' AND status = 'pending' AND pending_since IS NOT NULL",
    ) else {
        return None;
    };
    let oldest = st
        .query_map([], |r| r.get::<_, String>(0))
        .ok()?
        .flatten()
        .filter_map(|since| chrono::DateTime::parse_from_rfc3339(&since).ok())
        .map(|at| at.timestamp_millis())
        .min()?;
    Some(((chrono::Utc::now().timestamp_millis() - oldest) / 1000).max(0))
}

fn hop_capped_contexts(d: &Connection) -> Vec<String> {
    let Ok(mut st) = d.prepare(
        "SELECT DISTINCT context_id FROM nudges WHERE kind = 'requester' AND status = 'pending' AND reason = 'hop cap'
         ORDER BY context_id LIMIT ?",
    ) else {
        return Vec::new();
    };
    st.query_map([HINT_LIMIT], |r| r.get::<_, String>(0))
        .map(|rows| rows.flatten().filter(|c| printable(c)).collect())
        .unwrap_or_default()
}

/// A folder named in a hint: no control characters (never a raw escape sequence on a terminal), bounded length.
fn printable_path(dir: &str) -> bool {
    !dir.is_empty() && dir.len() <= 4096 && dir.chars().all(|c| !c.is_control())
}

/// Folders whose pending rows are held by the per-hour reopen cap (`pending::HoldReason::ReopenCap`). Unlike the hop
/// cap, nothing here raises or resets that cap on command: it only self-clears once an hour passes without a new
/// reopen in the folder, or at once if a live requester session is registered there. The hint says so instead of
/// naming a command that might not work.
fn reopen_capped_folders(d: &Connection) -> Vec<String> {
    let Ok(mut st) = d.prepare(
        "SELECT DISTINCT COALESCE(t.directory, t.from_directory, '') FROM nudges n JOIN tasks t ON t.id = n.task_id
         WHERE n.kind = 'requester' AND n.status = 'pending' AND n.reason = 'reopen cap'
         ORDER BY 1 LIMIT ?",
    ) else {
        return Vec::new();
    };
    st.query_map([HINT_LIMIT], |r| r.get::<_, String>(0))
        .map(|rows| rows.flatten().filter(|d| printable_path(d)).collect())
        .unwrap_or_default()
}

/// One hint per reopen-capped folder, naming it and what actually releases the hold.
fn reopen_cap_hints(d: &Connection) -> Vec<String> {
    reopen_capped_folders(d)
        .iter()
        .map(|dir| format!(
            "{dir}: held by the reopen cap (no command releases it; it clears once a live orchestrator session is registered there, or within an hour)"
        ))
        .collect()
}

fn events_last_day(d: &Connection) -> Vec<(&'static str, i64)> {
    let since = db::iso_ago_ms(86_400_000);
    EVENTS
        .iter()
        .map(|kind| {
            let n = d
                .query_row(
                    "SELECT COUNT(*) FROM events WHERE kind = ? AND ts >= ?",
                    [*kind, since.as_str()],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0);
            (*kind, n)
        })
        .collect()
}

/// Tasks waiting for their dependencies (`blockedBy`): how many, and the age in seconds of the oldest. Counts only.
fn blocked(d: &Connection) -> (i64, Option<i64>) {
    let sql = format!(
        "SELECT COUNT(*), MIN(created_at) FROM tasks WHERE state = 'submitted' AND {}",
        crate::hub::server_deps::BLOCKED_SQL
    );
    let Ok((count, oldest)) = d.query_row(&sql, [], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
    }) else {
        return (0, None);
    };
    let age = oldest
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(&at).ok())
        .map(|at| ((chrono::Utc::now().timestamp_millis() - at.timestamp_millis()) / 1000).max(0));
    (count, age)
}

/// Tasks the dispatcher gave up delivering (a `dead_letter` event in the last day) that still wait for the requester's
/// reply: the task is `input-required` and its budget is still spent (a reply renews it).
fn dead_letters(d: &Connection) -> i64 {
    d.query_row(
        "SELECT COUNT(*) FROM tasks WHERE state = 'input-required' AND dispatch_attempts >= ?
         AND EXISTS (SELECT 1 FROM events e WHERE e.task_id = tasks.id AND e.kind = 'dead_letter' AND e.ts >= ?)",
        rusqlite::params![crate::dispatcher::retry::MAX_DISPATCH_ATTEMPTS, db::iso_ago_ms(86_400_000)],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// Assignee deliveries that failed and are waiting for their next attempt. A row can stay `pending` after its task
/// moved on (claimed, finished or canceled); nothing is left to deliver then, so only `submitted` tasks count.
fn delivery_retries(d: &Connection) -> i64 {
    d.query_row(
        "SELECT COUNT(*) FROM nudges n JOIN tasks t ON t.id = n.task_id
         WHERE n.kind = 'assignee' AND n.status = 'pending' AND t.state = 'submitted'",
        [],
        |r| r.get(0),
    )
    .unwrap_or(0)
}

/// The additive `pending` block of `oc status --json`.
pub fn block(d: &Connection) -> Value {
    let by_reason = reasons(d);
    let waiting: i64 = by_reason.iter().map(|(_, n)| n).sum();
    let (blocked_count, blocked_age) = blocked(d);
    json!({
        "blocked": { "count": blocked_count, "oldest_age_secs": blocked_age },
        "dead_letters": dead_letters(d),
        "delivery_retries": delivery_retries(d),
        "waiting": waiting,
        "by_reason": by_reason.into_iter().map(|(k, n)| (k, json!(n))).collect::<serde_json::Map<String, Value>>(),
        "oldest_age_secs": oldest_age_secs(d),
        "last_24h": events_last_day(d).into_iter().map(|(k, n)| (k.to_string(), json!(n))).collect::<serde_json::Map<String, Value>>(),
        "hints": hop_capped_contexts(d).iter().map(|c| format!("run: oc continue {c}"))
            .chain(reopen_cap_hints(d))
            .collect::<Vec<_>>(),
    })
}

fn age_text(secs: i64) -> String {
    match secs {
        s if s < 120 => format!("{s}s"),
        s if s < 7_200 => format!("{}m", s / 60),
        s => format!("{}h", s / 3_600),
    }
}

/// The lines `oc status` prints; none when nothing waits and nothing happened in the last day.
pub fn lines(d: &Connection) -> Vec<String> {
    let by_reason = reasons(d);
    let waiting: i64 = by_reason.iter().map(|(_, n)| n).sum();
    let recent: Vec<String> = events_last_day(d)
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(kind, n)| format!("{kind} {n}"))
        .collect();
    let (blocked_count, blocked_age) = blocked(d);
    let (dead, retries) = (dead_letters(d), delivery_retries(d));
    if waiting == 0 && recent.is_empty() && blocked_count == 0 && dead == 0 && retries == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    if dead > 0 {
        out.push(format!(
            "DEAD-LETTER: {dead} task(s) waiting for your reply (reply on the task to retry)"
        ));
    }
    if retries > 0 {
        out.push(format!("DELIVERY RETRIES: {retries} in progress"));
    }
    if blocked_count > 0 {
        let oldest = blocked_age.map_or(String::new(), |s| format!(", oldest {}", age_text(s)));
        out.push(format!(
            "BLOCKED: {blocked_count} task(s) waiting for dependencies{oldest}"
        ));
    }
    if waiting > 0 {
        let oldest =
            oldest_age_secs(d).map_or(String::new(), |s| format!(", oldest {}", age_text(s)));
        out.push(format!(
            "PENDING: {waiting} result(s) waiting for an orchestrator session{oldest}"
        ));
        out.extend(
            by_reason
                .iter()
                .map(|(reason, n)| format!("  {reason}: {n}")),
        );
        out.extend(
            hop_capped_contexts(d)
                .iter()
                .map(|c| format!("  run: oc continue {c}")),
        );
        out.extend(reopen_cap_hints(d).iter().map(|h| format!("  {h}")));
    }
    if !recent.is_empty() {
        out.push(format!("pending, last 24h: {}", recent.join(", ")));
    }
    out
}

#[cfg(test)]
#[path = "../../tests/unit/launcher/pending_status_tests.rs"]
mod tests;
