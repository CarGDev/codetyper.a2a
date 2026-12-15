//! a2a-hub: a local A2A-style hub exposed as an MCP (stdio) server.
//!
//! OpenCode agents are sessions, not network servers, so instead of one A2A HTTP endpoint per
//! agent every agent talks to this shared hub through tools. Semantics follow the A2A spec:
//! AgentCard registry, Task lifecycle, Messages made of Parts, Artifacts, contextId grouping,
//! send/get/list/cancel. Delivery is pull-based (agents poll inbox); no push exists between
//! sessions. State lives in the shared SQLite file (WAL), see `hub::db`.
use super::auth::{self, Gate};
use super::db::{self, STATES, TERMINAL, TaskRow, now};
use super::project::same_project;
use super::questions;
use super::server_deps;
use crate::dispatcher::resolver::{
    self, BackendKind, CallerIdentity, Resolution, ResolutionSource, ResolveInput,
};
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};
use std::path::Path;
use uuid::Uuid;

type Args = Map<String, Value>;

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn backend_var(agent: &str) -> String {
    agent
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn configured_backends(agent: &str) -> (Option<String>, Option<String>) {
    if let Some(only) = crate::dispatcher::backend::only() {
        return (Some(only.to_string()), None);
    }
    let per = std::env::var(format!("DISPATCH_BACKEND_{}", backend_var(agent))).ok();
    let global = std::env::var("DISPATCH_BACKEND").ok();
    (per, global)
}

fn stored_context_backend(metadata: Option<&str>) -> Option<Option<&'static str>> {
    let value = metadata.and_then(|m| serde_json::from_str::<Value>(m).ok())?;
    let backend = value.get("routing")?.get("backend")?.as_str()?;
    match backend {
        "opencode" => Some(None),
        "claude" => Some(Some("claude")),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum ExplicitBackend {
    Missing,
    Valid(BackendKind),
    Invalid,
}

fn explicit_resolution(backend: ExplicitBackend, session: &str) -> Resolution {
    match backend {
        ExplicitBackend::Valid(backend) => Resolution {
            backend,
            source: ResolutionSource::Stored,
            caller_session: Some(session.to_owned()),
            diagnostic: "explicit session backend".into(),
        },
        ExplicitBackend::Missing => Resolution {
            backend: BackendKind::Opencode,
            source: ResolutionSource::SafeDefault,
            caller_session: Some(session.to_owned()),
            diagnostic: "explicit session unregistered; safe default".into(),
        },
        ExplicitBackend::Invalid => Resolution {
            backend: BackendKind::Opencode,
            source: ResolutionSource::SafeDefault,
            caller_session: Some(session.to_owned()),
            diagnostic: "explicit session backend invalid; safe default".into(),
        },
    }
}

fn uuid() -> String {
    Uuid::new_v4().to_string()
}

/// A non-empty string argument (JS: truthy string).
fn s<'a>(a: &'a Args, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|v| !v.is_empty())
}

fn need<'a>(a: &'a Args, k: &str) -> Result<&'a str, String> {
    s(a, k).ok_or_else(|| format!("'{k}' is required"))
}

/// JS `Number(v)`: numbers and numeric strings.
fn num(a: &Args, k: &str) -> Option<f64> {
    match a.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(t) => t.trim().parse().ok(),
        _ => None,
    }
}

fn limit(a: &Args) -> i64 {
    let n = num(a, "limit")
        .filter(|n| *n != 0.0 && !n.is_nan())
        .unwrap_or(20.0);
    n.clamp(1.0, 100.0) as i64
}

fn truthy_bool(a: &Args, k: &str) -> bool {
    a.get(k).is_some_and(|v| match v {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::String(t) => !t.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    })
}

fn to_parts(a: &Args) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(Value::Array(p)) = a.get("parts") {
        out.extend(p.iter().cloned());
    }
    if let Some(t) = a
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        out.push(json!({ "text": t }));
    }
    if let Some(d) = a.get("data").filter(|d| !d.is_null()) {
        out.push(json!({ "data": d }));
    }
    out
}

fn mk_message(role: &str, from: &str, parts: Vec<Value>, extra: Vec<(&str, Value)>) -> Value {
    let mut m = json!({
        "messageId": uuid(), "role": role, "from": from, "parts": parts, "timestamp": now(),
    });
    for (k, v) in extra {
        if !v.is_null() {
            m[k] = v;
        }
    }
    m
}

fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

