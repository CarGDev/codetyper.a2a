//! The `send_message` tool: task creation, replies and routing.
use super::server_reply;
use super::*;
use crate::hub::{capabilities, failure, requirements};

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
                let mut requirement_id = None;
                if truthy_bool(a, "requirement") {
                    if !is_requester {
                        return Err(format!("only the requester '{}' may add a requirement to task {task_id}", row.from_agent));
                    }
                    requirement_id = Some(requirements::add(&self.conn, &requirements::NewRequirement {
                        scope: "task", context_id: Some(&row.context_id), task_id: Some(task_id),
                        content: &server_reply::all_text(&msg), created_by: from,
                        source_message_id: msg["messageId"].as_str(), supersedes: s(a, "supersedes"),
                        priority: num(a, "priority").unwrap_or(0.0) as i64, expires_at: s(a, "expiresAt"),
                        ..Default::default()
                    })?);
                    db::record_event(&self.conn, Some(task_id), Some(&row.context_id), "requirement_added", Some(from), requirement_id.as_deref());
                }
                if is_requester {
                    questions::answer(&self.conn, task_id, from, &server_reply::all_text(&msg))?;
                    crate::hub::recover_ops::acknowledge(&self.conn, task_id, crate::hub::recover_ops::Seen::Acted, Some("replied"))?;
                    db::record_event(&self.conn, Some(task_id), Some(&row.context_id), "state_change", Some(from), Some(state));
                }
                let mut reply = self.ack(task_id)?;
                if let Some(id) = requirement_id {
                    reply["requirementId"] = json!(id);
                }
                return Ok(reply);
            }
            if truthy_bool(a, "requirement") {
                return self.context_requirement(a, from, gate);
            }
            if let Some(existing) = self.already_sent(from, s(a, "idempotencyKey"))? {
                return Ok(existing);
            }
            let required = capabilities::requested(a.get("requiredCapabilities"))?;
            let to = self.assignee_for(a, from, &required)?;
            let to = to.as_str();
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
            let blocked = server_deps::plan(&self.conn, &id, from, &ctx, server_deps::requested(a)?, server_deps::requested_optional(a)?, &|dep: &str| self.in_gate_scope(gate, dep))?;
            let released_at = (!blocked.waiting).then_some(ts.as_str());
            Self::db_err(self.conn.execute(
                "INSERT INTO tasks (id, context_id, parent_task_id, from_agent, to_agent, state, status_message, history, artifacts, priority, created_at, updated_at, directory, from_directory, from_session, released_at, size) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    id, ctx, parent, from, to, "submitted", msg.to_string(), json!([msg]).to_string(), "[]", priority,
                    ts, ts, dir, from_dir, session, released_at, size
                ],
            ))?;
            Self::db_err(self.conn.execute(
                "UPDATE tasks SET idempotency_key = ?, deadline_at = ? WHERE id = ?",
                params![s(a, "idempotencyKey"), s(a, "deadlineAt"), id],
            ))?;
            if !required.is_empty() {
                Self::db_err(self.conn.execute(
                    "UPDATE tasks SET required_capabilities = ?, capability_policy = ? WHERE id = ?",
                    params![json!(required).to_string(), s(a, "capabilityPolicy").unwrap_or("strict"), id],
                ))?;
            }
            crate::hub::executions::ensure_current(&self.conn, &id)?;
            let criteria = crate::domain::verification::parse_criteria(a.get("acceptanceCriteria"))?;
            let criteria: Vec<crate::store::contracts::NewCriterion> = criteria
                .iter()
                .map(|(kind, text, check)| crate::store::contracts::NewCriterion { kind, text, check_command: check.as_deref() })
                .collect();
            crate::store::contracts::insert(&self.conn, &id, &criteria)?;
            server_deps::insert(&self.conn, &id, &blocked, &ts)?;
            db::record_event(&self.conn, Some(&id), Some(&ctx), "task_created", Some(from), Some(to));
            let mut reply = self.ack(&id)?;
            if !required.is_empty() {
                reply["capabilityCheck"] = capabilities::to_json(&capabilities::evaluate(&self.conn, to, &required)?);
            }
            Ok(reply)
        })
    }
}

