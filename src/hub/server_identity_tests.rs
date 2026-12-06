//! `send_message` replies and `cancel_task` under an authenticated caller: the author must be the
//! caller, the credential is re-checked on every call, and requester paths are unchanged.
use super::server_bind_tests::{dump, expired_orchestrator, fixture, new_task, orchestrator, run};
use super::*;

const DENIED: &str = "denied: argument does not match the authenticated caller";
const EXPIRED: &str = "denied: credential expired";
const NOT_LIVE: &str = "denied: primary session could not be validated";

#[test]
fn an_orchestrator_connection_cannot_reply_as_the_assignee() {
    let f = fixture("reply-as");
    let gate = orchestrator(&f.hub);
    let id = new_task(&f.hub, "build");
    let before = dump(&f.hub, &id);
    for from in ["build", "reviewer", "Orchestrator", " orchestrator", ""] {
        let got = run(
            &f.hub,
            &gate,
            "send_message",
            json!({"from": from, "taskId": id, "text": "x"}),
        );
        assert!(got.is_err(), "{from:?}");
    }
    let got = run(
        &f.hub,
        &gate,
        "send_message",
        json!({"from": "build", "taskId": id, "text": "x"}),
    );
    assert_eq!(got, Err(DENIED.to_string()));
    assert_eq!(dump(&f.hub, &id), before);
}

#[test]
fn an_orchestrator_connection_cannot_cancel_as_the_assignee() {
    let f = fixture("cancel-as");
    let gate = orchestrator(&f.hub);
    let id = new_task(&f.hub, "build");
    let before = dump(&f.hub, &id);
    for agent in ["build", "reviewer"] {
        let got = run(
            &f.hub,
            &gate,
            "cancel_task",
            json!({"id": id, "agent": agent}),
        );
        assert_eq!(got, Err(DENIED.to_string()), "{agent}");
    }
    assert_eq!(dump(&f.hub, &id), before);
}

#[test]
fn requester_paths_still_work_for_the_authenticated_orchestrator() {
    let f = fixture("requester");
    let gate = orchestrator(&f.hub);
    let (t1, t2) = (new_task(&f.hub, "build"), new_task(&f.hub, "build"));
    let reply = run(
        &f.hub,
        &gate,
        "send_message",
        json!({"from": "orchestrator", "taskId": t1, "text": "again"}),
    )
    .unwrap();
    assert_eq!(reply["status"]["state"], "submitted");
    let cancelled = run(
        &f.hub,
        &gate,
        "cancel_task",
        json!({"id": t2, "agent": "orchestrator"}),
    )
    .unwrap();
    assert_eq!(cancelled["status"]["state"], "canceled");
    let created = run(
        &f.hub,
        &gate,
        "send_message",
        json!({"from": "orchestrator", "to": "build", "text": "n", "directory": "/p"}),
    );
    assert!(created.is_ok());
}

#[test]
fn an_expired_or_dead_credential_is_denied_on_reply_and_cancel() {
    let f = fixture("stale-cred");
    let expired = expired_orchestrator(&f.hub);
    let id = new_task(&f.hub, "build");
    let before = dump(&f.hub, &id);
    let reply = json!({"from": "orchestrator", "taskId": id, "text": "x"});
    assert_eq!(
        run(&f.hub, &expired, "send_message", reply),
        Err(EXPIRED.to_string())
    );
    assert_eq!(
        run(
            &f.hub,
            &expired,
            "cancel_task",
            json!({"id": id, "agent": "orchestrator"})
        ),
        Err(EXPIRED.to_string())
    );
    let gate = orchestrator(&f.hub);
    f.hub
        .conn
        .execute("UPDATE sessions SET status='stale'", [])
        .unwrap();
    let reply = json!({"from": "build", "taskId": id, "text": "x"});
    assert_eq!(
        run(&f.hub, &gate, "send_message", reply),
        Err(NOT_LIVE.to_string())
    );
    assert_eq!(
        run(
            &f.hub,
            &gate,
            "cancel_task",
            json!({"id": id, "agent": "build"})
        ),
        Err(NOT_LIVE.to_string())
    );
    assert_eq!(dump(&f.hub, &id), before);
}
