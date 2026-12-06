use super::*;
use crate::hub::db;
use rusqlite::params;
use std::path::PathBuf;

const SECRET: &str = "sk-live-SECRET-in-an-artifact";

struct Rig {
    root: PathBuf,
    proj: PathBuf,
    other: PathBuf,
    db: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let root = std::env::temp_dir().join(format!("a2a-inbox-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["proj/sub", "proj-other", "elsewhere"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let root = root.canonicalize().unwrap();
        let rig = Rig {
            proj: root.join("proj"),
            other: root.join("proj-other"),
            db: root.join("hub.db"),
            root,
        };
        let conn = db::open(&rig.db).unwrap();
        for agent in ["orchestrator", "build", "plan", "any"] {
            db::ensure_agent(&conn, agent).unwrap();
        }
        db::ensure_context(&conn, "ctx").unwrap();
        rig
    }

    fn conn(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.db).unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn task(&self, id: &str, from: &str, to: &str, state: &str, dir: &Path, text: &str) {
        let message =
            serde_json::json!({ "parts": [{ "text": text }], "role": "user" }).to_string();
        self.conn()
            .execute(
                "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, status_message, history, artifacts, created_at, updated_at, version, directory, from_directory, from_session)
                 VALUES (?, 'ctx', ?, ?, ?, ?, '[]', ?, ?, ?, 1, ?, ?, 'ses_PRIVATE_SESSION')",
                params![
                    id,
                    from,
                    to,
                    state,
                    message,
                    format!("[{{\"parts\":[{{\"text\":\"{SECRET}\"}}]}}]"),
                    db::iso_ago_ms(120_000),
                    db::iso_ago_ms(60_000),
                    dir.display().to_string(),
                    dir.display().to_string()
                ],
            )
            .unwrap();
    }

    fn run(&self, args: &[&str]) -> Outcome {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        execute(
            &args,
            &Env {
                db: self.db.clone(),
                cwd: self.proj.clone(),
            },
        )
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn json_ids(out: &Outcome) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_assignee_list_has_submitted_and_working_tasks_for_the_agent_and_any() {
    let rig = Rig::new("assignee");
    rig.task(
        "t-sub",
        "orchestrator",
        "build",
        "submitted",
        &rig.proj,
        "do it",
    );
    rig.task(
        "t-work",
        "orchestrator",
        "build",
        "working",
        &rig.proj,
        "doing it",
    );
    rig.task(
        "t-any",
        "orchestrator",
        "any",
        "submitted",
        &rig.proj,
        "anyone",
    );
    rig.task(
        "t-other",
        "orchestrator",
        "plan",
        "submitted",
        &rig.proj,
        "not mine",
    );
    rig.task(
        "t-done",
        "orchestrator",
        "build",
        "completed",
        &rig.proj,
        "finished",
    );
    rig.task(
        "t-wait",
        "orchestrator",
        "build",
        "submitted",
        &rig.proj,
        "blocked",
    );
    rig.task("t-dep", "orchestrator", "plan", "working", &rig.proj, "dep");
    rig.conn()
        .execute(
            "INSERT INTO task_deps (task_id, depends_on) VALUES ('t-wait', 't-dep')",
            [],
        )
        .unwrap();
    let out = rig.run(&["--agent", "build", "--json"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let mut ids = json_ids(&out);
    ids.sort();
    assert_eq!(ids, ["t-any", "t-sub", "t-work"]);
}

#[test]
fn the_requester_list_has_unseen_results_questions_and_dead_letters_only() {
    let rig = Rig::new("requester");
    rig.task(
        "t-q",
        "build",
        "plan",
        "input-required",
        &rig.proj,
        "Pick one:\n1. alpha\n2. beta\nDefault: 1",
    );
    rig.task("t-ok", "build", "plan", "completed", &rig.proj, "all done");
    rig.task("t-bad", "build", "plan", "failed", &rig.proj, "broke");
    rig.task(
        "t-seen",
        "build",
        "plan",
        "completed",
        &rig.proj,
        "already read",
    );
    rig.task(
        "t-sub",
        "build",
        "plan",
        "submitted",
        &rig.proj,
        "still queued",
    );
    rig.task("t-work", "build", "plan", "working", &rig.proj, "busy");
    rig.task(
        "t-dead",
        "build",
        "plan",
        "input-required",
        &rig.proj,
        "dead_letter: delivery failed",
    );
    rig.conn()
        .execute(
            "UPDATE tasks SET requester_seen_at = ? WHERE id = 't-seen'",
            [db::now()],
        )
        .unwrap();
    rig.conn()
        .execute(
            "UPDATE tasks SET dispatch_attempts = 3 WHERE id = 't-dead'",
            [],
        )
        .unwrap();
    rig.conn()
        .execute("INSERT INTO events (task_id, context_id, kind, ts) VALUES ('t-dead', 'ctx', 'dead_letter', ?)", [db::now()])
        .unwrap();
    let mut ids = json_ids(&rig.run(&["--agent", "build", "--as", "requester", "--json"]));
    ids.sort();
    assert_eq!(ids, ["t-bad", "t-dead", "t-ok", "t-q"]);
    let text = rig.run(&["--agent", "build", "--as", "requester"]).stdout;
    assert!(
        text.contains("2 options") && text.contains("a2a_get_task"),
        "{text}"
    );
    assert!(text.contains("DEAD-LETTER"), "{text}");
    assert!(
        !text.contains("alpha") && !text.contains("beta"),
        "options are counted, never printed: {text}"
    );
}

#[test]
fn only_tasks_in_the_folder_or_below_it_are_listed_not_a_sibling_with_the_same_prefix() {
    let rig = Rig::new("folder");
    rig.task(
        "t-here",
        "orchestrator",
        "build",
        "submitted",
        &rig.proj,
        "here",
    );
    rig.task(
        "t-sub",
        "orchestrator",
        "build",
        "submitted",
        &rig.proj.join("sub"),
        "below",
    );
    rig.task(
        "t-sibling",
        "orchestrator",
        "build",
        "submitted",
        &rig.other,
        "proj-other",
    );
    rig.task(
        "t-away",
        "orchestrator",
        "build",
        "submitted",
        &rig.root.join("elsewhere"),
        "away",
    );
    let mut ids = json_ids(&rig.run(&["--agent", "build", "--json"]));
    ids.sort();
    assert_eq!(ids, ["t-here", "t-sub"]);
    let dir = rig.other.display().to_string();
    assert_eq!(
        json_ids(&rig.run(&["--agent", "build", "--dir", &dir, "--json"])),
        ["t-sibling"]
    );
}

#[test]
fn a_missing_database_is_a_friendly_empty_result_and_is_not_created() {
    let rig = Rig::new("nodb");
    std::fs::remove_file(&rig.db).unwrap();
    let out = rig.run(&["--agent", "build"]);
    assert_eq!(out.code, 0);
    assert!(out.stdout.contains("no hub database"), "{}", out.stdout);
    assert_eq!(rig.run(&["--agent", "build", "--json"]).stdout.trim(), "[]");
    assert!(!rig.db.exists());
}

#[test]
fn an_old_or_unreadable_database_exits_1() {
    let rig = Rig::new("old");
    rig.conn().execute_batch("PRAGMA user_version = 3").unwrap();
    assert_eq!(rig.run(&["--agent", "build"]).code, 1);
    std::fs::write(&rig.db, b"this is not sqlite at all, just text").unwrap();
    assert_eq!(rig.run(&["--agent", "build"]).code, 1);
}

#[test]
fn nothing_is_written_to_the_database() {
    let rig = Rig::new("readonly");
    rig.task("t-ok", "build", "plan", "completed", &rig.proj, "all done");
    rig.task(
        "t-sub",
        "orchestrator",
        "build",
        "submitted",
        &rig.proj,
        "do it",
    );
    let before = std::fs::read(&rig.db).unwrap();
    for args in [
        &["--agent", "build", "--as", "requester"][..],
        &["--agent", "build"],
        &["--agent", "build", "--json"],
    ] {
        assert_eq!(rig.run(args).code, 0);
    }
    assert_eq!(std::fs::read(&rig.db).unwrap(), before);
    let seen: Option<String> = rig
        .conn()
        .query_row(
            "SELECT requester_seen_at FROM tasks WHERE id = 't-ok'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seen, None, "listing never marks a result as seen");
}

#[test]
fn titles_are_one_clean_line_of_at_most_80_characters_and_no_private_data_is_printed() {
    let rig = Rig::new("title");
    let long = format!(
        "\u{1b}[31mred\u{1b}[0m line one {}\nsecond line",
        "x".repeat(200)
    );
    rig.task(
        "t-long",
        "orchestrator",
        "build",
        "submitted",
        &rig.proj,
        &long,
    );
    let out = rig.run(&["--agent", "build", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    let title = v[0]["title"].as_str().unwrap();
    assert!(
        title.chars().count() <= 80
            && !title.contains('\n')
            && !title.chars().any(char::is_control),
        "{title:?}"
    );
    assert!(title.starts_with("red line one"), "{title:?}");
    for text in [
        &out.stdout,
        &rig.run(&["--agent", "build"]).stdout,
        &rig.run(&["--agent", "build"]).stderr,
    ] {
        for private in [SECRET, "ses_PRIVATE_SESSION", "second line", "\u{1b}"] {
            assert!(!text.contains(private), "{private:?} leaked: {text}");
        }
    }
}

#[test]
fn the_json_shape_is_stable() {
    let rig = Rig::new("json");
    rig.task(
        "t-1",
        "orchestrator",
        "build",
        "working",
        &rig.proj,
        "hello",
    );
    rig.conn()
        .execute(
            "UPDATE tasks SET lease_expires_at = ? WHERE id = 't-1'",
            [db::iso_ago_ms(-30_000)],
        )
        .unwrap();
    let v: serde_json::Value =
        serde_json::from_str(&rig.run(&["--agent", "build", "--json"]).stdout).unwrap();
    let keys: Vec<&str> = v[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "id",
            "contextId",
            "from",
            "to",
            "state",
            "ageSecs",
            "leaseSecs",
            "title",
            "directory"
        ]
    );
    assert_eq!(
        (
            v[0]["from"].as_str(),
            v[0]["to"].as_str(),
            v[0]["state"].as_str()
        ),
        (Some("orchestrator"), Some("build"), Some("working"))
    );
    assert!((115..=125).contains(&v[0]["ageSecs"].as_i64().unwrap()));
    assert!(
        (20..=30).contains(&v[0]["leaseSecs"].as_i64().unwrap()),
        "{}",
        v[0]["leaseSecs"]
    );
    assert_eq!(v[0]["directory"], rig.proj.display().to_string());
}

#[test]
fn the_limit_is_clamped_and_a_bad_value_is_a_usage_error() {
    let rig = Rig::new("limit");
    for n in 0..3 {
        rig.task(
            &format!("t-{n}"),
            "orchestrator",
            "build",
            "submitted",
            &rig.proj,
            "x",
        );
    }
    assert_eq!(
        json_ids(&rig.run(&["--agent", "build", "--json", "--limit", "0"])).len(),
        1
    );
    assert_eq!(
        json_ids(&rig.run(&["--agent", "build", "--json", "--limit", "1"])).len(),
        1
    );
    assert_eq!(
        json_ids(&rig.run(&["--agent", "build", "--json", "--limit", "999"])).len(),
        3
    );
    assert_eq!(json_ids(&rig.run(&["--agent", "build", "--json"])).len(), 3);
    for bad in ["abc", "-1", "", "1.5", "99999999999999999999"] {
        assert_eq!(
            rig.run(&["--agent", "build", "--limit", bad]).code,
            2,
            "{bad:?}"
        );
    }
    assert_eq!(rig.run(&["--agent", "build", "--limit"]).code, 2);
}

#[test]
fn usage_errors_exit_2() {
    let rig = Rig::new("usage");
    for args in [
        &["--agent", "build", "--bogus"][..],
        &["--agent", "build", "--as", "nobody"],
        &["--agent"],
        &["--dir"],
        &["stray"],
    ] {
        assert_eq!(rig.run(args).code, 2, "{args:?}");
    }
}

#[test]
fn without_an_agent_it_is_inferred_only_from_exactly_one_live_session_in_the_folder() {
    let rig = Rig::new("infer");
    rig.task("t-1", "orchestrator", "build", "submitted", &rig.proj, "x");
    assert_eq!(rig.run(&[]).code, 2, "no session in the folder");
    let add = |agent: &str, dir: &Path, sid: &str, status: &str| {
        rig.conn()
            .execute(
                "INSERT INTO sessions (agent, directory, session_id, status, created_at) VALUES (?, ?, ?, ?, ?)",
                params![agent, dir.display().to_string(), sid, status, db::now()],
            )
            .unwrap();
    };
    add("build", &rig.proj, "s1", "live");
    add("plan", &rig.other, "s2", "live");
    add("orchestrator", &rig.proj, "s3", "stale");
    assert_eq!(json_ids(&rig.run(&["--json"])), ["t-1"]);
    add("plan", &rig.proj.join("sub"), "s4", "live");
    let out = rig.run(&[]);
    assert_eq!(out.code, 2, "two agents in the folder");
    assert!(out.stderr.contains("--agent"), "{}", out.stderr);
}

#[test]
fn help_lists_the_command() {
    assert!(crate::cli::HELP.contains("inbox"));
}
