//! A send's per-task options through the real Claude backend, with a fake `claude`: the limit reaches the command line
//! and the failure message, and the task id reaches the recorded usage event.
use super::*;
use crate::dispatcher::backend::{Registration, SendOpts};
use std::path::PathBuf;

const TASK: &str = "11111111-aaaa-4bbb-8ccc-000000000009";
const SESSION: &str = "sess-opts";
const AGENT: &str = "zz-no-such-agent-file";

struct Rig {
    backend: ClaudeBackend,
    dir: PathBuf,
}

/// A backend whose `claude` is a script printing `output` (and exiting `code`), logging its arguments.
fn rig(name: &str, output: &str, code: i32) -> Rig {
    let dir = std::env::temp_dir().join(format!("a2a-send-opts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("runs")).unwrap();
    std::fs::create_dir_all(dir.join("proj")).unwrap();
    let bin = dir.join("claude");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\necho \"$@\" >> {args}\necho '{output}'\nexit {code}\n",
            args = dir.join("args.log").display()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    // a hub database with the task the usage is recorded for
    let db_path = dir.join("hub.db");
    let conn = crate::hub::db::open(&db_path).unwrap();
    for agent in ["orchestrator", AGENT] {
        crate::hub::db::ensure_agent(&conn, agent).unwrap();
    }
    crate::hub::db::ensure_context(&conn, "ctx").unwrap();
    conn.execute(
        "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, history, artifacts, created_at, updated_at, version)
         VALUES (?, 'ctx', 'orchestrator', ?, 'working', '[]', '[]', 't', 't', 1)",
        [TASK, AGENT],
    )
    .unwrap();
    let backend = ClaudeBackend {
        runs: dir.join("runs"),
        bin: bin.display().to_string(),
        failures: Arc::default(),
        auth: std::sync::OnceLock::new(),
        warned: Mutex::default(),
        usage_db: Some(db_path),
    };
    let _ = backend.auth.set(super::super::claude_auth::Choice {
        strip_key: false,
        summary: "test".into(),
    });
    Rig { backend, dir }
}

impl Rig {
    fn send(&self, text: &str, opts: &SendOpts) {
        let proj = self.dir.join("proj").display().to_string();
        let sent = self
            .backend
            .send_for_task(
                SESSION,
                AGENT,
                Some(&proj),
                text,
                Registration::Unregistered,
                opts,
            )
            .unwrap();
        assert!(sent);
        for _ in 0..100 {
            if self.backend.running_pid(SESSION).is_none()
                && !self.backend.pid_file(SESSION).exists()
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("the fake claude never finished");
    }

    fn args(&self) -> String {
        std::fs::read_to_string(self.dir.join("args.log")).unwrap_or_default()
    }

    fn events(&self, kind: &str) -> Vec<String> {
        let conn = crate::hub::db::open(&self.dir.join("hub.db")).unwrap();
        let mut st = conn
            .prepare("SELECT task_id FROM events WHERE kind = ?")
            .unwrap();
        st.query_map([kind], |r| r.get::<_, String>(0))
            .unwrap()
            .flatten()
            .collect()
    }
}

const OK: &str = r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"usage":{"input_tokens":10,"output_tokens":20}}"#;
const LIMIT: &str =
    r#"{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":7}"#;

#[test]
fn the_task_limit_reaches_the_command_line_and_the_default_is_still_the_environments() {
    let task = rig("limit-arg", OK, 0);
    task.send(
        "hello",
        &SendOpts {
            task_id: None,
            max_turns: Some(7),
        },
    );
    assert!(task.args().contains("--max-turns 7"), "{}", task.args());
    let plain = rig("limit-default", OK, 0);
    plain.send("hello", &SendOpts::default());
    let env_limit = claude_flags::effective_max_turns(
        None,
        std::env::var(claude_flags::MAX_TURNS_VAR).ok().as_deref(),
    );
    let expected = claude_flags::turn_flags(env_limit).join(" ");
    assert!(
        plain.args().contains(&expected),
        "{} vs {expected}",
        plain.args()
    );
    let _ = std::fs::remove_dir_all(&task.dir);
    let _ = std::fs::remove_dir_all(&plain.dir);
}

#[test]
fn the_failure_message_names_the_limit_the_task_ran_with() {
    let rig = rig("limit-message", LIMIT, 1);
    rig.send(
        "hello",
        &SendOpts {
            task_id: None,
            max_turns: Some(7),
        },
    );
    // the failure is recorded just after the run file goes away: wait for it
    let mut failure = None;
    for _ in 0..100 {
        failure = rig.backend.failure_since(SESSION, 0);
        if failure.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let why = failure.expect("the turn failed");
    assert!(why.contains("(7 turns"), "{why}");
    assert!(!why.contains("100 turns"), "{why}");
    let _ = std::fs::remove_dir_all(&rig.dir);
}

#[test]
fn the_task_named_in_the_options_gets_the_usage_event_even_when_the_prompt_names_none() {
    let rig = rig("task-usage", OK, 0);
    rig.send(
        "a prompt that names no task",
        &SendOpts {
            task_id: Some(TASK.into()),
            max_turns: None,
        },
    );
    // the usage is recorded just after the run file goes away: wait for it
    for _ in 0..100 {
        if !rig.events("claude_turn").is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(rig.events("claude_turn"), [TASK]);
    let _ = std::fs::remove_dir_all(&rig.dir);
}

#[test]
fn without_a_named_task_and_without_one_in_the_prompt_no_usage_is_recorded() {
    let rig = rig("no-task", OK, 0);
    rig.send("a prompt that names no task", &SendOpts::default());
    std::thread::sleep(std::time::Duration::from_millis(500)); // long enough for a recording that must not happen
    assert!(rig.events("claude_turn").is_empty());
    let _ = std::fs::remove_dir_all(&rig.dir);
}
