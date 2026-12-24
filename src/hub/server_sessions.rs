//! Agent registration, listing and session lookups.
use super::*;
use sha2::{Digest, Sha256};

impl Hub {
    /// Explicit caller sessions are authoritative. NULL is the legacy OpenCode backend.
    pub(super) fn explicit_backend(
        &self,
        agent: &str,
        session: &str,
        directory: Option<&str>,
    ) -> Result<ExplicitBackend, String> {
        // Session ids are only unique within an agent/project; without a caller directory any row
        // could belong to another project, so never guess.
        let Some(directory) = directory else {
            return Ok(ExplicitBackend::Missing);
        };
        let rows = db::sessions(
            &self.conn,
            "WHERE session_id = ? AND agent = ? AND status = 'live' ORDER BY created_at DESC",
            &[session, agent],
        )?;
        let Some(row) = rows
            .into_iter()
            .find(|row| directory == row.directory || same_project(directory, &row.directory))
        else {
            return Ok(ExplicitBackend::Missing);
        };
        Ok(match row.backend.as_deref() {
            None => ExplicitBackend::Valid(BackendKind::Opencode),
            Some(name) => BackendKind::from_name(name)
                .map_or(ExplicitBackend::Invalid, ExplicitBackend::Valid),
        })
    }

    /// A row for the orchestrator session exists in the same project but is no longer live.
    fn session_retired(&self, session: &str, project: &str) -> bool {
        db::sessions(
            &self.conn,
            "WHERE session_id = ? AND agent = ? AND status != 'live'",
            &[session, auth::PRIMARY_AGENT],
        )
        .map(|rows| rows.iter().any(|r| same_project(project, &r.directory)))
        .unwrap_or(true)
    }

    /// A live row for the orchestrator session in the same project as the credential claims.
    pub(super) fn session_live(&self, session: &str, project: &str) -> bool {
        db::sessions(
            &self.conn,
            "WHERE session_id = ? AND agent = ? AND status = 'live'",
            &[session, auth::PRIMARY_AGENT],
        )
        .map(|rows| rows.iter().any(|r| same_project(project, &r.directory)))
        .unwrap_or(false)
    }

    /// Proof of life: a call authenticated with a known session id revives that session's own row in
    /// `sessions` to `status = 'live'` (and bumps `last_seen_at`) if it had gone `stale`/`ended` - e.g.
    /// after `oc` last stopped and ended every session hub-wide while a long-lived orchestrator (or any
    /// agent) kept running and calling the hub regardless. Without this, a pending result can wait for
    /// a requester session the hub wrongly believes is dead until the reopen flow's own, separate retry
    /// gives up. Scoped to the caller's own session id: a call can never mark a DIFFERENT session live,
    /// so this adds no new way to impersonate another session's liveness.
    pub(super) fn touch_session(&self, identity: &CallerIdentity) {
        let Some(session) = identity.session() else {
            return;
        };
        let _ = self.conn.execute(
            "UPDATE sessions SET status='live', last_seen_at=? WHERE session_id=? AND status != 'live'",
            params![now(), session],
        );
    }

