//! Which session a task goes to: the assignee's own, the requester's, and delivery into it.
use super::*;

/// The runtime a `sessions` row belongs to; a NULL backend is opencode.
fn row_backend_name(row: &db::SessionRow) -> &str {
    row.backend.as_deref().unwrap_or("opencode")
}

/// Why a registered session can no longer be the agent's session, for the log.
fn stale_reason(state: &SessionState) -> &'static str {
    match state {
        SessionState::FolderGone => "its folder no longer exists",
        SessionState::Gone => "it no longer exists",
        SessionState::Usable => "its live agent is another one now",
    }
}

impl Dispatcher {
    /// The registered, still existing session of `agent` for the project of `dir`.
    pub(super) fn agent_session(&self, agent: &str, dir: &str) -> R<Option<String>> {
        self.agent_session_backend(self.backend_for(agent), agent, dir)
    }

    pub(super) fn agent_session_with(
        &self,
        t: &TaskRow,
        agent: &str,
        dir: &str,
    ) -> R<Option<String>> {
        self.agent_session_backend(self.backend_for_task(t, agent), agent, dir)
    }

    pub(super) fn agent_session_backend(
        &self,
        backend: &dyn Backend,
        agent: &str,
        dir: &str,
    ) -> R<Option<String>> {
        let rows = db::sessions(
            &self.conn,
            "WHERE agent = ? AND status = 'live' ORDER BY created_at DESC",
            &[agent],
        )?;
        let mine = rows
            .iter()
            .filter(|r| r.backend.as_deref() == backend.stored_name());
        for r in mine.filter(|r| r.directory == dir || same_project(dir, &r.directory)) {
            let state = backend.session_state(&r.session_id, &r.directory);
            if state == SessionState::Usable && !backend.runs_other_agent(&r.session_id, agent) {
                return Ok(Some(r.session_id.clone()));
            }
            self.conn
                .execute(
                    "UPDATE sessions SET status='stale' WHERE agent=? AND directory=? AND session_id=?",
                    params![r.agent, r.directory, r.session_id],
                )
                .map_err(e)?;
            log(&format!(
                "stale {} session for agent {agent} ({}); marked stale",
                backend.name(),
                stale_reason(&state)
            ));
        }
        Ok(None)
    }

    /// Where a result goes: the session the task was sent from, else the requester's own
    /// registered session. Only a session running the requester agent qualifies, and never the
    /// assignee's own; with none, the result stays in the hub.
    pub(super) fn requester_session(
        &self,
        t: &TaskRow,
        directory: Option<&str>,
    ) -> R<Option<String>> {
        let Some(id) = self.requester_candidate(t, directory)? else {
            return Ok(None);
        };
        if self.is_assignee_session(t, &id)? {
            log(&format!(
                "requester session for task {} is the assignee's own; result stays in the hub",
                &t.id[..8]
            ));
            return Ok(None);
        }
        Ok(Some(id))
    }

    pub(super) fn requester_candidate(
        &self,
        t: &TaskRow,
        directory: Option<&str>,
    ) -> R<Option<String>> {
        let backend = self.backend_for_task(t, &t.from_agent);
        if let Some(id) = t.from_session.as_deref().filter(|s| !s.is_empty()) {
            let rows = db::sessions(
                &self.conn,
                "WHERE agent = ? AND session_id = ? AND status = 'live'",
                &[&t.from_agent, id],
            )?;
            if (rows.iter().any(|r| {
                r.backend.as_deref() == backend.stored_name()
                    && directory.is_some_and(|d| d == r.directory || same_project(d, &r.directory))
            }) || (backend.name() == "opencode"
                && backend.session_matches(id, directory, &t.from_agent)))
                && let Some(found) = backend
                    .sent_from(id)
                    .or_else(|| Some(id.to_owned()).filter(|_| backend.name() == "claude"))
            {
                return Ok(Some(found));
            }
            log(&format!(
                "stored requester session mismatch for task {}",
                &t.id[..8]
            ));
        }
        let Some(dir) = directory else {
            return Ok(None);
        };
        // Without the exact session the task was sent from, two candidate sessions are ambiguous: the result is held
        // (pending, reason "two requester sessions") rather than sent to a guess.
        if self.requester_session_count(t, Some(dir))? > 1 {
            return Ok(None);
        }
        if let Some(id) = self.agent_session_with(t, &t.from_agent, dir)? {
            return Ok(Some(id));
        }
        self.usable_cross_backend_requester(t, dir)
    }

