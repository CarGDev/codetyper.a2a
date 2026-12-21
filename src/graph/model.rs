//! What the graph shows, read from the hub database and nothing else: agents, their sessions, the tasks between
//! them and the attachments (artifacts) of those tasks. Read-only; every text is cleaned before it can be drawn.
use crate::hub::db::{self, SessionRow, TaskRow};
use crate::hub::project::same_project;
use crate::launcher::sanitize;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::BTreeSet;

/// Longest attachment body kept for the viewer, in characters.
const BODY_MAX_CHARS: usize = 60_000;
/// Longest label of a node, in characters.
const LABEL_MAX_CHARS: usize = 28;
/// Sessions that ended are history, not structure: they are left out.
const HIDDEN_SESSION_STATUS: &str = "ended";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Session,
    Task,
    Attachment,
}

#[derive(Clone, Debug)]
pub struct Node {
    /// Stable across reloads (`agent:build`, `session:<id>`, `task:<id>`, `att:<task>:<n>`), so a layout survives.
    pub id: String,
    pub kind: Kind,
    pub label: String,
    /// A session's status or a task's state; empty for the other kinds.
    pub state: String,
    /// `(name, value)` lines of the detail panel.
    pub facts: Vec<(String, String)>,
    /// The text of an attachment, or the latest message of a task.
    pub body: String,
    /// How deep the node sits in the tree view.
    pub depth: u16,
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    /// In tree order: an agent, its sessions, the tasks it sent, their attachments.
    pub nodes: Vec<Node>,
    pub edges: Vec<(usize, usize)>,
}

/// Which part of the hub is shown.
#[derive(Clone, Debug)]
pub struct Scope {
    /// Only this project (same git root); `None` shows every project.
    pub dir: Option<String>,
    /// The newest tasks shown.
    pub task_limit: usize,
}

impl Graph {
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    pub fn neighbours(&self, index: usize) -> Vec<usize> {
        self.edges
            .iter()
            .filter_map(|&(a, b)| match (a == index, b == index) {
                (true, _) => Some(b),
                (_, true) => Some(a),
                _ => None,
            })
            .collect()
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.nodes.iter().filter(|n| n.kind == kind).count()
    }

    fn link(&mut self, a: &str, b: &str) {
        if let (Some(a), Some(b)) = (self.index_of(a), self.index_of(b))
            && a != b
            && !self.edges.contains(&(a, b))
            && !self.edges.contains(&(b, a))
        {
            self.edges.push((a, b));
        }
    }
}

/// The first 8 characters of an id (never a byte slice: an id is whatever its sender wrote).
fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// A node label: one cleaned line of bounded length, whatever the hub holds.
fn label(text: &str) -> String {
    sanitize::line(text, LABEL_MAX_CHARS)
}

fn in_scope(scope: &Scope, dirs: &[Option<&str>]) -> bool {
    let Some(wanted) = scope.dir.as_deref() else {
        return true;
    };
    dirs.iter()
        .flatten()
        .any(|d| *d == wanted || same_project(wanted, d))
}

