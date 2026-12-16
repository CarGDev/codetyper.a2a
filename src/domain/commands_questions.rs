//! Question commands: an assignee asks, the requester answers, escalates or cancels.
use super::commands::{as_assignee, resolve_task};
use super::{Authorize, Caller, TERMINAL, ack, message};
use crate::hub::db::iso_ago_ms;
use crate::store::notifications::{self, Seen};
use crate::store::questions::{self, broker};
use crate::store::{events, tasks};
use rusqlite::Connection;
use serde_json::{Value, json};

pub struct RegisterQuestion<'a> {
    pub caller: Caller<'a>,
    pub task: Option<&'a str>,
    pub execution: Option<&'a str>,
    pub question: &'a broker::Question,
    pub expires_in_secs: Option<i64>,
}

/// An assignee asks. The question is stored whole, the task parks on it, and who may answer is decided here.
pub fn register_question(
    conn: &Connection,
    cmd: &RegisterQuestion,
    authorize: Authorize,
) -> Result<Value, String> {
    let (asked, agent) = (cmd.question, cmd.caller.agent);
    let row = resolve_task(conn, &cmd.caller, cmd.task)?;
    let id = row.id.as_str();
    authorize(&row)?;
    if row.to_agent != agent {
        return Err(format!(
            "only the assignee '{}' may ask on task {id} (you are '{agent}')",
            row.to_agent
        ));
    }
    if TERMINAL.contains(&row.state.as_str()) {
        return Err(format!(
            "task {id} is {} (terminal); there is nothing left to ask about",
            row.state
        ));
    }
    let execution = as_assignee(conn, &row, &cmd.caller, cmd.execution, "ask on")?;
    let (question_id, duplicate) =
        broker::register(conn, id, &row.context_id, Some(&execution.id), agent, asked)?;
    if !duplicate {
        let msg = message(
            "agent",
            agent,
            id,
            vec![
                json!({ "text": broker::render(asked) }),
                json!({ "data": { "questionId": question_id } }),
            ],
        );
        tasks::append(
            conn,
            &row,
            &msg,
            &tasks::Change {
                state: Some("input-required"),
                claim_as: Some(agent),
                clear_lease: true,
                ..Default::default()
            },
        )?;
        let expires = cmd
            .expires_in_secs
            .filter(|n| *n > 0)
            .map(|wait| iso_ago_ms(-wait * 1000));
        broker::set_question_message(
            conn,
            question_id,
            msg["messageId"].as_str(),
            expires.as_deref(),
        )?;
        events::record(
            conn,
            Some(id),
            Some(&row.context_id),
            "question_created",
            Some(agent),
            Some(&question_id.to_string()),
        );
        events::record(
            conn,
            Some(id),
            Some(&row.context_id),
            "state_change",
            Some(agent),
            Some("input-required"),
        );
    }
    let mut reply = ack(&tasks::find(conn, id)?);
    reply["questionId"] = json!(question_id);
    reply["duplicate"] = json!(duplicate);
    reply["authority"] = json!(broker::authority_for(asked.category));
    reply["routedTo"] = json!(row.from_agent);
    reply["next"] = json!("stop this turn: the answer arrives as a new prompt on this task");
    Ok(reply)
}

pub struct AnswerQuestion<'a> {
    pub from: &'a str,
    pub question_id: Option<i64>,
    pub task: Option<&'a str>,
    /// `answer`, `escalate` or `cancel`.
    pub action: &'a str,
    pub answer: Option<&'a str>,
    pub option_id: Option<&'a str>,
    pub user_confirmed: bool,
    pub reason: Option<&'a str>,
}

fn question_for(conn: &Connection, cmd: &AnswerQuestion) -> Result<Value, String> {
    if let Some(id) = cmd.question_id {
        return broker::get(conn, id)?.ok_or_else(|| format!("question not found: {id}"));
    }
    let task = cmd.task.ok_or("'questionId' or 'taskId' is required")?;
    let mut open = broker::list(conn, &[("taskId", task), ("state", "open")], 2)?;
    match open.len() {
        1 => Ok(open.remove(0)),
        0 => Err(format!("task {task} has no open question")),
        _ => Err(format!(
            "task {task} has several open questions: pass questionId"
        )),
    }
}

