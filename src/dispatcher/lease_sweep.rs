//! The lease sweep: what happens to a claimed task whose assignee stopped renewing its lease.
//!
//! Order, by `hub::lease::next_action`: a context at its hop cap fails the task (re-dispatching would add a hop);
//! otherwise the first expiry sends the task to its assignee once more; the second fails it. Tasks waiting on the
//! requester (`input-required`, `auth-required`) and finished tasks are never swept. Each task is handled in its own
//! `BEGIN IMMEDIATE` transaction that re-reads it first, so two dispatchers sweeping at once, or a heartbeat or
//! update landing in between, give exactly one outcome.
use super::*;
use crate::hub::lease::{self, LeaseAction};
use crate::hub::lease_ops::{self, LeasedTask};

/// What one sweep did with one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SweepOutcome {
    Ignored,
    /// The assignee's session is mid-turn: its lease was pushed out instead of expiring.
    Renewed,
    Redispatched,
    Failed(&'static str),
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// The top-level field that marks a message as the sweep's. The hub builds every message an agent posts from the
/// agent's name and its parts only, so no agent can put this field on its own message.
const SWEEP_MARKER: &str = "dispatcherReason";
const SWEEP_MARKER_VALUE: &str = "lease-sweep";
pub(super) const HOP_CAP_MARKER_VALUE: &str = "hop-cap";
pub(super) const SYSTEM_MARKER: &str = SWEEP_MARKER;

/// A message from the sweep in the task history; the new id makes the next wake-up a new nudge.
fn system_message(task_id: &str, text: &str) -> Value {
    json!({
        "messageId": Uuid::new_v4().to_string(), "role": "agent", "from": "dispatcher",
        SWEEP_MARKER: SWEEP_MARKER_VALUE,
        "parts": [{ "text": text }], "timestamp": now(), "taskId": task_id,
    })
}

fn expiry_text(reason: &str, task: &LeasedTask, lease_secs: u64, max_age_secs: u64) -> String {
    let agent = &task.to_agent;
    match reason {
        lease::LEASE_EXPIRED_STALLED => format!(
            "{reason}: {agent}'s session has been running for more than {max_age_secs}s without finishing the task or reporting on it, so it is failed instead of waiting on it forever."
        ),
        lease::LEASE_EXPIRED_HOP_CAP => format!(
            "{reason}: {agent} did not renew its lease within {lease_secs}s and the context reached its hop cap, so the task was not sent again. `oc continue {}` allows more work.",
            task.context_id
        ),
        lease::LEASE_EXPIRED_BUDGET => format!(
            "{reason}: {agent} did not renew within {lease_secs}s and the task already used all {} delivery attempts, so it is failed instead of being sent again.",
            crate::dispatcher::retry::MAX_DISPATCH_ATTEMPTS
        ),
        _ => format!("{reason}: {agent} did not renew within {lease_secs}s after one retry."),
    }
}

/// Was this task's last message posted by the dispatcher itself for `reason`? The sender and the marker are checked,
/// never the wording or the state, so an assignee cannot forge it: the hub builds every agent message from the agent's
/// name and parts only, so no agent can set a top-level field. Every hop-cap exemption goes through here.
pub(super) fn sent_by_dispatcher(t: &TaskRow, reason: &str) -> bool {
    let message: Value =
        serde_json::from_str(t.status_message.as_deref().unwrap_or("{}")).unwrap_or(Value::Null);
    message["from"] == "dispatcher" && message[SWEEP_MARKER] == reason
}

/// Is this task's last message a failure the sweep itself posted? Its wake-up of the requester must pass the hop cap
/// (it adds no work).
pub(super) fn is_lease_failure(t: &TaskRow) -> bool {
    t.state == "failed" && sent_by_dispatcher(t, SWEEP_MARKER_VALUE)
}

/// Is this task's last message the hop-cap notice the dispatcher posted? Telling the user about the cap must pass it.
pub(super) fn is_hop_cap_notice(t: &TaskRow) -> bool {
    t.state == "input-required" && sent_by_dispatcher(t, HOP_CAP_MARKER_VALUE)
}

/// Remember `id` in `seen` (a bounded set); `true` the first time it is seen. When the set is full it is emptied, so
/// a long-running dispatcher never grows it without limit (the worst case is one repeated log line).
fn note_once(seen: &mut HashSet<String>, id: &str, cap: usize) -> bool {
    if seen.len() >= cap {
        seen.clear();
    }
    seen.insert(id.to_string())
}

const UNREADABLE_LEASE_LOG_CAP: usize = 1024;

/// One log line per task with an unreadable lease, not one per poll.
fn warn_once_about_lease(task_id: &str) {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
        std::sync::OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if seen
        .lock()
        .is_ok_and(|mut set| note_once(&mut set, task_id, UNREADABLE_LEASE_LOG_CAP))
    {
        log(&format!(
            "task {} has a lease that is not a timestamp; it is never swept",
            short(task_id)
        ));
    }
}

impl Dispatcher {
    /// Apply the lease rules to every leased task, as of `now_ms`. One task failing to sweep never stops the others.
    pub(super) fn lease_sweep(&mut self, now_ms: i64) -> R<()> {
        if !self.cfg.sweep {
            return Ok(()); // DISPATCH_LEASE_SECS=0: the sweep is off; leases are still stored
        }
        let active = self.active_sessions();
        for id in lease_ops::leased_ids(&self.conn)? {
            if let Err(err) = self.sweep_task(&id, now_ms, &active) {
                log(&format!("lease sweep of task {}: {err}", short(&id)));
            }
        }
        Ok(())
    }

    /// One task, one transaction: re-read it, decide, change it with a compare-and-swap on `version`.
    pub(super) fn sweep_task(
        &self,
        id: &str,
        now_ms: i64,
        active: &HashSet<String>,
    ) -> R<SweepOutcome> {
        self.sweep_task_hooked(id, now_ms, active, &|| {})
    }

    /// `sweep_task` with a hook that runs after the task was first read and before the transaction opens: the window
    /// in which a heartbeat or an owner update can land, which the tests use for real. An assignee whose session is
    /// mid-turn is working, whatever its lease says: its lease is pushed out instead of expiring. That is looked up
    /// before the transaction (it may ask a backend) and acted on inside it.
    pub(super) fn sweep_task_hooked(
        &self,
        id: &str,
        now_ms: i64,
        active: &HashSet<String>,
        between_read_and_change: &dyn Fn(),
    ) -> R<SweepOutcome> {
        let Some(first) = lease_ops::leased_task(&self.conn, id)? else {
            return Ok(SweepOutcome::Ignored);
        };
        if !self.cfg.sweep || self.action_for(&first, now_ms)? == LeaseAction::Ignore {
            return Ok(SweepOutcome::Ignored);
        }
        let mid_turn = self.assignee_mid_turn(id, active)?;
        // The turn is over and nothing was reported. If it ended on a question, the task waits for the answer
        // instead of being sent again or failed. Looked up before any transaction: it may ask a backend.
        if mid_turn.is_none()
            && let Some(task) = db::task_by_id(&self.conn, id)?
            && let Some(question) = self.detected_question(&task)
        {
            self.park_detected_question(&task, &question)?;
            return Ok(SweepOutcome::Ignored);
        }
        between_read_and_change();
        self.conn.execute_batch("BEGIN IMMEDIATE").map_err(e)?;
        match self.sweep_in_transaction(id, now_ms, mid_turn) {
            Ok(outcome) => {
                self.conn.execute_batch("COMMIT").map_err(e)?;
                Ok(outcome)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    /// What the rules say for `task` now. A lease that is not a timestamp is never swept (logged once per task).
    fn action_for(&self, task: &LeasedTask, now_ms: i64) -> R<LeaseAction> {
        let lease_ms = match task.lease_expires_at.as_deref() {
            None => None,
            Some(text) => match lease_ops::parse_lease_ms(text) {
                Some(ms) => Some(ms),
                None => {
                    warn_once_about_lease(&task.id);
                    return Ok(LeaseAction::Ignore);
                }
            },
        };
        let hop_capped = self.hops(&task.context_id)? >= self.allowed_hops(&task.context_id);
        let action = lease::next_action(&task.state, lease_ms, now_ms, hop_capped, task.retried);
        let budget_left = task.dispatch_attempts < crate::dispatcher::retry::MAX_DISPATCH_ATTEMPTS;
        Ok(lease::apply_budget(action, budget_left))
    }

    /// When (epoch ms) the task was handed to the session that is running a turn for it right now, `None` when the
    /// assignee is idle. The session must be the one this task was delivered to, and the newest delivery to that
    /// session must be this task's: a session busy with a later task of its own is not working on this one.
    fn assignee_mid_turn(&self, id: &str, active: &HashSet<String>) -> R<Option<i64>> {
        let Some(task) = db::task_by_id(&self.conn, id)? else {
            return Ok(None);
        };
        let Some(dir) = task.directory.as_deref() else {
            return Ok(None);
        };
        let Some(session) = self
            .agent_session_with(&task, &task.to_agent, dir)?
            .filter(|s| active.contains(s))
        else {
            return Ok(None);
        };
        // The cap counts from the first hand-over of the task, so a requester who keeps replying (each reply is a new
        // hand-over) cannot keep a stalled session alive for ever.
        let busy_with_this_task = lease_ops::latest_handover(&self.conn, &session)?
            .is_some_and(|(handed_task, _)| handed_task == id);
        if !busy_with_this_task {
            return Ok(None);
        }
        lease_ops::first_handover(&self.conn, id)
    }

    fn sweep_in_transaction(
        &self,
        id: &str,
        now_ms: i64,
        mid_turn: Option<i64>,
    ) -> R<SweepOutcome> {
        let Some(task) = lease_ops::leased_task(&self.conn, id)? else {
            return Ok(SweepOutcome::Ignored);
        };
        let action = self.action_for(&task, now_ms)?;
        if let (true, Some(handed_at_ms)) = (action != LeaseAction::Ignore, mid_turn) {
            let cap_ms = self.cfg.lease_max_age_secs as i64 * 1000;
            if now_ms - handed_at_ms > cap_ms {
                return self.fail_task(&task, lease::LEASE_EXPIRED_STALLED);
            }
            let deadline = lease_ops::lease_deadline_for(self.cfg.lease_secs);
            let renewed = lease_ops::renew(&self.conn, &task, &deadline).unwrap_or(false);
            return Ok(if renewed {
                SweepOutcome::Renewed
            } else {
                SweepOutcome::Ignored
            });
        }
        match action {
            LeaseAction::Ignore => Ok(SweepOutcome::Ignored),
            LeaseAction::Redispatch => {
                let text = format!(
                    "lease expired: {} did not renew within {}s; the task is sent to it once more.",
                    task.to_agent, self.cfg.lease_secs
                );
                let message = system_message(&task.id, &text);
                if !lease_ops::redispatch(&self.conn, &task, &message)? {
                    return Ok(SweepOutcome::Ignored);
                }
                self.record(&task, "lease_retry", &task.state);
                log(&format!(
                    "lease expired for task {} ({}); sending it again",
                    short(&task.id),
                    task.to_agent
                ));
                Ok(SweepOutcome::Redispatched)
            }
            LeaseAction::Fail(reason) => self.fail_task(&task, reason),
        }
    }

    /// End the task as failed with the sweep's message and mark it (event kind by reason).
    fn fail_task(&self, task: &LeasedTask, reason: &'static str) -> R<SweepOutcome> {
        let message = system_message(
            &task.id,
            &expiry_text(
                reason,
                task,
                self.cfg.lease_secs,
                self.cfg.lease_max_age_secs,
            ),
        );
        if !lease_ops::fail(&self.conn, task, &message)? {
            return Ok(SweepOutcome::Ignored);
        }
        let kind = if reason == lease::LEASE_EXPIRED_HOP_CAP {
            "lease_hop_capped"
        } else {
            "lease_failed"
        };
        self.record(task, kind, reason);
        self.record(task, "state_change", "failed");
        log(&format!(
            "task {} failed: {reason} ({})",
            short(&task.id),
            task.to_agent
        ));
        Ok(SweepOutcome::Failed(reason))
    }

    fn record(&self, task: &LeasedTask, kind: &str, detail: &str) {
        db::record_event(
            &self.conn,
            Some(&task.id),
            Some(&task.context_id),
            kind,
            Some(&task.to_agent),
            Some(detail),
        );
    }

    /// An assignee's session was just handed the task: record which session (the sweep only lets that session keep
    /// the lease alive) and start the lease if there is none, so a task whose agent never answers still expires (a
    /// claim or an update would have set one already). Never replaces a lease.
    pub(super) fn start_lease_on_handover(&self, task: &TaskRow, session: &str) {
        db::record_event(
            &self.conn,
            Some(&task.id),
            Some(&task.context_id),
            "handover",
            Some(&task.to_agent),
            Some(session),
        );
        let deadline = lease_ops::lease_deadline_for(self.cfg.lease_secs);
        if let Err(err) = lease_ops::start_if_missing(&self.conn, &task.id, &deadline) {
            log(&format!(
                "could not start the lease of task {}: {err}",
                short(&task.id)
            ));
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/exemption_tests.rs"]
mod exemption_tests;
#[cfg(test)]
#[path = "../../tests/unit/dispatcher/lease_sweep_safety_tests.rs"]
mod safety_tests;
#[cfg(test)]
#[path = "../../tests/unit/dispatcher/lease_sweep_scope_tests.rs"]
mod scope_tests;
#[cfg(test)]
#[path = "../../tests/unit/dispatcher/lease_sweep_tests.rs"]
pub(crate) mod tests;
