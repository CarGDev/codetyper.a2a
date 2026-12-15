//! Nudges: claiming, delivering, retrying and giving up a wake-up, and the prompt text it carries.
use super::*;

impl Dispatcher {
    pub(super) fn event(&self, t: &TaskRow, kind: &str, agent: &str, detail: &str) {
        db::record_event(
            &self.conn,
            Some(&t.id),
            Some(&t.context_id),
            kind,
            Some(agent),
            Some(detail),
        );
    }

    /// Claim (task, status message, kind) in the shared database. `true` = we own it. The insert is
    /// atomic, so even two dispatchers cannot both deliver the same nudge. A released nudge
    /// (`pending`, due) or one whose claimant died (`claimed`, lease expired) can be claimed again.
    pub(super) fn insert_nudge(&self, key: &str, t: &TaskRow, target: &str, kind: &str) -> R<bool> {
        let (ts, lease) = (now(), iso_after_ms(NUDGE_LEASE_MS));
        let owner = format!("dispatcher-{}", std::process::id());
        db::ensure_context(&self.conn, &t.context_id).map_err(e)?;
        let n = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO nudges (key, task_id, context_id, target, kind, status, attempts, claimed_by, claim_expires_at, created_at, updated_at) VALUES (?,?,?,?,?,'claimed',1,?,?,?,?)",
                params![key, t.id, t.context_id, target, kind, owner, lease, ts, ts],
            )
            .map_err(e)?;
        if n == 1 {
            return Ok(true);
        }
        let n = self
            .conn
            .execute(
                "UPDATE nudges SET status='claimed', attempts=attempts+1, claimed_by=?, claim_expires_at=?, updated_at=?
                 WHERE key=? AND ((status='pending' AND (next_attempt_at IS NULL OR next_attempt_at <= ?)) OR (status='claimed' AND claim_expires_at < ?))",
                params![owner, lease, ts, key, ts, ts],
            )
            .map_err(e)?;
        Ok(n == 1)
    }

    /// The requester's estimate of the task (`tasks.size`), if it gave one.
    fn task_size(&self, t: &TaskRow) -> Option<String> {
        self.conn
            .query_row("SELECT size FROM tasks WHERE id = ?", [&t.id], |r| r.get(0))
            .ok()
            .flatten()
    }

    /// Move a claimed nudge to its outcome: `delivered`, `dead` (nothing to deliver to) or `pending`
    /// (try again in `retry_in_ms`, with the reason in `last_error`).
    pub(super) fn finish_nudge(
        &self,
        key: &str,
        status: &str,
        retry_in_ms: i64,
        err: Option<&str>,
    ) {
        let ts = now();
        let _ = self.conn.execute(
            "UPDATE nudges SET status=?, updated_at=?, delivered_at=CASE WHEN ?='delivered' THEN ? END, next_attempt_at=CASE WHEN ?='pending' THEN ? END, last_error=?, reason=CASE WHEN ?='delivered' THEN NULL ELSE reason END, claimed_by=NULL, claim_expires_at=NULL WHERE key=?",
            params![status, ts, status, ts, status, iso_after_ms(retry_in_ms), err, status, key],
        );
    }

    /// True while the nudge must not be touched: delivered, dead, or claimed with a live lease or
    /// released but not yet due.
    pub(super) fn nudge_busy(&self, key: &str) -> bool {
        let ts = now();
        db::exists(
            &self.conn,
            "SELECT 1 FROM nudges WHERE key = ? AND NOT ((status='pending' AND (next_attempt_at IS NULL OR next_attempt_at <= ?)) OR (status='claimed' AND claim_expires_at < ?))",
            &[key, &ts, &ts],
        )
    }

    pub(super) fn nudge(
        &mut self,
        t: &TaskRow,
        kind: &str,
        target: &str,
        directory: Option<&str>,
    ) -> R<()> {
        let backend_name = self.task_backend_name(t, target);
        let key = format!("{}:{}:{kind}", t.id, status_message_id(t));
        if self.nudge_busy(&key) || self.end_exhausted_nudge(&key, t) {
            return Ok(());
        }
        let (n, allowed) = (self.hops(&t.context_id)?, self.allowed_hops(&t.context_id));
        let passes_cap = super::lease_sweep::is_hop_cap_notice(t)
            || (kind == "requester" && super::lease_sweep::is_lease_failure(t));
        if n >= allowed && !passes_cap {
            return self.announce_cap(t, n, allowed);
        }
        if kind == "assignee" && !self.agent_known(t, target, directory) {
            if !self.insert_nudge(&key, t, target, "no-agent")? {
                return Ok(()); // another dispatcher already handled it
            }
            self.event(t, "no_agent", target, target);
            log(&format!(
                "task {}: no agent file for \"{target}\"; failing it",
                &t.id[..8]
            ));
            // post first: if it fails the nudge stays claimed and is tried again when its claim runs out
            self.post_system_message(
                t,
                "failed",
                &format!(
                    "no_agent: {} has no agent named \"{target}\" (see a2a_list_agents).",
                    backend_name
                ),
            )?;
            self.finish_nudge(&key, "dead", 0, Some("no agent"));
            return Ok(());
        }
        // Claim before doing anything with side effects (opening a session, prompting it). An assignee wake counts
        // as one attempt of the task's dispatch budget in the same transaction.
        match self.claim_counted(&key, t, target, kind)? {
            Claim::Lost => return Ok(()),
            Claim::Exhausted => return self.dead_letter_spent(t, &key, target),
            Claim::Won => {}
        }
        self.event(t, "nudge_claimed", target, kind);
        if kind == "requester" {
            self.settle_usage(t);
        }
        if let (true, Some(d)) = (kind == "assignee", directory)
            && !std::path::Path::new(d).is_dir()
        {
            self.event(t, "directory_missing", target, d);
            log(&format!(
                "task {}: folder {d} does not exist; failing it",
                &t.id[..8]
            ));
            self.post_system_message(
                    t,
                    "failed",
                    &format!("directory_missing: {d} does not exist (was the project moved?). Send the task again with the new folder."),
                )?;
            self.finish_nudge(&key, "dead", 0, Some("directory missing"));
            return Ok(());
        }
        let session: Result<String, String> = if kind == "assignee" {
            match directory {
                None => Err("the task has no folder".into()),
                Some(d) if self.cfg.dry => match self.agent_session_with(t, target, d)? {
                    Some(id) => Ok(id),
                    None => {
                        log(&format!(
                            "[dry] would open a new session for {target} in {d}"
                        ));
                        self.finish_nudge(&key, "delivered", 0, None);
                        return Ok(());
                    }
                },
                Some(d) => self.assignee_session(t, target, d),
            }
        } else {
            self.requester_session(t, directory)?
                .ok_or_else(|| "no open session".to_string())
        };
        let session = match session {
            Ok(id) => id,
            Err(why) => {
                // the raw text can hold paths or secrets: it is logged, never stored on an event, row or message
                let shown: &str = match kind {
                    "assignee" => session_class(&why),
                    _ => "no open session",
                };
                self.event(t, "no_session", target, shown);
                if kind == "assignee" {
                    let in_dir = directory.map(|d| format!(" in {d}")).unwrap_or_default();
                    log(&format!(
                        "no session for {target}{in_dir} ({why}); telling requester {}",
                        t.from_agent
                    ));
                    self.post_system_message(
                        t,
                        "input-required",
                        &format!("no_session: could not open a session for \"{target}\"{in_dir}: {shown}. Fix that, then reply on this task to retry."),
                    )?;
                } else {
                    return self.park_requester(t, &key, directory);
                }
                // only an assignee nudge gets here (a requester returns above): it is re-labelled so it is not counted
                // as a hop
                let _ = self.conn.execute(
                    "UPDATE nudges SET kind = 'no-session' WHERE key = ?",
                    [&key],
                );
                self.finish_nudge(&key, "dead", 0, Some(shown));
                return Ok(());
            }
        };
        // a requester session picked by the cross-backend fallback is sent through its own runtime
        let send_backend = if kind == "assignee" {
            backend_name.to_owned()
        } else {
            self.requester_send_backend(t, &session, backend_name)?
        };
        let style = self
            .backends
            .iter()
            .find(|b| b.name() == send_backend)
            .map(|b| b.as_ref())
            .unwrap_or_else(|| self.backend_for(target))
            .style();
        let mut text = nudge_text(kind, t, &style);
        if kind == "assignee" {
            text.push_str(size_note(self.task_size(t).as_deref()));
        }
        if self.cfg.dry {
            log(&format!(
                "[dry] nudge {kind} -> {target} (session {session}) task {} state {}",
                &t.id[..8],
                t.state
            ));
            self.finish_nudge(&key, "delivered", 0, None);
            return Ok(());
        }
        match self.deliver_named(&send_backend, &session, target, directory, &text) {
            Ok(true) => {
                self.finish_nudge(&key, "delivered", 0, None);
                if kind == "assignee" {
                    self.usage_baseline(t, target, &session);
                    self.start_lease_on_handover(t, &session);
                }
                self.event(t, "nudge_delivered", target, kind);
                log(&format!(
                    "nudge {kind} -> {target} (session {session}) task {} state {}",
                    &t.id[..8],
                    t.state
                ));
                if let (true, Some(d)) = (kind == "assignee", directory)
                    && let Some(backend) = self.backends.iter().find(|b| b.name() == send_backend)
                {
                    backend.request_tab(&session, target, d);
                }
            }
            Ok(false) => return self.busy_release(t, &key, target, kind),
            Err(err) => self.delivery_failed(t, kind, target, &session, &key, &err)?,
        }
        Ok(())
    }

    /// A prompt could not be delivered. An ASSIGNEE wake follows the shared dispatch budget (`delivery_budget`); a
    /// requester wake is retried later with growing waits and given up after NUDGE_MAX_ATTEMPTS. A 404 on the first attempt means the session is unusable (folder gone), and a
    /// refusal means it belongs to another agent: either way it is retired and the retry is
    /// immediate, so the next try picks or creates the target agent's own session.
    pub(super) fn delivery_failed(
        &self,
        t: &TaskRow,
        kind: &str,
        target: &str,
        session: &str,
        key: &str,
        err: &str,
    ) -> R<()> {
        let attempt: i64 = self
            .conn
            .query_row("SELECT attempts FROM nudges WHERE key = ?", [key], |r| {
                r.get(0)
            })
            .unwrap_or(1);
        let why = first_line(err);
        log(&format!(
            "prompt failed (task {}, session {session}, attempt {attempt}/{NUDGE_MAX_ATTEMPTS}): {why}",
            &t.id[..8]
        ));
        let retire =
            (why.contains("404") && attempt == 1) || why.starts_with(backend::SESSION_REFUSED);
        let _ = retire.then(|| {
            self.conn.execute(
                "UPDATE sessions SET status='stale' WHERE session_id = ? AND agent = ?",
                [session, target],
            )
        });
        if kind == "assignee" {
            let class = error_class(why);
            return self.assignee_delivery_failed(t, target, key, class, retire);
        }
        let class = error_class(why);
        if attempt < NUDGE_MAX_ATTEMPTS {
            self.event(t, "nudge_released", target, "error");
            let wait = if !retire {
                retry_delay_ms(attempt, self.cfg.retry_base_ms)
            } else {
                0
            };
            self.finish_nudge(key, "pending", wait, Some(class));
            return Ok(());
        }
        self.give_up(t, kind, target, key, class)
    }

    /// A requester delivery is abandoned: the result stays in the hub. (An assignee delivery that runs out of budget
    /// is a dead letter, see `delivery_budget`.)
    pub(super) fn give_up(
        &self,
        t: &TaskRow,
        kind: &str,
        target: &str,
        key: &str,
        why: &str,
    ) -> R<()> {
        log(&format!(
            "giving up on {target} for task {} ({kind})",
            &t.id[..8]
        ));
        self.event(t, "nudge_dead", target, why);
        self.finish_nudge(key, "dead", 0, Some(why));
        Ok(())
    }

    /// Remember the assignee session's cumulative usage when it is handed the task, so what it
    /// spends on the task can be told apart from what the (reused) session spent before.
    pub(super) fn usage_baseline(&self, t: &TaskRow, agent: &str, session: &str) {
        // a backend without usage figures (Claude: the transcript ingester counts those turns)
        // records no baseline, so nothing is settled for it either
        let Some(u) = self.backend_for_task(t, agent).usage(session) else {
            return;
        };
        let detail =
            json!({ "session": session, "cum": u.to_json(), "model": u.model }).to_string();
        db::record_event(
            &self.conn,
            Some(&t.id),
            Some(&t.context_id),
            "usage_baseline",
            Some(agent),
            Some(&detail),
        );
    }

    /// Before the requester is woken: record what the assignee's session spent on this task since
    /// the last baseline/usage event, as one `usage` event (tokens, and cost when it can be known).
    /// Best effort: never fails a tick.
    pub(super) fn settle_usage(&self, t: &TaskRow) {
        let prev: Option<String> = self
            .conn
            .query_row(
                "SELECT detail FROM events WHERE task_id = ? AND kind IN ('usage_baseline','usage') ORDER BY id DESC LIMIT 1",
                [&t.id],
                |r| r.get(0),
            )
            .ok();
        let Some(prev) = prev.and_then(|d| serde_json::from_str::<Value>(&d).ok()) else {
            return;
        };
        let Some(session) = prev["session"].as_str() else {
            return;
        };
        let Some(cur) = self.backend_for_task(t, &t.to_agent).usage(session) else {
            return;
        };
        let delta = cur.since(&opencode::Usage::from_json(&prev["cum"], None));
        if delta.is_zero() && delta.cost == 0.0 {
            return;
        }
        let cost = delta.cost_usd();
        let detail = json!({
            "session": session, "cum": cur.to_json(), "delta": delta.to_json(), "model": cur.model,
            "cost_source": cost.map(|(_, est)| if est { "estimate" } else { "opencode" }),
        })
        .to_string();
        // cached input counts as input; reasoning counts as output
        db::record_usage(
            &self.conn,
            &t.id,
            &t.context_id,
            &t.to_agent,
            delta.input + delta.cache_read + delta.cache_write,
            delta.output + delta.reasoning,
            cost.map(|(c, _)| c),
            cur.model.as_deref(),
            &detail,
        );
    }
}

