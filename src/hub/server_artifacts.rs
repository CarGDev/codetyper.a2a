//! MCP adapters for deliverables: publishing a version of an artifact and reading any version of it.
use super::*;
use crate::domain::commands;
use crate::store::artifacts;

impl Hub {
    pub(super) fn publish_artifact(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        let caller = self.caller(a, identity, gate)?;
        let parts = to_parts(a);
        if parts.is_empty() {
            return Err("an artifact needs text, data or parts".into());
        }
        let command = commands::PublishArtifact {
            caller,
            task: s(a, "taskId"),
            execution: s(a, "executionId"),
            name: need(a, "name")?,
            description: s(a, "description"),
            parts,
            change_summary: s(a, "changeSummary"),
        };
        self.tx(|| commands::publish_artifact(&self.conn, &command, &Self::may_touch(gate)))
    }

    pub(super) fn get_artifact(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let row = self.row(need(a, "taskId")?)?;
        Self::may_touch(gate)(&row)?;
        let Some(name) = s(a, "name") else {
            return Ok(
                json!({ "taskId": row.id, "artifacts": artifacts::list(&self.conn, &row.id)? }),
            );
        };
        let version = num(a, "version").map(|n| n as i64);
        artifacts::get(&self.conn, &row.id, name, version)?.ok_or_else(|| match version {
            Some(n) => format!("task {} has no version {n} of artifact '{name}'", row.id),
            None => format!("task {} has no artifact '{name}'", row.id),
        })
    }
}
