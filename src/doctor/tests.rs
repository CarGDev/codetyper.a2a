use super::*;
use crate::hub::db;
use rusqlite::{Connection, params};
use std::path::PathBuf;

const SECRET: &str = "sk-live-SECRET-TOKEN-in-a-task-body";

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("a2a-doctor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Fixture { dir }
    }

    fn db_path(&self) -> PathBuf {
        self.dir.join("hub.db")
    }

    fn conn(&self) -> Connection {
        let conn = db::open(&self.db_path()).unwrap();
        for agent in ["orchestrator", "build"] {
            db::ensure_agent(&conn, agent).unwrap();
        }
        db::ensure_context(&conn, "ctx").unwrap();
        conn
    }

    fn env(&self) -> Env {
        Env {
            db: self.db_path(),
            pid_file: self.dir.join("dispatcher.pid"),
            lease_var: None,
            max_hops: 40,
            host: Host::isolated(&self.dir),
        }
    }

    fn report(&self) -> Report {
        run_checks(&self.env())
    }

    fn task(&self, conn: &Connection, id: &str, state: &str, lease_ago_ms: Option<i64>) {
        let lease = lease_ago_ms.map(db::iso_ago_ms);
        conn.execute(
            "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, status_message, history, artifacts, created_at, updated_at, version, lease_expires_at)
             VALUES (?, 'ctx', 'orchestrator', 'build', ?, ?, '[]', '[]', ?, ?, 1, ?)",
            params![id, state, SECRET, db::iso_ago_ms(120_000), db::iso_ago_ms(120_000), lease],
        )
        .unwrap();
    }
}

fn status_of(report: &Report, id: &str) -> Status {
    report
        .checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no check {id}"))
        .status
}

