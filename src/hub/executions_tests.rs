use super::*;
use crate::hub::db::open;

fn db(name: &str) -> Connection {
    let dir = std::env::temp_dir().join(format!("a2a-exec-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("t.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('orchestrator','{}','t','t'), ('build','{}','t','t'), ('fixer','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, created_at, updated_at) VALUES ('t1','c','orchestrator','build','submitted','t','t');",
    )
    .unwrap();
    conn
}

#[test]
fn the_first_attempt_is_opened_once_and_follows_the_task() {
    let conn = db("first");
    let first = ensure_current(&conn, "t1").unwrap();
    assert_eq!(
        ensure_current(&conn, "t1").unwrap(),
        first,
        "opening twice is the same attempt"
    );
    assert_eq!(
        (first.attempt, first.state.as_str(), first.reason.as_str()),
        (1, "queued", INITIAL)
    );
    conn.execute(
        "UPDATE tasks SET state='working', updated_at='t2' WHERE id='t1'",
        [],
    )
    .unwrap();
    assert_eq!(current(&conn, "t1").unwrap().unwrap().state, "running");
}

#[test]
fn a_new_attempt_releases_the_old_one_which_stays_for_auditing() {
    let conn = db("next");
    let first = ensure_current(&conn, "t1").unwrap();
    conn.execute("UPDATE tasks SET state='working' WHERE id='t1'", [])
        .unwrap();
    let second = open_next(&conn, "t1", "fixer", REASSIGN).unwrap();
    assert_eq!((second.attempt, second.agent.as_str()), (2, "fixer"));
    let all = history(&conn, "t1").unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(
        (all[0]["id"].as_str(), all[0]["state"].as_str()),
        (Some(first.id.as_str()), Some("released"))
    );
    assert_eq!(used(&conn, "t1").unwrap(), (0, 1));
    open_next(&conn, "t1", "fixer", RETRY).unwrap();
    assert_eq!(used(&conn, "t1").unwrap(), (1, 1));
}

#[test]
fn the_fence_refuses_a_stale_attempt_and_a_foreign_session() {
    let conn = db("fence");
    let first = ensure_current(&conn, "t1").unwrap();
    bind_session(&conn, "t1", "ses-old", Some("claude")).unwrap();
    assert!(check_fence(&conn, "t1", Some(&first.id), Some("ses-old")).is_ok());
    assert!(
        check_fence(&conn, "t1", None, None).is_ok(),
        "a caller the transport cannot identify is not refused for that"
    );
    assert!(
        check_fence(&conn, "t1", None, Some("ses-other"))
            .unwrap_err()
            .contains("another session")
    );
    let second = open_next(&conn, "t1", "build", RETRY).unwrap();
    assert!(
        check_fence(&conn, "t1", Some(&first.id), None)
            .unwrap_err()
            .contains("stale execution")
    );
    assert!(
        check_fence(&conn, "t1", Some(&second.id), Some("ses-old")).is_ok(),
        "the new attempt has no session yet"
    );
    bind_session(&conn, "t1", "ses-new", None).unwrap();
    assert!(
        check_fence(&conn, "t1", None, Some("ses-old"))
            .unwrap_err()
            .contains("stale execution")
    );
    assert_eq!(tasks_of_session(&conn, "ses-new").unwrap(), ["t1"]);
    assert!(tasks_of_session(&conn, "ses-old").unwrap().is_empty());
}