    pub(super) fn register_agent(
        &self,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Result<Value, String> {
        let name = need(a, "name")?;
        let directory = s(a, "directory");
        let detected = foreign_runtime_id(s(a, "sessionId"), identity.is_claude())
            .then(|| directory.and_then(|dir| crate::opencode::detect(dir, name)))
            .flatten();
        let session = match foreign_runtime_id(s(a, "sessionId"), identity.is_claude()) {
            true => detected.as_deref(),
            false => registered_session(a, identity),
        };
        gate.may_register(name, session, directory, unix_now(), &|session, project| {
            self.session_retired(session, project)
        })?;
        let foreign_owner = session
            .filter(|_| name == auth::PRIMARY_AGENT)
            .and_then(|sid| self.other_owner(sid, name, directory));
        let registration =
            session_registration(session, directory).filter(|_| foreign_owner.is_none());
        let card = self.tx(|| {
            let card = json!({
                "name": name,
                "description": a.get("description").and_then(Value::as_str).unwrap_or(""),
                "skills": crate::hub::agent_skills::from_json(a.get("skills")),
                "tags": a.get("tags").cloned().unwrap_or(json!([])),
                "source": "registered",
            });
            let ts = now();
            Self::db_err(self.conn.execute(
                "INSERT INTO agents (name, card, status, created_at, updated_at) VALUES (?, ?, 'active', ?, ?) ON CONFLICT(name) DO UPDATE SET card = excluded.card, status = 'active', updated_at = excluded.updated_at",
                params![name, card.to_string(), ts, ts],
            ))?;
            let skills: Vec<String> = card["skills"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            // a registered card is a configuration too: its skills belong to a version of the agent
            if !skills.is_empty() {
                let card_checksum: String = Sha256::digest(card.to_string().as_bytes())
                    .iter()
                    .take(16)
                    .map(|b| format!("{b:02x}"))
                    .collect();
                crate::store::agents::record(
                    &self.conn,
                    name,
                    &crate::store::agents::Configuration {
                        description: card["description"].as_str().unwrap_or(""),
                        system_prompt: None,
                        model: None,
                        source_path: None,
                        checksum: &card_checksum,
                        skills: &skills,
                    },
                )?;
            }
            if let Some((sid, dir)) = registration {
                self.record_session(name, sid, dir, &ts)?;
            }
            if let Some(Value::Array(tools)) = a.get("availableTools") {
                // a session's own statement of what it can call; without a session it cannot be dated to one
                let tools: Vec<String> = tools.iter().filter_map(|t| t.as_str().map(String::from)).collect();
                let backend = identity.is_claude().then_some("claude");
                crate::hub::capabilities::store_report(&self.conn, name, session.unwrap_or("unknown-session"), backend, &tools)?;
            }
            Ok(card)
        })?;
        Ok(match (registration, foreign_owner) {
            (Some(_), _) => card,
            (None, Some(owner)) => with_note(card, &foreign_session_note(&owner)),
            (None, None) => with_note(card, NO_SESSION_NOTE),
        })
    }

    /// The agent the hub knows `session` as, when that is not `name`. A session the dispatcher opened for a worker
    /// stays that worker's, whatever agent the tab was switched to later: registering it as the orchestrator would
    /// make a second orchestrator session, and results would be held as ambiguous or delivered to the wrong tab.
    /// Only rows of the caller's own project count: a session id is unique within a project, and a row planted in
    /// another project must never block a registration here.
    fn other_owner(&self, session: &str, name: &str, directory: Option<&str>) -> Option<String> {
        let dir = directory?;
        db::sessions(
            &self.conn,
            "WHERE session_id = ? AND agent != ? ORDER BY created_at",
            &[session, name],
        )
        .ok()?
        .into_iter()
        .find(|row| row.directory == dir || same_project(dir, &row.directory))
        .map(|row| row.agent)
    }

    /// Makes `sid` the live session of `name` in `dir`. A registration comes from an opencode session
    /// (backend NULL); the dispatcher's headless Claude sessions (`backend = 'claude'`) are its own and
    /// are never retired here.
    fn record_session(&self, name: &str, sid: &str, dir: &str, ts: &str) -> Result<(), String> {
        Self::db_err(self.conn.execute(
            "UPDATE sessions SET status='stale' WHERE agent=? AND directory=? AND session_id != ? AND backend IS NULL",
            params![name, dir, sid],
        ))?;
        Self::db_err(self.conn.execute(
            "INSERT INTO sessions (agent, directory, session_id, created_at, last_seen_at) VALUES (?,?,?,?,?) ON CONFLICT(agent, directory, session_id) DO UPDATE SET status='live', last_seen_at = excluded.last_seen_at",
            params![name, dir, sid, ts, ts],
        ))?;
        Ok(())
    }

    /// Agent names with a live session in `dir`'s project. Scoped to a given directory and never
    /// returned without one, so a caller that does not say which project it means learns nothing
    /// about sessions in any other project (or another user's).
    fn live_agent_names(&self, dir: &str) -> Vec<String> {
        db::sessions(&self.conn, "WHERE status = 'live'", &[])
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.directory == dir || same_project(dir, &r.directory))
            .map(|r| r.agent)
            .collect()
    }

    pub(super) fn list_agents(&self, a: &Args, identity: &CallerIdentity) -> Result<Value, String> {
        let mut st = Self::db_err(self.conn.prepare(
            "SELECT card FROM agents WHERE card != '{}' AND status = 'active' ORDER BY name",
        ))?;
        let mut cards: Vec<Value> = Self::db_err(st.query_map([], |r| r.get::<_, String>(0)))?
            .flatten()
            .map(|c| parse(&c))
            .collect();
        // Every agent the user has in opencode (not just the installed templates). Hidden ones
        // (compaction, title, internal reviewers) are left out unless asked for by name or flag.
        let query = s(a, "query");
        let want_hidden = truthy_bool(a, "includeHidden");
        // A Claude caller never reaches for opencode: its agents are the stored cards.
        let known = (!identity.is_claude())
            .then(|| crate::opencode::agents(s(a, "directory")).ok())
            .flatten();
        if let Some(known) = known {
            let agent_dir = crate::paths::agent_dir();
            for ag in known {
                let named = query.is_some_and(|q| q.eq_ignore_ascii_case(&ag.id));
                if ag.hidden && !want_hidden && !named {
                    cards.retain(|c| c["name"] != json!(ag.id));
                    continue;
                }
                // our agent file is the source of an agent's skills; opencode's report only fills in for others
                let mut skills = crate::hub::agent_skills::of_agent_file(&agent_dir, &ag.id);
                if skills.is_empty() {
                    skills = ag.skills;
                }
                let card = json!({
                    "name": ag.id, "description": ag.description, "mode": ag.mode,
                    "skills": skills, "source": "opencode", "hidden": ag.hidden,
                });
                match cards.iter_mut().find(|c| c["name"] == json!(ag.id)) {
                    Some(existing) => *existing = card,
                    None => cards.push(card),
                }
            }
            cards.sort_by(|x, y| x["name"].as_str().cmp(&y["name"].as_str()));
        }
        // never offer the separate harness orchestrator as someone to send work to
        cards.retain(|c| c["name"] != json!(auth::FORBIDDEN_TARGET));
        if let Some(dir) = s(a, "directory") {
            let live = self.live_agent_names(dir);
            for card in cards.iter_mut() {
                if let Some(name) = card["name"].as_str() {
                    card["live"] = json!(live.iter().any(|n| n == name));
                }
            }
        }
        if let Some(q) = query {
            let q = q.to_lowercase();
            cards.retain(|c| c.to_string().to_lowercase().contains(&q));
        }
        let required = crate::hub::capabilities::requested(a.get("requiredCapabilities"))?;
        if !required.is_empty() {
            use crate::hub::capabilities as caps;
            for card in cards.iter_mut() {
                let statuses = caps::evaluate(
                    &self.conn,
                    card["name"].as_str().unwrap_or_default(),
                    &required,
                )?;
                card["capabilityCheck"] = caps::to_json(&statuses);
                card["compatible"] = json!(match (
                    caps::blocking(&statuses).is_empty(),
                    caps::qualifies(&statuses, false)
                ) {
                    (false, _) => "no",
                    (true, true) => "yes",
                    (true, false) => "unknown",
                });
            }
            if truthy_bool(a, "compatibleOnly") {
                cards.retain(|c| c["compatible"] == "yes");
            }
        }
        Ok(json!({ "agents": cards }))
    }
}

/// Every `agent/*.md` becomes an AgentCard (description + mode from the frontmatter).
pub(super) fn seed_agent_cards(conn: &Connection, dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let fence = Regex::new(r"(?m)^---\s*$").unwrap();
    let desc_re = Regex::new(r"(?m)^description:\s*(.*)$").unwrap();
    let mode_re = Regex::new(r"(?m)^mode:\s*(.*)$").unwrap();
    let model_re = Regex::new(r"(?m)^model:\s*(.*)$").unwrap();
    let quotes = Regex::new(r#"^['"]|['"]$"#).unwrap();
    let mut names: Vec<(String, std::path::PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            Some((n.strip_suffix(".md")?.to_string(), e.path()))
        })
        .collect();
    names.sort();
    for (name, path) in names {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let head = fence.split(&text).nth(1).unwrap_or("");
        let cap = |re: &Regex| {
            re.captures(head)
                .map(|c| c[1].to_string())
                .unwrap_or_default()
        };
        let description = quotes.replace_all(&cap(&desc_re), "").into_owned();
        let skills = crate::hub::agent_skills::from_frontmatter(head);
        let card = json!({
            "name": name, "description": description, "mode": cap(&mode_re).trim(),
            "skills": skills, "source": "agent-file",
        });
        let _ = conn.execute(
            "INSERT OR IGNORE INTO agents (name, card, status, created_at, updated_at) VALUES (?, ?, 'active', ?, ?)",
            params![name, card.to_string(), now(), now()],
        );
        let _ = crate::store::agents::set_file_card_skills(conn, &name, &skills);
        // which version of the agent's file an execution ran under, and what that file allows or forbids
        let checksum: String = Sha256::digest(text.as_bytes())
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        let _ = conn.execute(
            "UPDATE agents SET card = json_set(card, '$.checksum', ?) WHERE name = ? AND COALESCE(json_extract(card, '$.checksum'), '') != ?",
            params![checksum, name, checksum],
        );
        let _ = crate::hub::capabilities::store_declared(
            conn,
            &name,
            &crate::hub::capabilities::declared_in(head),
        );
        let body = fence.splitn(&text, 3).nth(2).unwrap_or("");
        let model = model_re.captures(head).map(|c| c[1].trim().to_string());
        let _ = crate::store::agents::record(
            conn,
            &name,
            &crate::store::agents::Configuration {
                description: &description,
                system_prompt: Some(body.trim()),
                model: model.as_deref(),
                source_path: path.to_str(),
                checksum: &checksum,
                skills: &skills,
            },
        );
    }
}

/// Returned (never stored) when a registration wrote no session row, so the caller can tell that its
/// card is listed but it is not reachable as a live session.
pub(super) const NO_SESSION_NOTE: &str =
    "no session row was recorded: pass sessionId and directory to register a live session";

/// The session a registration records: the `sessionId` argument when given, else the transport's own
/// authenticated session. Without either, the registration still succeeds as a card-only one.
fn registered_session<'a>(a: &'a Args, identity: &'a CallerIdentity) -> Option<&'a str> {
    s(a, "sessionId").or_else(|| identity.session())
}

/// Is `session` the id of another runtime's conversation? A model that runs through opencode's Claude harness knows
/// its Claude conversation id (a UUID), not the opencode session it lives in (`ses_...`). Recorded as an opencode
/// session that id can never be prompted, and it retires the real one, so results find nobody. The caller then looks
/// the opencode session up instead.
pub(super) fn foreign_runtime_id(session: Option<&str>, is_claude: bool) -> bool {
    let looks_like_uuid = |id: &str| {
        id.len() == 36
            && id.chars().enumerate().all(|(at, c)| match at {
                8 | 13 | 18 | 23 => c == '-',
                _ => c.is_ascii_hexdigit(),
            })
    };
    !is_claude && session.is_some_and(looks_like_uuid)
}

/// The `(session, directory)` pair to write to `sessions`. A session row needs both: a session id is
/// only unique within a project, so without a directory nothing is written.
fn session_registration<'a>(
    session: Option<&'a str>,
    directory: Option<&'a str>,
) -> Option<(&'a str, &'a str)> {
    session.zip(directory)
}

fn with_note(mut card: Value, note: &str) -> Value {
    card["note"] = json!(note);
    card
}

/// Returned (never stored) when the orchestrator registers from a session that is another agent's.
fn foreign_session_note(owner: &str) -> String {
    format!(
        "this session belongs to agent \"{owner}\" and is not registered as the orchestrator: results go to the orchestrator session the work was sent from. Do not coordinate from this tab."
    )
}
