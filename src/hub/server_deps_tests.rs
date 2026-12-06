//! `blockedBy` on the hub: a task may wait for other tasks, validated in the same transaction that creates it, visible
//! only for tasks the caller may see, and shown read-only by `get_task` and `list_tasks`.
use super::*;

fn hub_in(name: &str) -> (Hub, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("a2a-deps-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    (hub, dir)
}

fn call(hub: &Hub, tool: &str, v: Value) -> Result<Value, String> {
    hub.call(tool, v.as_object().unwrap())
        .unwrap_or_else(|| panic!("no such tool: {tool}"))
}

fn send(hub: &Hub, from: &str, ctx: &str, blocked: Option<Vec<String>>) -> Result<Value, String> {
    let mut args = json!({"from": from, "to": "build", "text": "do it", "contextId": ctx, "directory": "/tmp/p"});
    if let Some(ids) = blocked {
        args["blockedBy"] = json!(ids);
    }
    call(hub, "send_message", args)
}

fn id_of(task: &Value) -> String {
    task["id"].as_str().unwrap().to_string()
}

fn plain(hub: &Hub) -> String {
    id_of(&send(hub, "orchestrator", "ctx", None).unwrap())
}

fn released_at(hub: &Hub, id: &str) -> (Option<String>, String) {
    hub.conn
        .query_row(
            "SELECT released_at, created_at FROM tasks WHERE id = ?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

fn dep_rows(hub: &Hub, id: &str) -> Vec<String> {
    let mut st = hub
        .conn
        .prepare("SELECT depends_on FROM task_deps WHERE task_id = ? ORDER BY depends_on")
        .unwrap();
    st.query_map([id], |r| r.get(0))
        .unwrap()
        .flatten()
        .collect()
}

fn set_state(hub: &Hub, id: &str, state: &str) {
    hub.conn
        .execute("UPDATE tasks SET state = ? WHERE id = ?", [state, id])
        .unwrap();
}

#[test]
fn a_task_with_an_unfinished_dependency_waits_unreleased_and_stays_submitted() {
    let (hub, _) = hub_in("waits");
    let a = plain(&hub);
    let b = send(&hub, "orchestrator", "ctx", Some(vec![a.clone()])).unwrap();
    let b_id = id_of(&b);
    assert_eq!(b["status"]["state"], "submitted", "no new public state");
    assert_eq!(b["blockedBy"], json!([a]));
    assert_eq!(b["dependencyState"], "waiting");
    assert_eq!(released_at(&hub, &b_id).0, None);
    assert_eq!(dep_rows(&hub, &b_id), [a]);
}

#[test]
fn a_task_without_dependencies_is_released_at_creation_as_before() {
    let (hub, _) = hub_in("plain");
    let a = plain(&hub);
    let (released, created) = released_at(&hub, &a);
    assert_eq!(released, Some(created));
    let t = call(&hub, "get_task", json!({"id": a})).unwrap();
    assert_eq!(
        (t["blockedBy"].clone(), t["dependencyState"].clone()),
        (json!([]), json!("none"))
    );
}

#[test]
fn dependencies_that_are_all_completed_release_the_task_at_once() {
    let (hub, _) = hub_in("done");
    let a = plain(&hub);
    set_state(&hub, &a, "completed");
    let b = send(&hub, "orchestrator", "ctx", Some(vec![a.clone()])).unwrap();
    let (released, created) = released_at(&hub, &id_of(&b));
    assert_eq!(released, Some(created));
    assert_eq!(b["dependencyState"], "ready");
    assert_eq!(
        dep_rows(&hub, &id_of(&b)),
        [a],
        "the edge is still recorded"
    );
}

#[test]
fn an_unknown_id_and_a_task_nobody_may_see_get_the_same_error() {
    let (hub, _) = hub_in("hidden");
    // another agent's task in another context: not visible to the orchestrator's new task
    let foreign = id_of(&send(&hub, "mentor", "other-ctx", None).unwrap());
    let unknown = "00000000-0000-4000-8000-000000000000".to_string();
    let hidden = send(&hub, "orchestrator", "ctx", Some(vec![foreign.clone()])).unwrap_err();
    let missing = send(&hub, "orchestrator", "ctx", Some(vec![unknown.clone()])).unwrap_err();
    assert_eq!(hidden, missing, "existence elsewhere is not revealed");
    assert!(!hidden.contains(&foreign) && !missing.contains(&unknown));
    let count: i64 = hub
        .conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1, "a rejected creation leaves nothing behind");
}

#[test]
fn another_agents_task_in_the_same_context_is_visible() {
    let (hub, _) = hub_in("same-ctx");
    let theirs = id_of(&send(&hub, "mentor", "ctx", None).unwrap());
    assert!(send(&hub, "orchestrator", "ctx", Some(vec![theirs])).is_ok());
}

#[test]
fn the_callers_own_task_in_another_context_is_visible() {
    let (hub, _) = hub_in("own");
    let mine = id_of(&send(&hub, "orchestrator", "ctx-1", None).unwrap());
    assert!(send(&hub, "orchestrator", "ctx-2", Some(vec![mine])).is_ok());
}

#[test]
fn a_failed_canceled_or_rejected_dependency_is_refused_with_its_state() {
    let (hub, _) = hub_in("bad-dep");
    for state in ["failed", "canceled", "rejected"] {
        let a = plain(&hub);
        set_state(&hub, &a, state);
        let err = send(&hub, "orchestrator", "ctx", Some(vec![a])).unwrap_err();
        assert!(err.contains(state), "{err}");
    }
}

#[test]
fn malformed_duplicate_and_oversized_lists_are_refused_through_the_hub() {
    let (hub, _) = hub_in("shape");
    let a = plain(&hub);
    for (list, why) in [
        (vec![a.clone(), a.clone()], "twice"),
        (vec!["a b".to_string()], "not allowed"),
        (vec![String::new()], "not allowed"),
        ((0..21).map(|n| format!("dep-{n}")).collect(), "too many"),
    ] {
        let err = send(&hub, "orchestrator", "ctx", Some(list)).unwrap_err();
        assert!(err.contains(why), "{err}");
    }
    assert!(
        call(
            &hub,
            "send_message",
            json!({"from": "orchestrator", "to": "build", "text": "x", "blockedBy": "not-a-list"})
        )
        .is_err()
    );
    assert!(
        call(
            &hub,
            "send_message",
            json!({"from": "orchestrator", "to": "build", "text": "x", "blockedBy": [1]})
        )
        .is_err()
    );
}

#[test]
fn a_chain_fifty_levels_deep_is_accepted_and_the_next_level_is_not() {
    let (hub, _) = hub_in("deep");
    let mut last = plain(&hub);
    for _ in 0..50 {
        last = id_of(&send(&hub, "orchestrator", "ctx", Some(vec![last])).unwrap());
    }
    let err = send(&hub, "orchestrator", "ctx", Some(vec![last])).unwrap_err();
    assert!(err.contains("too deep"), "{err}");
}

#[test]
fn get_task_and_list_tasks_show_the_dependencies_read_only() {
    let (hub, _) = hub_in("show");
    let a = plain(&hub);
    let b = id_of(&send(&hub, "orchestrator", "ctx", Some(vec![a.clone()])).unwrap());
    let t = call(&hub, "get_task", json!({"id": b})).unwrap();
    assert_eq!(
        (t["blockedBy"].clone(), t["dependencyState"].clone()),
        (json!([a.clone()]), json!("waiting"))
    );
    set_state(&hub, &a, "completed");
    let t = call(&hub, "get_task", json!({"id": b})).unwrap();
    assert_eq!(t["dependencyState"], "ready");
    let listed = call(&hub, "list_tasks", json!({})).unwrap();
    let row = listed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == b)
        .unwrap();
    assert_eq!(row["blockedBy"], json!([a]));
    assert_eq!(released_at(&hub, &b).0, None, "reading never releases");
}

#[test]
fn a_blocked_task_is_not_offered_or_claimable_until_it_is_released() {
    let (hub, _) = hub_in("claim");
    let a = plain(&hub);
    let b = id_of(&send(&hub, "orchestrator", "ctx", Some(vec![a])).unwrap());
    let inbox = call(&hub, "inbox", json!({"agent": "build"})).unwrap();
    let ids: Vec<&str> = inbox["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    assert!(!ids.contains(&b.as_str()) && ids.len() == 1, "{ids:?}");
    let err = call(&hub, "claim_task", json!({"id": b, "agent": "build"})).unwrap_err();
    assert!(err.contains("dependencies"), "{err}");
}

#[test]
fn deleting_a_task_removes_its_dependency_rows() {
    let (hub, _) = hub_in("cascade");
    let a = plain(&hub);
    let b = id_of(&send(&hub, "orchestrator", "ctx", Some(vec![a.clone()])).unwrap());
    hub.conn
        .execute("DELETE FROM tasks WHERE id = ?", [&a])
        .unwrap();
    assert!(dep_rows(&hub, &b).is_empty());
}

#[test]
fn concurrent_creations_on_one_dependency_all_succeed_with_their_own_rows() {
    let (hub, dir) = hub_in("race");
    let a = plain(&hub);
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let (dir, a) = (dir.clone(), a.clone());
            std::thread::spawn(move || {
                let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
                (0..5)
                    .map(|_| {
                        id_of(&send(&hub, "orchestrator", "ctx", Some(vec![a.clone()])).unwrap())
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let created: Vec<String> = workers
        .into_iter()
        .flat_map(|w| w.join().unwrap())
        .collect();
    assert_eq!(created.len(), 20);
    for id in created {
        assert_eq!(dep_rows(&hub, &id), std::slice::from_ref(&a));
        assert_eq!(released_at(&hub, &id).0, None);
    }
}

fn blocked_pair(hub: &Hub) -> (String, String) {
    let dep = plain(hub);
    let task = id_of(&send(hub, "orchestrator", "ctx", Some(vec![dep.clone()])).unwrap());
    (dep, task)
}

fn row_of(hub: &Hub, id: &str) -> (String, Option<String>, i64) {
    hub.conn
        .query_row(
            "SELECT state, claimed_by, version FROM tasks WHERE id = ?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
}

#[test]
fn the_assignee_cannot_move_or_finish_a_blocked_task_through_update_task() {
    let (hub, _) = hub_in("update");
    let (_, task) = blocked_pair(&hub);
    let before = row_of(&hub, &task);
    for state in ["working", "completed", "input-required", "failed"] {
        let err = call(
            &hub,
            "update_task",
            json!({"id": task, "agent": "build", "state": state, "text": "x"}),
        )
        .unwrap_err();
        assert!(err.contains("dependencies"), "{state}: {err}");
    }
    let err = call(
        &hub,
        "update_task",
        json!({"id": task, "agent": "build", "text": "no state"}),
    )
    .unwrap_err();
    assert!(err.contains("dependencies"), "{err}");
    assert_eq!(row_of(&hub, &task), before, "nothing was written");
}

#[test]
fn the_requester_may_still_cancel_a_blocked_task_and_it_is_never_released() {
    let (hub, _) = hub_in("cancel");
    let (_, task) = blocked_pair(&hub);
    let t = call(
        &hub,
        "cancel_task",
        json!({"id": task, "agent": "orchestrator"}),
    )
    .unwrap();
    assert_eq!(t["status"]["state"], "canceled");
}

#[test]
fn a_requester_reply_on_a_blocked_task_neither_releases_nor_unblocks_it() {
    let (hub, _) = hub_in("reply");
    let (_, task) = blocked_pair(&hub);
    call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": task, "text": "go now"}),
    )
    .unwrap();
    assert_eq!(released_at(&hub, &task).0, None);
    assert!(crate::hub::server_deps::is_blocked(&hub.conn, &task));
    assert_eq!(row_of(&hub, &task).0, "submitted");
}

#[test]
fn a_reply_that_names_blocked_by_is_refused_not_ignored() {
    let (hub, _) = hub_in("reply-dep");
    let (dep, task) = blocked_pair(&hub);
    let err = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "taskId": task, "text": "x", "blockedBy": [dep]}),
    )
    .unwrap_err();
    assert!(err.contains("blockedBy"), "{err}");
}

/// A hidden task (another agent, another context) at the top of a chain deeper than the limit.
fn hidden_chain(hub: &Hub, length: usize) -> String {
    let top = id_of(&send(hub, "mentor", "other-ctx", None).unwrap());
    let mut last = top.clone();
    for n in 0..length {
        let next = format!("hidden-{n:04}");
        hub.conn
            .execute(
                "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at, released_at) VALUES (?, 'other-ctx', 'mentor', 'build', 'submitted', '[]', '[]', 't', 't', 't')",
                [&next],
            )
            .unwrap();
        hub.conn
            .execute(
                "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES (?, ?, 't')",
                [&last, &next],
            )
            .unwrap();
        last = next;
    }
    top
}

#[test]
fn a_hidden_graph_shape_is_never_revealed_by_the_error() {
    let (hub, _) = hub_in("oracle");
    let hidden = hidden_chain(&hub, 60);
    let missing = send(
        &hub,
        "orchestrator",
        "ctx",
        Some(vec!["00000000-0000-4000-8000-000000000000".into()]),
    )
    .unwrap_err();
    let masked = send(&hub, "orchestrator", "ctx", Some(vec![hidden])).unwrap_err();
    assert_eq!(
        masked, missing,
        "depth or size of a hidden graph must not leak: {masked}"
    );
}

#[test]
fn a_database_error_while_reading_edges_fails_creation_and_writes_nothing() {
    let (hub, _) = hub_in("fail-open");
    let dep = plain(&hub);
    hub.conn
        .execute_batch("ALTER TABLE task_deps RENAME TO task_deps_gone")
        .unwrap();
    let err = send(&hub, "orchestrator", "ctx", Some(vec![dep])).unwrap_err();
    assert!(err.contains("internal error"), "{err}");
    let count: i64 = hub
        .conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 1, "nothing was created");
}

#[test]
fn a_database_error_is_not_reported_as_an_invisible_task() {
    let (hub, _) = hub_in("lookup");
    hub.conn
        .execute_batch("ALTER TABLE tasks RENAME TO tasks_gone")
        .unwrap();
    assert!(crate::hub::server_deps::lookup(&hub.conn, "any-id").is_err());
}

#[test]
fn blocked_by_precedence_is_top_level_when_present_and_not_null_else_data() {
    let (hub, _) = hub_in("precedence");
    let (a, b) = (plain(&hub), plain(&hub));
    let send_raw = |extra: Value| {
        let mut args =
            json!({"from": "orchestrator", "to": "build", "text": "x", "contextId": "ctx"});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        call(&hub, "send_message", args).unwrap()
    };
    let via_data = send_raw(json!({"blockedBy": null, "data": {"blockedBy": [a]}}));
    assert_eq!(
        via_data["blockedBy"],
        json!([a]),
        "null falls through to data"
    );
    let top_wins = send_raw(json!({"blockedBy": [a], "data": {"blockedBy": [b]}}));
    assert_eq!(top_wins["blockedBy"], json!([a]));
    let empty_wins = send_raw(json!({"blockedBy": [], "data": {"blockedBy": [b]}}));
    assert_eq!(
        empty_wins["blockedBy"],
        json!([]),
        "a present empty list is an answer"
    );
}

/// Continue a visible task's chain into hidden tasks (another agent, another context), deep and optionally cyclic.
fn continue_into_hidden(hub: &Hub, from: &str, length: usize, cyclic: bool) {
    let mut last = from.to_string();
    let mut first_hidden = None;
    crate::hub::db::ensure_agent(&hub.conn, "mentor").unwrap();
    hub.conn
        .execute("INSERT OR IGNORE INTO contexts (id, state, created_at, updated_at) VALUES ('other-ctx', 'active', 't', 't')", [])
        .unwrap();
    for n in 0..length {
        let next = format!("hid-{from}-{n:04}");
        hub.conn
            .execute(
                "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at, released_at) VALUES (?, 'other-ctx', 'mentor', 'build', 'submitted', '[]', '[]', 't', 't', 't')",
                [&next],
            )
            .unwrap();
        hub.conn
            .execute(
                "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES (?, ?, 't')",
                [&last, &next],
            )
            .unwrap();
        first_hidden.get_or_insert(next.clone());
        last = next;
    }
    if let (true, Some(first)) = (cyclic, first_hidden) {
        hub.conn
            .execute(
                "INSERT INTO task_deps (task_id, depends_on, created_at) VALUES (?, ?, 't')",
                [&last, &first],
            )
            .unwrap();
    }
}

#[test]
fn a_visible_dependency_whose_chain_runs_into_hidden_tasks_reveals_nothing() {
    let (hub, _) = hub_in("hidden-tail");
    let plain_dep = plain(&hub);
    let baseline = send(&hub, "orchestrator", "ctx", Some(vec![plain_dep])).unwrap();
    for (name, length, cyclic) in [
        ("deep", 60, false),
        ("cyclic", 4, true),
        ("deep-and-cyclic", 60, true),
    ] {
        let visible = plain(&hub);
        continue_into_hidden(&hub, &visible, length, cyclic);
        let made =
            send(&hub, "orchestrator", "ctx", Some(vec![visible.clone()])).unwrap_or_else(|err| {
                panic!("{name}: a hidden tail must not change the outcome: {err}")
            });
        assert_eq!(
            made["dependencyState"], baseline["dependencyState"],
            "{name}"
        );
        assert_eq!(made["blockedBy"], json!([visible]));
    }
}

#[test]
fn a_finished_blocked_task_answers_terminal_not_waiting() {
    let (hub, _) = hub_in("terminal");
    let (_, task) = blocked_pair(&hub);
    call(
        &hub,
        "cancel_task",
        json!({"id": task, "agent": "orchestrator"}),
    )
    .unwrap();
    let err = call(
        &hub,
        "update_task",
        json!({"id": task, "agent": "build", "text": "x"}),
    )
    .unwrap_err();
    assert!(err.contains("terminal"), "{err}");
    let err = call(&hub, "claim_task", json!({"id": task, "agent": "build"})).unwrap_err();
    assert!(!err.contains("dependencies"), "{err}");
}
