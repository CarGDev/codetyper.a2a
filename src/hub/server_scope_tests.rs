//! Project scope under a credential: creating, linking (`blockedBy`, `referenceTaskIds`) and
//! registering sessions never reach into another project. Projects are real folders, including
//! `git init` repositories, so `same_project` runs its git-toplevel rule.
use super::server_bind_tests::{fixture, run};
use super::server_project_tests::{credential_for, project, task_in};
use super::*;
use std::process::{Command, Stdio};

const OTHER_PROJECT: &str = "denied: task belongs to another project";
const OTHER_DIRECTORY: &str = "denied: directory belongs to another project";

/// A fresh git repository (its toplevel is the project) and one of its subfolders.
fn repo(name: &str) -> (String, String) {
    let root = project(name);
    let status = Command::new("git")
        .args(["-C", &root, "init", "-q"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("git is installed");
    assert!(status.success());
    let sub = format!("{root}/sub");
    std::fs::create_dir_all(&sub).unwrap();
    (root, sub)
}

/// Every task, event and session row, for before/after comparison.
fn rows(hub: &Hub) -> String {
    let mut out = String::new();
    for sql in [
        "SELECT id, from_agent, to_agent, state, directory, from_directory, parent_task_id FROM tasks ORDER BY id",
        "SELECT ts, task_id, kind, agent, detail FROM events ORDER BY id",
        "SELECT agent, directory, session_id, status, backend, created_at, last_seen_at FROM sessions ORDER BY 1, 2, 3",
        "SELECT name, card, status FROM agents ORDER BY 1",
    ] {
        let mut st = hub.conn.prepare(sql).unwrap();
        let n = st.column_count();
        let found = st
            .query_map([], |r| {
                (0..n)
                    .map(|i| {
                        r.get::<_, rusqlite::types::Value>(i)
                            .map(|v| format!("{v:?}"))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap();
        for row in found {
            out.push_str(&row.unwrap().join("|"));
            out.push('\n');
        }
    }
    out
}

fn create(hub: &Hub, gate: &Gate, extra: Value) -> Result<Value, String> {
    let mut v = json!({"from": "orchestrator", "to": "build", "text": "t"});
    v.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    run(hub, gate, "send_message", v)
}

fn row_dirs(hub: &Hub, task: &Value) -> (Option<String>, Option<String>) {
    let row = hub.row(task["id"].as_str().unwrap()).unwrap();
    (row.from_directory, row.directory)
}

#[test]
fn a_task_cannot_be_created_with_a_directory_in_another_project() {
    let f = fixture("create-split");
    let (a, a_sub) = repo("split-a");
    let (b, _) = repo("split-b");
    let gate = credential_for(&f.hub, &a);
    let before = rows(&f.hub);
    // Where `fromDirectory` is foreign, `may_create` (which looks at it first) refuses with its own text.
    let create_denied = "task creation denied: project does not match the authenticated session";
    for (extra, want) in [
        (json!({"fromDirectory": a, "directory": b}), OTHER_PROJECT),
        (json!({"fromDirectory": b, "directory": a}), create_denied),
        (json!({"directory": b}), create_denied),
        (json!({"fromDirectory": b}), create_denied),
    ] {
        assert_eq!(
            create(&f.hub, &gate, extra.clone()),
            Err(want.to_string()),
            "{extra}"
        );
    }
    assert_eq!(rows(&f.hub), before, "no row is written by a denial");

    let both = create(
        &f.hub,
        &gate,
        json!({"fromDirectory": a, "directory": a_sub}),
    )
    .unwrap();
    assert_eq!(
        row_dirs(&f.hub, &both),
        (Some(a.clone()), Some(a_sub.clone()))
    );
    let only_from = create(&f.hub, &gate, json!({"fromDirectory": a})).unwrap();
    assert_eq!(
        row_dirs(&f.hub, &only_from),
        (Some(a.clone()), Some(a.clone())),
        "the missing one is derived"
    );
    let only_dir = create(&f.hub, &gate, json!({"directory": a_sub})).unwrap();
    assert_eq!(
        row_dirs(&f.hub, &only_dir),
        (Some(a_sub.clone()), Some(a_sub.clone()))
    );
}

#[test]
fn plain_folders_outside_git_only_match_their_exact_path() {
    let f = fixture("create-plain");
    let (a, b) = (project("plain-a"), project("plain-b"));
    let gate = credential_for(&f.hub, &a);
    assert!(create(&f.hub, &gate, json!({"directory": a})).is_ok());
    assert_eq!(
        create(&f.hub, &gate, json!({"fromDirectory": a, "directory": b})),
        Err(OTHER_PROJECT.to_string())
    );
}

#[test]
fn open_and_enforced_none_store_the_directories_as_given() {
    let f = fixture("create-open");
    let (a, b) = (project("open-a"), project("open-b"));
    let sent = create(
        &f.hub,
        &Gate::Open,
        json!({"fromDirectory": a, "directory": b}),
    )
    .unwrap();
    assert_eq!(row_dirs(&f.hub, &sent), (Some(a.clone()), Some(b.clone())));
    let only = create(&f.hub, &Gate::Open, json!({"directory": b})).unwrap();
    assert_eq!(row_dirs(&f.hub, &only), (None, Some(b)));
}

#[test]
fn a_new_task_cannot_wait_on_or_descend_from_another_projects_task() {
    let f = fixture("links");
    let (a, _) = repo("links-a");
    let (b, _) = repo("links-b");
    let gate = credential_for(&f.hub, &a);
    let theirs = task_in(&f.hub, "build", &b);
    let mine = task_in(&f.hub, "build", &a);
    let before = rows(&f.hub);
    for extra in [
        json!({"directory": a, "blockedBy": [theirs]}),
        json!({"directory": a, "referenceTaskIds": [theirs]}),
    ] {
        let got = create(&f.hub, &gate, extra.clone());
        assert!(got.is_err(), "{extra}: {got:?}");
    }
    assert_eq!(rows(&f.hub), before);

    let waiting = create(
        &f.hub,
        &gate,
        json!({"directory": a, "blockedBy": [mine], "referenceTaskIds": [mine]}),
    )
    .unwrap();
    let parent: Option<String> = f
        .hub
        .conn
        .query_row(
            "SELECT parent_task_id FROM tasks WHERE id = ?",
            [waiting["id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(parent.as_deref(), Some(mine.as_str()));

    let legacy = task_in(&f.hub, "build", &a);
    f.hub
        .conn
        .execute(
            "UPDATE tasks SET directory = NULL, from_directory = NULL WHERE id = ?",
            [&legacy],
        )
        .unwrap();
    assert!(
        create(
            &f.hub,
            &gate,
            json!({"directory": a, "blockedBy": [legacy]})
        )
        .is_ok(),
        "legacy rows are not compared"
    );

    let open = create(
        &f.hub,
        &Gate::Open,
        json!({"directory": a, "blockedBy": [theirs], "referenceTaskIds": [theirs]}),
    );
    assert!(open.is_ok(), "Open links across projects as before");
}

fn register(hub: &Hub, gate: &Gate, name: &str, session: &str, dir: &str) -> Result<Value, String> {
    run(
        hub,
        gate,
        "register_agent",
        json!({"name": name, "sessionId": session, "directory": dir}),
    )
}

#[test]
fn a_credential_cannot_write_session_rows_in_another_project() {
    let f = fixture("sessions");
    let (a, a_sub) = repo("sess-a");
    let (b, _) = repo("sess-b");
    let gate = credential_for(&f.hub, &a);
    register(&f.hub, &Gate::Open, "build", "victim", &b).unwrap();
    let before = rows(&f.hub);
    assert_eq!(
        register(&f.hub, &gate, "build", "evil", &b),
        Err(OTHER_DIRECTORY.to_string())
    );
    assert_eq!(
        register(&f.hub, &gate, "reviewer", "evil", &b),
        Err(OTHER_DIRECTORY.to_string())
    );
    assert_eq!(
        rows(&f.hub),
        before,
        "the victim's live session is untouched"
    );

    assert!(register(&f.hub, &gate, "build", "mine", &a).is_ok());
    assert!(register(&f.hub, &gate, "build", "mine2", &a_sub).is_ok());
    let card_only = run(
        &f.hub,
        &gate,
        "register_agent",
        json!({"name": "mentor", "description": "d"}),
    );
    assert!(card_only.is_ok(), "agent cards stay global");
    let open = register(&f.hub, &Gate::Open, "build", "anyone", &b);
    assert!(open.is_ok(), "Open and Enforced(None) are unchanged");
    assert!(register(&f.hub, &Gate::Enforced(None), "build", "assignee", &b).is_ok());
}

#[test]
fn the_stale_update_and_the_insert_of_a_registration_succeed_or_fail_together() {
    let f = fixture("atomic");
    register(&f.hub, &Gate::Open, "build", "old", "/p").unwrap();
    f.hub
        .conn
        .execute_batch("CREATE TRIGGER no_new_session BEFORE INSERT ON sessions WHEN NEW.session_id = 'new' BEGIN SELECT RAISE(ABORT, 'refused'); END;")
        .unwrap();
    let before = rows(&f.hub);
    assert!(register(&f.hub, &Gate::Open, "build", "new", "/p").is_err());
    assert_eq!(
        rows(&f.hub),
        before,
        "the old session was not retired by a failed registration"
    );
    f.hub
        .conn
        .execute_batch("DROP TRIGGER no_new_session")
        .unwrap();
    assert!(register(&f.hub, &Gate::Open, "build", "new", "/p").is_ok());
}