fn row_to_task(r: &TaskRow, history_length: usize) -> Value {
    let history = parse(&r.history);
    let all = history.as_array().cloned().unwrap_or_default();
    let tail: Vec<Value> = if history_length == 0 {
        vec![]
    } else {
        all[all.len().saturating_sub(history_length)..].to_vec()
    };
    json!({
        "id": r.id,
        "contextId": r.context_id,
        "directory": r.directory,
        "fromSession": r.from_session,
        "from": r.from_agent,
        "to": r.to_agent,
        "status": {
            "state": r.state,
            "timestamp": r.updated_at,
            "message": r.status_message.as_deref().map(parse),
        },
        "history": tail,
        "historyTotal": all.len(),
        "artifacts": parse(&r.artifacts),
        "createdAt": r.created_at,
        "leaseExpiresAt": r.lease_expires_at,
    })
}

/// Same project (git root), not just the same folder. Rows without a folder match everyone.
fn in_project(dir: Option<&str>, folders: &[Option<&str>]) -> bool {
    match dir {
        None => true,
        Some(d) => {
            folders.iter().all(|f| f.is_none())
                || folders.iter().flatten().any(|f| same_project(d, f))
        }
    }
}

pub struct Hub {
    conn: Connection,
}

impl Hub {
    pub fn open(db_path: &Path, agent_dir: &Path) -> Result<Self, String> {
        let conn = db::open(db_path)?;
        seed_agent_cards(&conn, agent_dir);
        Ok(Hub { conn })
    }

    fn tx<T>(&self, f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        match f() {
            Ok(v) => {
                self.conn
                    .execute_batch("COMMIT")
                    .map_err(|e| e.to_string())?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    fn row(&self, id: &str) -> Result<TaskRow, String> {
        db::task_by_id(&self.conn, id)?.ok_or_else(|| format!("task not found: {id}"))
    }

    fn db_err<T>(r: rusqlite::Result<T>) -> Result<T, String> {
        r.map_err(|e| e.to_string())
    }

    /// Dispatch a tool call; `None` means the tool does not exist. This entry point is
    /// `Gate::Open` by design: it is for in-process callers (the launcher panel, the e2e harness,
    /// tests) that hold no connection credential; MCP connections go through `call_with_identity`.
    pub fn call(&self, name: &str, a: &Args) -> Option<Result<Value, String>> {
        self.call_with_identity(name, a, &CallerIdentity::Unknown, &Gate::Open)
    }

    /// Internal transport boundary: identity is supplied from MCP metadata, never tool arguments.
    fn call_with_identity(
        &self,
        name: &str,
        a: &Args,
        identity: &CallerIdentity,
        gate: &Gate,
    ) -> Option<Result<Value, String>> {
        self.touch_session(identity);
        Some(match name {
            "register_agent" => self.register_agent(a, identity, gate),
            "list_agents" => self.list_agents(a, identity),
            "send_message" => self.send_message(a, identity, gate),
            "inbox" => self.inbox(a),
            "get_task" => self.get_task(a),
            "list_tasks" => self.list_tasks(a),
            "update_task" => self.update_task(a, gate),
            "claim_task" => self.claim_task(a, gate),
            "heartbeat_task" => self.heartbeat_task(a, gate),
            "cancel_task" => self.cancel_task(a, gate),
            _ => return None,
        })
    }
}

fn reply(out: &mut impl Write, id: &Value, result: Value) {
    let _ = writeln!(
        out,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    );
    let _ = out.flush();
}

fn fail(out: &mut impl Write, id: &Value, code: i64, message: &str) {
    let _ = writeln!(
        out,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
    );
    let _ = out.flush();
}

fn handle(
    hub: &Hub,
    msg: &Value,
    out: &mut impl Write,
    transport_identity: &CallerIdentity,
    gate: &Gate,
) {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let is_notification = id.is_null();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    match msg.get("method").and_then(Value::as_str).unwrap_or("") {
        "initialize" => reply(
            out,
            &id,
            json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "a2a-hub", "version": "1.0.0" },
            }),
        ),
        "ping" => reply(out, &id, json!({})),
        "tools/list" => reply(out, &id, json!({ "tools": tools() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let identity = transport_identity.merge_mcp_meta(params.get("_meta"));
            match hub.call_with_identity(name, &args, &identity, gate) {
                None => reply(
                    out,
                    &id,
                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("unknown tool: {name}") }] }),
                ),
                Some(Ok(v)) => reply(
                    out,
                    &id,
                    json!({
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }],
                        "structuredContent": v,
                    }),
                ),
                Some(Err(e)) => reply(
                    out,
                    &id,
                    json!({ "isError": true, "content": [{ "type": "text", "text": e }] }),
                ),
            }
        }
        other => {
            if !is_notification {
                fail(out, &id, -32601, &format!("method not found: {other}"));
            }
        }
    }
}

