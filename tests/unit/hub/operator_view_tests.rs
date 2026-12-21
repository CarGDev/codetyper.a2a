use super::*;
use crate::hub::db::open;

#[test]
fn the_view_lists_open_questions_whole_and_a_tasks_attempts_and_cleans_agent_text() {
    let dir = std::env::temp_dir().join(format!("a2a-opview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let conn = open(&dir.join("t.db")).unwrap();
    conn.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('o','{}','t','t'), ('w','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c','t','t');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, created_at, updated_at) VALUES ('task-0001-x','c','o','w','input-required','t','t');
         INSERT INTO task_questions (task_id, context_id, asked_by, question, asked_at, authority, options, recommended)
           VALUES ('task-0001-x','c','w','Use token=hunter2secret or \u{1b}[31mask?','t','human','[{\"id\":\"a\",\"label\":\"Ask\"}]','a');
         INSERT INTO task_questions (task_id, context_id, asked_by, question, asked_at, state, answer) VALUES ('task-0001-x','c','w','old?','t','answered','yes');",
    )
    .unwrap();
    executions::ensure_current(&conn, "task-0001-x").unwrap();
    let open_only = render(&collect(&conn, false, None).unwrap());
    assert!(
        open_only.contains("QUESTIONS (1)")
            && open_only.contains("decides: human")
            && open_only.contains("- [a] Ask (recommended)"),
        "{open_only}"
    );
    assert!(
        !open_only.contains("hunter2secret") && !open_only.contains('\u{1b}'),
        "{open_only}"
    );
    let one_task = render(&collect(&conn, false, Some("task-0001-x")).unwrap());
    assert!(
        one_task.contains("QUESTIONS (2)")
            && one_task.contains("answer: yes")
            && one_task.contains("attempt 1"),
        "{one_task}"
    );
    assert!(parse(&["--nope".to_string()]).is_err());
    let metrics = crate::store::metrics::collect(&conn, "2000-01-01T00:00:00.000Z").unwrap();
    assert_eq!(metrics["questions"]["byState"]["open"], 1);
    assert_eq!(
        metrics["usage"]["estimatedCostMicroUsd"],
        Value::Null,
        "no reported cost is unavailable, not zero"
    );
    assert_eq!(metrics["agents"][0]["agent"], "w");
    let shown = render_metrics(&metrics, 24);
    assert!(
        shown.contains("QUESTIONS") && shown.contains("estimatedCostMicroUsd: unavailable"),
        "{shown}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
