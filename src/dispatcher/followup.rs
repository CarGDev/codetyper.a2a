//! What the dispatcher does after a delivery, so that "the prompt was sent" is never the end of the story:
//! it binds the execution to the session it was handed to, settles an answered question once the answer reached
//! the execution that asked, reminds a requester that never acknowledged a result, and lets the hub's recovery
//! policy act on failures the dispatcher itself observed. Everything here is bounded: reminders by count, recovery
//! by the per-task budgets in `hub::recovery`.
use super::prompts::Facts;
use super::*;
use crate::hub::{executions, failure, questions, recover_ops, recovery};
use crate::store::notifications;

/// `A2A_ACK_TIMEOUT_SECS`: how long a delivered result may stay unacknowledged before it is sent again. `0` = never.
pub const ACK_TIMEOUT_VAR: &str = "A2A_ACK_TIMEOUT_SECS";
/// `A2A_ACK_REMINDERS`: how often one result is sent again.
pub const ACK_REMINDERS_VAR: &str = "A2A_ACK_REMINDERS";
const DEFAULT_ACK_TIMEOUT_SECS: u64 = 300;
/// `A2A_VERIFY_COMMANDS=1`: the dispatcher runs the check commands of acceptance criteria itself.
pub const VERIFY_COMMANDS_VAR: &str = "A2A_VERIFY_COMMANDS";
/// `A2A_VERIFY_TIMEOUT_SECS`: how long one check command may run (default 600, at most 3600).
pub const VERIFY_TIMEOUT_VAR: &str = "A2A_VERIFY_TIMEOUT_SECS";
const DEFAULT_VERIFY_TIMEOUT_SECS: u64 = 600;
const DEFAULT_ACK_REMINDERS: i64 = 2;
/// A typo must not turn reminders into a stream of prompts.
const MAX_ACK_REMINDERS: i64 = 10;

fn env_number<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}