/// Serve MCP JSON-RPC over stdio until stdin closes.
pub fn run() -> i32 {
    let hub = match Hub::open(&crate::paths::db_path(), &crate::paths::agent_dir()) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("a2a-hub: {e}");
            return 1;
        }
    };
    // Loading this MCP server is what opencode does on startup, so use it to bring up the
    // dispatcher too. stdout is the MCP channel: report problems on stderr only.
    if std::env::var("A2A_NO_DISPATCHER").as_deref() != Ok("1") {
        if let Err(err) = crate::dispatcher::dispatcher::ensure_running() {
            eprintln!("a2a-hub: could not start the dispatcher: {err}");
        }
        if let Err(err) = crate::dispatcher::dispatcher::ensure_status_window() {
            eprintln!("a2a-hub: could not open the tmux status window: {err}");
        }
        // Keep it alive for as long as opencode keeps this hub: if the dispatcher dies, start it
        // again. Single-instance via its pidfile, so several hubs do not pile up dispatchers.
        let every = std::time::Duration::from_secs(crate::paths::env_u64("A2A_SUPERVISE_SECS", 15));
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(every);
                match crate::dispatcher::dispatcher::ensure_running_supervised() {
                    Ok(Some(pid)) => {
                        eprintln!("a2a-hub: dispatcher was not running; restarted (pid {pid})")
                    }
                    Ok(None) => {}
                    Err(err) => eprintln!("a2a-hub: could not restart the dispatcher: {err}"),
                }
            }
        });
    }
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let transport_identity = CallerIdentity::from_runtime_env();
    let credential_file = std::env::var_os("A2A_CREDENTIAL_FILE").map(std::path::PathBuf::from);
    let gate = Gate::load(
        &crate::paths::runtime_home(),
        credential_file.as_deref(),
        unix_now(),
    );
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&hub, &msg, &mut out, &transport_identity, &gate),
            Err(_) => fail(&mut out, &Value::Null, -32700, "parse error"),
        }
    }
    0
}

#[cfg(test)]
mod routing_tests {
    use super::*;

    #[test]
    fn registered_explicit_backend_is_authoritative() {
        let resolution = explicit_resolution(
            ExplicitBackend::Valid(BackendKind::Claude),
            "opaque-session",
        );
        assert_eq!(resolution.backend, BackendKind::Claude);
        assert_eq!(resolution.caller_session.as_deref(), Some("opaque-session"));
        assert!(!resolution.diagnostic.contains("opaque-session"));
    }

    #[test]
    fn unregistered_explicit_session_uses_safe_opencode() {
        let resolution = explicit_resolution(ExplicitBackend::Missing, "unknown-session");
        assert_eq!(resolution.backend, BackendKind::Opencode);
        assert_eq!(resolution.source, ResolutionSource::SafeDefault);
        assert!(!resolution.diagnostic.contains("unknown-session"));
    }

    #[test]
    fn invalid_explicit_backend_uses_safe_default() {
        let resolution = explicit_resolution(ExplicitBackend::Invalid, "opaque-session");
        assert_eq!(resolution.source, ResolutionSource::SafeDefault);
        assert!(!resolution.diagnostic.contains("opaque-session"));
    }
}

#[cfg(test)]
#[path = "server_bind_tests.rs"]
mod server_bind_tests;
#[path = "server_catalog.rs"]
mod server_catalog;
#[cfg(test)]
#[path = "server_deps_tests.rs"]
mod server_deps_tests;
#[cfg(test)]
#[path = "server_golden_tests.rs"]
mod server_golden_tests;
#[cfg(test)]
#[path = "server_identity_tests.rs"]
mod server_identity_tests;
#[path = "server_lease.rs"]
mod server_lease;
#[cfg(test)]
#[path = "server_lease_tests.rs"]
mod server_lease_tests;
#[cfg(test)]
#[path = "server_list_agents_tests.rs"]
mod server_list_agents_tests;
#[cfg(test)]
#[path = "server_list_tests.rs"]
mod server_list_tests;
#[cfg(test)]
#[path = "server_project_tests.rs"]
mod server_project_tests;
#[cfg(test)]
#[path = "server_questions_tests.rs"]
mod server_questions_tests;
#[cfg(test)]
#[path = "server_register_tests.rs"]
mod server_register_tests;
#[path = "server_reply.rs"]
mod server_reply;
#[cfg(test)]
#[path = "server_reply_tests.rs"]
mod server_reply_tests;
#[cfg(test)]
#[path = "server_revocation_tests.rs"]
mod server_revocation_tests;
#[cfg(test)]
#[path = "server_scope_tests.rs"]
mod server_scope_tests;
#[path = "server_send.rs"]
mod server_send;
#[path = "server_sessions.rs"]
mod server_sessions;
#[path = "server_tasks.rs"]
mod server_tasks;
#[cfg(test)]
#[path = "server_touch_session_tests.rs"]
mod server_touch_session_tests;

#[cfg(test)]
pub(crate) use server_catalog::tool_names;
use server_catalog::{str_prop, tools};
use server_sessions::seed_agent_cards;
