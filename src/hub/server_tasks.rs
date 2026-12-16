//! Task reads and lifecycle tools: inbox, get, list, update, claim and cancel.
use super::server_reply;
use super::*;

/// Longest preview or artifact name in a `list_tasks` summary, in characters.
const SUMMARY_TEXT_MAX_CHARS: usize = 120;

/// How many earlier answers of the same context a blocking notice repeats.
const EARLIER_ANSWERS_SHOWN: usize = 3;

/// One line of at most `SUMMARY_TEXT_MAX_CHARS` characters; `…` marks a cut.
pub(super) fn clip(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(SUMMARY_TEXT_MAX_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// What `list_tasks` shows unless the full task is asked for: no history and no artifact bodies,
/// so a page of tasks stays small enough to read inline.
fn row_to_summary(r: &TaskRow) -> Value {
    let message = r.status_message.as_deref().map(parse).unwrap_or_default();
    let preview = server_reply::first_text(&message);
    let artifacts = parse(&r.artifacts);
    let names: Vec<String> = artifacts
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["name"].as_str().map(clip))
        .collect();
    json!({
        "id": r.id,
        "contextId": r.context_id,
        "from": r.from_agent,
        "to": r.to_agent,
        "state": r.state,
        "updatedAt": r.updated_at,
        "preview": clip(preview),
        "artifacts": names,
    })
}

/// The agent a claim/update/heartbeat acts as. Under an authenticated caller the `agent` argument
/// is only checked against it (see `Gate::bind_agent`); without one it is the legacy argument,
/// with the legacy `'agent' is required` error, until per-agent credentials exist.
pub(super) fn acting_agent<'a>(
    gate: &'a Gate,
    a: &'a Args,
    now: i64,
    live: &dyn Fn(&str, &str) -> bool,
) -> Result<&'a str, String> {
    let claimed = match a.get("agent") {
        None | Some(Value::Null) => None,
        // Present but not a usable string: never equal to a caller, so it is denied under a credential.
        Some(value) => Some(value.as_str().unwrap_or("")),
    };
    let bound = gate.bind_agent(
        claimed.filter(|_| matches!(gate, Gate::Enforced(Some(_)))),
        now,
        live,
    )?;
    match bound {
        Some(agent) => Ok(agent),
        None => need(a, "agent"),
    }
}

impl Hub {
    pub(super) fn inbox(&self, a: &Args) -> Result<Value, String> {
        let agent = need(a, "agent")?;
        let lim = limit(a) as usize;
        let dir = s(a, "directory");
        if s(a, "as") == Some("requester") {
            let rows: Vec<TaskRow> = db::tasks(
                &self.conn,
                "WHERE from_agent = ? AND state != 'submitted' AND (requester_seen_at IS NULL OR updated_at > requester_seen_at) ORDER BY updated_at",
                &[agent],
            )?
            .into_iter()
            .filter(|r| {
                let own = r.from_directory.as_deref().or(r.directory.as_deref());
                in_project(dir, &[own, r.directory.as_deref()])
            })
            .take(lim)
            .collect();
            if !truthy_bool(a, "peek") {
                // reading the notice is receiving it: the dispatcher stops reminding
                for r in &rows {
                    crate::hub::recover_ops::acknowledge(
                        &self.conn,
                        &r.id,
                        crate::hub::recover_ops::Seen::Read,
                        None,
                    )?;
                }
            }
            return Ok(json!({
                "as": "requester", "count": rows.len(),
                "tasks": rows.iter().map(|r| self.notice(r)).collect::<Vec<_>>(),
            }));
        }
        let rows: Vec<TaskRow> = db::tasks(
            &self.conn,
            &format!(
                "WHERE ((to_agent = ? AND state IN ('submitted','working')) OR (to_agent = 'any' AND state = 'submitted'))
                   AND (claimed_by IS NULL OR claimed_by = ?) AND NOT {} ORDER BY priority DESC, created_at",
                server_deps::BLOCKED_SQL
            ),
            &[agent, agent],
        )?
        .into_iter()
        .filter(|r| in_project(dir, &[r.directory.as_deref()]))
        .take(lim)
        .collect();
        Ok(json!({
            "as": "assignee", "count": rows.len(),
            "tasks": rows.iter().map(|r| row_to_task(r, 3)).collect::<Vec<_>>(),
        }))
    }

    /// A requester notice; one that asks a question also carries what the user already answered in that context,
    /// so the requester can settle it without asking again.
    fn notice(&self, r: &TaskRow) -> Value {
        let mut notice = server_reply::row_to_notice(r);
        if server_reply::BLOCKING_STATES.contains(&r.state.as_str()) {
            let earlier = questions::earlier_answers(&self.conn, &r.id, EARLIER_ANSWERS_SHOWN);
            if !earlier.is_empty() {
                notice["answeredBefore"] = json!(earlier);
            }
        }
        notice
    }

