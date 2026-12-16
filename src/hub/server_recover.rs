//! MCP adapters for the requester's recovery commands and for acknowledging a notification.
use super::server_tasks::acting_agent;
use super::*;
use crate::domain::commands;

impl Hub {
    /// `kind` is `executions::RETRY` (same agent) or `executions::REASSIGN` (to `to`).
    pub(super) fn reopen_task(&self, a: &Args, gate: &Gate, kind: &str) -> Result<Value, String> {
        let id = need(a, "id")?;
        let by = acting_agent(gate, a, unix_now(), &|s, p| self.session_live(s, p))?;
        let command = commands::ReopenTask {
            id,
            by,
            kind,
            to: s(a, "to"),
            reason: s(a, "reason"),
            expected_revision: num(a, "expectedRevision")
                .or(num(a, "expectedVersion"))
                .map(|n| n as i64),
            inspected: truthy_bool(a, "inspected"),
        };
        self.tx(|| {
            commands::reopen_task(
                &self.conn,
                &command,
                &Self::may_touch(gate),
                &self.may_request(gate, by),
            )
        })
    }

    pub(super) fn ack_event(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let by = acting_agent(gate, a, unix_now(), &|s, p| self.session_live(s, p))?;
        // an event id is `<task>:<message>:requester`; the task id alone names the task's newest notification
        let id = s(a, "taskId")
            .or_else(|| s(a, "eventId").and_then(|event| event.split(':').next()))
            .ok_or("'eventId' or 'taskId' is required")?;
        self.tx(|| {
            commands::acknowledge_event(
                &self.conn,
                id,
                by,
                s(a, "resolution"),
                &Self::may_touch(gate),
            )
        })
    }
}
