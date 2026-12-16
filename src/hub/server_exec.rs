//! MCP adapters for the commands and queries that take operational memory away from the model. A handler here only
//! reads its arguments, establishes who is calling, and hands a typed command or query to the domain layer; it
//! holds no rule and no SQL.
use super::server_tasks::acting_agent;
use super::*;
use crate::domain::{self, Caller, commands, queries, results};

impl Hub {
    /// The caller of an assignee tool: the agent the gate lets it act as, with what the transport proved.
    pub(super) fn caller<'a>(
        &self,
        a: &'a Args,
        identity: &'a CallerIdentity,
        gate: &'a Gate,
    ) -> Result<Caller<'a>, String> {
        Ok(Caller {
            agent: acting_agent(gate, a, unix_now(), &|s, p| self.session_live(s, p))?,
            session: identity.session(),
            directory: s(a, "directory"),
        })
    }

    /// The transport's access check for a task: inside the credential's project (always true without a credential).
    pub(super) fn may_touch<'a>(gate: &'a Gate) -> impl Fn(&TaskRow) -> Result<(), String> + 'a {
        move |row: &TaskRow| {
            gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())
        }
    }

    /// The transport's proof that `agent` may act as a task's requester.
    pub(super) fn may_request<'a>(
        &'a self,
        gate: &'a Gate,
        agent: &'a str,
    ) -> impl Fn(&TaskRow) -> Result<(), String> + 'a {
        move |row: &TaskRow| {
            gate.may_act_as_requester(&row.from_agent, agent, unix_now(), &|s, p| {
                self.session_live(s, p)
            })
        }
    }

    pub(super) fn get_current_task(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        let caller = self.caller(a, identity, gate)?;
        let mut open = match s(a, "taskId") {
            Some(id) => vec![self.row(id)?],
            None => queries::open_tasks(&self.conn, &caller)?,
        };
        open.retain(|t| t.to_agent == caller.agent);
        open.iter().try_for_each(Self::may_touch(gate))?;
        let mut reply = json!({
            "protocolVersion": "2.0", "agent": caller.agent, "delegated": queries::delegated(&self.conn, &caller)?,
        });
        match open.len() {
            0 => reply["current"] = Value::Null,
            1 => {
                reply["current"] = queries::current_execution(&self.conn, &open[0])?;
                crate::store::events::record(
                    &self.conn,
                    Some(&open[0].id),
                    Some(&open[0].context_id),
                    "context_recovered",
                    Some(caller.agent),
                    None,
                );
            }
            _ => {
                reply["selectionRequired"] = json!(true);
                reply["tasks"] = json!(open
                    .iter()
                    .map(|t| json!({ "id": t.id, "state": t.state, "from": t.from_agent, "contextId": t.context_id }))
                    .collect::<Vec<_>>());
            }
        }
        Ok(reply)
    }

    pub(super) fn report_task_result(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        let caller = self.caller(a, identity, gate)?;
        let report = results::validate(a)?;
        let command = commands::CompleteExecution {
            caller,
            task: s(a, "taskId").or(s(a, "id")),
            execution: s(a, "executionId"),
            expected_version: num(a, "expectedVersion").map(|n| n as i64),
            report: &report,
        };
        self.tx(|| commands::complete_execution(&self.conn, &command, &Self::may_touch(gate)))
    }

    pub(super) fn verify_task(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let from = need(a, "from")?;
        let id = need(a, "id")?;
        let given = a
            .get("results")
            .and_then(Value::as_array)
            .ok_or("'results' is required: a list of {criterionId, status, evidence}")?;
        let verdicts: Vec<domain::verification::Verdict> = given
            .iter()
            .map(|v| {
                Ok(domain::verification::Verdict {
                    criterion_id: v["criterionId"]
                        .as_str()
                        .ok_or("results: every entry needs 'criterionId'")?,
                    status: v["status"]
                        .as_str()
                        .ok_or("results: every entry needs 'status' (passed, failed or waived)")?,
                    evidence: v["evidence"].as_str(),
                })
            })
            .collect::<Result<_, String>>()?;
        self.tx(|| {
            let from = gate.bind_agent(Some(from), unix_now(), &|s, p| self.session_live(s, p))?.unwrap_or(from);
            let row = self.row(id)?;
            Self::may_touch(gate)(&row)?;
            if from != row.from_agent {
                return Err(format!("only the requester '{}' may record the verification of task {id} (you are '{from}')", row.from_agent));
            }
            self.may_request(gate, from)(&row)?;
            domain::verification::verify(&self.conn, &row, &verdicts, from, "review")
        })
    }

    pub(super) fn create_checkpoint(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        let caller = self.caller(a, identity, gate)?;
        let summary = crate::launcher::sanitize::clean(need(a, "summary")?);
        let list = |key: &str| {
            a.get(key)
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!([]))
        };
        let command = commands::CreateCheckpoint {
            caller,
            task: s(a, "taskId"),
            summary: &summary,
            completed_steps: list("completedSteps"),
            remaining_steps: list("remainingSteps"),
            evidence: list("evidence"),
            token_count: num(a, "tokenCount").map(|n| n as i64),
        };
        self.tx(|| commands::create_checkpoint(&self.conn, &command, &Self::may_touch(gate)))
    }
}
