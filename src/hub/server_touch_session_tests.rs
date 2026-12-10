//! `touch_session`: an authenticated call revives its own session row to `status = 'live'` so a long-lived
//! requester is never seen as dead just because something else (e.g. `oc` stopping) ended every session row.
use super::*;

fn hub(name: &str) -> Hub {
    let dir = std::env::temp_dir().join(format!("a2a-touch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("agents")).unwrap();
    Hub::open(&dir.join("hub.db"), &dir.join("agents")).unwrap()
}

fn insert_session(hub: &Hub, agent: &str, dir: &str, session: &str, status: &str) {
    hub.conn
        .execute(
            "INSERT OR IGNORE INTO agents (name, card, status, created_at, updated_at) VALUES (?, '{}', 'active', 't', 't')",
            [agent],
        )
        .unwrap();
    hub.conn
        .execute(
            "INSERT INTO sessions (agent, directory, session_id, status, created_at, last_seen_at) VALUES (?, ?, ?, ?, 't', 't')",
            rusqlite::params![agent, dir, session, status],
        )
        .unwrap();
}

fn status_of(hub: &Hub, session: &str) -> String {
    hub.conn
        .query_row(
            "SELECT status FROM sessions WHERE session_id = ?",
            [session],
            |r| r.get(0),
        )
        .unwrap()
}

fn call(hub: &Hub, identity: &CallerIdentity) {
    hub.call_with_identity(
        "list_agents",
        &serde_json::Map::new(),
        identity,
        &Gate::Open,
    );
}

#[test]
fn a_call_with_a_known_session_revives_its_own_ended_row() {
    let hub = hub("revive");
    insert_session(&hub, "orchestrator", "/proj", "sess-1", "ended");
    call(
        &hub,
        &CallerIdentity::from_transport(Some("opencode"), Some("sess-1".to_string())),
    );
    assert_eq!(status_of(&hub, "sess-1"), "live");
}

#[test]
fn a_call_never_revives_a_different_sessions_row() {
    let hub = hub("scoped");
    insert_session(&hub, "orchestrator", "/proj", "sess-1", "stale");
    insert_session(&hub, "orchestrator", "/proj", "sess-2", "stale");
    call(
        &hub,
        &CallerIdentity::from_transport(Some("opencode"), Some("sess-1".to_string())),
    );
    assert_eq!(status_of(&hub, "sess-1"), "live");
    assert_eq!(
        status_of(&hub, "sess-2"),
        "stale",
        "another session id is never touched"
    );
}

#[test]
fn an_unknown_identity_touches_nothing() {
    let hub = hub("unknown");
    insert_session(&hub, "orchestrator", "/proj", "sess-1", "ended");
    call(&hub, &CallerIdentity::Unknown);
    assert_eq!(status_of(&hub, "sess-1"), "ended");
}

#[test]
fn a_known_identity_with_no_session_id_touches_nothing() {
    let hub = hub("no-session");
    insert_session(&hub, "orchestrator", "/proj", "sess-1", "ended");
    call(
        &hub,
        &CallerIdentity::from_transport(Some("opencode"), None),
    );
    assert_eq!(status_of(&hub, "sess-1"), "ended");
}

#[test]
fn a_session_id_that_matches_no_row_is_a_harmless_no_op() {
    let hub = hub("no-row");
    call(
        &hub,
        &CallerIdentity::from_transport(Some("opencode"), Some("no-such-session".to_string())),
    );
    // no panic, nothing to assert beyond: the call above completed
}
