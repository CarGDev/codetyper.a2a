//! The `orchestration` scenario of `codetypera2a eval`: the whole loop through the real hub and the real
//! dispatcher against a fake opencode. A worker that only knows its own name finds its task, asks, is answered,
//! reports, and the result is verified; every hand-over between them is the dispatcher's doing, not a model's.
use super::*;

fn wait_for(sb: &Sandbox, needle: &str, at_least: usize) -> Result<(), String> {
    let end = Instant::now() + Duration::from_secs(30);
    while sb.calls(needle) < at_least {
        if Instant::now() > end {
            return Err(format!(
                "timed out waiting for {at_least} x `{needle}` (saw {})",
                sb.calls(needle)
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Retry `check` until it passes or 30 s go by, then return its last error. The fake opencode logs a prompt while
/// the dispatcher is still delivering it; what the dispatcher records after the delivery (the session it bound, the
/// answer it delivered) lands a moment later, so a check of that state must wait for it, not for the log line.
fn eventually<T>(mut check: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        match check() {
            Ok(value) => return Ok(value),
            Err(err) if Instant::now() > end => return Err(err),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn field<'a>(value: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(value, |at, key| &at[*key])
}

fn want(what: &str, got: &Value, expected: Value) -> Result<(), String> {
    match *got == expected {
        true => Ok(()),
        false => Err(format!("{what}: expected {expected}, got {got}")),
    }
}

pub(super) fn orchestration() -> Check {
    let mut sb = Sandbox::new("mentor", 40)?;
    sb.dispatchers(1)?;
    let task = sb.hub("send_message", json!({
        "from": "orchestrator", "to": "mentor", "text": "explain borrowing", "directory": sb.project,
        "sessionId": "orch1", "contextId": "eval-orchestration", "acceptanceCriteria": ["the explanation has an example"],
    }))?;
    let id = task["id"]
        .as_str()
        .ok_or_else(|| format!("no task id: {task}"))?
        .to_string();
    wait_for(&sb, ASSIGNEE_PROMPT, 1)?;
    if !sb.log().contains("A2A EXECUTION CONTEXT") {
        return Err("the assignee prompt carries no execution context".into());
    }
    // the worker remembers nothing but its name
    eventually(|| {
        let me = sb.hub(
            "get_current_task",
            json!({"agent": "mentor", "directory": sb.project}),
        )?;
        want(
            "current task",
            field(&me, &["current", "task", "id"]),
            json!(id),
        )?;
        want(
            "requester",
            field(&me, &["current", "requester"]),
            json!("orchestrator"),
        )?;
        want(
            "session bound by the dispatcher",
            field(&me, &["current", "execution", "sessionId"]),
            json!("ses_a1"),
        )
    })
    .map_err(|err| {
        format!(
            "{err}\n--- dispatcher log (last lines) ---\n{}",
            sb.dispatcher_log(15)
        )
    })?;
    let asked = sb.hub(
        "ask_question",
        json!({"agent": "mentor", "question": "For beginners or for experts?"}),
    )?;
    want(
        "task parks on the question",
        &asked["state"],
        json!("input-required"),
    )?;
    wait_for(&sb, REQUESTER_PROMPT, 1)?;
    let answered = sb.hub(
        "answer_question",
        json!({"from": "orchestrator", "questionId": asked["questionId"], "answer": "beginners"}),
    )?;
    want(
        "answer reopens the task",
        &answered["state"],
        json!("submitted"),
    )?;
    wait_for(&sb, ASSIGNEE_PROMPT, 2)?;
    eventually(|| {
        expect(
            "answers delivered to the asker",
            sb.count("SELECT COUNT(*) FROM task_questions WHERE resolution = 'delivered'")?
                as usize,
            1,
        )
    })?;
    let reported = sb.hub("report_task_result", json!({"agent": "mentor", "outcome": "completed", "summary": "explained with an example", "sideEffects": {"occurred": false}}))?;
    want(
        "a result with criteria is verified first",
        &reported["state"],
        json!("verifying"),
    )?;
    wait_for(&sb, REQUESTER_PROMPT, 2)?;
    let criteria = sb.hub("get_task", json!({"id": id, "view": "criteria"}))?;
    let verified = sb.hub("verify_task", json!({"from": "orchestrator", "id": id,
        "results": [{"criterionId": criteria["criteria"][0]["id"], "status": "passed", "evidence": "read it: there is one"}]}))?;
    want(
        "verified result completes the task",
        &verified["state"],
        json!("completed"),
    )?;
    wait_for(&sb, REQUESTER_PROMPT, 3)?;
    std::thread::sleep(Duration::from_millis(400));
    expect(
        "attempts at the task",
        sb.count("SELECT COUNT(*) FROM task_executions")? as usize,
        1,
    )?;
    eventually(|| {
        let reached = sb.count("SELECT COUNT(*) FROM delivery_attempts WHERE status = 'delivered' AND target_session_id IS NOT NULL")?;
        match reached >= 5 {
            true => Ok(()),
            false => Err(format!(
                "only {reached} deliveries recorded with the session they reached, want at least 5"
            )),
        }
    })?;
    let trace = sb.hub("get_task", json!({"id": id, "view": "trace"}))?;
    let kinds: Vec<&str> = trace["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["kind"].as_str())
        .collect();
    for kind in [
        "task_created",
        "handover",
        "question_created",
        "question_answered",
        "question_resolved",
        "task_result",
        "task_verified",
    ] {
        if !kinds.contains(&kind) {
            return Err(format!("no {kind} event in {kinds:?}"));
        }
    }
    Ok("found its task, asked, was answered, reported, was verified: 2 worker prompts, 3 requester prompts".into())
}
