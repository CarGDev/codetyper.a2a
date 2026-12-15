//! The `send_message` tool: task creation, replies and routing.
use super::server_reply;
use super::*;

impl Hub {
    /// Whether task `id` is inside the credential's project (always true without a credential).
    /// A database error is "not inside": it never lets a link through.
    fn in_gate_scope(&self, gate: &Gate, id: &str) -> bool {
        if !matches!(gate, Gate::Enforced(Some(_))) {
            return true;
        }
        match self.row(id) {
            Ok(row) => gate
                .may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())
                .is_ok(),
            Err(_) => false,
        }
    }

    pub(super) fn send_message(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        // `from` must be present even under a credential (the binding below only compares it), so an
        // absent `from` fails here as it always did; that is stricter, not a bypass.
        let from = need(a, "from")?;
        let p = to_parts(a);
        if p.is_empty() {
            return Err("provide at least one of text, data, parts".into());
        }
        self.tx(|| {
            let ts = now();
            if let Some(task_id) = s(a, "taskId") {
                // The author of a reply is the authenticated caller when there is one (all roles).
                let from = gate
                    .bind_agent(Some(from), unix_now(), &|s, p| self.session_live(s, p))?
                    .unwrap_or(from);
                server_deps::refuse_on_reply(a)?;
                let row = self.row(task_id)?;
                gate.may_touch_project(row.from_directory.as_deref(), row.directory.as_deref())?;
                if TERMINAL.contains(&row.state.as_str()) {
                    return Err(format!(
                        "task {task_id} is {} (terminal); create a new task and set referenceTaskIds",
                        row.state
                    ));
                }
                let is_requester = from == row.from_agent;
                if is_requester {
                    gate.may_act_as_requester(&row.from_agent, from, unix_now(), &|s, p| self.session_live(s, p))?;
                }
                let msg = mk_message(
                    if is_requester { "user" } else { "agent" },
                    from,
                    p,
                    vec![("taskId", json!(task_id))],
                );
                let mut history = parse(&row.history);
                if let Some(h) = history.as_array_mut() {
                    h.push(msg.clone());
                }
                // A reply from the requester re-opens the task for the assignee.
                let state = if is_requester { "submitted" } else { row.state.as_str() };
                Self::db_err(self.conn.execute(
                    "UPDATE tasks SET history=?, state=?, status_message=?, updated_at=?, version=version+1,
                       dispatch_attempts=CASE WHEN ? THEN 0 ELSE dispatch_attempts END WHERE id=?",
                    params![history.to_string(), state, msg.to_string(), ts, is_requester, task_id],
                ))?;
                if is_requester {
                    questions::answer(&self.conn, task_id, from, &server_reply::all_text(&msg))?;
                    db::record_event(&self.conn, Some(task_id), Some(&row.context_id), "state_change", Some(from), Some(state));
                }
                return self.ack(task_id);
            }
            let to = need(a, "to")?;
            let size = questions::checked_size(s(a, "size"))?;
            gate.may_create(
                from,
                s(a, "fromDirectory").or(s(a, "directory")),
                unix_now(),
                &|s, p| self.session_live(s, p),
            )?;
            // Under a credential both directories are the credential's project (the stored ones).
            let (from_dir, dir) = gate.create_directories(s(a, "fromDirectory"), s(a, "directory"))?;
            if to == auth::FORBIDDEN_TARGET {
                return Err("task creation denied: that agent is not a valid assignee".into());
            }
            if to == from {
                return Err(format!(
                    "'{from}' cannot send a task to itself (it would never be delivered): delegate to a different agent, or do the work yourself"
                ));
            }
            if to == "orchestrator" {
                return Err("do not send a new task to the orchestrator (that would open another orchestrator session): report on the task you were given with update_task (completed / input-required) so the result returns to the one orchestrator that sent it".into());
            }
            let id = uuid();
            let msg = mk_message(
                "user",
                from,
                p,
                vec![
                    ("taskId", json!(id)),
                    ("referenceTaskIds", a.get("referenceTaskIds").cloned().unwrap_or(Value::Null)),
                ],
            );
            let ctx = s(a, "contextId").map(String::from).unwrap_or_else(uuid);
            // Explicit sessionId is authoritative; otherwise retain the existing OpenCode detection.
            let explicit_session = s(a, "sessionId");
            let detected_session = explicit_session.is_none().then(|| {
                let own = s(a, "fromDirectory").or(s(a, "directory")).map(String::from).or_else(|| {
                    std::env::current_dir().ok().map(|d| d.display().to_string())
                })?;
                crate::opencode::detect(&own, from)
            }).flatten();
            for ag in [from, to] {
                Self::db_err(db::ensure_agent(&self.conn, ag))?;
            }
            Self::db_err(db::ensure_context(&self.conn, &ctx))?;
            let context_metadata: Option<String> = self.conn.query_row(
                "SELECT metadata FROM contexts WHERE id = ?", [&ctx], |r| r.get(0)
            ).ok().flatten();
            let (per_agent, global) = configured_backends(from);
            let resolution = match explicit_session {
                Some(session) => explicit_resolution(
                    self.explicit_backend(from, session, s(a, "fromDirectory").or(s(a, "directory")))?,
                    session,
                ),
                None => resolver::resolve_backend(ResolveInput {
                    agent: from,
                    per_agent: per_agent.as_deref(),
                    global: global.as_deref(),
                    stored: stored_context_backend(context_metadata.as_deref()),
                    explicit_session: None,
                    identity,
                    detected_opencode_session: detected_session.as_deref(),
                    claude_available: true,
                }),
            };
            let session = resolution.caller_session.clone();
            let mut metadata = context_metadata.and_then(|m| serde_json::from_str::<Value>(&m).ok()).unwrap_or_else(|| json!({}));
            if metadata.get("routing").and_then(|r| r.get("backend")) != Some(&json!(resolution.backend.name())) {
                metadata["routing"] = json!({ "backend": resolution.backend.name(), "source": resolution.source.label(), "diagnostic": resolution.diagnostic });
                Self::db_err(self.conn.execute("UPDATE contexts SET metadata=?, updated_at=? WHERE id=?", params![metadata.to_string(), ts, ctx]))?;
            }
            // the first referenced task that exists becomes the parent (lineage)
            let parent = a
                .get("referenceTaskIds")
                .and_then(Value::as_array)
                .and_then(|ids| ids.iter().filter_map(Value::as_str).find(|r| self.row(r).is_ok()))
                .map(String::from);
            // Lineage never reaches into another project under a credential.
            for referenced in a.get("referenceTaskIds").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                if let Ok(other) = self.row(referenced) {
                    gate.may_touch_project(other.from_directory.as_deref(), other.directory.as_deref())?;
                }
            }
            let priority = num(a, "priority").unwrap_or(0.0) as i64;
            let blocked = server_deps::plan(&self.conn, &id, from, &ctx, server_deps::requested(a)?, &|dep: &str| self.in_gate_scope(gate, dep))?;
            let released_at = (!blocked.waiting).then_some(ts.as_str());
            Self::db_err(self.conn.execute(
                "INSERT INTO tasks (id, context_id, parent_task_id, from_agent, to_agent, state, status_message, history, artifacts, priority, created_at, updated_at, directory, from_directory, from_session, released_at, size) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    id, ctx, parent, from, to, "submitted", msg.to_string(), json!([msg]).to_string(), "[]", priority,
                    ts, ts, dir, from_dir, session, released_at, size
                ],
            ))?;
            server_deps::insert(&self.conn, &id, &blocked, &ts)?;
            db::record_event(&self.conn, Some(&id), Some(&ctx), "task_created", Some(from), Some(to));
            self.ack(&id)
        })
    }
}
