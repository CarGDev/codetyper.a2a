use super::*;

fn seeded(name: &str) -> Connection {
    let path = std::env::temp_dir().join(format!("a2a-oc-retry-{name}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let d = db::open(&path).expect("open db");
    d.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('orchestrator','{}','t','t'), ('worker','{}','t','t');
         INSERT INTO contexts (id, state, created_at, updated_at) VALUES ('ctx1','working','t','t');",
    )
    .expect("seed");
    d
}

fn task(d: &Connection, id: &str, state: &str) {
    d.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, created_at, updated_at) VALUES (?, 'ctx1', 'orchestrator', 'worker', ?, '[]', 't', 't')",
        [id, state],
    )
    .expect("insert task");
}

fn found(d: &Connection, id: &str) -> Vec<String> {
    candidates(d, id)
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect()
}

#[test]
fn every_state_retry_task_reopens_is_found() {
    let d = seeded("states");
    for state in [
        "failed",
        "rejected",
        "submitted",
        "working",
        "input-required",
        "auth-required",
    ] {
        let id = format!("{state}-task-0123456789");
        task(&d, &id, state);
        assert_eq!(found(&d, &id), std::slice::from_ref(&id), "{state}");
    }
}

#[test]
fn a_finished_task_is_not_found() {
    let d = seeded("finished");
    for state in ["completed", "canceled"] {
        let id = format!("{state}-task-0123456789");
        task(&d, &id, state);
        assert!(found(&d, &id).is_empty(), "{state}");
    }
}

#[test]
fn a_prefix_finds_one_task_or_every_task_it_matches() {
    let d = seeded("prefix");
    task(&d, "12345678-aaaa", "failed");
    assert_eq!(found(&d, "12345678"), ["12345678-aaaa"]);
    task(&d, "12345678-bbbb", "working");
    assert_eq!(
        found(&d, "12345678").len(),
        2,
        "ambiguous: the caller refuses it"
    );
    assert!(found(&d, "nope").is_empty());
}

#[test]
fn the_state_list_matches_what_retry_task_reopens() {
    for state in [
        "failed",
        "rejected",
        "submitted",
        "working",
        "input-required",
        "auth-required",
    ] {
        assert!(RETRYABLE.contains(&format!("'{state}'")), "{state}");
    }
    assert!(!RETRYABLE.contains("'completed'") && !RETRYABLE.contains("'canceled'"));
}
