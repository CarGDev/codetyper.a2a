//! The prompt a wake-up carries, written from the typed event behind it. Every word is the harness's own: ids,
//! states, codes from the closed failure list and the tools the receiver may call next. Nothing an agent wrote (a
//! summary, a question, a report) is ever put into a prompt; the receiver reads that through `get_task`, as data.
//! So a worker's report cannot inject an instruction into another agent's prompt.
//!
//! Two shapes are a contract with other code and stay fixed: an assignee wake starts with
//! `A2A: you are agent "<name>". Task <id> is waiting for you` and a requester wake with `A2A: task <id> that you
//! sent to` (`claude_task_session` reads the task id from them), and a requester wake fits the pane limit of
//! `wake::one_line`.
use super::backend::Style;
use crate::hub::db::TaskRow;

/// What the hub knows about the event, looked up by the dispatcher before the prompt is written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub execution_id: Option<String>,
    pub attempt: i64,
    /// A code of `hub::failure`, for a task that ended badly.
    pub failure_code: Option<String>,
    /// The open question: its id and who may decide (`requester` or `human`).
    pub question: Option<(i64, String)>,
    /// The assignee's last turn ended without a report: ask where the task stands.
    pub checkpoint: bool,
    /// Recovery tools the requester still has budget for.
    pub can_retry: bool,
    pub can_reassign: bool,
}

fn assignee_text(t: &TaskRow, style: &Style, facts: &Facts) -> String {
    let p = style.tool_prefix;
    let proj = t
        .directory
        .as_deref()
        .map(|d| format!(" (project {d})"))
        .unwrap_or_default();
    let execution = facts.execution_id.as_deref().unwrap_or("unknown");
    let head = format!(
        "A2A: you are agent \"{to}\". Task {id} is waiting for you{proj}. [A2A EXECUTION CONTEXT: task {id}, execution {execution} (attempt {attempt}), context {ctx}, requester \"{from}\". The hub keeps this for you.]",
        to = t.to_agent,
        id = t.id,
        attempt = facts.attempt.max(1),
        ctx = t.context_id,
        from = t.from_agent,
    );
    let recover = format!(
        "{p}get_current_task {{agent:\"{to}\", taskId:\"{id}\"}} returns the whole brief, every requirement and any answer, now and whenever you lose track",
        to = t.to_agent,
        id = t.id
    );
    let body = match facts.checkpoint {
        true => format!(
            " [A2A EXECUTION CHECKPOINT] Your previous turn ended while this task was still open and nothing was reported. Say where it stands: done or failed -> {p}report_task_result; a decision you need -> {p}ask_question (never leave a question only in the chat); work remains -> continue, then report. {recover}."
        ),
        false => format!(
            " Call {recover}. Mark it with {p}update_task state \"working\", do the work, then finish with {p}report_task_result {{agent, outcome, summary, files, evidence, blockers}} (failed or blocked needs a blocker code). A decision you cannot take goes through {p}ask_question."
        ),
    };
    format!(
        "{head}{body} The hub routes results and questions to your requester: never report by creating a new task. The only orchestrator is \"orchestrator\" (never \"gentle-orchestrator\"); do not send it work. Your lease is renewed while this turn runs: do not call {p}heartbeat_task.{tail}{note}",
        tail = crate::dispatcher::report::assignee_tail(),
        note = style.assignee_note
    )
}

fn requester_text(t: &TaskRow, style: &Style, facts: &Facts) -> String {
    let p = style.tool_prefix;
    let head = format!(
        "A2A: task {id} that you sent to \"{to}\" is now {state}.",
        id = t.id,
        to = t.to_agent,
        state = t.state
    );
    let read = format!(
        "{p}get_task {{id:\"{id}\", view:\"summary\", agent:\"{from}\"}}",
        id = t.id,
        from = t.from_agent
    );
    if matches!(t.state.as_str(), "input-required" | "auth-required") {
        let authority = match &facts.question {
            Some((id, who)) if who == "human" => {
                format!(" Question {id}: only the user may decide it.")
            }
            Some((id, _)) => format!(" Question {id}."),
            None => String::new(),
        };
        return format!(
            "{head}{authority} Call {read} and pop the whole question up for the user now, with your interactive question tool (every option, the default, free text allowed), or in the chat when you have none. Send their reply, in their own words, with {p}answer_question {{from, taskId, answer, userConfirmed:true}}; they never need a task id, an option number or a command."
        );
    }
    if t.state == "verifying" {
        return format!(
            "{head} Event task.verification_required, attempt {attempt}. The result is in, but the task has acceptance criteria and is not done until they are settled. Call {p}get_task {{id:\"{id}\", view:\"criteria\", agent:\"{from}\"}}, check each one yourself or through a reviewer, then record the verdicts with {p}verify_task. A failed criterion sends the task back for repair.",
            attempt = facts.attempt.max(1),
            id = t.id,
            from = t.from_agent
        );
    }
    if matches!(t.state.as_str(), "failed" | "rejected") {
        let code = facts
            .failure_code
            .as_deref()
            .map(|code| format!(" Code {code}."))
            .unwrap_or_default();
        let recover = match (facts.can_retry, facts.can_reassign) {
            (true, true) => format!(
                " You may {p}retry_task or {p}reassign_task: the task keeps its brief and requirements, never rebuild it by hand."
            ),
            (true, false) => format!(
                " You may {p}retry_task (the task keeps its brief and requirements); its reassignment budget is spent."
            ),
            (false, true) => format!(
                " You may {p}reassign_task (the task keeps its brief and requirements); its retry budget is spent."
            ),
            (false, false) => " Its recovery budgets are spent: tell the user.".to_string(),
        };
        return format!(
            "{head} Event task.failed, attempt {attempt}.{code} Call {read} for the blockers (reading it confirms receipt).{recover}{tail}",
            attempt = facts.attempt.max(1),
            tail = crate::dispatcher::report::requester_tail()
        );
    }
    format!(
        "{head} Event task.{state}, attempt {attempt}. Call {read} (reading it confirms receipt), judge the result, then continue your plan, or ask the user if it needs their decision.{tail}",
        state = t.state,
        attempt = facts.attempt.max(1),
        tail = crate::dispatcher::report::requester_tail()
    )
}

pub(super) fn nudge_text(kind: &str, t: &TaskRow, style: &Style, facts: &Facts) -> String {
    match kind {
        "assignee" => assignee_text(t, style, facts),
        _ => requester_text(t, style, facts),
    }
}

/// What the requester's own estimate changes for the assignee. A task called trivial or small is itself the approved
/// task, so a worker whose rules ask for plan, design and tasks documents does not stop to ask for them.
pub(super) fn size_note(size: Option<&str>) -> &'static str {
    match size {
        Some("trivial") => {
            " SIZE trivial: this message is the approved task. Change it directly: no plan.md, design.md or tasks.md, no new test unless one already covers it, run only the check that proves it. Ask nothing: take the obvious default and name it as ASSUMED. Report in 3 lines."
        }
        Some("small") => {
            " SIZE small: this message is the approved task: no plan.md, design.md or tasks.md. One focused test and targeted checks only; ask only if nothing safe can be assumed."
        }
        _ => "",
    }
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/prompts_tests.rs"]
mod tests;
