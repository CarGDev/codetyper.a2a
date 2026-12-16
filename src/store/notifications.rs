//! Notifications to a requester (`nudges`; delivery attempts and receipts follow by trigger).
use super::StoreError;
use crate::hub::db::now;
use rusqlite::{Connection, params};

/// How the requester came to have a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// A read (the inbox, `get_task` under its own name, `ack_event`): the task also leaves the requester's inbox.
    Read,
    /// An action that itself changes the task (a reply, an answer, a retry): only the notification is settled, so a
    /// result that arrives in the same millisecond as the action can never be mistaken for one already read.
    Acted,
}

/// Record that the requester has the notification of this task, and with `resolution` what it did about it. The
/// first acknowledgment time is kept.
pub fn acknowledge(
    conn: &Connection,
    task_id: &str,
    seen: Seen,
    resolution: Option<&str>,
) -> Result<(), StoreError> {
    let ts = now();
    if seen == Seen::Read {
        conn.execute(
            "UPDATE tasks SET requester_seen_at = ? WHERE id = ? AND (requester_seen_at IS NULL OR requester_seen_at < updated_at)",
            params![ts, task_id],
        )?;
    }
    conn.execute(
        "UPDATE nudges SET acknowledged_at = COALESCE(acknowledged_at, ?1),
           resolved_at = CASE WHEN ?2 IS NOT NULL THEN COALESCE(resolved_at, ?1) ELSE resolved_at END,
           resolution = COALESCE(resolution, ?2)
         WHERE task_id = ?3 AND kind IN ('requester','baseline')",
        params![ts, resolution, task_id],
    )?;
    Ok(())
}

/// Which session a nudge reached and through which runtime, on the attempt row its delivery just wrote.
pub fn note_delivery(
    conn: &Connection,
    key: &str,
    session: &str,
    transport: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE delivery_attempts SET target_session_id = ?, transport = ?
         WHERE id = (SELECT MAX(id) FROM delivery_attempts WHERE nudge_id = ?)",
        params![session, transport, key],
    )?;
    Ok(())
}

/// Release a delivered nudge for one more delivery, saying why. `false` when it was not in the delivered state.
pub fn release_for_redelivery(
    conn: &Connection,
    key: &str,
    reason: &str,
    count_reminder: bool,
) -> Result<bool, StoreError> {
    let changed = conn.execute(
        "UPDATE nudges SET status = 'pending', next_attempt_at = NULL, reason = ?1, updated_at = ?2,
           reminders = reminders + ?3 WHERE key = ?4 AND status = 'delivered'",
        params![reason, now(), count_reminder as i64, key],
    )?;
    Ok(changed == 1)
}

/// Delivered, unacknowledged requester nudges older than `before` with at most `max_reminders` reminders so far:
/// `(key, task id, reminders)`.
pub fn unacknowledged(
    conn: &Connection,
    before: &str,
    max_reminders: i64,
) -> Result<Vec<(String, String, i64)>, StoreError> {
    let mut st = conn.prepare(
        "SELECT n.key, n.task_id, n.reminders FROM nudges n JOIN tasks t ON t.id = n.task_id
         WHERE n.kind = 'requester' AND n.status = 'delivered' AND n.acknowledged_at IS NULL
           AND n.delivered_at < ?1 AND n.reminders <= ?2
           AND (t.requester_seen_at IS NULL OR t.requester_seen_at < t.updated_at)
           AND t.state IN ('input-required','auth-required','completed','failed','rejected','verifying')
         ORDER BY n.delivered_at LIMIT 20",
    )?;
    let rows = st
        .query_map(params![before, max_reminders], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// The reminders of a nudge are spent: say so on the row, once.
pub fn mark_unacknowledged(conn: &Connection, key: &str) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE nudges SET reminders = reminders + 1, reason = 'unacknowledged' WHERE key = ?",
        [key],
    )?;
    Ok(())
}
