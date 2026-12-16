//! The question broker: every way a question can reach the hub (the `ask_question` tool, a blocker in a task
//! result, a native backend question, a permission request, a question the dispatcher detected in a finished turn)
//! becomes one row of `task_questions` with one lifecycle. A question is stored whole, tied to the execution that
//! asked, deduplicated while it is open, and routed to an authority the hub decides, not the asker.
use super::super::db::now;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const CATEGORIES: [&str; 6] = [
    "clarification",
    "technical_decision",
    "requirements",
    "permission",
    "scope_change",
    "business_decision",
];
pub const MECHANISMS: [&str; 5] = ["a2a", "native", "permission", "blocker", "detected"];
/// Categories only a person (or an explicit policy) may settle: an agent cannot authorize itself by answering.
const HUMAN_CATEGORIES: [&str; 3] = ["permission", "scope_change", "business_decision"];
const MAX_OPTIONS: usize = 12;

/// Who may answer a question of `category`. Decided here, never by the asker.
pub fn authority_for(category: &str) -> &'static str {
    match HUMAN_CATEGORIES.contains(&category) {
        true => "human",
        false => "requester",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub question: String,
    pub context: Option<String>,
    pub category: &'static str,
    pub options: Vec<Value>,
    pub recommended: Option<String>,
    pub mechanism: &'static str,
    pub native_id: Option<String>,
}

fn text(item: &Value, key: &str) -> Option<String> {
    item.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        // a question is shown to people and other agents: no escape sequences, nothing that looks like a credential
        .map(crate::launcher::sanitize::clean)
}

