//! Unit tests for the Claude Code backend.
use super::*;
use crate::dispatcher::claude_stream::{Outcome, render_event};

#[test]
fn a_result_object_or_the_last_result_of_an_event_list_is_parsed() {
    let one = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-1","total_cost_usd":0.1}"#;
    assert_eq!(
        parse_result(one),
        Some(Outcome {
            is_error: false,
            text: "done".into(),
            session_id: Some("s-1".into())
        })
    );
    let list = r#"[{"type":"system","session_id":"s-1"},{"type":"result","is_error":true,"result":"Credit balance is too low","session_id":"s-1"}]"#;
    assert_eq!(
        parse_result(list),
        Some(Outcome {
            is_error: true,
            text: "Credit balance is too low".into(),
            session_id: Some("s-1".into())
        })
    );
    assert_eq!(parse_result("not json"), None);
    assert_eq!(parse_result(r#"{"type":"system"}"#), None);
    assert_eq!(
        parse_result(&format!("noise\n{one}\n")),
        Some(Outcome {
            is_error: false,
            text: "done".into(),
            session_id: Some("s-1".into())
        })
    );
}

#[test]
fn the_agents_tools_line_becomes_the_allow_list_and_always_has_the_hub() {
    let file = "---\nname: coder\ndescription: d, with a comma\ntools: Read, Bash, Agent(a, b), mcp__engram__*\nmodel: sonnet\n---\nbody\ntools: not this one\n";
    assert_eq!(
        allowed_tools(Some(file)),
        [
            "Read",
            "Bash",
            "Agent(a, b)",
            "mcp__engram__*",
            "mcp__a2a__*"
        ]
    );
    let hub = "---\ntools: mcp__a2a__*, Read\n---\n";
    assert_eq!(
        allowed_tools(Some(hub)),
        ["mcp__a2a__*", "Read"],
        "not added twice"
    );
    let none = allowed_tools(Some("---\nname: x\n---\nbody"));
    assert!(
        none.contains(&"Edit".to_string()) && none.contains(&"mcp__a2a__*".to_string()),
        "no tools line = the usual working set: {none:?}"
    );
    assert_eq!(allowed_tools(None), none);
}

#[test]
fn the_first_wake_names_the_session_and_later_ones_resume_it() {
    let tools = vec!["Read".to_string(), "mcp__a2a__*".to_string()];
    let first = argv("hi", "coder", "uuid-1", false, Some("/p"), "/p", &tools);
    assert_eq!(
        first,
        [
            "-p",
            "hi",
            "--output-format",
            "stream-json",
            "--verbose",
            "--agent",
            "coder",
            "--session-id",
            "uuid-1",
            "--allowedTools",
            "Read",
            "mcp__a2a__*"
        ]
    );
    let later = argv("hi", "coder", "uuid-1", true, Some("/p/sub"), "/p", &tools);
    assert_eq!(
        later,
        [
            "-p",
            "hi",
            "--output-format",
            "stream-json",
            "--verbose",
            "--agent",
            "coder",
            "--resume",
            "uuid-1",
            "--add-dir",
            "/p/sub",
            "--allowedTools",
            "Read",
            "mcp__a2a__*"
        ]
    );
    assert_eq!(
        *first.last().unwrap(),
        "mcp__a2a__*",
        "the variadic list comes last so it cannot swallow other flags"
    );
}

#[test]
fn stream_events_render_as_readable_lines() {
    let init = r#"{"type":"system","subtype":"init","model":"sonnet"}"#;
    assert_eq!(render_event(init), ["-- turn started (sonnet) --"]);
    let msg = r#"{"type":"assistant","message":{"content":[{"type":"text","text":" hello "},{"type":"tool_use","name":"Read","input":{"file_path":"/a"}},{"type":"thinking"}]}}"#;
    assert_eq!(
        render_event(msg),
        ["hello", "> Read {\"file_path\":\"/a\"}"]
    );
    assert_eq!(
        render_event(r#"{"type":"result","is_error":true}"#),
        ["-- turn failed --"]
    );
    assert_eq!(
        render_event(r#"{"type":"result","is_error":false}"#),
        ["-- turn done --"]
    );
    assert!(render_event("noise").is_empty() && render_event(r#"{"type":"user"}"#).is_empty());
}

#[test]
fn the_window_command_follows_the_log_and_survives_the_oc_name() {
    let log = Path::new("/r/s 1.log");
    assert_eq!(
        follow_command(Path::new("/b/codetypera2a"), log),
        "A2A_STATUS_WINDOW=1 A2A_NO_DISPATCHER=1 '/b/codetypera2a' oc follow '/r/s 1.log'"
    );
    assert!(follow_command(Path::new("/b/oc"), log).contains("'/b/oc' follow "));
}

#[test]
fn a_stream_log_settles_like_the_old_single_result() {
    let log = "{\"type\":\"system\",\"subtype\":\"init\"}\n{\"type\":\"result\",\"is_error\":false,\"result\":\"ok\",\"session_id\":\"s\"}\n";
    assert_eq!(
        settle(Some(0), log, ""),
        Settled {
            failure: None,
            started: true
        }
    );
}

#[test]
fn exit_codes_and_error_results_map_to_failures() {
    let ok = r#"{"type":"result","is_error":false,"result":"done","session_id":"s"}"#;
    assert_eq!(
        settle(Some(0), ok, ""),
        Settled {
            failure: None,
            started: true
        }
    );
    let bad = r#"{"type":"result","is_error":true,"result":"Credit balance is too low","session_id":"s"}"#;
    assert_eq!(
        settle(Some(1), bad, "x"),
        Settled {
            failure: Some("Credit balance is too low".into()),
            started: true
        }
    );
    assert_eq!(
        settle(Some(1), "", "boom\nmore"),
        Settled {
            failure: Some("claude exited with code 1: boom".into()),
            started: false
        }
    );
    assert_eq!(
        settle(Some(0), bad, ""),
        Settled {
            failure: Some("Credit balance is too low".into()),
            started: true
        }
    );
    assert_eq!(
        settle(Some(0), "plain text", ""),
        Settled {
            failure: None,
            started: true
        },
        "a clean exit is a success"
    );
    assert_eq!(
        settle(None, "", ""),
        Settled {
            failure: None,
            started: false
        },
        "killed by a signal (oc cancel): not a failure"
    );
}

fn backend_in(name: &str) -> ClaudeBackend {
    let runs = std::env::temp_dir().join(format!("a2a-runs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&runs);
    std::fs::create_dir_all(&runs).unwrap();
    ClaudeBackend {
        runs,
        bin: "claude".into(),
        failures: Arc::default(),
        auth: std::sync::OnceLock::new(),
        warned: Mutex::default(),
        usage_db: None,
    }
}

#[test]
fn a_run_file_with_a_reserved_pid_is_not_a_run() {
    let backend = backend_in("reserved");
    for (n, content) in ["0", "1", "2147483648", "4294967295", "-5", "abc", ""]
        .iter()
        .enumerate()
    {
        let session = format!("s{n}");
        std::fs::write(backend.pid_file(&session), content).unwrap();
        assert_eq!(backend.running_pid(&session), None, "{content:?}");
        assert!(
            !backend.pid_file(&session).exists(),
            "{content:?} stays behind"
        );
    }
    let _ = std::fs::remove_dir_all(&backend.runs);
}

#[test]
fn a_run_file_naming_a_process_outside_its_own_group_never_signals_a_group() {
    let backend = backend_in("group");
    let mut bystander = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    std::fs::write(backend.pid_file("s"), bystander.id().to_string()).unwrap();
    let interrupted = backend.interrupt("s");
    let alive = bystander.try_wait().unwrap().is_none();
    let _ = bystander.kill();
    let _ = bystander.wait();
    assert!(interrupted.is_err(), "no run is in progress");
    assert!(alive, "the bystander was signalled");
    let _ = std::fs::remove_dir_all(&backend.runs);
}

#[test]
fn a_run_that_leads_its_own_group_is_found_and_interrupted() {
    use std::os::unix::process::CommandExt;
    let backend = backend_in("leader");
    let mut run = std::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    std::fs::write(backend.pid_file("s"), run.id().to_string()).unwrap();
    assert_eq!(backend.running_pid("s"), Some(run.id()));
    assert!(backend.interrupt("s").is_ok());
    let stopped = (0..250).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        run.try_wait().unwrap().is_some()
    });
    let _ = run.kill();
    let _ = run.wait();
    assert!(stopped, "the run's group was not interrupted");
    let _ = std::fs::remove_dir_all(&backend.runs);
}

const DENIED_RESULT: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"I do not have permission to do that.","session_id":"s-1","permission_denials":[{"tool_name":"Bash","tool_use_id":"t1","tool_input":{}},{"tool_name":"Edit","tool_use_id":"t2","tool_input":{}}]}"#;

#[test]
fn a_turn_that_was_refused_tools_fails_naming_them() {
    let settled = settle(Some(0), DENIED_RESULT, "");
    let why = settled.failure.expect("a refusal is reported");
    assert!(why.starts_with("tool(s) refused: Bash, Edit."), "{why}");
    assert!(settled.started);
    assert!(!why.contains('\n'), "{why}");
}

#[test]
fn a_refusal_is_added_to_an_error_the_turn_already_reported() {
    let result = DENIED_RESULT.replace(
        r#""is_error":false,"result":"I do not have permission to do that.""#,
        r#""is_error":true,"result":"API Error: overloaded""#,
    );
    let why = settle(Some(1), &result, "").failure.unwrap();
    assert!(why.starts_with("API Error: overloaded"), "{why}");
    assert!(why.contains("tool(s) refused: Bash, Edit."), "{why}");
}

#[test]
fn a_clean_turn_and_a_cancelled_turn_report_no_refusal() {
    let clean = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-1","permission_denials":[]}"#;
    assert_eq!(settle(Some(0), clean, "").failure, None);
    assert_eq!(
        settle(None, DENIED_RESULT, "").failure,
        None,
        "oc cancel is not a failure"
    );
}

#[test]
fn every_run_passes_the_allow_list_even_when_it_resumes_a_session() {
    let tools = allowed_tools(Some("---\ntools: Read\n---\n"));
    for resume in [false, true] {
        let args = argv("go", "build", "s-1", resume, None, "/p", &tools);
        let at = args
            .iter()
            .position(|a| a == "--allowedTools")
            .expect("--allowedTools is always passed");
        assert_eq!(&args[at + 1..], ["Read", "mcp__a2a__*"], "resume={resume}");
        assert!(
            !args
                .iter()
                .any(|a| a.contains("dangerously") || a == "--permission-mode"),
            "{args:?}"
        );
    }
}

#[test]
fn a_stale_agent_file_still_gets_the_hub_and_the_subagent_list_on_the_allow_list() {
    let dir = std::env::temp_dir().join(format!("a2a-allow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let agents = dir.join("project/.claude/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("orchestrator.md"),
        "---\nname: orchestrator\ntools: Read\n---\nbody\n",
    )
    .unwrap();
    let project = dir.join("project");
    let tools =
        backend_in("allow").allowed_in(&dir.join("claude"), "orchestrator", project.to_str());
    assert!(tools.starts_with(&["Read".to_string()]), "{tools:?}");
    assert!(tools.contains(&"mcp__a2a__*".to_string()), "{tools:?}");
    let subagents: Vec<_> = tools.iter().filter(|t| t.starts_with("Agent(")).collect();
    assert_eq!(
        subagents.len(),
        1,
        "the template's subagent list, once: {tools:?}"
    );
    assert!(subagents[0].contains("code-reviewer"), "{subagents:?}");
    assert_eq!(
        std::fs::read_to_string(agents.join("orchestrator.md")).unwrap(),
        "---\nname: orchestrator\ntools: Read\n---\nbody\n",
        "a project copy is never rewritten"
    );
    let again =
        backend_in("allow").allowed_in(&dir.join("claude"), "orchestrator", project.to_str());
    assert_eq!(again, tools);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_agent_the_release_does_not_ship_keeps_exactly_its_own_list_plus_the_hub() {
    let dir = std::env::temp_dir().join(format!("a2a-allow-custom-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let agents = dir.join("project/.claude/agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("my-own-agent.md"),
        "---\ntools: Read, Bash\n---\n",
    )
    .unwrap();
    let tools = backend_in("allow").allowed_in(
        &dir.join("claude"),
        "my-own-agent",
        dir.join("project").to_str(),
    );
    assert_eq!(tools, ["Read", "Bash", "mcp__a2a__*"]);
    let _ = std::fs::remove_dir_all(&dir);
}
