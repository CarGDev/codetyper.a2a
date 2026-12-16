//! Bounded waits. An MCP call is answered on the caller's own connection, so a wait holds only that connection and
//! no transaction: the hub polls between short sleeps and gives up after a limit. A wait that times out is a normal
//! answer (`timedOut: true`), never an error, and the thing waited for still arrives as a prompt when it happens.
use super::*;
use std::time::{Duration, Instant};

const DEFAULT_WAIT_SECS: f64 = 20.0;
/// Below the request timeouts of the MCP hosts this hub runs under.
const MAX_WAIT_SECS: f64 = 50.0;
const POLL: Duration = Duration::from_millis(400);
const MAX_TASKS: usize = 50;

fn deadline(a: &Args) -> Instant {
    let secs = num(a, "timeoutSecs")
        .unwrap_or(DEFAULT_WAIT_SECS)
        .clamp(0.0, MAX_WAIT_SECS);
    Instant::now() + Duration::from_secs_f64(secs)
}

impl Hub {
    pub(super) fn wait_for_answer(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let id = num(a, "questionId").ok_or("'questionId' is required")? as i64;
        let until = deadline(a);
        loop {
            let question = questions::broker::get(&self.conn, id)?
                .ok_or_else(|| format!("question not found: {id}"))?;
            let row = self.row(question["taskId"].as_str().unwrap_or_default())?;
            gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
            if question["state"] != "open" {
                return Ok(
                    json!({ "questionId": id, "state": question["state"], "answer": question["answer"],
                                  "resolution": question["resolution"], "timedOut": false }),
                );
            }
            if Instant::now() >= until {
                return Ok(json!({ "questionId": id, "state": "open", "timedOut": true,
                                  "next": "the answer arrives as a new prompt on the task; nothing is lost by not waiting" }));
            }
            std::thread::sleep(POLL);
        }
    }

    /// Wait until every named task (or every task the caller sent in a context) needs the caller: finished, or
    /// waiting on its answer.
    pub(super) fn wait_for_tasks(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let agent = need(a, "agent")?;
        let named: Vec<String> = a
            .get("taskIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        if named.is_empty() && s(a, "contextId").is_none() {
            return Err("give 'taskIds' or 'contextId'".into());
        }
        if named.len() > MAX_TASKS {
            return Err(format!("at most {MAX_TASKS} tasks per wait"));
        }
        let until = deadline(a);
        loop {
            let rows: Vec<TaskRow> = match named.is_empty() {
                true => crate::store::tasks::sent_in_context(
                    &self.conn,
                    s(a, "contextId").unwrap_or_default(),
                    agent,
                )?,
                false => named
                    .iter()
                    .map(|id| self.row(id))
                    .collect::<Result<_, _>>()?,
            };
            let mut ready = Vec::new();
            let mut pending = Vec::new();
            for row in &rows {
                gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
                if row.from_agent != agent {
                    return Err(format!("task {} was not sent by '{agent}'", row.id));
                }
                let entry = json!({ "id": row.id, "to": row.to_agent, "state": row.state });
                match matches!(row.state.as_str(), "submitted" | "working") {
                    true => pending.push(entry),
                    false => ready.push(entry),
                }
            }
            let timed_out = Instant::now() >= until;
            if pending.is_empty() || timed_out {
                return Ok(
                    json!({ "ready": ready, "pending": pending, "timedOut": !pending.is_empty() }),
                );
            }
            std::thread::sleep(POLL);
        }
    }
}
