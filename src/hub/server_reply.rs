//! Shapes of what the hub sends back. The text of a task is already stored, so a reply repeats it
//! only when the caller asks to read it.
use super::server_tasks::clip;
use super::*;

/// Size of a default `get_task` reply and of one page of a paged read.
const GET_TASK_MAX_BYTES: usize = 4096;
/// Smallest share a clipped part is reduced to before whole entries are left out.
const MIN_PART_BYTES: usize = 64;
const CUT_MARK: &str = "…[truncated]";
/// States that wait on the requester: their question is delivered whole.
pub(super) const BLOCKING_STATES: [&str; 2] = ["input-required", "auth-required"];
/// States in which the assignee still needs the requester's messages whole.
const OPEN_STATES: [&str; 2] = ["submitted", "working"];

/// The first text part of a message.
pub(super) fn first_text(message: &Value) -> &str {
    message["parts"]
        .as_array()
        .and_then(|parts| parts.iter().find_map(|p| p["text"].as_str()))
        .unwrap_or_default()
}

/// Every text part of a message, one per line.
pub(super) fn all_text(message: &Value) -> String {
    message["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The acknowledgement of a state change: identity and state, no stored text.
pub(super) fn row_to_ack(r: &TaskRow) -> Value {
    json!({
        "id": r.id,
        "contextId": r.context_id,
        "from": r.from_agent,
        "to": r.to_agent,
        "state": r.state,
        "version": r.version,
    })
}

/// One entry of the requester's inbox: what happened and what there is to read.
pub(super) fn row_to_notice(r: &TaskRow) -> Value {
    let message = r.status_message.as_deref().map(parse).unwrap_or_default();
    let artifacts: Vec<Value> = parse(&r.artifacts)
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| json!({ "name": a["name"], "bytes": a["parts"].to_string().len() }))
        .collect();
    let mut notice = json!({
        "id": r.id,
        "contextId": r.context_id,
        "from": r.from_agent,
        "to": r.to_agent,
        "state": r.state,
        "eventId": format!("{}:{}:requester", r.id, message["messageId"].as_str().unwrap_or(&r.updated_at)),
        "summary": clip(first_text(&message)),
        "artifacts": artifacts,
    });
    if BLOCKING_STATES.contains(&r.state.as_str()) {
        notice["message"] = message;
    }
    notice
}

/// Remove from `history` the message that `status.message` already carries.
pub(super) fn drop_status_echo(task: &mut Value) {
    let Some(current) = task["status"]["message"]["messageId"]
        .as_str()
        .map(String::from)
    else {
        return;
    };
    if let Some(history) = task["history"].as_array_mut() {
        history.retain(|m| m["messageId"].as_str() != Some(current.as_str()));
    }
}

/// The longest start of `text` that fits `max_bytes` without splitting a character.
fn prefix(text: &str, max_bytes: usize) -> &str {
    let mut end = text.len().min(max_bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn chunks(text: &str) -> Vec<&str> {
    let mut rest = text;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let head = prefix(rest, GET_TASK_MAX_BYTES);
        out.push(head);
        rest = &rest[head.len()..];
    }
    out
}

/// One page of the whole task's JSON text; pages are numbered from 1.
pub(super) fn page(task: &Value, number: f64) -> Result<Value, String> {
    let text = task.to_string();
    let pages = chunks(&text);
    if number.fract() != 0.0 || number < 1.0 || number > pages.len() as f64 {
        return Err(format!(
            "'page' must be a whole number from 1 to {}",
            pages.len()
        ));
    }
    Ok(json!({
        "id": task["id"],
        "page": number as usize,
        "pages": pages.len(),
        "content": pages[number as usize - 1],
    }))
}

fn clip_string(value: &mut Value, max_bytes: usize) {
    if let Some(text) = value.as_str().filter(|t| t.len() > max_bytes) {
        *value = json!(format!("{}{CUT_MARK}", prefix(text, max_bytes)));
    }
}

/// Clip the parts (and artifact description) of one message or artifact. A part that is not text
/// is replaced by the start of its JSON.
fn clip_entry(entry: &mut Value, max_bytes: usize) {
    if let Some(description) = entry.get_mut("description") {
        clip_string(description, max_bytes);
    }
    let parts = entry.get_mut("parts").and_then(Value::as_array_mut);
    for part in parts.into_iter().flatten() {
        let json_text = part.to_string();
        if json_text.len() > max_bytes {
            let mut text = json!(part["text"].as_str().unwrap_or(&json_text));
            clip_string(&mut text, max_bytes);
            *part = json!({ "text": text });
        }
    }
}

fn clipped(task: &Value, max_bytes: usize, is_kept: &dyn Fn(&Value) -> bool) -> Value {
    let mut out = task.clone();
    let message = &mut out["status"]["message"];
    if message.is_object() && !is_kept(message) {
        clip_entry(message, max_bytes);
    }
    for key in ["history", "artifacts"] {
        for entry in out[key].as_array_mut().into_iter().flatten() {
            if !is_kept(entry) {
                clip_entry(entry, max_bytes);
            }
        }
    }
    out
}

/// Fit a task into the default reply size. A blocking question is never cut, nor is the brief of a
/// task that is still open; anything else that was cut is announced under `truncated`.
pub(super) fn cap(task: Value) -> Value {
    let text = task.to_string();
    let state = task["status"]["state"].as_str().unwrap_or_default();
    if text.len() <= GET_TASK_MAX_BYTES || BLOCKING_STATES.contains(&state) {
        return task;
    }
    let is_open = OPEN_STATES.contains(&state);
    let is_kept = |entry: &Value| is_open && entry["role"] == "user";
    let marker = json!({
        "fullBytes": text.len(),
        "pages": chunks(&text).len(),
        "hint": "call get_task with page=1..pages, or full=true",
    });
    let mut part_bytes = GET_TASK_MAX_BYTES / 2;
    loop {
        let mut out = clipped(&task, part_bytes, &is_kept);
        out["truncated"] = marker.clone();
        if out.to_string().len() <= GET_TASK_MAX_BYTES {
            return out;
        }
        if part_bytes <= MIN_PART_BYTES {
            if let Some(history) = out["history"].as_array_mut() {
                history.retain(|entry| is_kept(entry));
            }
            for artifact in out["artifacts"].as_array_mut().into_iter().flatten() {
                *artifact = json!({ "name": artifact["name"] });
            }
            return out;
        }
        part_bytes /= 2;
    }
}
