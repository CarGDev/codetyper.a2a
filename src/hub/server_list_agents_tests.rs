//! `list_agents` only answers "is this agent live" for the caller's own project, and only when a
//! directory was actually given: cross-project session presence is never leaked otherwise.
use super::*;

fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-list-agents-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

fn register(hub: &Hub, name: &str, session: &str, dir: &str) {
    hub.call(
        "register_agent",
        json!({"name": name, "sessionId": session, "directory": dir})
            .as_object()
            .unwrap(),
    )
    .unwrap()
    .unwrap();
}

fn card_of<'a>(agents: &'a [Value], name: &str) -> &'a Value {
    agents.iter().find(|c| c["name"] == json!(name)).unwrap()
}

#[test]
fn without_a_directory_no_card_claims_to_be_live() {
    let hub = hub("no-dir");
    register(&hub, "build", "sess-1", "/proj/a");
    let out = hub
        .call("list_agents", &serde_json::Map::new())
        .unwrap()
        .unwrap();
    let agents = out["agents"].as_array().unwrap();
    assert!(card_of(agents, "build").get("live").is_none());
}

#[test]
fn with_its_own_directory_a_live_session_is_reported_true() {
    let hub = hub("own-dir");
    register(&hub, "build", "sess-1", "/proj/a");
    let out = hub
        .call(
            "list_agents",
            json!({"directory": "/proj/a"}).as_object().unwrap(),
        )
        .unwrap()
        .unwrap();
    let agents = out["agents"].as_array().unwrap();
    assert_eq!(card_of(agents, "build")["live"], json!(true));
}

#[test]
fn an_agent_with_no_session_there_is_reported_false_not_absent() {
    let hub = hub("idle");
    register(&hub, "build", "sess-1", "/proj/a");
    hub.conn
        .execute("UPDATE sessions SET status = 'stale'", [])
        .unwrap();
    let out = hub
        .call(
            "list_agents",
            json!({"directory": "/proj/a"}).as_object().unwrap(),
        )
        .unwrap()
        .unwrap();
    let agents = out["agents"].as_array().unwrap();
    assert_eq!(card_of(agents, "build")["live"], json!(false));
}

#[test]
fn a_live_session_in_another_project_is_never_reported_as_live_here() {
    let hub = hub("cross-project");
    register(&hub, "build", "sess-1", "/no/such/project-a");
    let out = hub
        .call(
            "list_agents",
            json!({"directory": "/no/such/project-b"})
                .as_object()
                .unwrap(),
        )
        .unwrap()
        .unwrap();
    let agents = out["agents"].as_array().unwrap();
    assert_eq!(card_of(agents, "build")["live"], json!(false));
}
