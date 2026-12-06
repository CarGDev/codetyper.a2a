use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// System folders only: `git` is there on Linux and macOS, a user's `opencode`, `claude` and `tmux` are not.
const SYSTEM_PATH: &str = "/usr/bin:/bin";

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("a2a-cc-statusline-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The binary with an empty environment, so nothing of the developer's or the CI runner's leaks in.
fn isolated(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codetypera2a"));
    command
        .env_clear()
        .current_dir(dir)
        .env("PATH", SYSTEM_PATH)
        .env("HOME", dir.join("home"))
        .env("CODETYPERA2A_HOME", dir.join("runtime"))
        .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
        .env("OPENCODE_CONFIG_DIR", dir.join("oc"))
        .env("OPENCODE_BIN", dir.join("no-opencode"))
        .env("A2A_DB", dir.join("hub.db"))
        .env("A2A_DISPATCHER_PID", dir.join("d.pid"))
        .env("A2A_STATUSLINE_DIR", dir.join("sub"));
    command
}

/// What a successful step printed, plus the text every later assertion shows about it.
struct Run {
    stdout: String,
    report: String,
}

/// Runs one step and fails with its name, exit status and stderr.
fn run(step: &str, dir: &Path, args: &[&str], stdin: &str) -> Run {
    let mut child = isolated(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("step '{step}': cannot start {args:?}: {error}"));
    let written = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    let out = child
        .wait_with_output()
        .unwrap_or_else(|error| panic!("step '{step}': cannot wait for {args:?}: {error}"));
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let report = format!(
        "step '{step}': {args:?} exit {}\nstdout: {stdout}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(written.is_ok(), "stdin write {written:?}\n{report}");
    assert!(out.status.success(), "{report}");
    Run { stdout, report }
}

fn oc(step: &str, dir: &Path, args: &[&str], stdin: &str) -> Run {
    run(step, dir, &[&["oc"], args].concat(), stdin)
}

#[test]
fn statusline_prints_one_line_and_exits_zero_on_any_stdin() {
    let dir = tmp("line");
    for stdin in [
        "",
        "{}",
        "garbage \u{0} {{{",
        r#"{"model":{"display_name":"x"}}"#,
    ] {
        let line = oc("footer without a hub", &dir, &["statusline"], stdin);
        assert_eq!(
            line.stdout, "a2a\n",
            "no hub database yet, so just the name; stdin {stdin:?}\n{}",
            line.report
        );
    }
    assert!(
        !dir.join("hub.db").exists(),
        "the status line must not create or migrate the hub"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn hooks_make_the_line_show_and_forget_a_subagent() {
    let dir = tmp("hooks");
    oc(
        "start hook",
        &dir,
        &["statusline", "--hook", "start"],
        r#"{"agent_id":"a1","agent_type":"Explore","session_id":"s"}"#,
    );
    let running = oc("footer with a subagent", &dir, &["statusline"], "{}");
    assert_eq!(
        running.stdout, "a2a · 1 subagent: Explore\n",
        "{}",
        running.report
    );
    oc(
        "stop hook",
        &dir,
        &["statusline", "--hook", "stop"],
        r#"{"agent_id":"a1"}"#,
    );
    let stopped = oc("footer after stop", &dir, &["statusline"], "{}");
    assert_eq!(stopped.stdout, "a2a\n", "{}", stopped.report);
    oc(
        "a bad hook payload still exits 0",
        &dir,
        &["statusline", "--hook", "start"],
        "not json",
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn init_claude_adds_the_status_line_once() {
    let dir = tmp("init");
    let init = |step: &str| {
        let args = ["init", "--claude", "--yes", "--no-models"];
        let done = run(step, &dir, &args, "");
        let settings = std::fs::read_to_string(dir.join("claude/settings.json"))
            .unwrap_or_else(|error| panic!("no settings.json: {error}\n{}", done.report));
        (settings, done.report)
    };
    let (first, report) = init("first init");
    assert!(
        first.contains("\"statusLine\"")
            && first.contains("--hook start")
            && first.contains("--hook stop"),
        "{first}\n{report}"
    );
    let (second, report) = init("second init");
    assert_eq!(second, first, "a second run changes nothing\n{report}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A hub with two finished tasks for the orchestrator (one in this folder, one elsewhere) and one still running.
fn seeded(name: &str) -> PathBuf {
    let dir = tmp(name);
    oc(
        "create the hub",
        &dir,
        &["continue", "__statusline_seed__"],
        "",
    );
    let c = rusqlite::Connection::open(dir.join("hub.db")).unwrap();
    c.execute(
        "DELETE FROM hop_allow WHERE context_id='__statusline_seed__'",
        [],
    )
    .unwrap();
    c.execute("DELETE FROM contexts WHERE id='__statusline_seed__'", [])
        .unwrap();
    c.execute_batch(
        "INSERT INTO agents (name, card, created_at, updated_at) VALUES ('orchestrator','{}','t','t'), ('mentor','{}','t','t');
         INSERT INTO contexts (id, created_at, updated_at) VALUES ('c1','t','t');",
    )
    .unwrap();
    for (id, state, dir_, msg) in [
        ("aaaaaaaa-1", "completed", "/proj/a", "the review is done"),
        (
            "bbbbbbbb-2",
            "input-required",
            "/elsewhere",
            "which branch?",
        ),
        ("cccccccc-3", "working", "/proj/a", "busy"),
    ] {
        let status = serde_json::json!({"role":"agent","parts":[{"text":msg}]}).to_string();
        c.execute(
            "INSERT INTO tasks (id, context_id, from_agent, to_agent, state, status_message, created_at, updated_at, directory, from_directory)
             VALUES (?, 'c1', 'orchestrator', 'mentor', ?, ?, '2026-10-24T00:00:00.000Z', '2026-10-24T00:00:01.000Z', ?, ?)",
            rusqlite::params![id, state, status, dir_, dir_],
        )
        .unwrap();
    }
    dir
}

#[test]
fn the_inbox_hook_adds_the_finished_results_of_this_folder_once() {
    let dir = seeded("inbox");
    let inbox = |step: &str, stdin: &str| oc(step, &dir, &["statusline", "--hook", "inbox"], stdin);
    let first = inbox(
        "first delivery",
        r#"{"hook_event_name":"UserPromptSubmit","cwd":"/proj/a","prompt":"hi"}"#,
    );
    let v: serde_json::Value = serde_json::from_str(first.stdout.trim())
        .unwrap_or_else(|error| panic!("not JSON: {error}\n{}", first.report));
    assert_eq!(
        v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit",
        "{}",
        first.report
    );
    let text = v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap_or_else(|| panic!("no additionalContext\n{}", first.report));
    assert!(
        text.contains("aaaaaaaa")
            && text.contains("completed")
            && text.contains("the review is done"),
        "{}",
        first.report
    );
    assert!(text.contains("mcp__a2a__get_task"), "{}", first.report);
    assert!(
        !text.contains("bbbbbbbb") && !text.contains("cccccccc"),
        "other folders and running tasks stay out\n{}",
        first.report
    );
    let other = inbox("another folder", r#"{"cwd":"/not-a-seeded-folder"}"#);
    assert!(
        other.stdout.trim().is_empty(),
        "folder scoped\n{}",
        other.report
    );
    let again = inbox("second delivery", r#"{"cwd":"/proj/a"}"#);
    assert!(
        again.stdout.trim().is_empty(),
        "delivered once, then silent\n{}",
        again.report
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_inbox_hook_is_silent_without_a_hub_or_on_bad_input() {
    let dir = tmp("inbox-none");
    for stdin in ["", "not json", "{}"] {
        let silent = oc(
            "inbox without a hub",
            &dir,
            &["statusline", "--hook", "inbox"],
            stdin,
        );
        assert!(
            silent.stdout.is_empty(),
            "stdin {stdin:?}\n{}",
            silent.report
        );
    }
    assert!(!dir.join("hub.db").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_footer_counts_results_waiting_without_consuming_them() {
    let dir = seeded("footer");
    let first = oc("first footer", &dir, &["statusline"], "{}");
    assert!(
        first.stdout.contains("2 results waiting"),
        "{}",
        first.report
    );
    let second = oc("second footer", &dir, &["statusline"], "{}");
    assert_eq!(
        first.stdout, second.stdout,
        "reading the footer marks nothing\n{}",
        second.report
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_mode_reads_its_stdin_so_the_writer_never_gets_a_broken_pipe() {
    let dir = tmp("drain");
    // Larger than any pipe buffer: the write only succeeds if the command reads it.
    let payload = " ".repeat(512 * 1024);
    let modes: [&[&str]; 2] = [&["statusline"], &["statusline", "--hook", "inbox"]];
    for args in modes {
        oc("large stdin", &dir, args, &payload);
    }
    assert!(!dir.join("hub.db").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
