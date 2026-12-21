//! The v8 -> v9 upgrade: `tasks.size` and the `task_questions` ledger are added, nothing is lost, and a fresh
//! database and an upgraded one have the same shape.
use super::*;
use crate::hub::db::open;
use std::collections::BTreeMap;

fn temp_db(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("a2a-mig9-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    (dir.clone(), dir.join("t.db"))
}

/// What a v8 binary left behind: a fresh database without any v9 object, version 8, and one task.
fn make_v8(path: &Path) {
    drop(open(path).unwrap());
    let conn = Connection::open(path).unwrap();
    crate::hub::migrations_v10::strip_for_tests(&conn);
    conn.execute_batch(
        "DROP INDEX IF EXISTS idx_questions_task; DROP INDEX IF EXISTS idx_questions_context;
         DROP TABLE IF EXISTS task_questions;
         ALTER TABLE tasks DROP COLUMN size;
         PRAGMA user_version = 8;
         PRAGMA foreign_keys = OFF;
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at)
           VALUES ('t-kept', 'c', 'a', 'b', 'working', '[]', '[]', 't', 't');",
    )
    .unwrap();
}

fn shape(conn: &Connection) -> BTreeMap<String, String> {
    let mut st = conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL")
        .unwrap();
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .flatten()
        .map(|(name, sql)| {
            let flat = sql.split_whitespace().collect::<Vec<_>>().join(" ");
            (
                name,
                flat.replace(" ,", ",")
                    .replace("( ", "(")
                    .replace(" )", ")"),
            )
        })
        .collect()
}

#[test]
fn a_v8_database_upgrades_to_v9_keeps_its_rows_and_a_backup() {
    let (dir, path) = temp_db("rows");
    make_v8(&path);
    let conn = open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), SCHEMA_VERSION);
    assert!(has_column(&conn, "tasks", "size"));
    assert!(table_exists(&conn, "task_questions"));
    let kept: (String, Option<String>) = conn
        .query_row(
            "SELECT state, size FROM tasks WHERE id = 't-kept'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        kept,
        ("working".to_string(), None),
        "an old task has no size"
    );
    assert!(
        backup::backup_path(&path, 8).is_file(),
        "the v8 file is kept before it is changed"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_upgraded_database_has_the_shape_of_a_fresh_one() {
    let (dir, path) = temp_db("shape");
    make_v8(&path);
    let upgraded = shape(&open(&path).unwrap());
    let fresh_path = dir.join("fresh.db");
    let fresh = shape(&open(&fresh_path).unwrap());
    assert_eq!(upgraded, fresh);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_upgrade_can_run_again_without_changing_anything() {
    let (dir, path) = temp_db("again");
    make_v8(&path);
    let conn = open(&path).unwrap();
    let before = shape(&conn);
    migrations_v9::upgrade_v8_to_v9(&conn).unwrap();
    assert_eq!(shape(&conn), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_question_row_needs_a_known_state_and_goes_with_its_task() {
    let (dir, path) = temp_db("rules");
    let conn = open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('a', '{}', 't', 't'), ('b', '{}', 't', 't');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c', 't', 't');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, created_at, updated_at) VALUES ('t1', 'c', 'a', 'b', 't', 't');
         INSERT INTO task_questions (task_id, context_id, asked_by, question, asked_at) VALUES ('t1', 'c', 'b', 'q?', 't');",
    )
    .unwrap();
    let bad = conn.execute(
        "UPDATE task_questions SET state = 'maybe' WHERE task_id = 't1'",
        [],
    );
    assert!(bad.is_err(), "an unknown state is refused by the table");
    conn.execute("DELETE FROM tasks WHERE id = 't1'", [])
        .unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM task_questions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0, "questions are deleted with their task");
    let _ = std::fs::remove_dir_all(&dir);
}
