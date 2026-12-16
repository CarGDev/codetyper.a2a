//! MCP adapters for the question commands and queries.
use super::*;
use crate::domain::commands;

impl Hub {
    pub(super) fn ask_question(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        let caller = self.caller(a, identity, gate)?;
        let question = questions::broker::parse(a)?;
        let command = commands::RegisterQuestion {
            caller,
            task: s(a, "taskId"),
            execution: s(a, "executionId"),
            question: &question,
            expires_in_secs: num(a, "expiresInSecs").map(|n| n as i64),
        };
        self.tx(|| commands::register_question(&self.conn, &command, &Self::may_touch(gate)))
    }

    pub(super) fn answer_question(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let from = need(a, "from")?;
        self.tx(|| {
            let from = gate
                .bind_agent(Some(from), unix_now(), &|s, p| self.session_live(s, p))?
                .unwrap_or(from);
            let command = commands::AnswerQuestion {
                from,
                question_id: num(a, "questionId").map(|n| n as i64),
                task: s(a, "taskId"),
                action: s(a, "action").unwrap_or("answer"),
                answer: s(a, "answer"),
                option_id: s(a, "optionId"),
                user_confirmed: truthy_bool(a, "userConfirmed"),
                reason: s(a, "reason"),
            };
            commands::answer_question(
                &self.conn,
                &command,
                &Self::may_touch(gate),
                &self.may_request(gate, from),
            )
        })
    }

    /// GetPendingQuestions (and any other state on request), scoped to what the caller may see.
    pub(super) fn get_questions(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let visible = |question: &Value| {
            self.row(question["taskId"].as_str().unwrap_or_default())
                .is_ok_and(|row| {
                    Self::may_touch(gate)(&row).is_ok()
                        && in_project(
                            s(a, "directory"),
                            &[
                                row.from_directory.as_deref().or(row.directory.as_deref()),
                                row.directory.as_deref(),
                            ],
                        )
                })
        };
        if let Some(id) = num(a, "questionId") {
            let question = questions::broker::get(&self.conn, id as i64)?
                .ok_or_else(|| format!("question not found: {id}"))?;
            let row = self.row(question["taskId"].as_str().unwrap_or_default())?;
            Self::may_touch(gate)(&row)?;
            return Ok(json!({ "count": 1, "questions": [question] }));
        }
        let state = s(a, "state").unwrap_or("open");
        let mut filters = Vec::new();
        for (key, column) in [
            ("taskId", "taskId"),
            ("contextId", "contextId"),
            ("agent", "requester"),
            ("askedBy", "askedBy"),
        ] {
            if let Some(value) = s(a, key) {
                filters.push((column, value));
            }
        }
        if state != "all" {
            filters.push(("state", state));
        }
        let found: Vec<Value> = questions::broker::list(&self.conn, &filters, limit(a))?
            .into_iter()
            .filter(visible)
            .collect();
        Ok(json!({ "count": found.len(), "questions": found }))
    }
}