fn pick(list: &[&'static str], given: Option<&str>, what: &str) -> Result<&'static str, String> {
    let given = given.unwrap_or(list[0]);
    list.iter()
        .find(|known| **known == given)
        .copied()
        .ok_or_else(|| format!("'{what}' must be one of {}", list.join(", ")))
}

/// Check the arguments of a question. Every refusal names the field.
pub fn parse(a: &Map<String, Value>) -> Result<Question, String> {
    let args = Value::Object(a.clone());
    let question = text(&args, "question").ok_or("'question' is required")?;
    let mut options = Vec::new();
    for option in a
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let label = text(option, "label").ok_or("options: every option needs a 'label'")?;
        let id = text(option, "id").unwrap_or_else(|| format!("option-{}", options.len() + 1));
        if options.iter().any(|seen: &Value| seen["id"] == json!(id)) {
            return Err(format!("options: id '{id}' is used twice"));
        }
        options.push(json!({
            "id": id, "label": label, "description": text(option, "description"),
            "consequences": text(option, "consequences"),
        }));
    }
    if options.len() > MAX_OPTIONS {
        return Err(format!("options: at most {MAX_OPTIONS}"));
    }
    let recommended = text(&args, "recommendedOptionId");
    if let Some(id) = recommended.as_deref()
        && !options.iter().any(|o| o["id"] == json!(id))
    {
        return Err(format!(
            "recommendedOptionId '{id}' is not one of the options"
        ));
    }
    Ok(Question {
        question,
        context: text(&args, "context"),
        category: pick(
            &CATEGORIES,
            a.get("category").and_then(Value::as_str),
            "category",
        )?,
        options,
        recommended,
        mechanism: pick(
            &MECHANISMS,
            a.get("mechanism").and_then(Value::as_str),
            "mechanism",
        )?,
        native_id: text(&args, "nativeQuestionId"),
    })
}

/// The same question asked again (same native id, or the same words) maps to the same key.
fn dedup_key(q: &Question) -> String {
    let basis = q.native_id.clone().unwrap_or_else(|| {
        q.question
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    });
    let digest = Sha256::digest(basis.as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Store the question. `(id, true)` when the same question is already open on the task: nothing new is stored and
/// no budget is spent.
pub fn register(
    conn: &Connection,
    task_id: &str,
    context_id: &str,
    execution_id: Option<&str>,
    agent: &str,
    q: &Question,
) -> Result<(i64, bool), String> {
    let key = dedup_key(q);
    let open: Option<i64> = conn
        .query_row(
            "SELECT id FROM task_questions WHERE task_id = ? AND dedup_key = ? AND state = 'open'",
            params![task_id, key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(id) = open {
        return Ok((id, true));
    }
    // What the harness captured itself is never refused for budget: refusing would lose the question.
    if q.mechanism == "a2a" {
        super::check_budget(conn, task_id)?;
    }
    conn.execute(
        "INSERT INTO task_questions (task_id, context_id, asked_by, question, asked_at, execution_id, category,
           authority, options, recommended, context, mechanism, native_id, dedup_key)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            task_id, context_id, agent, q.question, now(), execution_id, q.category,
            authority_for(q.category), json!(q.options).to_string(), q.recommended, q.context,
            q.mechanism, q.native_id, key
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok((conn.last_insert_rowid(), false))
}

/// The question as the text of a task message: the question, its context and every option, whole.
pub fn render(q: &Question) -> String {
    let mut out = q.question.clone();
    if let Some(context) = &q.context {
        out.push_str(&format!("\n\nCONTEXT: {context}"));
    }
    if !q.options.is_empty() {
        out.push_str("\n\nOPTIONS:");
        for option in &q.options {
            let id = option["id"].as_str().unwrap_or_default();
            let mark = if q.recommended.as_deref() == Some(id) {
                " (recommended)"
            } else {
                ""
            };
            out.push_str(&format!(
                "\n- [{id}] {}{mark}",
                option["label"].as_str().unwrap_or_default()
            ));
            for key in ["description", "consequences"] {
                if let Some(more) = option[key].as_str() {
                    out.push_str(&format!("\n    {key}: {more}"));
                }
            }
        }
    }
    out
}

const COLUMNS: &str = "q.id, q.task_id, q.context_id, q.asked_by, q.question, q.state, q.answer, q.answered_by,
  q.asked_at, q.answered_at, q.execution_id, q.category, q.authority, q.options, q.recommended, q.context,
  q.mechanism, q.native_id, q.resolution, q.delivered_at";

fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let options: Option<String> = r.get(13)?;
    let category: Option<String> = r.get(11)?;
    let authority: Option<String> = r.get(12)?;
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "taskId": r.get::<_, String>(1)?, "contextId": r.get::<_, String>(2)?,
        "askedBy": r.get::<_, String>(3)?, "question": r.get::<_, String>(4)?,
        "state": r.get::<_, String>(5)?, "answer": r.get::<_, Option<String>>(6)?,
        "answeredBy": r.get::<_, Option<String>>(7)?, "askedAt": r.get::<_, String>(8)?,
        "answeredAt": r.get::<_, Option<String>>(9)?, "executionId": r.get::<_, Option<String>>(10)?,
        "category": category.unwrap_or_else(|| "clarification".into()),
        "authority": authority.unwrap_or_else(|| "requester".into()),
        "options": options.and_then(|o| serde_json::from_str::<Value>(&o).ok()).unwrap_or_else(|| json!([])),
        "recommendedOptionId": r.get::<_, Option<String>>(14)?,
        "context": r.get::<_, Option<String>>(15)?, "mechanism": r.get::<_, String>(16)?,
        "nativeQuestionId": r.get::<_, Option<String>>(17)?,
        "resolution": r.get::<_, Option<String>>(18)?, "deliveredAt": r.get::<_, Option<String>>(19)?,
    }))
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Value>, String> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM task_questions q WHERE q.id = ?"),
        [id],
        from_row,
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Questions by filter, oldest first. `column` is one of the fixed names below, never caller text.
pub fn list(conn: &Connection, filters: &[(&str, &str)], limit: i64) -> Result<Vec<Value>, String> {
    let mut clauses = Vec::new();
    let mut values: Vec<String> = Vec::new();
    for (key, value) in filters {
        let column = match *key {
            "taskId" => "q.task_id",
            "contextId" => "q.context_id",
            "state" => "q.state",
            "askedBy" => "q.asked_by",
            "requester" => "t.from_agent",
            _ => continue,
        };
        clauses.push(format!("{column} = ?"));
        values.push((*value).to_owned());
    }
    let filter = match clauses.is_empty() {
        true => String::new(),
        false => format!("WHERE {}", clauses.join(" AND ")),
    };
    let sql = format!(
        "SELECT {COLUMNS} FROM task_questions q JOIN tasks t ON t.id = q.task_id {filter} ORDER BY q.id LIMIT {limit}"
    );
    let mut st = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = st
        .query_map(rusqlite::params_from_iter(values.iter()), from_row)
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

/// Hand the decision to a person: from here on only a confirmed answer is accepted.
pub fn escalate(conn: &Connection, id: i64) -> Result<bool, String> {
    conn.execute(
        "UPDATE task_questions SET authority = 'human' WHERE id = ? AND state = 'open'",
        [id],
    )
    .map(|n| n == 1)
    .map_err(|e| e.to_string())
}

/// The text an answer stands for: the chosen option's label, the free text, or both.
pub fn answer_text(
    question: &Value,
    option_id: Option<&str>,
    free: Option<&str>,
) -> Result<String, String> {
    let chosen = match option_id {
        None => None,
        Some(id) => Some(
            question["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| o["id"] == json!(id))
                .and_then(|o| o["label"].as_str())
                .map(|label| format!("[{id}] {label}"))
                .ok_or_else(|| format!("'{id}' is not an option of question {}", question["id"]))?,
        ),
    };
    match (chosen, free.map(str::trim).filter(|f| !f.is_empty())) {
        (Some(option), Some(free)) => Ok(format!("{option}\n{free}")),
        (Some(option), None) => Ok(option),
        (None, Some(free)) => Ok(free.to_owned()),
        (None, None) => Err("give 'answer' (your own words) or 'optionId'".into()),
    }
}

/// Tie a question to the message that asked it and, if it has one, to its deadline.
pub fn set_question_message(
    conn: &Connection,
    id: i64,
    message_id: Option<&str>,
    expires_at: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE task_questions SET question_message_id = ?, expires_at = COALESCE(?, expires_at) WHERE id = ?",
        params![message_id, expires_at, id],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn set_answer_message(
    conn: &Connection,
    id: i64,
    message_id: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE task_questions SET answer_message_id = ? WHERE id = ?",
        params![message_id, id],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Withdraw an open question. A question that is no longer open is left as it is.
pub fn cancel(conn: &Connection, id: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE task_questions SET state = 'closed', resolution = 'canceled', answered_at = ? WHERE id = ? AND state = 'open'",
        params![now(), id],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}
