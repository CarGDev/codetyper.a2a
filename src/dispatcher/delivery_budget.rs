//! The shared dispatch budget of a task (`tasks.dispatch_attempts`, rules in `retry`): every claimed assignee
//! delivery uses one of `MAX_DISPATCH_ATTEMPTS` (a lease re-dispatch spends none itself). The attempt is counted in the same transaction that
//! claims the nudge, so a claim that fails or loses a race counts nothing and a claim never goes uncounted. When the
//! budget is spent the nudge ends `dead`, the task moves to `input-required` with one dispatcher message and the
//! requester decides; only the requester's reply (see the hub's reply path) renews the budget. Requester wake-ups and
//! the pending flow never touch the count. Decisions read database state only, never message text.
//!
//! A unit is one CLAIMED delivery. A lease re-dispatch is not a unit (it is only allowed while one is left); the
//! delivery that follows it is. Known limit: a dispatcher that dies between taking the claim and sending the prompt
//! leaves a unit spent for a prompt that may never have gone out; the claim runs out after `NUDGE_LEASE_MS` and is
//! taken again, so the loss is one unit per crash, and the dead-letter text says some attempts may be unconfirmed.
use super::*;
use crate::dispatcher::retry::{self, AttemptKind, MAX_DISPATCH_ATTEMPTS, RetryStep};
use rusqlite::{Transaction, TransactionBehavior};

/// Marks the one dispatcher message of a dead letter (see `lease_sweep::sent_by_dispatcher`).
const DEAD_LETTER_MARKER: &str = "dead-letter";

/// Reason class when the budget was already spent before the attempt.
const BUDGET_SPENT_CLASS: &str = "delivery budget exhausted";

/// Reason class when the assignee's session stayed busy for `BUSY_GIVE_UP_MS`.
const BUSY_CLASS: &str = "session busy";

/// A session that is busy this long without a break ends the nudge as a dead letter (30 minutes).
const BUSY_GIVE_UP_MS: u64 = 30 * 60_000;

/// A busy-streak assignee row still claimed this long after the give-up point (its dead letter could not be posted) is
/// ended by `end_exhausted_nudge`: such rows legitimately collect many claims, so the claim count cannot bound them.
pub(super) const BUSY_STREAK_END_MS: u64 = BUSY_GIVE_UP_MS + 5 * 60_000;

/// The "busy" event is written at most this often per task and agent (10 minutes).
const BUSY_EVENT_REPEAT_MS: i64 = 600_000;

/// Wait before the next look at a busy session, given how long it has been busy: 5 s, 10 s, 20 s, ... capped at 60 s.
/// Derived from the elapsed time of the streak (stored as the nudge's `pending_since`), so no counter is needed.
pub(super) fn busy_wait_ms(elapsed_ms: u64) -> u64 {
    let (mut waited, mut wait) = (0_u64, 5_000_u64);
    while waited.saturating_add(wait) <= elapsed_ms && wait < 60_000 {
        waited += wait;
        wait = (wait * 2).min(60_000);
    }
    if waited.saturating_add(wait) <= elapsed_ms {
        return 60_000;
    }
    wait
}

/// What claiming an assignee nudge came to.
pub(super) enum Claim {
    Won,
    /// Another dispatcher holds it, or it is delivered, dead or not yet due.
    Lost,
    /// The task already used its whole budget; nothing was claimed or counted.
    Exhausted,
}

/// The failure of a delivery as one of a few fixed words: raw error text can hold paths and secrets, so it is only
/// logged, never stored on the row or written on the task.
pub(super) fn error_class(why: &str) -> &'static str {
    let lower = why.to_ascii_lowercase();
    if why.starts_with(backend::SESSION_REFUSED) {
        "session refused"
    } else if lower.contains("404") {
        "session not found"
    } else if lower.contains("timed out") || lower.contains("timeout") {
        "timeout"
    } else {
        "delivery error"
    }
}

/// Like `error_class`, for the failure to open or find a session: fixed words only, never the raw text.
pub(super) fn session_class(why: &str) -> &'static str {
    match error_class(why) {
        "delivery error" if why.contains("no folder") => "no folder",
        "delivery error" => "could not open a session",
        other => other,
    }
}