#[test]
fn a_missing_database_fails_and_is_not_created() {
    let fx = Fixture::new("missing");
    let report = fx.report();
    assert_eq!(status_of(&report, "hub-schema"), Status::Fail);
    assert!(!fx.db_path().exists(), "doctor must not create the hub");
    assert_eq!(report.exit_code(), 1);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn a_current_schema_passes_and_a_foreign_one_fails() {
    let fx = Fixture::new("schema");
    drop(fx.conn());
    assert_eq!(status_of(&fx.report(), "hub-schema"), Status::Pass);
    Connection::open(fx.db_path())
        .unwrap()
        .execute_batch("PRAGMA user_version = 3")
        .unwrap();
    let report = fx.report();
    assert_eq!(status_of(&report, "hub-schema"), Status::Fail);
    assert_eq!(
        status_of(&report, "leases"),
        Status::Warn,
        "skipped, not a crash"
    );
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn a_migration_backup_is_looked_for_next_to_the_database() {
    let fx = Fixture::new("backup");
    drop(fx.conn());
    assert_eq!(status_of(&fx.report(), "hub-backup"), Status::Warn);
    std::fs::write(fx.dir.join("hub.db.bak-v7"), b"x").unwrap();
    assert_eq!(status_of(&fx.report(), "hub-backup"), Status::Pass);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn the_dispatcher_lock_is_read_never_taken_or_removed() {
    let fx = Fixture::new("lock");
    drop(fx.conn());
    assert_eq!(
        status_of(&fx.report(), "dispatcher"),
        Status::Warn,
        "no lock: down"
    );
    std::fs::write(fx.dir.join("dispatcher.pid"), "2147483000").unwrap();
    assert_eq!(
        status_of(&fx.report(), "dispatcher"),
        Status::Fail,
        "dead pid: stale lock"
    );
    assert_eq!(
        std::fs::read_to_string(fx.dir.join("dispatcher.pid")).unwrap(),
        "2147483000",
        "the stale file is left for the dispatcher to clear"
    );
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn expired_leases_warn_and_long_expired_ones_fail() {
    let fx = Fixture::new("lease");
    let conn = fx.conn();
    assert_eq!(status_of(&fx.report(), "leases"), Status::Pass);
    fx.task(&conn, "t-fresh", "working", Some(-30_000));
    assert_eq!(status_of(&fx.report(), "leases"), Status::Pass);
    fx.task(&conn, "t-late", "working", Some(70_000));
    assert_eq!(status_of(&fx.report(), "leases"), Status::Warn);
    fx.task(&conn, "t-dead", "submitted", Some(500_000));
    assert_eq!(status_of(&fx.report(), "leases"), Status::Fail);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn stale_live_sessions_warn() {
    let fx = Fixture::new("sessions");
    let conn = fx.conn();
    assert_eq!(status_of(&fx.report(), "sessions"), Status::Pass);
    conn.execute(
        "INSERT INTO sessions (agent, directory, session_id, status, created_at, lease_expires_at) VALUES ('build', '/p', 's1', 'live', ?, ?)",
        params![db::now(), db::iso_ago_ms(60_000)],
    )
    .unwrap();
    assert_eq!(status_of(&fx.report(), "sessions"), Status::Warn);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn pending_dead_nudges_and_dead_lettered_tasks_are_counted() {
    let fx = Fixture::new("nudges");
    let conn = fx.conn();
    assert_eq!(status_of(&fx.report(), "nudges"), Status::Pass);
    fx.task(&conn, "t-dl", "input-required", None);
    conn.execute(
        "UPDATE tasks SET dispatch_attempts = 3 WHERE id = 't-dl'",
        [],
    )
    .unwrap();
    assert_eq!(
        status_of(&fx.report(), "nudges"),
        Status::Pass,
        "no dead_letter event yet"
    );
    conn.execute(
        "INSERT INTO events (task_id, context_id, kind, ts) VALUES ('t-dl', 'ctx', 'dead_letter', ?)",
        [db::now()],
    )
    .unwrap();
    let report = fx.report();
    assert_eq!(status_of(&report, "nudges"), Status::Warn);
    let detail = &report
        .checks
        .iter()
        .find(|c| c.id == "nudges")
        .unwrap()
        .detail;
    assert!(detail.contains("1 dead-lettered"), "{detail}");
    conn.execute(
        "INSERT INTO nudges (key, task_id, context_id, target, kind, status, created_at, updated_at) VALUES ('k1', 't-dl', 'ctx', 'build', 'assignee', 'dead', ?, ?)",
        params![db::now(), db::now()],
    )
    .unwrap();
    let detail = fx
        .report()
        .checks
        .into_iter()
        .find(|c| c.id == "nudges")
        .unwrap()
        .detail;
    assert!(detail.contains("1 dead nudge"), "{detail}");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn tasks_waiting_on_dependencies_are_counted_with_their_age() {
    let fx = Fixture::new("blocked");
    let conn = fx.conn();
    fx.task(&conn, "t-dep", "working", None);
    fx.task(&conn, "t-wait", "submitted", None);
    conn.execute(
        "INSERT INTO task_deps (task_id, depends_on) VALUES ('t-wait', 't-dep')",
        [],
    )
    .unwrap();
    let report = fx.report();
    assert_eq!(status_of(&report, "blocked"), Status::Pass);
    let detail = &report
        .checks
        .iter()
        .find(|c| c.id == "blocked")
        .unwrap()
        .detail;
    assert!(detail.contains("1 blocked"), "{detail}");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn a_context_at_its_hop_cap_warns_and_a_grant_lifts_it() {
    let fx = Fixture::new("hops");
    let conn = fx.conn();
    fx.task(&conn, "t-open", "working", None);
    let mut env = fx.env();
    env.max_hops = 2;
    for k in ["a", "b"] {
        conn.execute(
            "INSERT INTO nudges (key, task_id, context_id, target, kind, status, created_at, updated_at) VALUES (?, 't-open', 'ctx', 'build', 'assignee', 'delivered', ?, ?)",
            params![k, db::now(), db::now()],
        )
        .unwrap();
    }
    assert_eq!(status_of(&run_checks(&env), "hop-cap"), Status::Warn);
    conn.execute(
        "INSERT INTO hop_allow (context_id, grants, notified_level, updated_at) VALUES ('ctx', 1, 2, ?)",
        [db::now()],
    )
    .unwrap();
    assert_eq!(status_of(&run_checks(&env), "hop-cap"), Status::Pass);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn the_lease_setting_is_range_checked_and_zero_means_sweep_off() {
    let fx = Fixture::new("leasevar");
    drop(fx.conn());
    for (value, want) in [
        (None, Status::Pass),
        (Some("60"), Status::Pass),
        (Some("0"), Status::Pass),
        (Some("10"), Status::Warn),
        (Some("900"), Status::Warn),
        (Some("abc"), Status::Warn),
    ] {
        let mut env = fx.env();
        env.lease_var = value.map(str::to_string);
        assert_eq!(
            status_of(&run_checks(&env), "lease-config"),
            want,
            "{value:?}"
        );
    }
    let mut env = fx.env();
    env.lease_var = Some("0".into());
    let detail = run_checks(&env)
        .checks
        .into_iter()
        .find(|c| c.id == "lease-config")
        .unwrap()
        .detail;
    assert!(detail.contains("sweep off"), "{detail}");
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn the_json_shape_is_stable_and_the_exit_code_follows_fail() {
    let fx = Fixture::new("json");
    drop(fx.conn());
    let report = fx.report();
    let v: serde_json::Value = serde_json::from_str(&render::json(&report)).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["version", "checks", "summary"]);
    let check = v["checks"][0].as_object().unwrap();
    assert_eq!(
        check.keys().map(String::as_str).collect::<Vec<_>>(),
        ["id", "name", "status", "detail"]
    );
    let ids: Vec<&str> = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "hub-schema",
            "hub-backup",
            "dispatcher",
            "sessions",
            "hop-cap",
            "leases",
            "nudges",
            "blocked",
            "lease-config",
            "tmux",
            "opencode-cli",
            "opencode-mcp",
            "claude-cli",
            "claude-mcp",
            "opencode-agents",
            "claude-agents",
            "model-policy",
            "byte-budgets",
            "default-agent",
            "slash-commands",
            "vscode",
            "usage-meter",
            "identity"
        ]
    );
    let summary = v["summary"].as_object().unwrap();
    assert_eq!(
        summary.keys().map(String::as_str).collect::<Vec<_>>(),
        ["pass", "warn", "fail"]
    );
    assert!(["pass", "warn", "fail"].contains(&check["status"].as_str().unwrap()));
    let mut failing = report;
    failing.checks[0].status = Status::Fail;
    assert_eq!(failing.exit_code(), 1);
    failing.checks[0].status = Status::Warn;
    assert_eq!(failing.exit_code(), 0);
    let _ = std::fs::remove_dir_all(&fx.dir);
}

#[test]
fn nothing_from_a_task_body_reaches_the_output_and_the_database_is_untouched() {
    let fx = Fixture::new("readonly");
    let conn = fx.conn();
    fx.task(&conn, "t-late", "working", Some(500_000));
    drop(conn);
    let before = std::fs::read(fx.db_path()).unwrap();
    let report = fx.report();
    let text = render::text(&report);
    let json = render::json(&report);
    for out in [&text, &json] {
        assert!(!out.contains(SECRET), "{out}");
        assert!(!out.contains("sk-live"), "{out}");
    }
    assert_eq!(
        std::fs::read(fx.db_path()).unwrap(),
        before,
        "doctor never writes"
    );
    assert!(text.contains("FAIL"), "{text}");
    let _ = std::fs::remove_dir_all(&fx.dir);
}
