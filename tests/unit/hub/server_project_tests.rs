//! Under an authenticated credential a task of another project is out of reach: replying,
//! cancelling, claiming, updating and renewing compare the task's project with the credential's.
use super::server_bind_tests::{dump, fixture, live_session, run};
use super::*;
use crate::hub::auth::test_support::{gate_for, mint};

const OTHER_PROJECT: &str = "denied: task belongs to another project";

/// A folder that is a git toplevel (a `.git` directory is enough for `git rev-parse` to refuse it,
/// so the folder counts as a plain path) and one outside git: both only match their exact path.
pub(super) fn project(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("a2a-proj-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.to_string_lossy().into_owned()
}

pub(super) fn credential_for(hub: &Hub, project: &str) -> Gate {
    live_session(hub, "s1", project);
    let now = chrono::Utc::now().timestamp();
    gate_for(&mint("s1", project, now, now + 600, "j-proj"), "", now).unwrap()
}

pub(super) fn task_in(hub: &Hub, to: &str, project: &str) -> String {
    let v = run(
        hub,
        &Gate::Open,
        "send_message",
        json!({"from": "orchestrator", "to": to, "text": "t", "directory": project}),
    )
    .unwrap();
    v["id"].as_str().unwrap().to_string()
}

#[test]
fn a_credential_cannot_reply_cancel_claim_update_or_heartbeat_in_another_project() {
    let f = fixture("cross");
    let (a, b) = (project("a"), project("b"));
    let gate = credential_for(&f.hub, &a);
    let theirs = task_in(&f.hub, "any", &b);
    let before = dump(&f.hub, &theirs);
    for (tool, args) in [
        (
            "send_message",
            json!({"from": "orchestrator", "taskId": theirs, "text": "x"}),
        ),
        (
            "cancel_task",
            json!({"id": theirs, "agent": "orchestrator"}),
        ),
        ("claim_task", json!({"id": theirs, "agent": "orchestrator"})),
        (
            "update_task",
            json!({"id": theirs, "agent": "orchestrator"}),
        ),
        (
            "heartbeat_task",
            json!({"id": theirs, "agent": "orchestrator"}),
        ),
    ] {
        assert_eq!(
            run(&f.hub, &gate, tool, args),
            Err(OTHER_PROJECT.to_string()),
            "{tool}"
        );
    }
    assert_eq!(dump(&f.hub, &theirs), before);
}

#[test]
fn the_same_project_and_rows_without_a_directory_are_allowed() {
    let f = fixture("same");
    let a = project("same-a");
    let gate = credential_for(&f.hub, &a);
    let mine = task_in(&f.hub, "build", &a);
    assert!(
        run(
            &f.hub,
            &gate,
            "send_message",
            json!({"from": "orchestrator", "taskId": mine, "text": "x"})
        )
        .is_ok()
    );
    let legacy = task_in(&f.hub, "build", &a);
    f.hub
        .conn
        .execute(
            "UPDATE tasks SET directory = NULL, from_directory = NULL WHERE id = ?",
            [&legacy],
        )
        .unwrap();
    assert!(
        run(
            &f.hub,
            &gate,
            "cancel_task",
            json!({"id": legacy, "agent": "orchestrator"})
        )
        .is_ok()
    );
}

#[test]
fn open_and_enforced_none_ignore_the_project_of_the_row() {
    let f = fixture("open");
    let b = project("open-b");
    for gate in [Gate::Open, Gate::Enforced(None)] {
        let id = task_in(&f.hub, "any", &b);
        assert!(
            run(
                &f.hub,
                &gate,
                "claim_task",
                json!({"id": id, "agent": "build"})
            )
            .is_ok()
        );
        assert!(
            run(
                &f.hub,
                &gate,
                "send_message",
                json!({"from": "build", "taskId": id, "text": "x"})
            )
            .is_ok()
        );
    }
}
