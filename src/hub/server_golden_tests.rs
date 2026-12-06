//! Goldens for tools whose `Gate::Open` and `Gate::Enforced(None)` behaviour must not change:
//! the same operations run under both gates must give the same stable output, equal to the
//! literals below (captured from the code before the caller binding of `send_message` replies and
//! `cancel_task`).
use super::*;

fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-golden-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

fn run(hub: &Hub, gate: &Gate, tool: &str, v: Value) -> Result<Value, String> {
    hub.call_with_identity(tool, v.as_object().unwrap(), &CallerIdentity::Unknown, gate)
        .expect("tool exists")
}

fn strip(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for key in [
                "id",
                "messageId",
                "artifactId",
                "createdAt",
                "updatedAt",
                "timestamp",
                "leaseExpiresAt",
                "completedAt",
                "taskId",
                "contextId",
            ] {
                m.remove(key);
            }
            m.values_mut().for_each(strip);
        }
        Value::Array(a) => a.iter_mut().for_each(strip),
        _ => {}
    }
}

fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let body: Vec<String> = keys
                .iter()
                .map(|k| format!("{k:?}:{}", canonical(&m[*k])))
                .collect();
            format!("{{{}}}", body.join(","))
        }
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        other => other.to_string(),
    }
}

/// Stable text of a result: volatile fields removed and task ids in errors replaced.
fn shown(r: Result<Value, String>, ids: &[&str]) -> String {
    let mut text = match r {
        Ok(mut v) => {
            strip(&mut v);
            format!("ok {}", canonical(&v))
        }
        Err(e) => format!("err {e}"),
    };
    for id in ids {
        text = text.replace(id, "<ID>");
    }
    text
}

fn create(hub: &Hub, to: &str) -> String {
    let v = run(
        hub,
        &Gate::Open,
        "send_message",
        json!({"from": "orchestrator", "to": to, "text": "t", "directory": "/p"}),
    )
    .unwrap();
    v["id"].as_str().unwrap().to_string()
}

/// Operations that need no credential: every assignee runs them today.
fn ungated_scenario(gate: &Gate, name: &str) -> Vec<String> {
    let h = hub(name);
    let (t1, t2) = (create(&h, "build"), create(&h, "build"));
    let ids = [t1.as_str(), t2.as_str()];
    let mut out = Vec::new();
    let mut step = |tool: &str, v: Value| out.push(shown(run(&h, gate, tool, v), &ids));
    step(
        "send_message",
        json!({"from": "build", "taskId": t1, "text": "r1"}),
    );
    step(
        "send_message",
        json!({"from": "build", "taskId": "nope", "text": "r1"}),
    );
    step("send_message", json!({"taskId": t1, "text": "r1"}));
    step(
        "cancel_task",
        json!({"id": t2, "agent": "build", "reason": "no"}),
    );
    step("cancel_task", json!({"id": t2, "agent": "build"}));
    step("cancel_task", json!({"id": t1, "agent": "stranger"}));
    step("cancel_task", json!({"id": t1}));
    step("get_task", json!({"id": t1}));
    step("list_tasks", json!({"state": "canceled"}));
    step("inbox", json!({"agent": "build"}));
    step(
        "register_agent",
        json!({"name": "build", "description": "d"}),
    );
    out
}

/// Requester paths: only `Gate::Open` runs them without a credential.
fn requester_scenario(name: &str) -> Vec<String> {
    let h = hub(name);
    let (t1, t2) = (create(&h, "build"), create(&h, "build"));
    let ids = [t1.as_str(), t2.as_str()];
    let gate = Gate::Open;
    let mut out = Vec::new();
    let mut step = |tool: &str, v: Value| out.push(shown(run(&h, &gate, tool, v), &ids));
    step(
        "send_message",
        json!({"from": "orchestrator", "taskId": t1, "text": "again"}),
    );
    step(
        "cancel_task",
        json!({"id": t2, "agent": "orchestrator", "reason": "stop"}),
    );
    step(
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "new", "directory": "/p"}),
    );
    out
}

#[test]
fn ungated_tools_are_identical_under_open_and_enforced_none() {
    let open = ungated_scenario(&Gate::Open, "open");
    let none = ungated_scenario(&Gate::Enforced(None), "none");
    assert_eq!(open, none);
    assert_eq!(open.join("\n"), GOLDEN_UNGATED);
}

#[test]
fn requester_paths_under_open_are_unchanged() {
    assert_eq!(requester_scenario("req").join("\n"), GOLDEN_REQUESTER);
}

const GOLDEN_UNGATED: &str = r#"ok {"artifacts":[],"directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"orchestrator","parts":[{"text":"t"}],"role":"user"},{"from":"build","parts":[{"text":"r1"}],"role":"agent"}],"historyTotal":2,"status":{"message":{"from":"build","parts":[{"text":"r1"}],"role":"agent"},"state":"submitted"},"to":"build"}
err task not found: nope
err 'from' is required
ok {"artifacts":[],"directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"orchestrator","parts":[{"text":"t"}],"role":"user"},{"from":"build","parts":[{"text":"no"}],"role":"agent"}],"historyTotal":2,"status":{"message":{"from":"build","parts":[{"text":"no"}],"role":"agent"},"state":"canceled"},"to":"build"}
err task <ID> is already canceled
err only the requester or assignee may cancel
err 'agent' is required
ok {"artifacts":[],"blockedBy":[],"dependencyState":"none","directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"orchestrator","parts":[{"text":"t"}],"role":"user"},{"from":"build","parts":[{"text":"r1"}],"role":"agent"}],"historyTotal":2,"status":{"message":{"from":"build","parts":[{"text":"r1"}],"role":"agent"},"state":"submitted"},"to":"build"}
ok {"count":1,"tasks":[{"artifacts":[],"blockedBy":[],"dependencyState":"none","directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"build","parts":[{"text":"no"}],"role":"agent"}],"historyTotal":2,"status":{"message":{"from":"build","parts":[{"text":"no"}],"role":"agent"},"state":"canceled"},"to":"build"}]}
ok {"as":"assignee","count":1,"tasks":[{"artifacts":[],"directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"orchestrator","parts":[{"text":"t"}],"role":"user"},{"from":"build","parts":[{"text":"r1"}],"role":"agent"}],"historyTotal":2,"status":{"message":{"from":"build","parts":[{"text":"r1"}],"role":"agent"},"state":"submitted"},"to":"build"}]}
ok {"description":"d","name":"build","skills":[],"source":"registered","tags":[]}"#;
const GOLDEN_REQUESTER: &str = r#"ok {"artifacts":[],"directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"orchestrator","parts":[{"text":"t"}],"role":"user"},{"from":"orchestrator","parts":[{"text":"again"}],"role":"user"}],"historyTotal":2,"status":{"message":{"from":"orchestrator","parts":[{"text":"again"}],"role":"user"},"state":"submitted"},"to":"build"}
ok {"artifacts":[],"directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"orchestrator","parts":[{"text":"t"}],"role":"user"},{"from":"orchestrator","parts":[{"text":"stop"}],"role":"agent"}],"historyTotal":2,"status":{"message":{"from":"orchestrator","parts":[{"text":"stop"}],"role":"agent"},"state":"canceled"},"to":"build"}
ok {"artifacts":[],"blockedBy":[],"dependencyState":"none","directory":"/p","from":"orchestrator","fromSession":null,"history":[{"from":"orchestrator","parts":[{"text":"new"}],"role":"user"}],"historyTotal":1,"status":{"message":{"from":"orchestrator","parts":[{"text":"new"}],"role":"user"},"state":"submitted"},"to":"build"}"#;