impl Dispatcher {
    /// The facts a prompt may state about `t`, all from the hub's own tables.
    pub(super) fn event_facts(&self, t: &TaskRow) -> Facts {
        let execution = executions::ensure_current(&self.conn, &t.id).ok();
        let reported: Option<String> = self
            .conn
            .query_row(
                "SELECT failure_code FROM task_reports WHERE task_id = ? ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [&t.id],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        let last = status_text(t);
        let from_dispatcher =
            serde_json::from_str::<Value>(t.status_message.as_deref().unwrap_or("{}"))
                .is_ok_and(|message| message["from"] == "dispatcher");
        let failed = matches!(t.state.as_str(), "failed" | "rejected");
        let failure_code = failed
            .then(|| {
                reported.or_else(|| {
                    from_dispatcher
                        .then(|| failure::classify_system_text(&last).map(String::from))
                        .flatten()
                })
            })
            .flatten();
        let question = questions::broker::list(
            &self.conn,
            &[("taskId", t.id.as_str()), ("state", "open")],
            1,
        )
        .ok()
        .and_then(|mut open| open.pop())
        .and_then(|q| Some((q["id"].as_i64()?, q["authority"].as_str()?.to_owned())));
        let policy = recovery::Policy::from_env();
        let (retries, reassignments) =
            executions::used(&self.conn, &t.id).unwrap_or((u32::MAX, u32::MAX));
        Facts {
            attempt: execution.as_ref().map_or(1, |e| e.attempt),
            execution_id: execution.map(|e| e.id),
            failure_code,
            question,
            checkpoint: t.state == "submitted"
                && from_dispatcher
                && last.starts_with("lease expired"),
            can_retry: retries < policy.max_retries,
            can_reassign: reassignments < policy.max_reassignments,
        }
    }

    /// An assignee's session was handed the task: the execution is now that session's, and an answer the requester
    /// gave has reached the execution that asked.
    pub(super) fn note_handover(&self, t: &TaskRow, session: &str, backend: &str) {
        if let Err(err) = executions::bind_session(&self.conn, &t.id, session, Some(backend)) {
            log(&format!(
                "could not bind the execution of task {}: {err}",
                super::posting::short_id(&t.id)
            ));
        }
        // A runtime that fixes a session's tools itself has told us exactly what this attempt can call.
        let granted = self
            .backends
            .iter()
            .find(|b| b.name() == backend)
            .and_then(|b| b.granted_tools(&t.to_agent, t.directory.as_deref()));
        if let Some(tools) = granted {
            let _ = crate::store::capabilities::store_report(
                &self.conn,
                &t.to_agent,
                session,
                Some(backend),
                &tools,
            );
        }
        match questions::mark_delivered(&self.conn, &t.id) {
            Ok(0) => {}
            Ok(_) => self.event(t, "question_resolved", &t.to_agent, "answer delivered"),
            Err(err) => log(&format!(
                "could not settle the question of task {}: {err}",
                super::posting::short_id(&t.id)
            )),
        }
    }

    /// Which session a nudge reached and through which runtime, on the attempt row the delivery just wrote.
    pub(super) fn note_delivery(&self, key: &str, session: &str, backend: &str) {
        let _ = notifications::note_delivery(&self.conn, key, session, backend);
    }

    /// Questions nobody answered. After `A2A_QUESTION_ESCALATE_SECS` a question is the user's to decide and its
    /// requester is woken once more; after its own `expires_at` (or `A2A_QUESTION_EXPIRE_SECS`) it expires and the
    /// task fails saying what it waited for, so nothing waits for ever without anybody being told.
    pub(super) fn follow_up_questions(&mut self) -> R<()> {
        for (question, task_id) in questions::escalate_overdue(&self.conn)? {
            let Some(t) = db::task_by_id(&self.conn, &task_id)? else {
                continue;
            };
            self.event(
                &t,
                "question_escalated",
                "dispatcher",
                &format!("{question}: no answer in time"),
            );
            let key = format!("{}:{}:requester", t.id, status_message_id(&t));
            notifications::release_for_redelivery(&self.conn, &key, "question-escalated", false)?;
        }
        for (question, task_id, waited) in questions::overdue_for_expiry(&self.conn)? {
            let Some(t) = db::task_by_id(&self.conn, &task_id)? else {
                continue;
            };
            if !matches!(t.state.as_str(), "input-required" | "auth-required") {
                continue;
            }
            let text = format!(
                "question_expired: question {question} of {} was not answered within {waited}s, so the task ends instead of waiting for ever. The question is kept (get_task view=questions); retry_task sends the task again.",
                t.to_agent
            );
            self.post_system_message(&t, "failed", &text)?;
            questions::close_as(&self.conn, &t.id, "expired")?;
            self.event(&t, "question_expired", "dispatcher", &question.to_string());
        }
        Ok(())
    }

    /// Acceptance criteria that carry a check command are run by the harness itself, when that is switched on
    /// (`A2A_VERIFY_COMMANDS=1`): a command's exit code is evidence no agent wrote. Off by default: the dispatcher
    /// then runs nothing, and the criteria wait for the requester's `verify_task`.
    pub(super) fn verify_results(&mut self) -> R<()> {
        if self.cfg.dry || std::env::var(VERIFY_COMMANDS_VAR).as_deref() != Ok("1") {
            return Ok(());
        }
        let timeout = env_number::<u64>(VERIFY_TIMEOUT_VAR)
            .unwrap_or(DEFAULT_VERIFY_TIMEOUT_SECS)
            .clamp(1, 3600);
        let ran = crate::domain::verification::run_checks(&self.conn, &|command, directory| {
            super::verify_run::run(command, directory, Duration::from_secs(timeout))
        })?;
        if ran > 0 {
            log(&format!("verification: ran {ran} check command(s)"));
        }
        Ok(())
    }

    /// Failures the dispatcher wrote itself go through the hub's recovery policy, once each.
    pub(super) fn recover_failures(&mut self) -> R<()> {
        let recovered = recover_ops::recover_observed(&self.conn, &recovery::Policy::from_env())?;
        if recovered > 0 {
            log(&format!("recovery: looked at {recovered} failed task(s)"));
        }
        Ok(())
    }

    /// A result that was delivered but never acknowledged is released for one more delivery, a bounded number of
    /// times. Acknowledged means the requester read it (`inbox`, `get_task` with its name), answered, retried,
    /// reassigned or called `ack_event`. After the last reminder the notification stays in the inbox and an
    /// `notification_unacknowledged` event says so.
    pub(super) fn remind_unacknowledged(&mut self) -> R<()> {
        let timeout = env_number::<u64>(ACK_TIMEOUT_VAR).unwrap_or(DEFAULT_ACK_TIMEOUT_SECS);
        if timeout == 0 {
            return Ok(());
        }
        let max = env_number::<i64>(ACK_REMINDERS_VAR)
            .unwrap_or(DEFAULT_ACK_REMINDERS)
            .clamp(0, MAX_ACK_REMINDERS);
        let before = iso_ago_ms(timeout as i64 * 1000);
        for (key, task_id, reminders) in notifications::unacknowledged(&self.conn, &before, max)? {
            let Some(t) = db::task_by_id(&self.conn, &task_id)? else {
                continue;
            };
            // only the notification of the task's current message is worth sending again
            if key != format!("{}:{}:requester", t.id, status_message_id(&t)) {
                continue;
            }
            if reminders >= max {
                notifications::mark_unacknowledged(&self.conn, &key)?;
                self.event(
                    &t,
                    "notification_unacknowledged",
                    &t.from_agent,
                    "reminders spent; it stays in the inbox",
                );
                continue;
            }
            notifications::release_for_redelivery(&self.conn, &key, "unacknowledged", true)?;
            self.event(
                &t,
                "notification_reminder",
                &t.from_agent,
                &(reminders + 1).to_string(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/followup_tests.rs"]
mod tests;
