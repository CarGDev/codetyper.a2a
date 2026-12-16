//! `oc statusline --hook permission`: Claude Code's `PermissionRequest` hook. When a Claude Code session that works
//! on a task is about to ask for permission, the request is recorded in the hub as a question of that task (kind
//! `permission`, to be decided by a person), so it reaches the task's requester instead of waiting in a terminal
//! nobody looks at or being denied unseen in a headless turn.
//!
//! The hook decides nothing. It prints no decision, so Claude Code does what it would have done anyway: an
//! interactive session shows its prompt, a headless turn denies the call. Nothing is ever approved from here.
use crate::domain::{Caller, commands};
use crate::hub::db::{self, TaskRow};
use crate::store::questions::broker::Question;
use crate::store::{self, executions};
use rusqlite::Connection;
use serde_json::Value;
use std::path::Path;

/// The longest rendering of a tool's input kept in the question, in characters.
const INPUT_MAX_CHARS: usize = 400;

/// The task a Claude Code session is working on: the open task whose execution was handed to that session, or
/// whose own headless conversation it is.
fn task_of_session(conn: &Connection, session: &str) -> Option<TaskRow> {
    let direct = executions::tasks_of_session(conn, session).ok()?;
    if let Some(row) = direct
        .first()
        .and_then(|id| db::task_by_id(conn, id).ok().flatten())
    {
        return Some(row);
    }
    db::tasks(
        conn,
        "WHERE state IN ('submitted','working') ORDER BY updated_at DESC LIMIT 200",
        &[],
    )
    .ok()?
    .into_iter()
    .find(|t| {
        crate::dispatcher::claude_conversation_ids(&t.to_agent, &t.id)
            .iter()
            .any(|id| id == session)
    })
}

/// Record the permission request in `stdin` (the hook's JSON). Returns the question's id, or `None` when the
/// session is not working on a task (the orchestrator's own session, a session the hub does not know).
pub fn handle(stdin: &str, db_path: &Path) -> Option<i64> {
    let input: Value = serde_json::from_str(stdin).ok()?;
    let session = input["session_id"].as_str().filter(|s| !s.is_empty())?;
    let tool = input["tool_name"].as_str().filter(|t| !t.is_empty())?;
    let conn = db::open(db_path).ok()?;
    let row = task_of_session(&conn, session)?;
    let shown = crate::launcher::sanitize::line(&input["tool_input"].to_string(), INPUT_MAX_CHARS);
    let question = Question {
        question: format!(
            "{} asks for permission to use the tool {tool}.",
            row.to_agent
        ),
        context: Some(format!("Requested call: {shown}")),
        category: "permission",
        options: Vec::new(),
        recommended: None,
        mechanism: "permission",
        // the same request again (a retry, a second hook run) is the same question
        native_id: Some(format!("{session}:{tool}:{shown}")),
    };
    let command = commands::RegisterQuestion {
        caller: Caller {
            agent: &row.to_agent,
            session: None,
            directory: None,
        },
        task: Some(&row.id),
        execution: None,
        question: &question,
        expires_in_secs: None,
    };
    let registered = store::transaction(&conn, || {
        commands::register_question(&conn, &command, &|_| Ok(()))
    });
    registered.ok()?["questionId"].as_i64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db_with_task(name: &str) -> (std::path::PathBuf, Connection) {
        let dir = std::env::temp_dir().join(format!("a2a-permhook-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("hub.db");
        let conn = db::open(&path).unwrap();
        conn.execute_batch(
            "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('orchestrator','{}','t','t'), ('build','{}','t','t');
             INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');
             INSERT INTO tasks (id, context_id, from_agent, to_agent, state, created_at, updated_at) VALUES ('task-1','c','orchestrator','build','working','t','t');",
        )
        .unwrap();
        (path, conn)
    }

    fn request(session: &str) -> String {
        serde_json::json!({ "session_id": session, "hook_event_name": "PermissionRequest", "tool_name": "Bash",
            "tool_input": { "command": "curl -H 'Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz0123456789' https://x" } })
        .to_string()
    }

    #[test]
    fn a_permission_request_of_a_working_session_becomes_one_question_for_a_person() {
        let (path, conn) = db_with_task("known");
        executions::bind_session(&conn, "task-1", "ses-claude", Some("claude")).unwrap();
        let id = handle(&request("ses-claude"), &path).expect("recorded");
        assert_eq!(
            handle(&request("ses-claude"), &path),
            Some(id),
            "the same request again is the same question"
        );
        let (mechanism, authority, context, state): (String, String, String, String) = conn
            .query_row("SELECT q.mechanism, q.authority, q.context, t.state FROM task_questions q JOIN tasks t ON t.id = q.task_id", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!(
            (mechanism.as_str(), authority.as_str(), state.as_str()),
            ("permission", "human", "input-required")
        );
        assert!(
            context.contains("curl") && !context.contains("ghp_abc"),
            "the call is shown, a credential in it is not: {context}"
        );
    }

    #[test]
    fn a_headless_task_conversation_is_found_and_an_unknown_session_records_nothing() {
        let (path, conn) = db_with_task("headless");
        let conversation = crate::dispatcher::claude_conversation_ids("build", "task-1").remove(0);
        assert!(
            handle(&request(&conversation), &path).is_some(),
            "the task's own headless conversation"
        );
        let (other, conn2) = db_with_task("unknown");
        assert_eq!(
            handle(&request("the-orchestrators-own-session"), &other),
            None
        );
        assert_eq!(handle("not json", &other), None);
        let questions: i64 = conn2
            .query_row("SELECT COUNT(*) FROM task_questions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(questions, 0);
        drop(conn);
    }
}
