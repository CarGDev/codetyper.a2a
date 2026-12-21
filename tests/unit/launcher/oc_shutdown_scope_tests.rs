use super::{project_live_sessions, retire_sessions};
use crate::hub::db;

const FOLDER_ONE: &str = "/nonexistent/a2a-shutdown-one";
const FOLDER_TWO: &str = "/nonexistent/a2a-shutdown-two";

fn insert_live(conn: &rusqlite::Connection, session: &str, folder: &str) {
    conn.execute(
        "INSERT INTO sessions (agent, directory, session_id, backend, created_at) VALUES ('orchestrator', ?, ?, NULL, 't')",
        rusqlite::params![folder, session],
    )
    .unwrap();
}

fn status_of(conn: &rusqlite::Connection, session: &str) -> String {
    conn.query_row(
        "SELECT status FROM sessions WHERE session_id = ?",
        [session],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn shutdown_retires_only_the_sessions_of_its_own_project() {
    let dir = std::env::temp_dir().join(format!("a2a-oc-shutdown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = db::open(&dir.join("hub.db")).unwrap();
    db::ensure_agent(&conn, "orchestrator").unwrap();
    insert_live(&conn, "ses-one", FOLDER_ONE);
    insert_live(&conn, "ses-two", FOLDER_TWO);

    let mine = project_live_sessions(&conn, FOLDER_ONE);
    assert_eq!(mine.len(), 1);
    retire_sessions(&conn, &mine);

    assert_eq!(status_of(&conn, "ses-one"), "ended");
    assert_eq!(status_of(&conn, "ses-two"), "live");
    let _ = std::fs::remove_dir_all(&dir);
}
