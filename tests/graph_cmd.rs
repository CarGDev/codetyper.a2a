//! `codetypera2a graph`: the text tree of `--once`, its refusals, and that it never writes to the hub.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn lab(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-graph-cmd-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The binary with a private home, so the real one is never touched.
fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_codetypera2a"))
        .args(args)
        .current_dir(home)
        .env("A2A_DB", home.join("hub.db"))
        .env("HOME", home)
        .env("CODETYPERA2A_HOME", home.join(".codetypera2a"))
        .env("A2A_DISPATCHER_PID", home.join("hub.pid"))
        .env("OPENCODE_BIN", "/usr/bin/false")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A hub with one orchestrator session, one worker session and one finished task with an attachment.
fn seeded(name: &str) -> PathBuf {
    let home = lab(name);
    // a mutating `oc` call creates and migrates the database
    assert!(run(&home, &["oc", "continue", "__seed__"]).status.success());
    let conn = rusqlite::Connection::open(home.join("hub.db")).unwrap();
    conn.execute_batch(
        "INSERT OR IGNORE INTO agents (name, card, created_at, updated_at) VALUES
           ('orchestrator', '{}', 't', 't'), ('build', '{}', 't', 't');
         INSERT OR IGNORE INTO contexts (id, created_at, updated_at) VALUES ('c', 't', 't');
         INSERT INTO sessions (agent, directory, session_id, status, created_at) VALUES
           ('orchestrator', '/p', 'ses_orchestrator1', 'live', 't1'), ('build', '/p', 'ses_buildtab01', 'stale', 't2');
         INSERT INTO tasks (id, context_id, from_agent, to_agent, state, artifacts, created_at, updated_at, directory, from_session)
           VALUES ('aaaaaaaa-0000-4000-8000-000000000001', 'c', 'orchestrator', 'build', 'completed',
                   '[{\"name\":\"report\",\"parts\":[{\"text\":\"done\"}]}]', 't3', 't4', '/p', 'ses_orchestrator1');",
    )
    .unwrap();
    home
}

#[test]
fn once_prints_agents_sessions_tasks_and_attachments_as_a_tree() {
    let home = seeded("tree");
    let out = run(&home, &["graph", "--all", "--once"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let tree = text(&out.stdout);
    let lines: Vec<&str> = tree.lines().collect();
    assert_eq!(
        lines,
        [
            "⬤ build",
            "  ○ opencode buildtab  [stale]",
            "⬤ orchestrator",
            "  ○ opencode orchestr  [live]",
            "  ● aaaaaaaa  [completed]",
            "    ▪ report",
        ],
        "{tree}"
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn the_default_scope_is_the_current_project_and_oc_graph_is_the_same_command() {
    let home = seeded("scope");
    let own = run(&home, &["graph", "--once"]);
    assert!(own.status.success());
    assert_eq!(
        text(&own.stdout),
        "",
        "nothing in the hub belongs to this folder"
    );
    let via_oc = run(&home, &["oc", "graph", "--all", "--once"]);
    assert!(
        text(&via_oc.stdout).contains("⬤ orchestrator"),
        "{}",
        text(&via_oc.stderr)
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn it_reads_the_hub_and_never_writes_it() {
    let home = seeded("readonly");
    let db = home.join("hub.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    drop(conn);
    let before = std::fs::read(&db).unwrap();
    assert!(run(&home, &["graph", "--all", "--once"]).status.success());
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "the database file changed"
    );
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn without_a_terminal_or_a_hub_it_says_what_to_do() {
    let home = seeded("refusals");
    let piped = run(&home, &["graph", "--all"]);
    assert_eq!(piped.status.code(), Some(1));
    assert!(
        text(&piped.stderr).contains("use --once"),
        "{}",
        text(&piped.stderr)
    );
    let bad = run(&home, &["graph", "--limit", "0"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(text(&bad.stderr).contains("--limit takes 1 to 500"));
    let help = run(&home, &["graph", "--help"]);
    assert!(help.status.success());
    for needed in ["--once", "--all", "Mouse:", "/ searches"] {
        assert!(text(&help.stdout).contains(needed), "help lacks {needed}");
    }
    let empty = lab("no-hub");
    let none = run(&empty, &["graph", "--once"]);
    assert_eq!(none.status.code(), Some(1));
    assert!(
        text(&none.stderr).contains("no hub database"),
        "{}",
        text(&none.stderr)
    );
    assert!(
        !empty.join("hub.db").exists(),
        "looking never creates the database"
    );
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&empty);
}