    /// The single usable requester session in `dir` under any backend. The session found here is sent through its own
    /// row's backend, not the task's frozen one (`requester_send_backend`); each row is judged by its own backend.
    /// Read-only: an unusable row is left for `agent_session_backend` to retire.
    fn usable_cross_backend_requester(&self, t: &TaskRow, dir: &str) -> R<Option<String>> {
        let usable: Vec<db::SessionRow> = self
            .live_requester_rows(t, dir)?
            .into_iter()
            .filter(|r| self.row_is_usable(r))
            .collect();
        let [only] = usable.as_slice() else {
            return Ok(None);
        };
        log(&format!(
            "cross-backend requester session for {} in {dir}: the task's backend found none, using the live {} session instead",
            t.from_agent,
            only.backend.as_deref().unwrap_or("opencode")
        ));
        Ok(Some(only.session_id.clone()))
    }

    /// Live sessions of the requester agent in `dir`'s project under any backend, never the assignee's own.
    pub(super) fn live_requester_rows(&self, t: &TaskRow, dir: &str) -> R<Vec<db::SessionRow>> {
        let live = db::sessions(
            &self.conn,
            "WHERE agent = ? AND status = 'live' ORDER BY created_at DESC",
            &[&t.from_agent],
        )?;
        let mut rows = Vec::new();
        for row in live {
            let in_project = row.directory == dir || same_project(dir, &row.directory);
            if in_project && !self.is_assignee_session(t, &row.session_id)? {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    /// The backend that sends a requester delivery. A session that the cross-backend fallback chose is sent through its
    /// own row's backend, because only that runtime can take a prompt for that session. Any other session keeps the
    /// task's frozen backend. The frozen backend in `contexts.metadata` is never changed here.
    pub(super) fn requester_send_backend(
        &self,
        t: &TaskRow,
        session: &str,
        frozen: &str,
    ) -> R<String> {
        let rows = db::sessions(
            &self.conn,
            "WHERE agent = ? AND session_id = ? AND status = 'live'",
            &[&t.from_agent, session],
        )?;
        let Some(own) = rows.first() else {
            return Ok(frozen.to_owned());
        };
        if rows.iter().any(|r| row_backend_name(r) == frozen) {
            return Ok(frozen.to_owned());
        }
        Ok(row_backend_name(own).to_owned())
    }

    /// Whether the row's own backend (its stored name; NULL = opencode) still finds its session usable.
    fn row_is_usable(&self, row: &db::SessionRow) -> bool {
        let name = row.backend.as_deref().unwrap_or("opencode");
        if let Some(configured) = self.backends.iter().find(|b| b.name() == name) {
            return configured.session_state(&row.session_id, &row.directory)
                == SessionState::Usable;
        }
        backend::for_stored(row.backend.as_deref()).is_some_and(|b| {
            b.session_state(&row.session_id, &row.directory) == SessionState::Usable
        })
    }

    /// Is `session` one the task's assignee runs in? A result must never wake it.
    pub(super) fn is_assignee_session(&self, t: &TaskRow, session: &str) -> R<bool> {
        let assignee = t.claimed_by.as_deref().unwrap_or(&t.to_agent);
        let rows = db::sessions(
            &self.conn,
            "WHERE agent = ? AND session_id = ? AND status = 'live'",
            &[assignee, session],
        )?;
        Ok(!rows.is_empty())
    }

    /// The assignee's own session in this project; created (and shown as a tab) the first time.
    pub(super) fn assignee_session(
        &mut self,
        t: &TaskRow,
        agent: &str,
        dir: &str,
    ) -> Result<String, String> {
        if let Some(id) = self.agent_session_with(t, agent, dir)? {
            return Ok(id);
        }
        if agent == "orchestrator" {
            // the orchestrator is the user's own session; results return to it, and the dispatcher
            // must never open a second one
            return Err(format!(
                "no open orchestrator session in {dir}; open `oc` in that folder (the dispatcher never starts an orchestrator)"
            ));
        }
        if !self.cfg.auto_open {
            return Err("opening sessions is disabled (DISPATCH_AUTO_OPEN=0)".into());
        }
        let created: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE task_id = ? AND kind = 'session_created'",
                [&t.id],
                |r| r.get(0),
            )
            .map_err(e)?;
        if created >= MAX_SESSIONS_PER_TASK {
            return Err(format!(
                "{created} sessions were already opened for this task and none took the prompt"
            ));
        }
        let backend = self.backend_for_task(t, agent);
        let r = backend
            .create_session(agent, dir)
            .map_err(|err| format!("session create failed: {}", first_line(&err)))?;
        let root = project_root(dir).unwrap_or_else(|| dir.to_string());
        self.conn
            .execute(
                "UPDATE sessions SET status='stale' WHERE agent=? AND directory=?",
                params![agent, root],
            )
            .map_err(e)?;
        db::ensure_agent(&self.conn, agent).map_err(e)?;
        self.conn
            .execute(
                "INSERT INTO sessions (agent, directory, session_id, tmux_target, backend, created_at, last_seen_at) VALUES (?,?,?,?,?,?,?)",
                params![agent, root, r, Option::<String>::None, backend.stored_name(), now(), now()],
            )
            .map_err(e)?;
        db::record_event(
            &self.conn,
            Some(&t.id),
            Some(&t.context_id),
            "session_created",
            Some(agent),
            Some(&r),
        );
        log(&format!("opened session {r} for {agent} in {root}"));
        Ok(r)
    }

    /// Wake `agent` in `session` with the prompt. A session running another agent is refused, never
    /// switched. `Ok(false)` = the session is mid-turn; try again on a later tick.
    pub(super) fn deliver_named(
        &mut self,
        name: &str,
        session: &str,
        agent: &str,
        dir: Option<&str>,
        text: &str,
    ) -> R<bool> {
        if self.active_sessions().contains(session) {
            return Ok(false);
        }
        // Fail closed: a missing backend never sends through another runtime.
        let Some(backend) = self
            .backends
            .iter()
            .find(|b| b.name() == name)
            .map(|b| b.as_ref())
        else {
            return Err(format!(
                "backend {name} is not available (DISPATCH_ONLY or not configured)"
            ));
        };
        let registration = self.registration_of(session, agent)?;
        backend.send_for_task(
            session,
            agent,
            dir,
            text,
            registration,
            &backend::SendOpts::default(),
        )
    }

    /// Did this dispatcher create, or register, `session` for `agent`? Only such a session may be
    /// woken while the runtime does not yet report its agent.
    pub(super) fn registration_of(&self, session: &str, agent: &str) -> R<backend::Registration> {
        let rows = db::sessions(
            &self.conn,
            "WHERE agent = ? AND session_id = ? AND status = 'live'",
            &[agent, session],
        )?;
        Ok(if rows.is_empty() {
            backend::Registration::Unregistered
        } else {
            backend::Registration::RegisteredForAgent
        })
    }

    pub(super) fn deliver(
        &mut self,
        session: &str,
        agent: &str,
        dir: Option<&str>,
        text: &str,
    ) -> R<bool> {
        let name = self.cfg.choice.of(agent);
        self.deliver_named(name, session, agent, dir, text)
    }
}
