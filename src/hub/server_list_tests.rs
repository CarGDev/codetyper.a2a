//! `list_tasks` returns a summary per task by default and the whole task only with `full: true`.
use super::*;

fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-list-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

fn call(hub: &Hub, tool: &str, v: Value) -> Value {
    hub.call(tool, v.as_object().unwrap())
        .expect("tool exists")
        .unwrap()
}

fn finished_task(hub: &Hub, text: &str) -> String {
    let sent = call(
        hub,
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": text, "contextId": "ctx"}),
    );
    let id = sent["id"].as_str().unwrap().to_string();
    call(
        hub,
        "update_task",
        json!({"id": id, "agent": "build", "state": "completed", "text": text,
               "artifact": {"name": "report", "text": "ARTIFACT-BODY"}}),
    );
    id
}

#[test]
fn list_tasks_defaults_to_a_summary_without_history_or_artifact_bodies() {
    let hub = hub("summary");
    let id = finished_task(&hub, "done\n  well");
    let listed = call(&hub, "list_tasks", json!({}));
    let task = &listed["tasks"][0];
    assert_eq!(listed["count"], 1);
    assert_eq!(
        *task,
        json!({
            "id": id, "contextId": "ctx", "from": "orchestrator", "to": "build",
            "state": "completed", "updatedAt": task["updatedAt"], "preview": "done well",
            "artifacts": ["report"], "blockedBy": [], "dependencyState": "none",
        })
    );
    assert!(task["updatedAt"].is_string());
    assert!(!listed.to_string().contains("ARTIFACT-BODY"));
}

#[test]
fn the_preview_and_artifact_names_are_bounded_on_character_boundaries() {
    let hub = hub("bounded");
    let long = "é".repeat(500);
    let id = finished_task(&hub, &long);
    hub.conn
        .execute(
            "UPDATE tasks SET artifacts = ? WHERE id = ?",
            [json!([{ "name": long }]).to_string(), id],
        )
        .unwrap();
    let task = call(&hub, "list_tasks", json!({}))["tasks"][0].clone();
    let expected = format!("{}…", "é".repeat(120));
    assert_eq!(task["preview"], json!(expected));
    assert_eq!(task["artifacts"], json!([expected]));
}

#[test]
fn full_returns_the_whole_task() {
    let hub = hub("full");
    finished_task(&hub, "done");
    let task = call(&hub, "list_tasks", json!({"full": true}))["tasks"][0].clone();
    assert_eq!(task["status"]["state"], "completed");
    assert_eq!(task["history"].as_array().map(Vec::len), Some(1));
    assert_eq!(task["artifacts"][0]["parts"][0]["text"], "ARTIFACT-BODY");
}

#[test]
fn only_a_boolean_true_asks_for_the_full_output() {
    let hub = hub("strict");
    finished_task(&hub, "done");
    for value in [
        json!("false"),
        json!("true"),
        json!(1),
        json!({}),
        Value::Null,
    ] {
        let listed = call(&hub, "list_tasks", json!({"full": value}));
        assert!(listed["tasks"][0].get("history").is_none(), "{value}");
    }
}
