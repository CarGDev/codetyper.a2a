//! Caller binding for claim/update/heartbeat: with an authenticated caller the `agent` argument
//! must match it, and the credential's expiry and session liveness are re-checked on every call;
//! with `Gate::Open` or no credential the legacy behaviour is untouched. Enforced gates come from
//! a signed credential through `authenticate_connection`.
use super::*;
use crate::hub::auth::AuthenticatedCaller;
use crate::hub::auth::test_support::{gate_for, mint};

const DENIED: &str = "denied: argument does not match the authenticated caller";
const EXPIRED: &str = "denied: credential expired";
const NOT_LIVE: &str = "denied: primary session could not be validated";

pub(super) struct Fixture {
    pub(super) hub: Hub,
    pub(super) dir: std::path::PathBuf,
}

pub(super) fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("a2a-bind-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    let hub = Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap();
    Fixture { hub, dir }
}

pub(super) fn run(hub: &Hub, gate: &Gate, tool: &str, v: Value) -> Result<Value, String> {
    hub.call_with_identity(tool, v.as_object().unwrap(), &CallerIdentity::Unknown, gate)
        .unwrap_or_else(|| panic!("no such tool: {tool}"))
}

/// A live session row for the orchestrator, written as the runtime would (legacy open registration).
pub(super) fn live_session(hub: &Hub, session: &str, project: &str) {
    run(
        hub,
        &Gate::Open,
        "register_agent",
        json!({"name": "orchestrator", "sessionId": session, "directory": project}),
    )
    .unwrap();
}

/// A valid signed orchestrator credential for session `s1` in `/p`, with its live session row.
pub(super) fn orchestrator(hub: &Hub) -> Gate {
    live_session(hub, "s1", "/p");
    let now = chrono::Utc::now().timestamp();
    gate_for(&mint("s1", "/p", now, now + 600, "j1"), "", now).unwrap()
}

/// A credential that verified at its issue time but is past its window by the time the hub calls.
pub(super) fn expired_orchestrator(hub: &Hub) -> Gate {
    live_session(hub, "s1", "/p");
    let now = chrono::Utc::now().timestamp();
    let issued = now - 2_000;
    gate_for(&mint("s1", "/p", issued, issued + 600, "j-old"), "", issued).unwrap()
}

pub(super) fn new_task(hub: &Hub, to: &str) -> String {
    let v = run(
        hub,
        &Gate::Open,
        "send_message",
        json!({"from": "orchestrator", "to": to, "text": "t", "directory": "/p"}),
    )
    .unwrap();
    v["id"].as_str().unwrap().to_string()
}