    pub(super) fn get_task(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let row = self.row(need(a, "id")?)?;
        gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
        if let Some(view) = s(a, "view").filter(|view| *view != "full") {
            return self.task_view(&row, view, a);
        }
        if s(a, "view") == Some("full") {
            let mut task = row_to_task(&row, usize::MAX);
            server_deps::annotate(&self.conn, &mut task);
            return Ok(task);
        }
        let n = num(a, "historyLength").unwrap_or(10.0).max(0.0) as usize;
        let mut task = row_to_task(&row, n);
        server_deps::annotate(&self.conn, &mut task);
        server_reply::drop_status_echo(&mut task);
        if let Some(number) = num(a, "page") {
            return server_reply::page(&task, number);
        }
        if a.get("full") == Some(&Value::Bool(true)) {
            return Ok(task);
        }
        Ok(server_reply::cap(task))
    }

    /// The acknowledgement of a change to task `id`.
    pub(super) fn ack(&self, id: &str) -> Result<Value, String> {
        let mut reply = server_reply::row_to_ack(&self.row(id)?);
        server_deps::annotate(&self.conn, &mut reply);
        Ok(reply)
    }

    pub(super) fn list_tasks(&self, a: &Args) -> Result<Value, String> {
        let mut clauses = Vec::new();
        let mut args: Vec<&str> = Vec::new();
        for (key, col) in [
            ("contextId", "context_id"),
            ("state", "state"),
            ("from", "from_agent"),
            ("to", "to_agent"),
        ] {
            if let Some(v) = s(a, key) {
                clauses.push(format!("{col} = ?"));
                args.push(v);
            }
        }
        let wh = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {} ", clauses.join(" AND "))
        };
        let rows = db::tasks(
            &self.conn,
            &format!("{wh}ORDER BY updated_at DESC LIMIT {}", limit(a)),
            &args,
        )?;
        let full = a.get("full") == Some(&Value::Bool(true));
        Ok(json!({ "count": rows.len(), "tasks": rows.iter().map(|r| {
                let mut task = if full { row_to_task(r, 1) } else { row_to_summary(r) };
                server_deps::annotate(&self.conn, &mut task);
                task
            }).collect::<Vec<_>>() }))
    }

    /// Only the structured `state` argument is validated (against `STATES`, below). Free text in
    /// `text`/`parts` or an artifact's body is never parsed for a "STATUS:" line and cross-checked
    /// against it: that convention is an agent-instruction layer, not an A2A field, and the same
    /// prefix is reused for unrelated content (e.g. a test runner's "STATUS: pass"/"STATUS: fail")
    /// that has no relation to the task-state enum. Matching on it would misfire on those and give
    /// no safety a caller can't already get by keeping `state` and its own report in agreement.
    pub(super) fn update_task(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        let id = need(a, "id")?;
        let agent = acting_agent(gate, a, unix_now(), &|s, p| self.session_live(s, p))?;
        let state = s(a, "state");
        if let Some(st) = state
            && !STATES.contains(&st)
        {
            return Err(format!(
                "invalid state '{st}'; use one of {}",
                STATES.join(", ")
            ));
        }
        self.tx(|| {
            let row = self.row(id)?;
            gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
            if server_deps::is_blocked(&self.conn, id) {
                return Err(format!("task {id} is waiting for its dependencies"));
            }
            if TERMINAL.contains(&row.state.as_str()) {
                return Err(format!("task {id} is {} (terminal); it cannot change", row.state));
            }
            if row.to_agent == "any" {
                return Err(format!("task {id} is not claimed yet: call claim_task first"));
            }
            if row.to_agent != agent {
                return Err(format!(
                    "only the assignee '{}' may update this task (you are '{agent}')",
                    row.to_agent
                ));
            }
            if let Some(owner) = row.claimed_by.as_deref().filter(|o| *o != agent) {
                return Err(format!("task {id} is claimed by '{owner}', not '{agent}'"));
            }
            if let Some(want) = num(a, "expectedVersion")
                && want as i64 != row.version {
                    return Err(format!("version conflict on task {id}: expected {want}, current {}", row.version));
                }
            // an attempt that was retried or reassigned away can no longer change the task
            crate::hub::executions::check_fence(&self.conn, id, s(a, "executionId"), identity.session())?;
            let ts = now();
            let mut history = parse(&row.history);
            let mut artifacts = parse(&row.artifacts);
            let mut status_message = row.status_message.clone();
            let p = to_parts(a);
            let has_text = !p.is_empty();
            if has_text {
                let msg = mk_message("agent", agent, p, vec![("taskId", json!(id))]);
                if let Some(h) = history.as_array_mut() {
                    h.push(msg.clone());
                }
                status_message = Some(msg.to_string());
            }
            if let Some(Value::Object(art)) = a.get("artifact").filter(|v| !v.is_null()) {
                let ap = to_parts(art);
                if ap.is_empty() {
                    return Err("artifact needs text, data or parts".into());
                }
                let str_or = |k: &str, d: &str| s(art, k).unwrap_or(d).to_string();
                if let Some(v) = artifacts.as_array_mut() { v.push(json!({
                        "artifactId": uuid(), "name": str_or("name", "result"),
                        "description": str_or("description", ""), "parts": ap, "createdAt": ts,
                    })) }
            }
            if row.state == crate::domain::VERIFYING {
                return Err(format!("task {id} waits for verification; it cannot change until that is settled"));
            }
            let new_state = state.unwrap_or(if row.state == "submitted" { "working" } else { &row.state });
            // a task with acceptance criteria is not done because its assignee says so
            let new_state = match new_state {
                "completed" => crate::domain::verification::state_after_report(&self.conn, id, "completed")?,
                other => other,
            };
            // both blocking states cost the user's attention; only a message sent with this update is the question
            let blocks = |state: &str| server_reply::BLOCKING_STATES.contains(&state);
            if blocks(new_state) && !blocks(&row.state) {
                let asked = status_message.as_deref().filter(|_| has_text).map(parse).unwrap_or_default();
                questions::ask(&self.conn, id, &row.context_id, agent, &server_reply::all_text(&asked))?;
            }
            if TERMINAL.contains(&new_state) {
                questions::close(&self.conn, id)?;
            }
            Self::db_err(self.conn.execute(
                "UPDATE tasks SET state=?, status_message=?, history=?, artifacts=?, updated_at=?, claimed_by=COALESCE(claimed_by, ?),
                   version=version+1, completed_at=CASE WHEN ? THEN ? END, lease_expires_at=? WHERE id=? AND version=?",
                params![new_state, status_message, history.to_string(), artifacts.to_string(), ts, agent,
                        TERMINAL.contains(&new_state), ts, server_lease::lease_after_update(new_state), id, row.version],
            ))?;
            crate::hub::artifacts::sync(&self.conn, id, &crate::hub::artifacts::Origin {
                agent: Some(agent), ..Default::default()
            })?;
            db::record_event(&self.conn, Some(id), Some(&row.context_id), "state_change", Some(agent), Some(new_state));
            self.ack(id)
        })
    }

    /// Atomic claim: of any number of agents asking for the same task, exactly one wins. The task
    /// must still be `submitted` and addressed to the caller or to `any`.
    pub(super) fn claim_task(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let id = need(a, "id")?;
        let agent = acting_agent(gate, a, unix_now(), &|s, p| self.session_live(s, p))?;
        self.tx(|| {
            let row = self.row(id)?;
            gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
            if server_deps::is_blocked(&self.conn, id) {
                return Err(format!("task {id} is waiting for its dependencies"));
            }
            Self::db_err(db::ensure_agent(&self.conn, agent))?;
            let ts = now();
            let n = Self::db_err(self.conn.execute(
                "UPDATE tasks SET to_agent=?, claimed_by=?, state='working', version=version+1, updated_at=?, lease_expires_at=?
                 WHERE id=? AND state='submitted' AND claimed_by IS NULL AND (to_agent=? OR to_agent='any')",
                params![agent, agent, ts, server_lease::lease_deadline(), id, agent],
            ))?;
            if n != 1 {
                return Err(match row.claimed_by.as_deref() {
                    Some(owner) => format!("task {id} is already claimed by '{owner}'"),
                    None if row.to_agent != "any" && row.to_agent != agent => {
                        format!("task {id} is addressed to '{}', not '{agent}'", row.to_agent)
                    }
                    None => format!("task {id} cannot be claimed (state {})", row.state),
                });
            }
            crate::hub::executions::ensure_current(&self.conn, id)?;
            db::record_event(&self.conn, Some(id), Some(&row.context_id), "task_claimed", Some(agent), Some(&row.to_agent));
            self.ack(id)
        })
    }

    pub(super) fn cancel_task(&self, a: &Args, gate: &Gate) -> Result<Value, String> {
        let id = need(a, "id")?;
        let agent = acting_agent(gate, a, unix_now(), &|s, p| self.session_live(s, p))?;
        self.tx(|| {
            let row = self.row(id)?;
            gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
            if TERMINAL.contains(&row.state.as_str()) {
                return Err(format!("task {id} is already {}", row.state));
            }
            if agent != row.from_agent && agent != row.to_agent {
                return Err("only the requester or assignee may cancel".into());
            }
            if agent == row.from_agent {
                gate.may_act_as_requester(&row.from_agent, agent, unix_now(), &|s, p| self.session_live(s, p))?;
            }
            let msg = mk_message(
                "agent",
                agent,
                vec![json!({ "text": s(a, "reason").unwrap_or("canceled") })],
                vec![("taskId", json!(id))],
            );
            let mut history = parse(&row.history);
            if let Some(h) = history.as_array_mut() {
                h.push(msg.clone());
            }
            Self::db_err(self.conn.execute(
                "UPDATE tasks SET state='canceled', status_message=?, history=?, updated_at=?, completed_at=?, version=version+1 WHERE id=?",
                params![msg.to_string(), history.to_string(), now(), now(), id],
            ))?;
            questions::close(&self.conn, id)?;
            db::record_event(&self.conn, Some(id), Some(&row.context_id), "state_change", Some(agent), Some("canceled"));
            self.ack(id)
        })
    }
}
