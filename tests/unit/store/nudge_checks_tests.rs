use super::*;
use crate::hub::db::open;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn db(name: &str) -> Connection {
    let dir = std::env::temp_dir().join(format!("a2a-nudge-checks-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("t.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('o','{}','t','t'), ('w','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');",
    )
    .unwrap();
    conn
}

fn task(conn: &Connection, id: &str, state: &str, directory: &str) {
    conn.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, directory, created_at, updated_at) VALUES (?, 'c', 'o', 'w', ?, ?, 't', 't')",
        [id, state, directory],
    )
    .unwrap();
}

#[test]
fn an_open_task_in_the_same_folder_keeps_the_tab() {
    let conn = db("same-folder");
    let src = format!("{ROOT}/src");
    task(&conn, "t1", "completed", &src);
    assert!(
        !has_pending_tasks_for(&conn, "w", &src).unwrap(),
        "only a finished task"
    );
    task(&conn, "t2", "working", &src);
    assert!(has_pending_tasks_for(&conn, "w", &src).unwrap());
    assert!(
        !has_pending_tasks_for(&conn, "o", &src).unwrap(),
        "another agent's work does not count"
    );
}

#[test]
fn an_open_task_in_another_folder_of_the_same_project_keeps_the_tab() {
    let conn = db("same-project");
    task(&conn, "t1", "input-required", &format!("{ROOT}/tests"));
    assert!(has_pending_tasks_for(&conn, "w", &format!("{ROOT}/src")).unwrap());
}

#[test]
fn an_open_task_in_another_project_does_not_keep_the_tab() {
    let conn = db("other-project");
    let elsewhere = std::env::temp_dir().join(format!("a2a-not-a-repo-{}", std::process::id()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    task(&conn, "t1", "working", &elsewhere.display().to_string());
    assert!(!has_pending_tasks_for(&conn, "w", &format!("{ROOT}/src")).unwrap());
    let _ = std::fs::remove_dir_all(&elsewhere);
}
