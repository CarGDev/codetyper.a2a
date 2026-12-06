//! The two output forms of `inbox`: a short human list and a stable JSON array.
use super::Role;
use super::query::{Found, Row};
use serde_json::json;
use std::path::Path;

const SHORT_ID: usize = 8;

fn duration(secs: i64) -> String {
    match secs.abs() {
        s if s < 90 => format!("{secs}s"),
        s if s < 5400 => format!("{}m", secs / 60),
        s if s < 172_800 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

pub fn json(rows: &[Row]) -> String {
    let list: Vec<_> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id, "contextId": r.context_id, "from": r.from, "to": r.to, "state": r.state,
                "ageSecs": r.age_secs, "leaseSecs": r.lease_secs, "title": r.title, "directory": r.directory,
            })
        })
        .collect();
    serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_string()) + "\n"
}

pub fn text(agent: &str, role: Role, folder: &Path, found: &Found, limit: usize) -> String {
    let role_word = if role == Role::Assignee {
        "assignee"
    } else {
        "requester"
    };
    if found.rows.is_empty() {
        return format!(
            "inbox: nothing is waiting for {agent} as {role_word} in {}\n",
            folder.display()
        );
    }
    let mut out = format!(
        "inbox: {} task(s) waiting for {agent} as {role_word} in {}\n",
        found.total,
        folder.display()
    );
    for r in &found.rows {
        let id: String =
            r.id.chars()
                .filter(|c| !c.is_control())
                .take(SHORT_ID)
                .collect();
        let lease = r
            .lease_secs
            .map(|s| format!("  lease {}", duration(s)))
            .unwrap_or_default();
        let dead = if r.dead_letter { "  DEAD-LETTER" } else { "" };
        out.push_str(&format!(
            "{id}  {:<14} {} -> {}  age {}{lease}{dead}  ctx {}  {}\n",
            r.state,
            r.from,
            r.to,
            duration(r.age_secs),
            r.context_id,
            r.title
        ));
        if r.options > 0 {
            out.push_str(&format!(
                "          {} options; use a2a_inbox / a2a_get_task for details\n",
                r.options
            ));
        }
    }
    if found.total > limit {
        out.push_str(&format!(
            "inbox: showing the first {limit} of {}; raise --limit (200 at most)\n",
            found.total
        ));
    }
    out
}