impl Dispatcher {
    /// Claim a nudge. For an assignee wake the attempt is counted in the same immediate transaction; every other kind
    /// is claimed exactly as before.
    pub(super) fn claim_counted(
        &self,
        key: &str,
        t: &TaskRow,
        target: &str,
        kind: &str,
    ) -> R<Claim> {
        if kind != "assignee" {
            return Ok(match self.insert_nudge(key, t, target, kind)? {
                true => Claim::Won,
                false => Claim::Lost,
            });
        }
        let tx =
            Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate).map_err(e)?;
        if !self.insert_nudge(key, t, target, kind)? {
            return Ok(Claim::Lost);
        }
        let counted = tx
            .execute(
                "UPDATE tasks SET dispatch_attempts = dispatch_attempts + 1 WHERE id = ? AND dispatch_attempts < ?",
                params![t.id, MAX_DISPATCH_ATTEMPTS],
            )
            .map_err(e)?;
        // Nothing is counted past the budget, but the claim stands: the dead letter below is posted under it, and a
        // message that can never be posted is ended by the usual claim limit instead of being retried for ever (a busy-streak
        // row, which collects many claims legitimately, is ended by the age of its streak instead).
        tx.commit().map_err(e)?;
        Ok(if counted == 1 {
            Claim::Won
        } else {
            Claim::Exhausted
        })
    }

    /// The session was busy: nothing was delivered or refused. The wait grows 5 s -> 60 s with the length of the streak
    /// (`busy_wait_ms`), and the "busy" event is written once per 10 minutes per task and agent, so a busy session is
    /// not claimed and logged on every tick. An ASSIGNEE wake also gives its unit back, times the streak from the
    /// nudge's `pending_since` (unused by assignee rows otherwise) and after `BUSY_GIVE_UP_MS` ends as a dead letter.
    /// A REQUESTER wake never gives up and never touches the count; its streak is timed from the row's `created_at`
    /// (`pending_since` would make the pending-requester scan pick the row up).
    pub(super) fn busy_release(&self, t: &TaskRow, key: &str, target: &str, kind: &str) -> R<()> {
        let assignee = kind == "assignee";
        if assignee {
            let _ = self.conn.execute(
                "UPDATE tasks SET dispatch_attempts = MAX(dispatch_attempts - 1, 0) WHERE id = ?",
                [&t.id],
            );
            let _ = self.conn.execute(
                "UPDATE nudges SET pending_since = ? WHERE key = ? AND pending_since IS NULL",
                params![now(), key],
            );
        }
        let column = if assignee {
            "pending_since"
        } else {
            "created_at"
        };
        let since: Option<String> = self
            .conn
            .query_row(
                &format!("SELECT {column} FROM nudges WHERE key = ?"),
                [key],
                |r| r.get(0),
            )
            .map_err(e)?;
        let elapsed_ms = since
            .map(|s| (db::parse_ms(&now()) - db::parse_ms(&s)).max(0) as u64)
            .unwrap_or(0);
        if assignee && elapsed_ms >= BUSY_GIVE_UP_MS {
            return self.dead_letter(t, key, target, BUSY_CLASS);
        }
        let reported = db::exists(
            &self.conn,
            "SELECT 1 FROM events WHERE task_id = ? AND kind = 'nudge_released' AND detail = 'busy' AND agent = ? AND ts > ?",
            &[&t.id, target, &db::iso_ago_ms(BUSY_EVENT_REPEAT_MS)],
        );
        if !reported {
            self.event(t, "nudge_released", target, "busy");
        }
        self.finish_nudge(
            key,
            "pending",
            busy_wait_ms(elapsed_ms) as i64,
            Some(BUSY_CLASS),
        );
        Ok(())
    }

    /// An assignee prompt could not be delivered: wait as `retry::next_step` says, or dead-letter when the budget is
    /// spent. `immediate` skips the wait (a retired session is replaced on the very next try).
    pub(super) fn assignee_delivery_failed(
        &self,
        t: &TaskRow,
        target: &str,
        key: &str,
        class: &'static str,
        immediate: bool,
    ) -> R<()> {
        let used: i64 = self
            .conn
            .query_row(
                "SELECT dispatch_attempts FROM tasks WHERE id = ?",
                [&t.id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        match retry::next_step(used, AttemptKind::Delivery) {
            RetryStep::DeadLetter { .. } => self.dead_letter(t, key, target, class),
            RetryStep::Retry { delay_ms } => {
                self.event(t, "nudge_released", target, class);
                // `DISPATCH_RETRY_BASE_MS` (default 5000 = the first delay) scales the whole schedule, for tests
                let scaled = delay_ms.saturating_mul(clamp_retry_base(self.cfg.retry_base_ms))
                    / retry::BACKOFF_MS[0];
                let wait = if immediate {
                    0
                } else {
                    i64::try_from(scaled).unwrap_or(i64::MAX)
                };
                self.finish_nudge(key, "pending", wait, Some(class));
                Ok(())
            }
            RetryStep::Idle => Ok(()),
        }
    }

    /// The budget is spent: record it (event `dead_letter`, once per nudge however often this is retried), tell the
    /// requester once (one marked message, state `input-required`) and end the nudge. The event comes first so it exists
    /// even when the message cannot be posted (a damaged task history): then the nudge is not finished here, stays
    /// claimed, and the ordinary claim limit (`NUDGE_MAX_ATTEMPTS`), or for a busy-streak row the age of its streak
    /// (`BUSY_STREAK_END_MS`), ends it without the message.
    pub(super) fn dead_letter(&self, t: &TaskRow, key: &str, target: &str, class: &str) -> R<()> {
        let recorded = db::exists(
            &self.conn,
            "SELECT 1 FROM events WHERE task_id = ? AND kind = 'dead_letter'
             AND ts >= COALESCE((SELECT created_at FROM nudges WHERE key = ?), '')",
            &[&t.id, key],
        );
        if !recorded {
            self.event(t, "dead_letter", target, class);
        }
        let text = format!(
            "dead_letter: {}; last reason: {class}. Reply on this task to retry.",
            retry::dead_letter_text(target)
        );
        self.post_marked_message(t, "input-required", &text, Some(DEAD_LETTER_MARKER))?;
        self.finish_nudge(key, "dead", 0, Some(class));
        log(&format!(
            "task {}: dead letter for {target} ({class}); the requester decides",
            &t.id[..8]
        ));
        Ok(())
    }

    /// A claim found the budget already spent.
    pub(super) fn dead_letter_spent(&self, t: &TaskRow, key: &str, target: &str) -> R<()> {
        self.dead_letter(t, key, target, BUDGET_SPENT_CLASS)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/delivery_budget_fix_tests.rs"]
mod delivery_budget_fix_tests;
#[cfg(test)]
#[path = "../../tests/unit/dispatcher/delivery_budget_tests.rs"]
mod delivery_budget_tests;
