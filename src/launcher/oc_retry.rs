//! `oc retry <task>`: retry a task from the terminal, as its requester, through the hub's `retry_task`.
//!
//! Like `oc cancel`, this is a local command: it opens the hub in-process and is not subject to the trusted-keys check
//! an MCP connection goes through. Anyone who can run it can already write the hub database.
use super::oc::{die, ok};
use crate::hub::db::{self, TaskRow};
use crate::paths;
use rusqlite::Connection;

/// The states `retry_task` reopens (`REOPENABLE` in `hub::recover_ops`): a failed or lease-expired task included.
pub(crate) const RETRYABLE: &str = "WHERE state IN ('failed','rejected','submitted','working','input-required','auth-required') ORDER BY created_at";

const USAGE: &str = "usage: oc retry <task-id|8-char-prefix> [--reason <text>] [--yes]";

/// The retryable tasks whose id starts with `id`.
pub(crate) fn candidates(conn: &Connection, id: &str) -> Result<Vec<TaskRow>, String> {
    Ok(db::tasks(conn, RETRYABLE, &[])?
        .into_iter()
        .filter(|t| t.id.starts_with(id))
        .collect())
}

pub(super) fn run(args: &[String]) -> i32 {
    let (mut id, mut reason, mut yes) = (None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--reason" => {
                reason = it.next().cloned();
                if reason.is_none() {
                    die("--reason requires an argument");
                }
            }
            "--yes" | "-y" => yes = true,
            arg if !arg.starts_with('-') && id.is_none() => id = Some(arg.to_string()),
            _ => die(USAGE),
        }
    }
    let Some(id) = id else {
        die(USAGE);
    };
    let d = ok(db::open(&paths::db_path()));
    let tasks = ok(candidates(&d, &id));
    let t = match tasks.as_slice() {
        [] => die(&format!("no retryable task matches {id}")),
        [one] => one,
        many => die(&format!(
            "{} tasks match {id}; be more specific",
            many.len()
        )),
    };
    println!(
        "{} {:<14} {} → {} ctx={}",
        &t.id[..8.min(t.id.len())],
        t.state,
        t.from_agent,
        t.to_agent,
        t.context_id
    );
    if !yes && std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        use std::io::Write;
        print!("Retry 1 task? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        if !line.trim().eq_ignore_ascii_case("y") {
            println!("nothing retried");
            return 0;
        }
    }
    let hub = ok(crate::hub::server::Hub::open(
        &paths::db_path(),
        &paths::agent_dir(),
    ));
    let mut a = serde_json::Map::new();
    a.insert("id".into(), serde_json::json!(t.id));
    a.insert("agent".into(), serde_json::json!(t.from_agent));
    if let Some(r) = reason {
        a.insert("reason".into(), serde_json::json!(r));
    }
    match hub.call("retry_task", &a) {
        Some(Ok(result)) => {
            match result.get("message").and_then(|v| v.as_str()) {
                Some(msg) => println!("{msg}"),
                None => println!("retried {} (now {})", &t.id[..8.min(t.id.len())], result),
            }
            0
        }
        Some(Err(e)) => die(&e),
        None => die("hub call failed"),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/launcher/oc_retry_tests.rs"]
mod tests;
