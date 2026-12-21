//! The turn inspector: what a turn that ended without a report was probably trying to say. An agent that ends its
//! turn with "Should I reuse the service or write a new one?" and calls no tool has blocked itself silently; this
//! reads the last reply and decides, conservatively, whether it is a question for somebody.
//!
//! Structured signals come first and are not this file's business (a registered question, a report, a running
//! turn). This is the last resort, a deterministic text rule, deliberately narrow: a question mark alone is never
//! enough. Code, quotations and inline code are ignored, only the end of the reply counts, and the sentence must
//! address the reader with a decision. Anything else is `Unclear`, which leads to a checkpoint prompt, never to an
//! invented decision.
use super::*;
use crate::hub::questions::{self, broker};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEnd {
    /// The reply ends by asking the reader to decide something; the text is that closing part.
    Question(String),
    /// The reply claims the work is over (the one-token chat reply, or a STATUS line) but no result was reported.
    ClaimsDone,
    ClaimsFailed,
    Unclear,
}

/// Phrases that address the reader with a decision. Lower case.
const ASKS_THE_READER: [&str; 20] = [
    "should i",
    "shall i",
    "do you want",
    "would you like",
    "would you prefer",
    "which one",
    "which option",
    "which approach",
    "can you confirm",
    "could you confirm",
    "please confirm",
    "may i",
    "could you clarify",
    "can you clarify",
    "could you provide",
    "what should i",
    "how should i",
    "is it ok",
    "is that ok",
    "do i have permission",
];
/// The same without a question mark.
const WAITS_FOR_THE_READER: [&str; 4] = [
    "let me know which",
    "let me know whether",
    "let me know if you",
    "waiting for your",
];
/// The longest closing part that is kept as the question, in characters; the whole reply stays in the session.
const QUESTION_MAX_CHARS: usize = 1500;

/// The reply without what is not the agent speaking: fenced code, inline code, quoted lines and quoted strings.
fn spoken(text: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence
            || trimmed.starts_with('>')
            || line.starts_with("    ")
            || line.starts_with('\t')
        {
            continue;
        }
        let (mut in_code, mut in_quote) = (false, false);
        for c in line.chars() {
            match c {
                '`' => in_code = !in_code,
                '"' | '\u{201c}' | '\u{201d}' if !in_code => in_quote = !in_quote,
                _ if !in_code && !in_quote => out.push(c),
                _ => {}
            }
        }
        out.push('\n');
    }
    out
}

pub fn classify(reply: &str) -> TurnEnd {
    let spoken = spoken(reply);
    let closing = spoken
        .rsplit("\n\n")
        .map(str::trim)
        .find(|paragraph| !paragraph.is_empty())
        .unwrap_or_default();
    let lower = closing.to_lowercase();
    let token = lower.trim_matches(|c: char| !c.is_alphanumeric());
    if matches!(token, "done" | "send" | "updated") || lower.contains("status: completed") {
        return TurnEnd::ClaimsDone;
    }
    if token == "failed" || lower.contains("status: failed") {
        return TurnEnd::ClaimsFailed;
    }
    // only the last sentence decides: a question in the middle that the agent went on to answer itself is not one
    let last_sentence = lower
        .trim_end()
        .rsplit_terminator(['.', '!', '\n'])
        .find(|s| !s.trim().is_empty())
        .unwrap_or_default();
    let asks = last_sentence.trim_end().ends_with('?')
        && ASKS_THE_READER.iter().any(|phrase| lower.contains(phrase));
    let waits = WAITS_FOR_THE_READER
        .iter()
        .any(|phrase| last_sentence.contains(phrase));
    match asks || waits {
        true => TurnEnd::Question(closing.chars().take(QUESTION_MAX_CHARS).collect()),
        false => TurnEnd::Unclear,
    }
}

impl Dispatcher {
    /// The question the assignee's last turn ended with, when the backend can show that reply and it reads as one.
    /// Asked once per task: a task that already had a detected question is never inspected again, so a wrong guess
    /// cannot repeat.
    pub(super) fn detected_question(&self, t: &TaskRow) -> Option<String> {
        if self.cfg.dry
            || db::exists(
                &self.conn,
                "SELECT 1 FROM task_questions WHERE task_id = ? AND mechanism = 'detected'",
                &[&t.id],
            )
        {
            return None;
        }
        let dir = t.directory.as_deref()?;
        let session = self.agent_session_with(t, &t.to_agent, dir).ok()??;
        let since = crate::hub::lease_ops::latest_handover(&self.conn, &session)
            .ok()?
            .filter(|(task, _)| *task == t.id)?
            .1;
        let backend = self.backend_for_task(t, &t.to_agent);
        let reply = match backend.name() {
            // a headless Claude turn leaves its result in its own log file
            "claude" => crate::dispatcher::claude_stream::reply_in_log(
                &paths::claude_runs_dir().join(format!("{session}.log")),
                since,
            ),
            _ => backend.last_reply(&session, since),
        }?;
        let verdict = classify(&reply);
        self.event(
            t,
            "turn_inspected",
            &t.to_agent,
            match &verdict {
                TurnEnd::Question(_) => "question",
                TurnEnd::ClaimsDone => "claims-done",
                TurnEnd::ClaimsFailed => "claims-failed",
                TurnEnd::Unclear => "unclear",
            },
        );
        match verdict {
            TurnEnd::Question(text) => Some(text),
            _ => None,
        }
    }

    /// Park the task on a question nobody registered: it becomes an ordinary question of the task, marked as
    /// detected, and the requester is woken like for any other. The agent's words are stored as data on the task.
    pub(super) fn park_detected_question(&self, t: &TaskRow, text: &str) -> R<()> {
        let question = broker::Question {
            question: text.to_owned(),
            context: Some("The assignee's turn ended with this and registered no question; the dispatcher read it from its last reply. It may not be a real question.".into()),
            category: "clarification",
            options: Vec::new(),
            recommended: None,
            mechanism: "detected",
            native_id: None,
        };
        let execution = crate::hub::executions::ensure_current(&self.conn, &t.id)?;
        broker::register(
            &self.conn,
            &t.id,
            &t.context_id,
            Some(&execution.id),
            &t.to_agent,
            &question,
        )?;
        let note = format!(
            "detected_question: {}'s turn ended with what reads as a question, but it registered none. Its own words:\n\n{text}",
            t.to_agent
        );
        match self.post_system_message(t, "input-required", &note) {
            Ok(()) => {
                self.event(t, "question_detected", &t.to_agent, "plain text");
                Ok(())
            }
            Err(err) => {
                let _ = questions::close_as(&self.conn, &t.id, "superseded");
                Err(err)
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/turn_inspect_tests.rs"]
mod tests;
