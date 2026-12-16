use super::*;
use crate::hub::db::open;

fn db(name: &str) -> Connection {
    let dir = std::env::temp_dir().join(format!("a2a-artifacts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("t.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('o','{}','t','t'), ('w','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, created_at, updated_at) VALUES ('t1','c','o','w','t','t');",
    )
    .unwrap();
    conn
}

fn publish(conn: &Connection, entries: Value) -> usize {
    conn.execute(
        "UPDATE tasks SET artifacts = ? WHERE id = 't1'",
        [entries.to_string()],
    )
    .unwrap();
    sync(
        conn,
        "t1",
        &Origin {
            agent: Some("w"),
            ..Origin::default()
        },
    )
    .unwrap()
}

#[test]
fn publishing_the_same_name_again_adds_a_version_and_keeps_the_earlier_one_readable() {
    let conn = db("versions");
    let first = json!({ "artifactId": "v1", "name": "report", "parts": [{ "text": "draft" }], "createdAt": "2026-01-01T00:00:00.000Z" });
    assert_eq!(publish(&conn, json!([first])), 1);
    let second = json!({ "artifactId": "v2", "name": "report", "description": "final", "parts": [{ "text": "final text" }, { "data": { "rows": 3 } }], "createdAt": "2026-01-02T00:00:00.000Z" });
    assert_eq!(
        publish(&conn, json!([first, second])),
        1,
        "only the new entry is a new version"
    );
    assert_eq!(
        publish(&conn, json!([first, second])),
        0,
        "running it again adds nothing"
    );
    let listed = list(&conn, "t1").unwrap();
    assert_eq!(
        (
            listed.len(),
            listed[0]["versions"].clone(),
            listed[0]["currentVersionId"].clone()
        ),
        (1, json!(2), json!("v2"))
    );
    let current = get(&conn, "t1", "report", None).unwrap().unwrap();
    assert_eq!(
        current["parts"],
        json!([{ "text": "final text" }, { "data": { "rows": 3 } }]),
        "a part that is not text comes back whole"
    );
    assert_eq!(current["version"]["previousVersionId"], "v1");
    let earlier = get(&conn, "t1", "report", Some(1)).unwrap().unwrap();
    assert_eq!(
        earlier["parts"],
        json!([{ "text": "draft" }]),
        "an earlier version is never overwritten"
    );
    assert_ne!(
        earlier["version"]["checksum"],
        current["version"]["checksum"]
    );
    assert_eq!(get(&conn, "t1", "report", Some(9)).unwrap(), None);
    assert_eq!(get(&conn, "t1", "missing", None).unwrap(), None);
}

#[test]
fn artifacts_written_before_the_tables_existed_are_filled_in_once() {
    let conn = db("backfill");
    conn.execute(
        "UPDATE tasks SET artifacts = ? WHERE id = 't1'",
        [json!([{ "name": "old", "parts": [{ "text": "x" }] }, "not an object"]).to_string()],
    )
    .unwrap();
    assert_eq!(
        sync_all(&conn).unwrap(),
        1,
        "an entry without an id gets one; a malformed entry is skipped, not fatal"
    );
    assert_eq!(sync_all(&conn).unwrap(), 0);
    let who: Option<String> = conn
        .query_row(
            "SELECT created_by_agent_id FROM artifact_versions",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        who, None,
        "nobody is invented as the author of an old artifact"
    );
}