pub(super) fn status_message_id(t: &TaskRow) -> String {
    serde_json::from_str::<Value>(t.status_message.as_deref().unwrap_or("{}"))
        .ok()
        .and_then(|m| {
            m["messageId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
        })
        .unwrap_or_else(|| t.updated_at.clone())
}

pub(super) fn status_text(t: &TaskRow) -> String {
    serde_json::from_str::<Value>(t.status_message.as_deref().unwrap_or("{}"))
        .ok()
        .and_then(|m| m["parts"].as_array().cloned())
        .map(|ps| {
            ps.iter()
                .map(|p| p["text"].as_str().unwrap_or(""))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

pub(super) fn nudge_text(kind: &str, t: &TaskRow, style: &backend::Style) -> String {
    let p = style.tool_prefix;
    if kind == "assignee" {
        let proj = t
            .directory
            .as_deref()
            .map(|d| format!(" (project {d})"))
            .unwrap_or_default();
        let dir = t
            .directory
            .as_deref()
            .map(|d| format!(", directory:\"{d}\""))
            .unwrap_or_default();
        return format!(
            "A2A: you are agent \"{to}\". Task {id} is waiting for you{proj}. Call {p}inbox {{agent:\"{to}\"{dir}}}, claim the task with {p}update_task state \"working\", do the work, then finish with {p}update_task state completed | input-required | failed and put the deliverable in an artifact. Your requester is \"{from}\": report ONLY with {p}update_task on this task, never by creating a new task. The only orchestrator is \"orchestrator\" (never \"gentle-orchestrator\"); do not send it work. Your lease is renewed while this turn runs: do not call {p}heartbeat_task.{tail}{note}",
            tail = crate::dispatcher::report::assignee_tail(),
            from = t.from_agent,
            to = t.to_agent,
            id = t.id,
            note = style.assignee_note
        );
    }
    if matches!(t.state.as_str(), "input-required" | "auth-required") {
        return format!(
            "A2A: task {id} that you sent to \"{to}\" is now {state}. Call {p}get_task {{id:\"{id}\"}} and pop the whole question up for the user now, with your interactive question tool (every option, the default, free text allowed), or in the chat when you have none. Send their reply, in their own words, with {p}send_message {{taskId}}; they never need a task id, an option number or a command.",
            id = t.id,
            to = t.to_agent,
            state = t.state
        );
    }
    format!(
        "A2A: task {id} that you sent to \"{to}\" is now {state}. Call {p}get_task {{id:\"{id}\"}}, judge the result, then continue your plan, answer the question with {p}send_message {{taskId}}, or ask the user if it needs their decision.{tail}",
        tail = crate::dispatcher::report::requester_tail(),
        id = t.id,
        to = t.to_agent,
        state = t.state
    )
}

/// What the requester's own estimate changes for the assignee. A task called trivial or small is itself the approved
/// task, so a worker whose rules ask for plan, design and tasks documents does not stop to ask for them.
pub(super) fn size_note(size: Option<&str>) -> &'static str {
    match size {
        Some("trivial") => {
            " SIZE trivial: this message is the approved task. Change it directly: no plan.md, design.md or tasks.md, no new test unless one already covers it, run only the check that proves it. Ask nothing: take the obvious default and name it as ASSUMED. Report in 3 lines."
        }
        Some("small") => {
            " SIZE small: this message is the approved task: no plan.md, design.md or tasks.md. One focused test and targeted checks only; ask only if nothing safe can be assumed."
        }
        _ => "",
    }
}

pub(super) const NUDGE_LEASE_MS: i64 = 60_000;

/// The instant `ms` from now (negative = before), as the hub writes timestamps. Never panics: the offset is clamped to
/// about 100 years either way, and an instant that still does not fit is "now".
pub(super) fn iso_after_ms(ms: i64) -> String {
    const LIMIT_MS: i64 = 100 * 365 * 86_400_000;
    let now = chrono::Utc::now();
    let offset =
        chrono::Duration::try_milliseconds(ms.clamp(-LIMIT_MS, LIMIT_MS)).unwrap_or_default();
    now.checked_add_signed(offset)
        .unwrap_or(now)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