fn parts_text(entry: &Value) -> String {
    entry["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| match p["text"].as_str() {
            Some(text) => text.to_string(),
            None => p.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn body(text: &str) -> String {
    sanitize::clean(text).chars().take(BODY_MAX_CHARS).collect()
}

fn fact(name: &str, value: impl AsRef<str>) -> (String, String) {
    (name.to_string(), sanitize::line(value.as_ref(), 200))
}

fn agent_node(name: &str) -> Node {
    Node {
        id: format!("agent:{name}"),
        kind: Kind::Agent,
        label: sanitize::line(name, LABEL_MAX_CHARS),
        state: String::new(),
        facts: Vec::new(),
        body: String::new(),
        depth: 0,
    }
}

fn session_node(row: &SessionRow) -> Node {
    let backend = row.backend.as_deref().unwrap_or("opencode");
    let mut facts = vec![
        fact("agent", &row.agent),
        fact("status", &row.status),
        fact("runtime", backend),
        fact("session", &row.session_id),
        fact("folder", &row.directory),
        fact("since", &row.created_at),
    ];
    if let Some(pane) = row.tmux_target.as_deref() {
        facts.push(fact("tmux pane", pane));
    }
    Node {
        id: format!("session:{}", row.session_id),
        kind: Kind::Session,
        label: label(&format!(
            "{backend} {}",
            short(row.session_id.trim_start_matches("ses_"))
        )),
        state: label(&row.status),
        facts,
        body: String::new(),
        depth: 1,
    }
}

fn task_node(row: &TaskRow, attachments: usize) -> Node {
    let message: Value = row
        .status_message
        .as_deref()
        .and_then(|m| serde_json::from_str(m).ok())
        .unwrap_or(Value::Null);
    let mut facts = vec![
        fact("state", &row.state),
        fact("from", &row.from_agent),
        fact("to", &row.to_agent),
        fact("task", &row.id),
        fact("context", &row.context_id),
        fact("updated", &row.updated_at),
        fact("attachments", attachments.to_string()),
    ];
    if let Some(dir) = row.directory.as_deref() {
        facts.push(fact("folder", dir));
    }
    Node {
        id: format!("task:{}", row.id),
        kind: Kind::Task,
        label: label(&format!("{} {}", short(&row.id), row.state)),
        state: label(&row.state),
        facts,
        body: body(&parts_text(&message)),
        depth: 1,
    }
}

fn attachment_nodes(row: &TaskRow) -> Vec<Node> {
    let artifacts: Value = serde_json::from_str(&row.artifacts).unwrap_or(Value::Null);
    artifacts
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(n, artifact)| {
            let name = artifact["name"].as_str().unwrap_or("result");
            let text = parts_text(artifact);
            Node {
                id: format!("att:{}:{n}", row.id),
                kind: Kind::Attachment,
                label: sanitize::line(name, LABEL_MAX_CHARS),
                state: String::new(),
                facts: vec![
                    fact("attachment", name),
                    fact("of task", &row.id),
                    fact("by", &row.to_agent),
                    fact("size", format!("{} bytes", text.len())),
                    fact("created", artifact["createdAt"].as_str().unwrap_or("-")),
                ],
                body: body(&text),
                depth: 2,
            }
        })
        .collect()
}

/// Read the hub as a graph. Tasks are the newest `scope.task_limit`; ended sessions are left out.
pub fn load(conn: &Connection, scope: &Scope) -> Result<Graph, String> {
    let sessions: Vec<SessionRow> = db::sessions(conn, "ORDER BY created_at DESC", &[])?
        .into_iter()
        .filter(|s| s.status != HIDDEN_SESSION_STATUS)
        .filter(|s| in_scope(scope, &[Some(s.directory.as_str())]))
        .collect();
    let tasks: Vec<TaskRow> = db::tasks(conn, "ORDER BY updated_at DESC LIMIT 2000", &[])?
        .into_iter()
        .filter(|t| {
            in_scope(
                scope,
                &[t.directory.as_deref(), t.from_directory.as_deref()],
            )
        })
        .take(scope.task_limit)
        .collect();
    let mut names: BTreeSet<&str> = sessions.iter().map(|s| s.agent.as_str()).collect();
    for task in &tasks {
        names.insert(&task.from_agent);
        names.insert(&task.to_agent);
    }
    let mut graph = Graph::default();
    for name in &names {
        graph.nodes.push(agent_node(name));
        for row in sessions.iter().filter(|s| s.agent == *name) {
            graph.nodes.push(session_node(row));
        }
        for task in tasks.iter().filter(|t| t.from_agent == *name) {
            let attachments = attachment_nodes(task);
            graph.nodes.push(task_node(task, attachments.len()));
            graph.nodes.extend(attachments);
        }
    }
    for row in &sessions {
        graph.link(
            &format!("agent:{}", row.agent),
            &format!("session:{}", row.session_id),
        );
    }
    for task in &tasks {
        let id = format!("task:{}", task.id);
        // a task hangs off the session it was sent from when that session is shown, else off its requester
        let from_session = task.from_session.as_deref().map(|s| format!("session:{s}"));
        match from_session.filter(|s| graph.index_of(s).is_some()) {
            Some(session) => graph.link(&session, &id),
            None => graph.link(&format!("agent:{}", task.from_agent), &id),
        }
        graph.link(&id, &format!("agent:{}", task.to_agent));
        let count = graph
            .nodes
            .iter()
            .filter(|n| n.id.starts_with(&format!("att:{}:", task.id)))
            .count();
        for n in 0..count {
            graph.link(&id, &format!("att:{}:{n}", task.id));
        }
    }
    for index in 0..graph.nodes.len() {
        if graph.nodes[index].kind != Kind::Agent {
            continue;
        }
        let name = graph.nodes[index]
            .id
            .trim_start_matches("agent:")
            .to_string();
        let live = sessions
            .iter()
            .filter(|s| s.agent == name && s.status == "live")
            .count();
        let sent = tasks.iter().filter(|t| t.from_agent == name).count();
        let received = tasks.iter().filter(|t| t.to_agent == name).count();
        graph.nodes[index].facts = vec![
            fact("agent", &name),
            fact("live sessions", live.to_string()),
            fact("tasks sent", sent.to_string()),
            fact("tasks received", received.to_string()),
        ];
    }
    Ok(graph)
}

#[cfg(test)]
#[path = "../../tests/unit/graph/model_tests.rs"]
mod tests;
