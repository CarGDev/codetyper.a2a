//! Posting a dispatcher message on a task: against the version it was read in, retried once on a fresh read, and
//! never lost without a recorded `message_dropped`.
use super::*;

/// States in which a dispatcher message may still be posted on a task.
const POSTABLE_STATES: [&str; 4] = ["submitted", "working", "input-required", "auth-required"];

pub(super) fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

impl Dispatcher {
    pub(super) fn post_system_message(&self, t: &TaskRow, state: &str, text: &str) -> R<()> {
        self.post_marked_message(t, state, text, None)
    }

    /// Post a dispatcher message. `reason` is the marker that lets the message through the hop cap (see
    /// `sent_by_dispatcher`); plain messages carry none.
    pub(super) fn post_marked_message(
        &self,
        t: &TaskRow,
        state: &str,
        text: &str,
        reason: Option<&str>,
    ) -> R<()> {
        let mut msg = json!({
            "messageId": Uuid::new_v4().to_string(), "role": "agent", "from": "dispatcher",
            "parts": [{ "text": text }], "timestamp": now(), "taskId": t.id,
        });
        if let Some(reason) = reason {
            msg[super::lease_sweep::SYSTEM_MARKER] = json!(reason);
        }
        if self.try_post(t, state, &msg)? {
            self.event(t, "state_change", "dispatcher", state);
            return Ok(());
        }
        // The task changed since it was read. If it is still open, look again once and post against what it is now;
        // if it is over (the assignee just finished it, the sweep just failed it) the message no longer applies. Either
        // way the outcome is written down, never silently lost.
        let fresh = db::task_by_id(&self.conn, &t.id)?;
        let Some(fresh) = fresh.filter(|f| POSTABLE_STATES.contains(&f.state.as_str())) else {
            self.event(
                t,
                "message_dropped",
                "dispatcher",
                &format!("{state}: the task is no longer open"),
            );
            return Ok(());
        };
        if self.try_post(&fresh, state, &msg)? {
            self.event(t, "state_change", "dispatcher", state);
            return Ok(());
        }
        self.event(
            t,
            "message_dropped",
            "dispatcher",
            &format!("{state}: the task kept changing"),
        );
        Err(format!(
            "could not post the {state} message on task {}: it kept changing",
            short_id(&t.id)
        ))
    }

    /// One attempt: append `msg` and set `state`, only if the task is still the version and open state `t` was read in.
    fn try_post(&self, t: &TaskRow, state: &str, msg: &Value) -> R<bool> {
        let mut history: Value = serde_json::from_str(&t.history).map_err(e)?;
        history
            .as_array_mut()
            .ok_or_else(|| format!("the history of task {} is not a list", short_id(&t.id)))?
            .push(msg.clone());
        let changed = self
            .conn
            .execute(
                "UPDATE tasks SET state=?, status_message=?, history=?, updated_at=?, version=version+1, completed_at=CASE WHEN ? IN ('completed','failed','canceled','rejected') THEN ? END
                 WHERE id=? AND version=? AND state IN ('submitted','working','input-required','auth-required')",
                params![state, msg.to_string(), history.to_string(), now(), state, now(), t.id, t.version],
            )
            .map_err(e)?;
        Ok(changed == 1)
    }

    /// A nudge whose claim ran out again and again (its message could never be posted) is ended after NUDGE_MAX_ATTEMPTS
    /// claims instead of being reclaimed for ever. The drop is recorded, and written on the task as a dispatcher note
    /// when the task is still open, because a requester cannot see events through `get_task`. `true` = ended.
    pub(super) fn end_exhausted_nudge(&self, key: &str, t: &TaskRow) -> bool {
        let row: Option<(i64, Option<String>, String)> = self
            .conn
            .query_row(
                "SELECT attempts, pending_since, kind FROM nudges WHERE key = ? AND status = 'claimed'",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        let Some((attempts, since, kind)) = row else {
            return false;
        };
        // A busy-streak assignee row (`pending_since` set) legitimately collects many claims: its streak age bounds it.
        let streak_over = kind == "assignee"
            && since.as_deref().is_some_and(|s| {
                let age = (db::parse_ms(&now()) - db::parse_ms(s)).max(0) as u64;
                age >= super::delivery_budget::BUSY_STREAK_END_MS
            });
        let claims_over = since.is_none() && attempts >= NUDGE_MAX_ATTEMPTS;
        if !(claims_over || streak_over) {
            return false;
        }
        let why =
            format!("a dispatcher message could not be posted after {NUDGE_MAX_ATTEMPTS} attempts");
        self.event(t, "message_dropped", "dispatcher", &why);
        self.finish_nudge(key, "dead", 0, Some(&why));
        log(&format!("task {}: {why}; giving up", short_id(&t.id)));
        if POSTABLE_STATES.contains(&t.state.as_str()) {
            let note = format!("dispatcher: {why}. The task itself is unchanged.");
            // history only: a new status message would be a new wake-up of the task's requester or assignee
            self.note_in_history(t, &note, "message-dropped");
        }
        true
    }

    /// Add a dispatcher note to the history of `t` without touching its state or status message (so it is not a new
    /// message to wake anyone about). Written against the version it was read in, once more on a fresh read; if that
    /// fails too the drop is recorded, never silent.
    pub(super) fn note_in_history(&self, t: &TaskRow, text: &str, reason: &str) {
        let note = json!({
            "messageId": Uuid::new_v4().to_string(), "role": "agent", "from": "dispatcher",
            super::lease_sweep::SYSTEM_MARKER: reason,
            "parts": [{ "text": text }], "timestamp": now(), "taskId": t.id,
        });
        let mut current = t.clone();
        for _ in 0..2 {
            match self.try_note(&current, &note) {
                Ok(true) => return,
                Ok(false) => match db::task_by_id(&self.conn, &t.id) {
                    Ok(Some(fresh)) => current = fresh,
                    _ => break,
                },
                Err(err) => {
                    log(&format!(
                        "note on task {} not written: {err}",
                        short_id(&t.id)
                    ));
                    self.event(
                        t,
                        "message_dropped",
                        "dispatcher",
                        "note: could not be written",
                    );
                    return;
                }
            }
        }
        self.event(
            t,
            "message_dropped",
            "dispatcher",
            "note: the task kept changing",
        );
    }

    fn try_note(&self, t: &TaskRow, note: &Value) -> R<bool> {
        let mut history: Value = serde_json::from_str(&t.history).map_err(e)?;
        history
            .as_array_mut()
            .ok_or_else(|| format!("the history of task {} is not a list", short_id(&t.id)))?
            .push(note.clone());
        let changed = self
            .conn
            .execute(
                "UPDATE tasks SET history=?, version=version+1 WHERE id=? AND version=?",
                params![history.to_string(), t.id, t.version],
            )
            .map_err(e)?;
        Ok(changed == 1)
    }
}