/// Every task row and every event row, for before/after comparison.
pub(super) fn dump(hub: &Hub, id: &str) -> String {
    let events: Vec<String> = {
        let mut st = hub
            .conn
            .prepare("SELECT ts, task_id, context_id, kind, agent, detail FROM events ORDER BY id")
            .unwrap();
        st.query_map([], |r| {
            (0..6)
                .map(|i| {
                    r.get::<_, rusqlite::types::Value>(i)
                        .map(|v| format!("{v:?}"))
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap()
        .map(|row| row.unwrap().join("|"))
        .collect()
    };
    format!("{:?}\n{}", hub.row(id).unwrap(), events.join("\n"))
}

#[test]
fn bind_agent_table() {
    let live = |_: &str, _: &str| true;
    let now = 1_000;
    let some = Gate::Enforced(Some(AuthenticatedCaller::for_test("orchestrator")));
    let none = Gate::Enforced(None);
    assert_eq!(Gate::Open.bind_agent(Some("x"), now, &live), Ok(Some("x")));
    assert_eq!(Gate::Open.bind_agent(None, now, &live), Ok(None));
    assert_eq!(Gate::Open.bind_agent(Some(""), now, &live), Ok(Some("")));
    assert_eq!(
        none.bind_agent(Some("build"), now, &live),
        Ok(Some("build"))
    );
    assert_eq!(none.bind_agent(None, now, &live), Ok(None));
    assert_eq!(some.bind_agent(None, now, &live), Ok(Some("orchestrator")));
    assert_eq!(
        some.bind_agent(Some("orchestrator"), now, &live),
        Ok(Some("orchestrator"))
    );
    let long = "a".repeat(1_000_000);
    let bad = [
        "build",
        "Orchestrator",
        " orchestrator",
        "orchestrator\n",
        "orchestrator\0",
        "",
        &long,
    ];
    for claimed in bad {
        assert_eq!(
            some.bind_agent(Some(claimed), now, &live),
            Err(DENIED.to_string())
        );
    }
}

#[test]
fn bind_agent_rechecks_expiry_and_liveness_before_comparing() {
    let some = Gate::Enforced(Some(AuthenticatedCaller::for_test("orchestrator")));
    let live = |_: &str, _: &str| true;
    let dead = |_: &str, _: &str| false;
    assert_eq!(
        some.bind_agent(Some("orchestrator"), i64::MAX / 2 + 1_000, &live),
        Err(EXPIRED.to_string())
    );
    assert_eq!(
        some.bind_agent(Some("orchestrator"), 5, &dead),
        Err(NOT_LIVE.to_string())
    );
    assert_eq!(some.bind_agent(None, 5, &dead), Err(NOT_LIVE.to_string()));
    assert_eq!(
        some.bind_agent(Some("build"), 5, &dead),
        Err(NOT_LIVE.to_string())
    );
}

#[test]
fn an_orchestrator_connection_cannot_claim_update_or_heartbeat_as_another_agent() {
    let f = fixture("deny");
    let gate = orchestrator(&f.hub);
    let id = new_task(&f.hub, "build");
    let before = dump(&f.hub, &id);
    for (tool, args) in [
        ("claim_task", json!({"id": id, "agent": "build"})),
        (
            "update_task",
            json!({"id": id, "agent": "build", "state": "completed"}),
        ),
        ("heartbeat_task", json!({"id": id, "agent": "build"})),
        ("claim_task", json!({"id": id, "agent": "reviewer"})),
        ("claim_task", json!({"id": id, "agent": 7})),
    ] {
        assert_eq!(
            run(&f.hub, &gate, tool, args),
            Err(DENIED.to_string()),
            "{tool}"
        );
    }
    assert_eq!(
        dump(&f.hub, &id),
        before,
        "a denial must not touch the row or add an event"
    );
}

#[test]
fn an_orchestrator_connection_may_act_as_orchestrator() {
    let f = fixture("allow");
    let gate = orchestrator(&f.hub);
    let id = new_task(&f.hub, "any");
    let claimed = run(
        &f.hub,
        &gate,
        "claim_task",
        json!({"id": id, "agent": "orchestrator"}),
    )
    .unwrap();
    assert_eq!(claimed["status"]["state"], "working");
    assert!(
        run(
            &f.hub,
            &gate,
            "heartbeat_task",
            json!({"id": id, "agent": "orchestrator"})
        )
        .is_ok()
    );
    let done = run(
        &f.hub,
        &gate,
        "update_task",
        json!({"id": id, "agent": "orchestrator", "state": "completed"}),
    )
    .unwrap();
    assert_eq!(done["status"]["state"], "completed");
}

#[test]
fn a_missing_agent_acts_as_the_caller_under_a_credential_and_errors_as_before_without() {
    let f = fixture("absent");
    let id = new_task(&f.hub, "any");
    let claimed = run(
        &f.hub,
        &orchestrator(&f.hub),
        "claim_task",
        json!({"id": id}),
    )
    .unwrap();
    assert_eq!(claimed["status"]["state"], "working");
    for gate in [Gate::Open, Gate::Enforced(None)] {
        assert_eq!(
            run(&f.hub, &gate, "claim_task", json!({"id": id})),
            Err("'agent' is required".into())
        );
    }
}

#[test]
fn without_a_credential_assignees_keep_working() {
    let f = fixture("assignee");
    for gate in [Gate::Open, Gate::Enforced(None)] {
        let id = new_task(&f.hub, "any");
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
                "heartbeat_task",
                json!({"id": id, "agent": "build"})
            )
            .is_ok()
        );
        let done = run(
            &f.hub,
            &gate,
            "update_task",
            json!({"id": id, "agent": "build", "state": "completed"}),
        )
        .unwrap();
        assert_eq!(done["status"]["state"], "completed");
    }
}

#[test]
fn an_expired_credential_is_denied_even_for_the_matching_agent() {
    let f = fixture("expired");
    let gate = expired_orchestrator(&f.hub);
    let id = new_task(&f.hub, "any");
    let before = dump(&f.hub, &id);
    for (tool, args) in [
        ("claim_task", json!({"id": id, "agent": "orchestrator"})),
        ("update_task", json!({"id": id, "agent": "orchestrator"})),
        ("heartbeat_task", json!({"id": id, "agent": "orchestrator"})),
        ("claim_task", json!({"id": id})),
    ] {
        assert_eq!(
            run(&f.hub, &gate, tool, args),
            Err(EXPIRED.to_string()),
            "{tool}"
        );
    }
    assert_eq!(dump(&f.hub, &id), before);
}

#[test]
fn a_dead_session_or_another_project_is_denied() {
    let f = fixture("dead");
    let gate = orchestrator(&f.hub);
    let id = new_task(&f.hub, "any");
    let before = dump(&f.hub, &id);
    f.hub
        .conn
        .execute("UPDATE sessions SET status='stale'", [])
        .unwrap();
    assert_eq!(
        run(
            &f.hub,
            &gate,
            "claim_task",
            json!({"id": id, "agent": "orchestrator"})
        ),
        Err(NOT_LIVE.to_string())
    );
    f.hub.conn.execute("DELETE FROM sessions", []).unwrap();
    live_session(&f.hub, "s1", "/other");
    assert_eq!(
        run(
            &f.hub,
            &gate,
            "heartbeat_task",
            json!({"id": id, "agent": "orchestrator"})
        ),
        Err(NOT_LIVE.to_string())
    );
    assert_eq!(dump(&f.hub, &id), before);
}

#[test]
fn a_revoked_credential_never_becomes_an_authenticated_caller() {
    let now = chrono::Utc::now().timestamp();
    let minted = mint("s1", "/p", now, now + 600, "j-revoked");
    assert!(gate_for(&minted, "j-revoked\n", now).is_err());
    assert!(gate_for(&minted, "other\n", now).is_ok());
}

#[test]
fn eight_racing_claims_have_one_winner_and_the_losers_get_the_unchanged_error() {
    let f = fixture("race");
    let id = new_task(&f.hub, "any");
    let db = f.dir.join("hub.db");
    let agents = f.dir.join("agents");
    let results: Vec<(String, Result<Value, String>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|n| {
                let (db, agents, id) = (db.clone(), agents.clone(), id.clone());
                scope.spawn(move || {
                    let hub = Hub::open(&db, &agents).unwrap();
                    let agent = format!("c{n}");
                    let got = run(
                        &hub,
                        &Gate::Open,
                        "claim_task",
                        json!({"id": id, "agent": agent}),
                    );
                    (agent, got)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let winners: Vec<&String> = results
        .iter()
        .filter(|(_, r)| r.is_ok())
        .map(|(a, _)| a)
        .collect();
    assert_eq!(winners.len(), 1, "{results:?}");
    for (agent, got) in &results {
        if agent != winners[0] {
            assert_eq!(
                got,
                &Err(format!("task {id} is already claimed by '{}'", winners[0]))
            );
        }
    }
}
