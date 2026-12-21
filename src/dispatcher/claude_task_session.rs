//! One Claude conversation per (assignee agent, task) instead of one per agent, so a new task does not replay the
//! history of every earlier one. The run files (pid, log, failures) stay keyed by the registered session; only the
//! `--session-id` / `--resume` id changes.
use serde_json::Value;

pub(super) const PER_TASK_VAR: &str = "DISPATCH_CLAUDE_SESSION_PER_TASK";

/// How many task conversations the run's meta file remembers as started.
pub(super) const REMEMBERED_TASKS: usize = 64;

/// How many replacement conversations a task may get after its remembered ones lost their transcripts.
pub(super) const MAX_LOST_RETRIES: u32 = 8;

/// `DISPATCH_CLAUDE_SESSION_PER_TASK=0` restores one resumed conversation per agent.
pub(super) fn per_task_enabled_from(value: Option<&str>) -> bool {
    value.map(str::trim) != Some("0")
}

fn looks_like_id(id: &str) -> bool {
    id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// The task id in a prompt the dispatcher built for an assignee wake of `agent`; `None` for any other text. Only
/// the dispatcher's own wording matches, and the id must look like an id: a miss falls back to one conversation per
/// agent, so this never grants anything.
pub(super) fn task_of_assignee_prompt(text: &str, agent: &str) -> Option<String> {
    let rest = text.strip_prefix(&format!("A2A: you are agent \"{agent}\". Task "))?;
    let (id, tail) = rest.split_once(' ')?;
    (looks_like_id(id) && tail.starts_with("is waiting for you")).then(|| id.to_string())
}

/// The task a wake prompt of the dispatcher is about: an assignee wake of `agent` ("Task <id> is waiting for you") or a
/// requester wake ("task <id> that you sent"). Only the dispatcher's own wording at the very start of the prompt
/// counts; the one parser the conversation choice and the usage capture share.
pub(super) fn task_of_prompt(text: &str, agent: &str) -> Option<String> {
    task_of_assignee_prompt(text, agent).or_else(|| {
        let rest = text.strip_prefix("A2A: task ")?;
        let (id, tail) = rest.split_once(' ')?;
        (looks_like_id(id) && tail.starts_with("that you sent to ")).then(|| id.to_string())
    })
}

/// The task of a turn: the one the caller named in its options, else the one the dispatcher's own prompt names.
pub(super) fn task_for_turn(named: Option<&str>, text: &str, agent: &str) -> Option<String> {
    named
        .map(String::from)
        .or_else(|| task_of_prompt(text, agent))
}

fn fnv(seed: u64, text: &str) -> u64 {
    let mut h = seed;
    for b in text.bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// A stable UUID-shaped id for (agent, task). Not an RFC 4122 v5 (that needs a hash crate this product does not use).
pub(super) fn conversation_id(agent: &str, task: &str) -> String {
    conversation_id_nth(agent, task, 0)
}

/// The first few ids a conversation of (agent, task) can have.
pub(super) fn conversation_ids(agent: &str, task: &str) -> Vec<String> {
    (0..4)
        .map(|retry| conversation_id_nth(agent, task, retry))
        .collect()
}

/// The `retry`-th id of a task: 0 is the first, each later one replaces a conversation whose transcript was lost.
fn conversation_id_nth(agent: &str, task: &str, retry: u32) -> String {
    let name = match retry {
        0 => format!("{agent}\u{0}{task}"),
        n => format!("{agent}\u{0}{task}\u{0}{n}"),
    };
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&fnv(0xcbf2_9ce4_8422_2325, &name).to_be_bytes());
    bytes[8..].copy_from_slice(&fnv(0x8422_2325_cbf2_9ce4, &name).to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).to_string()
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Conversation {
    /// The id passed to `--session-id` / `--resume`.
    pub id: String,
    pub resume: bool,
    /// Set when the id is a per-task one (so the meta file must remember it once it has started).
    pub task: Option<String>,
}

/// Agents that are never the assignee of a wake and so never get a per-task conversation.
const SINGLE_SESSION_AGENTS: [&str; 1] = ["orchestrator"];

/// Which conversation a wake uses. An assignee wake of a task gets that task's own; everything else (the requester, the
/// orchestrator, a prompt that is not the dispatcher's, the opt-out) keeps the registered session and its `started`
/// flag. A remembered conversation is resumed only while its transcript is still on disk: when Claude Code has removed
/// it, the next id of the task is used (a fresh `--session-id`), at most `MAX_LOST_RETRIES` times, then a random
/// fresh id. A task never falls back to the agent's shared session: that one replays the history of every earlier
/// task, which is what per-task conversations exist to avoid.
pub(super) fn conversation(
    session: &str,
    agent: &str,
    text: &str,
    meta: &Value,
    per_task: bool,
    transcript_exists: &dyn Fn(&str) -> bool,
) -> Conversation {
    let single = Conversation {
        id: session.to_string(),
        resume: meta["started"].as_bool().unwrap_or(false),
        task: None,
    };
    if !per_task || SINGLE_SESSION_AGENTS.contains(&agent) {
        return single;
    }
    let Some(task) = task_of_assignee_prompt(text, agent) else {
        return single;
    };
    let remembered = |id: &str| {
        meta[STARTED_KEY]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == id))
    };
    for retry in 0..=MAX_LOST_RETRIES {
        let id = conversation_id_nth(agent, &task, retry);
        match (remembered(&id), transcript_exists(&id)) {
            (true, false) => continue,
            (is_remembered, on_disk) => {
                return Conversation {
                    resume: is_remembered || on_disk,
                    id,
                    task: Some(task),
                };
            }
        }
    }
    Conversation {
        id: uuid::Uuid::new_v4().to_string(),
        resume: false,
        task: Some(task),
    }
}

/// What a finished run leaves in the session's meta: for a per-task conversation, that it started; otherwise the
/// session's own `started` flag. The folder is always kept.
pub(super) fn note_finished(
    meta: &mut Value,
    conv: &Conversation,
    session: &str,
    cwd: &str,
    run_started: bool,
    transcript_exists: &dyn Fn(&str) -> bool,
) {
    if !meta.is_object() {
        *meta = Value::Object(Default::default());
    }
    if conv.task.is_some() {
        if run_started || transcript_exists(&conv.id) {
            mark_started(meta, &conv.id);
        }
    } else {
        let was = meta["started"].as_bool().unwrap_or(false);
        meta["started"] = Value::Bool(was || run_started || transcript_exists(session));
    }
    meta["cwd"] = Value::String(cwd.to_string());
}

const STARTED_KEY: &str = "started_conversations";

/// Remember that the conversation `id` exists (bounded to the newest `REMEMBERED_TASKS`).
pub(super) fn mark_started(meta: &mut Value, id: &str) {
    if !meta.is_object() {
        *meta = Value::Object(Default::default());
    }
    let list = meta[STARTED_KEY].take();
    let mut ids: Vec<Value> = list.as_array().cloned().unwrap_or_default();
    ids.retain(|v| v != id);
    ids.push(Value::String(id.to_string()));
    let excess = ids.len().saturating_sub(REMEMBERED_TASKS);
    ids.drain(..excess);
    meta[STARTED_KEY] = Value::Array(ids);
}

#[cfg(test)]
#[path = "../../tests/unit/dispatcher/claude_task_session_tests.rs"]
mod tests;
