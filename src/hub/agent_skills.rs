//! An agent's skills: the `skills:` list of its agent file, or what a registration or opencode reports. Every source is
//! cleaned the same way, because the names reach every `list_agents` caller and the agent registry.
use serde_json::Value;
use std::path::Path;

/// At most this many skills per agent; the rest are dropped.
pub const MAX_SKILLS: usize = 16;
/// Longest skill name kept.
pub const MAX_SKILL_CHARS: usize = 64;

/// A skill name is a short plain word: letters, digits, `.`, `_` and `-`.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SKILL_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Trimmed, plain, unique names in their first order, at most `MAX_SKILLS`. Anything else is dropped, not repaired.
pub fn clean<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for name in names.into_iter().map(str::trim) {
        if kept.len() == MAX_SKILLS {
            break;
        }
        if plain(name) && !kept.iter().any(|k| k == name) {
            kept.push(name.to_string());
        }
    }
    kept
}

/// The string entries of a JSON array (anything else counts as no skills), cleaned.
pub fn from_json(value: Option<&Value>) -> Vec<String> {
    let names = value.and_then(Value::as_array).into_iter().flatten();
    clean(names.filter_map(Value::as_str))
}

/// The `skills:` list of an agent file's frontmatter (`head`, the text between the `---` fences): a block list
/// (`skills:` then `  - name` lines) or an inline one (`skills: [a, b]`).
pub fn from_frontmatter(head: &str) -> Vec<String> {
    let mut lines = head.lines();
    let Some(first) = lines.by_ref().find(|l| l.starts_with("skills:")) else {
        return Vec::new();
    };
    let inline = first["skills:".len()..].trim();
    if let Some(items) = inline.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return clean(items.split(',').map(unquote));
    }
    let items = lines
        .take_while(|l| l.starts_with(' ') || l.starts_with('\t'))
        .filter_map(|l| l.trim_start().strip_prefix("- "));
    clean(items.map(unquote))
}

fn unquote(s: &str) -> &str {
    let s = s.trim();
    s.strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')))
        .unwrap_or(s)
}

/// The skills `<dir>/<agent>.md` declares; empty when the name is not a plain file name or the file has none.
pub fn of_agent_file(dir: &Path, agent: &str) -> Vec<String> {
    if !plain(agent) {
        return Vec::new();
    }
    let text = std::fs::read_to_string(dir.join(format!("{agent}.md"))).unwrap_or_default();
    let head = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.split("\n---").next())
        .unwrap_or("");
    from_frontmatter(head)
}

#[cfg(test)]
#[path = "../../tests/unit/hub/agent_skills_tests.rs"]
mod tests;
