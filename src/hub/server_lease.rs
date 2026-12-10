//! The `heartbeat_task` tool and the lease helpers `claim_task` uses. A lease says "the assignee is
//! still working on this"; the dispatcher's sweep fails or re-dispatches a task whose lease ran out
//! (rules in `hub::lease`). A heartbeat renews the lease and touches nothing else: not the state,
//! the owner, the artifacts, the version or `updated_at`, so it can never race an `update_task`
//! that carries `expectedVersion`.
use super::*;
use crate::hub::lease::HEARTBEAT_SECS;

pub(super) use crate::hub::lease_ops::lease_deadline;

/// States whose assignee owes the hub a heartbeat; the others hold no lease to renew.
fn holds_lease(state: &str) -> bool {
    matches!(state, "submitted" | "working")
}

/// The lease an owner's `update_task` leaves behind: a fresh one while the task is `submitted` or
/// `working` (any owner update renews it), none once it waits on the requester or has ended. Set in
/// the same statement as the state change, so a task never sits in `working` without a lease.
pub(super) fn lease_after_update(new_state: &str) -> Option<String> {
    holds_lease(new_state).then(lease_deadline)
}

impl Hub {
    /// Owner-only renewal of a claimed task's lease. Returns the acknowledgement with the new
    /// `leaseExpiresAt`.
    pub(super) fn heartbeat_task(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let id = need(a, "id")?;
        let agent = super::server_tasks::acting_agent(gate, a, unix_now(), &|s, p| {
            self.session_live(s, p)
        })?;
        self.tx(|| {
            let row = self.row(id)?;
            gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
            if TERMINAL.contains(&row.state.as_str()) {
                return Err(format!(
                    "task {id} is {} (terminal); there is no lease to renew",
                    row.state
                ));
            }
            let Some(owner) = row.claimed_by.as_deref() else {
                return Err(format!("task {id} is not claimed yet: call claim_task first"));
            };
            if owner != agent {
                return Err(format!(
                    "task {id} is claimed by '{owner}', not '{agent}'; only the owner may renew its lease"
                ));
            }
            if !holds_lease(&row.state) {
                return Err(format!(
                    "task {id} is {} and waits on the requester; it holds no lease to renew",
                    row.state
                ));
            }
            let deadline = lease_deadline();
            let renewed = Self::db_err(self.conn.execute(
                "UPDATE tasks SET lease_expires_at = ? WHERE id = ? AND claimed_by = ? AND state IN ('submitted', 'working')",
                params![deadline, id, agent],
            ))?;
            if renewed != 1 {
                return Err(format!("task {id} changed while renewing; try again"));
            }
            let mut reply = self.ack(id)?;
            reply["leaseExpiresAt"] = json!(deadline);
            Ok(reply)
        })
    }
}

/// The catalog entry for `heartbeat_task`.
pub(super) fn heartbeat_tool() -> Value {
    json!({
        "name": "heartbeat_task",
        "description": format!(
            "Claiming owner only: renew the lease on a task you are still working on. Call this about every {HEARTBEAT_SECS} s while you work (or update the task): when the lease runs out the dispatcher re-dispatches the task once and then fails it with 'lease expired'. The lease is advisory until the dispatcher's sweep acts: a heartbeat on an already expired lease still renews it, as long as the task has not been re-dispatched or failed yet. Changes nothing else (not even version or updated_at); rejected for finished tasks, tasks waiting on the requester (input-required, auth-required) and tasks you did not claim."
        ),
        "inputSchema": { "type": "object", "required": ["id", "agent"], "properties": {
            "id": str_prop("task id"), "agent": str_prop("your agent name"),
        }},
    })
}
