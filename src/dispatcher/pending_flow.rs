//! A requester result with no session to go to stays pending in the nudges table: retried with the backoff of
//! `pending`, delivered once a single valid requester session exists, and told to the requester once through a note
//! in the task history. The decisions are `pending::next_step`; this file only reads the facts and applies the answer.
use super::lease_sweep::{is_hop_cap_notice, is_lease_failure};
use super::nudges::iso_after_ms;
use super::pending::{self, Row, RowStatus, Step, World};
use super::posting::short_id;
use super::reopen_flow::Folder;
use super::*;

#[cfg(test)]
use super::reopen_flow::{REOPEN_WAIT_MS, folder_key};

const NO_SESSION: &str = "no open session";
const SUPERSEDED: &str = "superseded by a newer result";
const GONE: &str = "the task no longer exists";
pub(super) const PENDING_NOTE: &str = "result is waiting for an orchestrator session";
pub(super) const PENDING_MARKER: &str = "pending-requester";

/// What to do with a requester nudge that found no session, as decided by the pure rules.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    /// Keep the row pending, retried with backoff, and say why.
    Park { reason: &'static str },
    /// Stop trying; the result stays in the hub.
    GiveUp { reason: &'static str },
    /// Open an orchestrator session (if nothing stands in the way) and look again soon.
    Reopen,
}

pub(super) fn outcome_for(step: Step) -> Outcome {
    match step {
        Step::Hold(hold) => Outcome::Park {
            reason: hold.reason(),
        },
        Step::GiveUp(why) => Outcome::GiveUp {
            reason: why.reason(),
        },
        Step::Reopen => Outcome::Reopen,
        Step::Idle | Step::Wait { .. } | Step::Deliver => Outcome::Park { reason: NO_SESSION },
    }
}

impl Dispatcher {
    /// Live sessions of the backend the result goes through that run the requester agent in the task's project,
    /// never one the assignee runs in. The single count every call site uses, so "none" and "two" mean the same
    /// thing to `requester_session` and to the pending rules (`requester_session` reports both as no session).
    pub(super) fn requester_session_count(&self, t: &TaskRow, directory: Option<&str>) -> R<usize> {
        let Some(dir) = directory else {
            return Ok(0);
        };
        let live = db::sessions(
            &self.conn,
            "WHERE agent = ? AND status = 'live'",
            &[&t.from_agent],
        )?;
        let backend = self.backend_for_task(t, &t.from_agent);
        let mut count = 0;
        for session in live
            .into_iter()
            .filter(|s| s.backend.as_deref() == backend.stored_name())
        {
            let in_project = session.directory == dir || same_project(dir, &session.directory);
            if in_project && !self.is_assignee_session(t, &session.session_id)? {
                count += 1;
            }
        }
        Ok(count)
    }

    /// A requester nudge this dispatcher holds a claim on found no valid session: decide with the rules, then park the
    /// row as `pending` (visible, retried when due) or, when the rules say stop, end it. The first time a row parks the
    /// requester gets one note in the task history.
    pub(super) fn park_requester(&self, t: &TaskRow, key: &str, directory: Option<&str>) -> R<()> {
        let (attempts, reopened): (i64, i64) = self
            .conn
            .query_row(
                "SELECT attempts, reopen_attempts FROM nudges WHERE key = ?",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(e)?;
        let misses = u32::try_from(attempts.saturating_sub(1)).unwrap_or(u32::MAX);
        let row = Row {
            status: RowStatus::Pending,
            attempts: misses,
            next_attempt_at_ms: 0,
            reopen_attempts: u32::try_from(reopened).unwrap_or(u32::MAX),
        };
        // resolved once: the cap, the opener and the unusable-folder rule all use this one answer
        let folder = directory.map(Folder::of);
        let world = World {
            requester_sessions: self.requester_session_count(t, directory)?,
            // the hop cap is decided before this point (in `nudge`, and in the scan for rows already pending)
            hop_capped: false,
            folder_reopens_last_hour: self.folder_reopens_last_hour(folder.as_ref())?,
        };
        match outcome_for(pending::next_step(&row, &world, db::parse_ms(&now()))) {
            Outcome::GiveUp { reason } => self.give_up_pending(t, key, reason),
            Outcome::Reopen => self.reopen_or_park(t, key, folder.as_ref(), misses),
            Outcome::Park { reason } => self.park(t, key, reason, pending::backoff_ms(misses)),
        }
    }
}

/// How long a pending result may wait for a requester session: 7 days.
pub(super) const PENDING_MAX_AGE_SECS: u64 = 7 * 86_400;

/// Most pending rows looked at in one tick, oldest first, so a large backlog cannot slow a tick down.
pub(super) const PENDING_SCAN_LIMIT: usize = 50;

pub(super) fn max_age_secs_from(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(PENDING_MAX_AGE_SECS)
}

impl Dispatcher {
    /// The pending requester rows that are due, least recently looked at first (then oldest), at most `limit`:
    /// independent of the age of their task. Every look refreshes `updated_at`, so rows that stay due (a busy
    /// session) go to the back and cannot keep the ones behind them out of the limit.
    pub(super) fn due_pending_rows(&self, limit: usize) -> R<Vec<(String, String)>> {
        let mut st = self
            .conn
            .prepare(
                "SELECT key, task_id FROM nudges WHERE kind = 'requester' AND status = 'pending' AND pending_since IS NOT NULL
                 AND (next_attempt_at IS NULL OR next_attempt_at <= ?) ORDER BY updated_at, pending_since LIMIT ?",
            )
            .map_err(e)?;
        let rows = st
            .query_map(params![now(), limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }

    /// Every due pending requester row gets looked at, however old its task: replaced by a newer result and ended
    /// (`pending_superseded`), too old and ended (`pending_expired`), held by the hop cap, or tried again through the
    /// normal nudge. Nothing is dropped without an event.
    pub(super) fn scan_pending_requesters(&mut self) -> R<()> {
        for (key, task_id) in self.due_pending_rows(PENDING_SCAN_LIMIT)? {
            if let Err(err) = self.review_pending(&key, &task_id) {
                log(&format!("pending row {key}: {err}"));
                if let Err(defer_err) = self.defer_row(&key) {
                    super::tick_stages::report("pending row deferral", &defer_err);
                }
            }
        }
        Ok(())
    }

    /// A row whose review failed would stay first in the scan for ever: it is looked at again after a pause.
    pub(super) fn defer_row(&self, key: &str) -> R<()> {
        self.conn
            .execute(
                "UPDATE nudges SET updated_at = ?, next_attempt_at = ? WHERE key = ? AND status = 'pending'",
                params![now(), iso_after_ms(pending::BACKOFF_CAP_MS as i64), key],
            )
            .map(|_| ())
            .map_err(e)
    }

    fn review_pending(&mut self, key: &str, task_id: &str) -> R<()> {
        let Some(mut t) = db::task_by_id(&self.conn, task_id)? else {
            return self.end_pending(key, None, task_id, "pending_superseded", GONE);
        };
        // the key is `<task>:<message id>:requester`: the row belongs to that message
        let message = key
            .strip_prefix(task_id)
            .and_then(|k| k.strip_prefix(':'))
            .and_then(|k| k.strip_suffix(":requester"));
        if message != Some(status_message_id(&t).as_str()) {
            return self.end_pending(key, Some(&t), task_id, "pending_superseded", SUPERSEDED);
        }
        if self.pending_too_old(key)? {
            let days = self.cfg.pending_max_age_secs.div_ceil(86_400);
            let reason =
                format!("no orchestrator session for {days} days; result stays in the hub");
            return self.end_pending(key, Some(&t), task_id, "pending_expired", &reason);
        }
        if self.cap_holds(&t)? {
            return self.hold_for_cap(key, &t);
        }
        t.explicit_dir = t.directory.as_deref().is_some_and(|d| !d.is_empty())
            || t.from_directory.as_deref().is_some_and(|d| !d.is_empty());
        let directory = self.effective_directory(&t)?;
        t.directory = directory.clone();
        let target = t.from_agent.clone();
        self.nudge(&t, "requester", &target, directory.as_deref())
    }

    fn pending_too_old(&self, key: &str) -> R<bool> {
        let since: Option<String> = self
            .conn
            .query_row(
                "SELECT pending_since FROM nudges WHERE key = ?",
                [key],
                |r| r.get(0),
            )
            .map_err(e)?;
        let max_ms =
            i64::try_from(self.cfg.pending_max_age_secs.saturating_mul(1000)).unwrap_or(i64::MAX);
        Ok(since.is_some_and(|s| db::parse_ms(&now()) - db::parse_ms(&s) > max_ms))
    }

    /// The same cap test `nudge` applies, so a result the cap holds does not stay due (and first in the scan).
    pub(super) fn cap_holds(&self, t: &TaskRow) -> R<bool> {
        let capped = self.hops(&t.context_id)? >= self.allowed_hops(&t.context_id);
        Ok(capped && !(is_hop_cap_notice(t) || is_lease_failure(t)))
    }

    fn hold_for_cap(&self, key: &str, t: &TaskRow) -> R<()> {
        let attempts: i64 = self
            .conn
            .query_row("SELECT attempts FROM nudges WHERE key = ?", [key], |r| {
                r.get(0)
            })
            .map_err(e)?;
        let wait = pending::backoff_ms(u32::try_from(attempts).unwrap_or(u32::MAX));
        self.conn
            .execute(
                "UPDATE nudges SET reason = ?, last_error = ?, next_attempt_at = ?, updated_at = ? WHERE key = ? AND status = 'pending'",
                params![
                    pending::HoldReason::HopCap.reason(),
                    format!("hop cap; run: oc continue {}", t.context_id),
                    iso_after_ms(wait as i64),
                    now(),
                    key
                ],
            )
            .map_err(e)?;
        Ok(())
    }

    /// End a pending row for good and say so: once (the update only matches a row that is still pending), with an
    /// event and the reason in the row, so `oc status` can show it later.
    fn end_pending(
        &self,
        key: &str,
        t: Option<&TaskRow>,
        task_id: &str,
        event: &str,
        reason: &str,
    ) -> R<()> {
        let ended = self
            .conn
            .execute(
                "UPDATE nudges SET status='dead', reason=?, last_error=?, updated_at=?, claimed_by=NULL, claim_expires_at=NULL WHERE key=? AND status='pending'",
                params![reason, reason, now(), key],
            )
            .map_err(e)?;
        if ended == 1 {
            db::record_event(
                &self.conn,
                Some(task_id),
                t.map(|t| t.context_id.as_str()),
                event,
                Some("dispatcher"),
                Some(reason),
            );
            log(&format!(
                "task {}: {event} ({reason}); the result stays in the hub",
                short_id(task_id)
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "pending_fix_tests.rs"]
mod fix_tests;
#[cfg(test)]
#[path = "reopen_review_tests.rs"]
mod reopen_review_tests;
#[cfg(test)]
#[path = "reopen_tests.rs"]
mod reopen_tests;
#[cfg(test)]
#[path = "pending_scan_tests.rs"]
mod scan_tests;
#[cfg(test)]
#[path = "pending_flow_tests.rs"]
mod tests;
