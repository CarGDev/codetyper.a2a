//! `register_agent` and the primary's session row: under an enforced gate only the authenticated
//! primary may write it, for its own credential's session and project; `Gate::Open` is unchanged.
use super::*;
use crate::hub::auth::AuthenticatedCaller;
use crate::hub::server::server_sessions::NO_SESSION_NOTE;

const DENIED: &str = "denied: the primary agent session is registered by the runtime";

fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-register-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

/// The primary is a signed credential (so expiry and revocation really run); any other caller
/// cannot be signed (the verifier only accepts the primary) and is built for the string logic.
fn caller(agent: &str) -> Gate {
    if agent == "orchestrator" {
        return credential(chrono::Utc::now().timestamp());
    }
    Gate::Enforced(Some(AuthenticatedCaller::for_test(agent)))
}

fn register(hub: &Hub, gate: &Gate, v: Value) -> Result<Value, String> {
    hub.call_with_identity(
        "register_agent",
        v.as_object().unwrap(),
        &CallerIdentity::Unknown,
        gate,
    )
    .expect("tool exists")
}

/// Every column of every `sessions` and `agents` row, for before/after comparison.
fn dump(hub: &Hub) -> String {
    let mut out = String::new();
    for sql in [
        "SELECT agent, directory, session_id, status, backend, created_at, last_seen_at FROM sessions ORDER BY 1, 2, 3",
        "SELECT name, card, status, created_at, updated_at FROM agents ORDER BY 1",
    ] {
        let mut st = hub.conn.prepare(sql).unwrap();
        let n = st.column_count();
        let rows = st
            .query_map([], |r| {
                (0..n)
                    .map(|i| {
                        r.get::<_, rusqlite::types::Value>(i)
                            .map(|v| format!("{v:?}"))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap();
        for row in rows {
            out.push_str(&row.unwrap().join("|"));
            out.push('\n');
        }
    }
    out
}

fn sessions_of(hub: &Hub, agent: &str) -> Vec<(String, String, String)> {
    let mut st = hub
        .conn
        .prepare("SELECT directory, session_id, status FROM sessions WHERE agent = ? ORDER BY 1, 2")
        .unwrap();
    st.query_map([agent], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn orch(session: &str, dir: &str) -> Value {
    json!({"name": "orchestrator", "sessionId": session, "directory": dir})
}

#[test]
fn gate_open_registration_is_unchanged() {
    let h = hub("golden");
    let card = register(
        &h,
        &Gate::Open,
        json!({"name": "orchestrator", "description": "d", "sessionId": "fake", "directory": "/p"}),
    )
    .unwrap();
    assert_eq!(
        card.to_string(),
        r#"{"name":"orchestrator","description":"d","skills":[],"tags":[],"source":"registered"}"#
    );
    assert_eq!(
        sessions_of(&h, "orchestrator"),
        vec![("/p".into(), "fake".into(), "live".into())]
    );
    assert_eq!(
        register(&h, &Gate::Open, json!({})),
        Err("'name' is required".into())
    );
    assert!(register(&h, &Gate::Open, orch("s2", "/p")).is_ok());
    assert_eq!(
        sessions_of(&h, "orchestrator"),
        vec![
            ("/p".into(), "fake".into(), "stale".into()),
            ("/p".into(), "s2".into(), "live".into())
        ]
    );
}

#[test]
fn spellings_of_the_primary_name_and_foreign_sessions_are_denied_and_change_nothing() {
    let h = hub("fake");
    let before = dump(&h);
    let spellings = [
        "Orchestrator",
        " orchestrator",
        "orchestrator\n",
        "orchestrator\0",
        "ORCHESTRATOR ",
    ];
    for gate in [
        Gate::Enforced(None),
        caller("orchestrator"),
        caller("build"),
    ] {
        for name in spellings {
            let got = register(
                &h,
                &gate,
                json!({"name": name, "sessionId": "s1", "directory": "/p"}),
            );
            assert_eq!(got, Err(DENIED.to_string()), "{name:?}");
        }
        assert_eq!(
            register(&h, &gate, orch("evil", "/p")),
            Err(DENIED.to_string())
        );
        assert_eq!(
            register(&h, &gate, orch("s1", "/elsewhere")),
            Err(DENIED.to_string())
        );
        assert_eq!(
            register(&h, &gate, orch("s1", "/p/../q")),
            Err(DENIED.to_string())
        );
    }
    assert_eq!(dump(&h), before);
}

#[test]
fn an_unrelated_very_long_name_is_not_mistaken_for_the_primary() {
    let h = hub("long");
    let long = "o".repeat(100_000);
    assert!(register(&h, &Gate::Enforced(None), json!({"name": long})).is_ok());
}

#[test]
fn a_denial_leaves_the_tables_byte_identical() {
    let h = hub("untouched");
    let gate = Gate::Enforced(None);
    let before = dump(&h);
    for v in [
        orch("s1", "/p"),
        orch("evil", "/p"),
        json!({"name": "orchestrator"}),
        json!({"name": "Orchestrator", "description": "x"}),
    ] {
        assert_eq!(register(&h, &gate, v), Err(DENIED.to_string()));
    }
    assert_eq!(dump(&h), before);
    let other = caller("orchestrator");
    for v in [
        orch("evil", "/p"),
        orch("s1", "/other"),
        json!({"name": "orchestrator"}),
        json!({"name": "orchestrator", "sessionId": "s1"}),
    ] {
        assert_eq!(register(&h, &other, v), Err(DENIED.to_string()));
    }
    assert_eq!(dump(&h), before);
    assert_eq!(
        register(&h, &caller("build"), orch("s1", "/p")),
        Err(DENIED.to_string())
    );
    assert_eq!(dump(&h), before);
}

#[test]
fn the_authenticated_primary_may_register_its_own_session() {
    let h = hub("legit");
    let gate = caller("orchestrator");
    assert!(register(&h, &gate, orch("s1", "/p")).is_ok());
    assert_eq!(
        sessions_of(&h, "orchestrator"),
        vec![("/p".into(), "s1".into(), "live".into())]
    );
    assert!(h.session_live("s1", "/p"));
    assert!(!h.session_live("evil", "/p"));
}

#[test]
fn other_agent_names_are_unchanged_under_an_enforced_gate() {
    let h = hub("others");
    for gate in [
        Gate::Enforced(None),
        caller("orchestrator"),
        caller("build"),
    ] {
        let card = register(
            &h,
            &gate,
            json!({"name": "build", "sessionId": "b1", "directory": "/p"}),
        )
        .unwrap();
        assert_eq!(card["name"], "build");
        assert!(
            register(
                &h,
                &gate,
                json!({"name": "orchestrator2", "sessionId": "x", "directory": "/p"})
            )
            .is_ok()
        );
        assert!(register(&h, &gate, json!({"name": "gentle-orchestrator"})).is_ok());
    }
    assert_eq!(
        sessions_of(&h, "build"),
        vec![("/p".into(), "b1".into(), "live".into())]
    );
}

#[test]
fn a_fake_row_cannot_make_a_stolen_credential_live() {
    let h = hub("steal");
    let attacker = Gate::Enforced(None);
    assert_eq!(
        register(&h, &attacker, orch("s1", "/p")),
        Err(DENIED.to_string())
    );
    assert!(!h.session_live("s1", "/p"));
}

#[test]
fn a_denied_registration_leaves_a_real_live_primary_row_unchanged() {
    let h = hub("live-row");
    register(&h, &Gate::Open, orch("real", "/p")).unwrap();
    assert!(h.session_live("real", "/p"));
    let before = dump(&h);
    for gate in [Gate::Enforced(None), caller("build")] {
        for v in [
            orch("evil", "/p"),
            orch("real", "/p"),
            orch("real", "/other"),
        ] {
            assert_eq!(register(&h, &gate, v), Err(DENIED.to_string()));
        }
    }
    assert_eq!(dump(&h), before);
    assert!(h.session_live("real", "/p"));
}

/// A signed orchestrator credential (session `s1`, project `/p`) with no session row yet, verified
/// at `issued` and valid for ten minutes after it.
fn credential(issued: i64) -> Gate {
    use crate::hub::auth::test_support::{gate_for, mint};
    gate_for(&mint("s1", "/p", issued, issued + 600, "j-reg"), "", issued).unwrap()
}

#[test]
fn a_valid_credential_registers_its_first_session_but_not_after_it_expired_or_was_retired() {
    let h = hub("recheck");
    let now = chrono::Utc::now().timestamp();
    let before = dump(&h);
    let expired = credential(now - 2_000);
    assert_eq!(
        register(&h, &expired, orch("s1", "/p")),
        Err("denied: credential expired".to_string())
    );
    assert_eq!(dump(&h), before);

    let gate = credential(now);
    assert!(
        register(&h, &gate, orch("s1", "/p")).is_ok(),
        "first registration"
    );
    assert!(
        register(&h, &gate, orch("s1", "/p")).is_ok(),
        "refresh while live"
    );
    h.conn
        .execute("UPDATE sessions SET status='stale'", [])
        .unwrap();
    let retired = dump(&h);
    assert_eq!(
        register(&h, &gate, orch("s1", "/p")),
        Err("denied: primary session retired; start a new session".to_string())
    );
    assert_eq!(dump(&h), retired, "a retired session is not revived");
    assert!(!h.session_live("s1", "/p"));
}

#[test]
fn a_credential_for_another_project_cannot_register_here() {
    let h = hub("project");
    let gate = credential(chrono::Utc::now().timestamp());
    let before = dump(&h);
    assert_eq!(
        register(&h, &gate, orch("s1", "/other")),
        Err(DENIED.to_string())
    );
    assert_eq!(dump(&h), before);
}

#[test]
fn names_with_invisible_format_characters_are_refused_under_an_enforced_gate() {
    let h = hub("format");
    let before = dump(&h);
    for name in [
        "orche\u{200B}strator",
        "build\u{FEFF}",
        "\u{202E}build",
        "a\u{2060}b",
    ] {
        for gate in [Gate::Enforced(None), caller("build")] {
            let got = register(&h, &gate, json!({"name": name}));
            assert_eq!(
                got,
                Err("denied: invalid agent name".to_string()),
                "{name:?}"
            );
        }
        assert!(
            register(&h, &Gate::Open, json!({"name": name})).is_ok(),
            "Open is unchanged"
        );
    }
    assert_ne!(dump(&h), before);
}

fn register_as(
    hub: &Hub,
    gate: &Gate,
    identity: &CallerIdentity,
    v: Value,
) -> Result<Value, String> {
    hub.call_with_identity("register_agent", v.as_object().unwrap(), identity, gate)
        .expect("tool exists")
}

fn register_with_identity(hub: &Hub, identity: &CallerIdentity, v: Value) -> Result<Value, String> {
    register_as(hub, &Gate::Open, identity, v)
}

#[test]
fn a_registration_without_a_session_argument_records_the_transport_session() {
    let h = hub("identity-session");
    let identity = CallerIdentity::from_transport(Some("opencode"), Some("transport-s".into()));
    assert!(
        register_with_identity(&h, &identity, json!({"name": "build", "directory": "/p"})).is_ok()
    );
    assert_eq!(
        sessions_of(&h, "build"),
        vec![("/p".into(), "transport-s".into(), "live".into())]
    );
}

#[test]
fn the_session_argument_wins_over_the_transport_session() {
    let h = hub("argument-wins");
    let identity = CallerIdentity::from_transport(Some("opencode"), Some("transport-s".into()));
    assert!(
        register_with_identity(
            &h,
            &identity,
            json!({"name": "build", "sessionId": "arg-s", "directory": "/p"})
        )
        .is_ok()
    );
    assert_eq!(
        sessions_of(&h, "build"),
        vec![("/p".into(), "arg-s".into(), "live".into())]
    );
}

#[test]
fn a_registration_with_no_session_anywhere_succeeds_card_only_with_a_visible_note() {
    let h = hub("no-session");
    let result = register_with_identity(
        &h,
        &CallerIdentity::Unknown,
        json!({"name": "build", "directory": "/p"}),
    )
    .unwrap();
    assert_eq!(result["note"], json!(NO_SESSION_NOTE));
    assert!(sessions_of(&h, "build").is_empty());
    let stored: String = h
        .conn
        .query_row("SELECT card FROM agents WHERE name = 'build'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(!stored.contains("note"), "the note is returned, not stored");
}

#[test]
fn a_recorded_session_carries_no_note() {
    let h = hub("recorded-no-note");
    let result = register_with_identity(
        &h,
        &CallerIdentity::Unknown,
        json!({"name": "build", "sessionId": "s1", "directory": "/p"}),
    )
    .unwrap();
    assert!(result.get("note").is_none());
}

#[test]
fn a_registration_without_a_directory_keeps_its_card_and_writes_no_session() {
    let h = hub("no-dir-card");
    let identity = CallerIdentity::from_transport(Some("opencode"), Some("transport-s".into()));
    assert!(register_with_identity(&h, &identity, json!({"name": "build"})).is_ok());
    assert!(sessions_of(&h, "build").is_empty());
}

#[test]
fn an_enforced_primary_registers_the_identity_session_its_credential_holds() {
    let h = hub("enforced-identity");
    let now = chrono::Utc::now().timestamp();
    let gate = credential(now);
    let identity = CallerIdentity::from_transport(Some("opencode"), Some("s1".into()));
    assert!(
        register_as(
            &h,
            &gate,
            &identity,
            json!({"name": "orchestrator", "directory": "/p"})
        )
        .is_ok()
    );
    assert_eq!(
        sessions_of(&h, "orchestrator"),
        vec![("/p".into(), "s1".into(), "live".into())]
    );
}

#[test]
fn an_enforced_primary_with_a_foreign_identity_session_is_denied_and_changes_nothing() {
    let h = hub("enforced-foreign");
    let now = chrono::Utc::now().timestamp();
    let gate = credential(now);
    let before = dump(&h);
    let identity = CallerIdentity::from_transport(Some("opencode"), Some("other".into()));
    assert_eq!(
        register_as(
            &h,
            &gate,
            &identity,
            json!({"name": "orchestrator", "directory": "/p"})
        ),
        Err(DENIED.to_string())
    );
    assert_eq!(dump(&h), before);
    assert_eq!(dump(&h), before);
}

#[test]
fn an_enforced_primary_with_no_identity_session_is_denied_and_changes_nothing() {
    let h = hub("enforced-unknown");
    let now = chrono::Utc::now().timestamp();
    let gate = credential(now);
    let before = dump(&h);
    assert_eq!(
        register_as(
            &h,
            &gate,
            &CallerIdentity::Unknown,
            json!({"name": "orchestrator", "directory": "/p"})
        ),
        Err(DENIED.to_string())
    );
    assert_eq!(dump(&h), before);
}
