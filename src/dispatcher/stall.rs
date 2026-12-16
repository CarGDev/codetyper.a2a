//! Failed-turn detection (the lease sweep handles tasks that go silent).
use super::*;

impl Dispatcher {
    /// The error the assignee's last turn ended with, when that turn ended after `since` (the
    /// hand-over). `None`: nothing to report, or no session to ask.
    pub(super) fn failed_turn(
        &self,
        t: &TaskRow,
        since: &str,
        active: &HashSet<String>,
    ) -> R<Option<String>> {
        let Some(dir) = t.directory.as_deref().filter(|_| !self.cfg.dry) else {
            return Ok(None);
        };
        let Some(session) = self.agent_session_with(t, &t.to_agent, dir)? else {
            return Ok(None);
        };
        if active.contains(&session) {
            return Ok(None);
        }
        Ok(self
            .backend_for_task(t, &t.to_agent)
            .failure_since(&session, parse_ms(since)))
    }

    pub(super) fn fail_for_agent_error(&self, t: &TaskRow, err: &str) -> R<()> {
        log(&format!(
            "task {}: {}'s turn failed ({err}); failing the task",
            &t.id[..8],
            t.to_agent
        ));
        self.event(t, "agent_error", &t.to_agent, err);
        let text = format!(
            "agent_error: {}'s turn failed: {err}. Fix that (model, credentials), then send the task again.",
            t.to_agent
        );
        self.post_system_message(t, "failed", &text)
    }

    /// A task whose assignee's last turn already ended with an error (provider failure, no licence, ...) fails now
    /// with that error. Silence without an error is the lease sweep's job.
    pub(super) fn check_failed_turns(&mut self) -> R<()> {
        let open = db::tasks(
            &self.conn,
            "WHERE state IN ('submitted','working') AND to_agent != 'any'",
            &[],
        )?;
        let active = self.active_sessions();
        for t in open {
            let last: Option<String> = self
                .conn
                .query_row(
                    "SELECT created_at FROM nudges WHERE task_id = ? AND kind = 'assignee' ORDER BY created_at DESC LIMIT 1",
                    [&t.id],
                    |r| r.get(0),
                )
                .ok();
            let Some(last) = last else { continue };
            if let Some(err) = self.failed_turn(&t, &last, &active)? {
                self.fail_for_agent_error(&t, &err)?;
            }
        }
        Ok(())
    }

    /// On start, treat every already-finished task as handled so old results never wake anyone. A result the requester
    /// has not read yet and that changed within the last day is not old: it finished while no dispatcher ran, and is
    /// delivered like any other.
    pub(super) fn baseline(&self) -> R<()> {
        let recent = iso_ago_ms(86_400_000);
        let mut params: Vec<&str> = WAKE_REQUESTER.to_vec();
        params.push(&recent);
        let rows = db::tasks(
            &self.conn,
            "WHERE state IN (?,?,?,?,?,?) AND NOT (updated_at > ? AND (requester_seen_at IS NULL OR requester_seen_at < updated_at))",
            &params,
        )?;
        for t in &rows {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO nudges (key, task_id, context_id, target, kind, status, delivered_at, created_at, updated_at) VALUES (?,?,?,?,?,'delivered',?,?,?)",
                    params![format!("{}:{}:requester", t.id, status_message_id(t)), t.id, t.context_id, t.from_agent, "baseline", now(), now(), now()],
                )
                .map_err(e)?;
        }
        log(&format!(
            "baseline: {} finished task(s) marked as already handled",
            rows.len()
        ));
        Ok(())
    }
}
