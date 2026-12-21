//! The graph is what the hub holds, scoped to a project: agents, sessions, tasks, attachments and the lines between.
use super::*;
use crate::hub::db::open;

struct Lab {
    dir: std::path::PathBuf,
    conn: Connection,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn lab(name: &str) -> Lab {
    let dir = std::env::temp_dir().join(format!("a2a-graph-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("hub.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES
           ('orchestrator', '{}', 't', 't'), ('build', '{}', 't', 't'), ('plan', '{}', 't', 't');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c', 't', 't');
         INSERT INTO sessions (agent, directory, session_id, status, created_at) VALUES
           ('orchestrator', '/p', 'ses_orch', 'live', 't1'),
           ('build', '/p', 'ses_build', 'live', 't2'),
           ('build', '/p', 'ses_old', 'ended', 't0'),
           ('plan', '/other', 'ses_plan', 'live', 't3');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, artifacts, created_at, updated_at, directory, from_session)
           VALUES ('task-aaaa-1', 'c', 'orchestrator', 'build', 'completed',
                   '[{\"name\":\"report\",\"parts\":[{\"text\":\"port is 3001\\u001b[31m now\"}],\"createdAt\":\"t5\"}]',
                   't4', 't5', '/p', 'ses_orch'),
                  ('task-bbbb-2', 'c', 'orchestrator', 'plan', 'working', '[]', 't6', 't7', '/other', NULL);",
    )
    .unwrap();
    Lab { dir, conn }
}

fn scope(dir: Option<&str>) -> Scope {
    Scope {
        dir: dir.map(String::from),
        task_limit: 40,
    }
}

fn linked(graph: &Graph, a: &str, b: &str) -> bool {
    let (a, b) = (graph.index_of(a).unwrap(), graph.index_of(b).unwrap());
    graph.neighbours(a).contains(&b)
}

#[test]
fn a_project_shows_its_agents_sessions_tasks_and_attachments() {
    let lab = lab("project");
    let graph = load(&lab.conn, &scope(Some("/p"))).unwrap();
    assert_eq!(graph.count(Kind::Agent), 2, "orchestrator and build");
    assert_eq!(
        graph.count(Kind::Session),
        2,
        "the ended session is left out"
    );
    assert_eq!(graph.count(Kind::Task), 1);
    assert_eq!(graph.count(Kind::Attachment), 1);
    assert!(
        graph.index_of("session:ses_plan").is_none(),
        "another project"
    );
    assert!(graph.index_of("session:ses_old").is_none());
}

#[test]
fn a_task_hangs_off_the_session_it_was_sent_from_and_reaches_its_assignee() {
    let lab = lab("edges");
    let graph = load(&lab.conn, &scope(Some("/p"))).unwrap();
    assert!(linked(&graph, "agent:orchestrator", "session:ses_orch"));
    assert!(linked(&graph, "session:ses_orch", "task:task-aaaa-1"));
    assert!(linked(&graph, "task:task-aaaa-1", "agent:build"));
    assert!(linked(&graph, "task:task-aaaa-1", "att:task-aaaa-1:0"));
    assert!(
        !linked(&graph, "agent:orchestrator", "task:task-aaaa-1"),
        "the session already joins them"
    );
}

#[test]
fn a_task_without_a_known_session_hangs_off_its_requester() {
    let lab = lab("no-session");
    let graph = load(&lab.conn, &scope(None)).unwrap();
    assert_eq!(graph.count(Kind::Task), 2, "every project");
    assert!(linked(&graph, "agent:orchestrator", "task:task-bbbb-2"));
    assert!(linked(&graph, "task:task-bbbb-2", "agent:plan"));
}

#[test]
fn an_attachment_keeps_its_text_without_escape_sequences() {
    let lab = lab("body");
    let graph = load(&lab.conn, &scope(Some("/p"))).unwrap();
    let attachment = &graph.nodes[graph.index_of("att:task-aaaa-1:0").unwrap()];
    assert_eq!(attachment.label, "report");
    assert_eq!(attachment.body, "port is 3001 now");
    assert!(
        attachment
            .facts
            .iter()
            .any(|(k, v)| k == "of task" && v == "task-aaaa-1")
    );
}

#[test]
fn a_session_id_with_escape_sequences_never_reaches_the_screen() {
    let lab = lab("escape");
    lab.conn
        .execute(
            "INSERT INTO sessions (agent, directory, session_id, status, created_at) VALUES ('build', '/p', ?, 'live', 't9')",
            ["\u{1b}]0;owned\u{7}\u{1b}[2Jééééééééé"],
        )
        .unwrap();
    let graph = load(&lab.conn, &scope(Some("/p"))).unwrap();
    for node in &graph.nodes {
        let drawn = format!("{}{}{:?}", node.label, node.state, node.facts);
        assert!(
            !drawn.contains('\u{1b}') && !drawn.contains('\u{7}'),
            "{drawn:?}"
        );
        assert!(node.label.chars().count() <= 28, "{}", node.label);
    }
}

#[test]
fn the_tree_order_puts_children_right_after_their_parent() {
    let lab = lab("order");
    let graph = load(&lab.conn, &scope(Some("/p"))).unwrap();
    let ids: Vec<&str> = graph.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "agent:build",
            "session:ses_build",
            "agent:orchestrator",
            "session:ses_orch",
            "task:task-aaaa-1",
            "att:task-aaaa-1:0"
        ]
    );
    let depths: Vec<u16> = graph.nodes.iter().map(|n| n.depth).collect();
    assert_eq!(depths, [0, 1, 0, 1, 1, 2]);
}

#[test]
fn the_task_limit_keeps_only_the_newest_tasks() {
    let lab = lab("limit");
    let mut newest = scope(None);
    newest.task_limit = 1;
    let graph = load(&lab.conn, &newest).unwrap();
    assert_eq!(graph.count(Kind::Task), 1);
    assert!(graph.index_of("task:task-bbbb-2").is_some(), "updated last");
}

#[test]
fn an_agent_counts_its_live_sessions_and_tasks() {
    let lab = lab("facts");
    let graph = load(&lab.conn, &scope(Some("/p"))).unwrap();
    let build = &graph.nodes[graph.index_of("agent:build").unwrap()];
    let fact = |name: &str| {
        build
            .facts
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(fact("live sessions"), Some("1"));
    assert_eq!(fact("tasks received"), Some("1"));
    assert_eq!(fact("tasks sent"), Some("0"));
}