/// The requester answers, escalates or cancels a question. `as_requester` is the transport's proof that the caller
/// may act as the task's requester.
pub fn answer_question(
    conn: &Connection,
    cmd: &AnswerQuestion,
    authorize: Authorize,
    as_requester: Authorize,
) -> Result<Value, String> {
    let from = cmd.from;
    let question = question_for(conn, cmd)?;
    let qid = question["id"].as_i64().unwrap_or_default();
    let task_id = question["taskId"].as_str().unwrap_or_default().to_owned();
    let row = tasks::find(conn, &task_id)?;
    authorize(&row)?;
    let event = |kind: &str, detail: &str| {
        events::record(
            conn,
            Some(&task_id),
            Some(&row.context_id),
            kind,
            Some(from),
            Some(detail),
        )
    };
    if cmd.action == "cancel" {
        if from != row.to_agent && from != row.from_agent {
            return Err("only the asker or the requester may cancel a question".into());
        }
        broker::cancel(conn, qid)?;
        event("question_canceled", cmd.reason.unwrap_or(""));
        return Ok(json!({ "questionId": qid, "state": "closed", "resolution": "canceled" }));
    }
    if from != row.from_agent {
        return Err(format!(
            "only the requester '{}' may answer or escalate this question (you are '{from}')",
            row.from_agent
        ));
    }
    as_requester(&row)?;
    if cmd.action == "escalate" {
        if !broker::escalate(conn, qid)? {
            return Err(format!(
                "question {qid} is {}; only an open question can be escalated",
                question["state"]
            ));
        }
        event("question_escalated", cmd.reason.unwrap_or(""));
        return Ok(
            json!({ "questionId": qid, "state": "open", "authority": "human",
            "next": "put the whole question to the user; answer with userConfirmed=true once they decided" }),
        );
    }
    if cmd.action != "answer" {
        return Err("'action' must be answer, escalate or cancel".into());
    }
    let text = broker::answer_text(&question, cmd.option_id, cmd.answer)?;
    if question["state"] != "open" {
        // the same answer again is the same answer; a different one cannot replace it
        return match question["answer"].as_str() == Some(text.as_str()) {
            true => Ok(json!({ "questionId": qid, "state": question["state"], "duplicate": true })),
            false => Err(format!(
                "question {qid} is already {}; its answer cannot be changed",
                question["state"]
            )),
        };
    }
    if TERMINAL.contains(&row.state.as_str()) {
        questions::close(conn, &task_id)?;
        return Err(format!(
            "task {task_id} is {}: the answer came too late and resumes nothing",
            row.state
        ));
    }
    if question["authority"] == "human" && !cmd.user_confirmed {
        return Err(format!(
            "question {qid} ({}) needs a person's decision: put it to the user whole, then answer with userConfirmed=true. An agent cannot settle it on its own.",
            question["category"].as_str().unwrap_or_default()
        ));
    }
    let mut msg = message("user", from, &task_id, vec![json!({ "text": text })]);
    msg["questionId"] = json!(qid);
    tasks::append(
        conn,
        &row,
        &msg,
        &tasks::Change {
            state: Some("submitted"),
            reset_delivery_budget: true,
            ..Default::default()
        },
    )?;
    questions::answer(conn, &task_id, from, &text)?;
    broker::set_answer_message(conn, qid, msg["messageId"].as_str())?;
    notifications::acknowledge(conn, &task_id, Seen::Acted, Some("answered"))?;
    event(
        "question_answered",
        &json!({ "questionId": qid, "userConfirmed": cmd.user_confirmed }).to_string(),
    );
    event("state_change", "submitted");
    let mut reply = ack(&tasks::find(conn, &task_id)?);
    reply["questionId"] = json!(qid);
    reply["delivery"] =
        json!("the task is reopened; the dispatcher hands the answer to the execution that asked");
    Ok(reply)
}