impl Hub {
    /// The assignee of a new task. With required capabilities the hub checks them first: `strict` (the default)
    /// refuses an agent known not to have one, `auto` picks an agent that has them all, `prefer` only reports.
    fn assignee_for(&self, a: &Args, from: &str, required: &[String]) -> Result<String, String> {
        let policy = s(a, "capabilityPolicy").unwrap_or("strict");
        if !capabilities::POLICIES.contains(&policy) {
            return Err(format!(
                "'capabilityPolicy' must be one of {}",
                capabilities::POLICIES.join(", ")
            ));
        }
        let named = s(a, "to").filter(|to| *to != "auto");
        if required.is_empty() {
            return named
                .map(String::from)
                .ok_or_else(|| "'to' is required".to_string());
        }
        let blocking = match named {
            Some(to) => capabilities::blocking(&capabilities::evaluate(&self.conn, to, required)?),
            None => vec!["no assignee named".to_string()],
        };
        if blocking.is_empty() || (policy == "prefer" && named.is_some()) {
            return Ok(named.unwrap_or_default().to_owned());
        }
        let excluded = [
            from,
            named.unwrap_or(""),
            "any",
            auth::PRIMARY_AGENT,
            auth::FORBIDDEN_TARGET,
        ];
        let compatible: Vec<String> = capabilities::candidates(&self.conn, required, &excluded)?
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        match (policy, compatible.first()) {
            ("auto", Some(first)) => Ok(first.clone()),
            _ => Err(format!(
                "{}: {} cannot take this task: {}. Agents known to have every required capability: {}. Nothing was created.",
                failure::REQUIRED_CAPABILITY_UNAVAILABLE,
                named.map_or("no agent".to_string(), |to| format!("'{to}'")),
                blocking.join(", "),
                if compatible.is_empty() {
                    "none known (a session reports its tools with register_agent {availableTools})"
                        .to_string()
                } else {
                    compatible.join(", ")
                },
            )),
        }
    }

    /// A standing requirement: for every task of a context (the default), of a project folder (`scope: workspace`)
    /// or given to one agent (`scope: agent`), present and future. No task is created.
    fn context_requirement(&self, a: &Args, from: &str, gate: &Gate) -> Result<Value, String> {
        let scope = s(a, "scope").unwrap_or("context");
        if scope == "task" {
            return Err("a task requirement needs taskId".into());
        }
        gate.may_create(
            from,
            s(a, "fromDirectory").or(s(a, "directory")),
            unix_now(),
            &|s, p| self.session_live(s, p),
        )?;
        let text = server_reply::all_text(&json!({ "parts": to_parts(a) }));
        // an agent-wide requirement may be set before the agent ever got a task: it still needs a row to point at
        for agent in [Some(from), s(a, "to")].into_iter().flatten() {
            Self::db_err(db::ensure_agent(&self.conn, agent))?;
        }
        let id = requirements::add(
            &self.conn,
            &requirements::NewRequirement {
                scope,
                context_id: s(a, "contextId"),
                directory: s(a, "directory")
                    .or(s(a, "fromDirectory"))
                    .filter(|_| scope == "workspace"),
                agent: s(a, "to").filter(|_| scope == "agent"),
                content: &text,
                created_by: from,
                supersedes: s(a, "supersedes"),
                priority: num(a, "priority").unwrap_or(0.0) as i64,
                expires_at: s(a, "expiresAt"),
                ..Default::default()
            },
        )?;
        db::record_event(
            &self.conn,
            None,
            s(a, "contextId"),
            "requirement_added",
            Some(from),
            Some(&id),
        );
        Ok(json!({ "requirementId": id, "scope": scope }))
    }

    /// The task a requester already created with this key, if any: sending the same request twice is one task.
    fn already_sent(&self, from: &str, key: Option<&str>) -> Result<Option<Value>, String> {
        let Some(key) = key else {
            return Ok(None);
        };
        let existing = db::tasks(
            &self.conn,
            "WHERE from_agent = ? AND idempotency_key = ?",
            &[from, key],
        )?;
        match existing.first() {
            None => Ok(None),
            Some(row) => {
                let mut reply = self.ack(&row.id)?;
                reply["duplicate"] = json!(true);
                Ok(Some(reply))
            }
        }
    }
}
