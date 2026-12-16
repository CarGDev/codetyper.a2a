//! Replies stay within the caller's context budget: acknowledgements carry no stored text, the
//! requester inbox carries notices and `get_task` is capped unless more is asked for.
use super::*;

fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-reply-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

fn call(hub: &Hub, tool: &str, v: Value) -> Value {
    hub.call(tool, v.as_object().unwrap())
        .expect("tool exists")
        .unwrap()
}

fn send(hub: &Hub, text: &str) -> String {
    let v = json!({"from": "orchestrator", "to": "build", "text": text});
    call(hub, "send_message", v)["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn report(hub: &Hub, id: &str, state: &str, text: &str, artifact: &str) {
    let v = json!({"id": id, "agent": "build", "state": state, "text": text,
                   "artifact": {"name": "report", "text": artifact}});
    call(hub, "update_task", v);
}

fn long(marker: &str) -> String {
    format!("{} {marker}", "é".repeat(6000))
}

fn keys(v: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

const ACK: [&str; 8] = [
    "blockedBy",
    "contextId",
    "dependencyState",
    "from",
    "id",
    "state",
    "to",
    "version",
];

#[test]
fn state_changes_are_acknowledged_without_stored_text() {
    let hub = hub("ack");
    let sent = call(
        &hub,
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "SECRET-BRIEF"}),
    );
    let id = sent["id"].as_str().unwrap();
    let claimed = call(&hub, "claim_task", json!({"id": id, "agent": "build"}));
    let beat = call(&hub, "heartbeat_task", json!({"id": id, "agent": "build"}));
    let replied = call(
        &hub,
        "send_message",
        json!({"from": "build", "taskId": id, "text": "SECRET-BRIEF"}),
    );
    let updated = call(
        &hub,
        "update_task",
        json!({"id": id, "agent": "build", "text": "SECRET-BRIEF"}),
    );
    let canceled = call(&hub, "cancel_task", json!({"id": id, "agent": "build"}));
    for reply in [&sent, &claimed, &replied, &updated, &canceled] {
        assert_eq!(keys(reply), ACK);
        assert!(!reply.to_string().contains("SECRET-BRIEF"));
    }
    assert_eq!(canceled["state"], "canceled");
    assert!(beat["leaseExpiresAt"].is_string());
    assert_eq!(beat.as_object().unwrap().len(), ACK.len() + 1);
}

#[test]
fn the_requester_inbox_lists_notices_and_artifact_sizes() {
    let hub = hub("notice");
    let id = send(&hub, "brief");
    report(&hub, &id, "completed", &long("END"), &long("BODY"));
    let inbox = call(
        &hub,
        "inbox",
        json!({"agent": "orchestrator", "as": "requester"}),
    );
    let notice = &inbox["tasks"][0];
    assert_eq!(
        keys(notice),
        [
            "artifacts",
            "contextId",
            "eventId",
            "from",
            "id",
            "state",
            "summary",
            "to"
        ]
    );
    assert_eq!(notice["artifacts"][0]["name"], "report");
    assert!(notice["artifacts"][0]["bytes"].as_u64().unwrap() > 6000);
    assert!(inbox.to_string().len() < 600, "{inbox}");
}

#[test]
fn a_blocking_choice_reaches_the_requester_whole() {
    for state in ["input-required", "auth-required"] {
        let hub = hub(state);
        let id = send(&hub, "brief");
        report(&hub, &id, state, &long("OPTION-2"), &long("DETAIL"));
        let task = call(&hub, "get_task", json!({"id": id}));
        assert!(task.get("truncated").is_none());
        assert!(task.to_string().contains("OPTION-2") && task.to_string().contains("DETAIL"));
        let inbox = call(
            &hub,
            "inbox",
            json!({"agent": "orchestrator", "as": "requester"}),
        );
        assert!(
            inbox["tasks"][0]["message"]
                .to_string()
                .contains("OPTION-2")
        );
    }
}

#[test]
fn the_assignee_brief_is_never_truncated() {
    let hub = hub("brief");
    let id = send(&hub, &long("LAST-LINE"));
    let inbox = call(&hub, "inbox", json!({"agent": "build"}));
    assert!(inbox.to_string().contains("LAST-LINE"));
    let task = call(&hub, "get_task", json!({"id": id}));
    assert!(task.to_string().contains("LAST-LINE"));
    report(&hub, &id, "working", "progress", &long("PARTIAL"));
    let task = call(&hub, "get_task", json!({"id": id}));
    assert!(task.to_string().contains("LAST-LINE"));
    assert!(!task.to_string().contains("PARTIAL"));
}

#[test]
fn get_task_is_capped_marked_and_readable_in_full_or_by_page() {
    let hub = hub("cap");
    let id = send(&hub, &long("BRIEF"));
    report(&hub, &id, "completed", &long("END"), &long("BODY"));
    let capped = call(&hub, "get_task", json!({"id": id}));
    assert!(capped.to_string().len() <= 4096, "{capped}");
    assert_eq!(capped["artifacts"][0]["name"], "report");
    assert!(capped.to_string().contains("…[truncated]"));
    let full = call(&hub, "get_task", json!({"id": id, "full": true}));
    assert!(full.to_string().contains("BODY") && full.get("truncated").is_none());
    let pages = capped["truncated"]["pages"].as_u64().unwrap();
    let whole: String = (1..=pages)
        .map(|page| {
            let chunk = call(&hub, "get_task", json!({"id": id, "page": page}));
            let content = chunk["content"].as_str().unwrap().to_string();
            assert!(content.len() <= 4096);
            content
        })
        .collect();
    assert_eq!(serde_json::from_str::<Value>(&whole).unwrap(), full);
    for page in [json!(0), json!(pages + 1), json!(1.5), json!(-1)] {
        let args = json!({"id": id, "page": page});
        let reply = hub.call("get_task", args.as_object().unwrap()).unwrap();
        assert!(reply.is_err(), "{page}");
    }
}

#[test]
fn many_messages_still_fit_the_cap() {
    let hub = hub("many");
    let id = send(&hub, "brief");
    for _ in 0..12 {
        report(&hub, &id, "working", &"x".repeat(900), &"y".repeat(900));
    }
    report(&hub, &id, "completed", "done", "last");
    let capped = call(&hub, "get_task", json!({"id": id}));
    assert!(
        capped.to_string().len() <= 4096,
        "{}",
        capped.to_string().len()
    );
}

#[test]
fn get_task_does_not_repeat_the_status_message_in_history() {
    let hub = hub("echo");
    let id = send(&hub, "brief");
    report(&hub, &id, "completed", "RESULT", "body");
    let task = call(&hub, "get_task", json!({"id": id}));
    assert_eq!(task.to_string().matches("RESULT").count(), 1);
    assert_eq!(task["history"].as_array().map(Vec::len), Some(1));
    assert_eq!(task["historyTotal"], 2);
}
