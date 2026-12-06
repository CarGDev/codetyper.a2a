//! The text of an `init --diff` preview: a compact line diff for files init owns, and the names of the keys that would
//! change in a JSON config (never their values, which may hold tokens or credentials in a URL).
use serde_json::Value;

/// At most this many diff lines are shown per file; the rest is counted.
pub(super) const MAX_DIFF_LINES: usize = 40;
/// A file with more lines than this is compared by size only (the diff needs a table of lines x lines).
const MAX_DIFF_INPUT_LINES: usize = 2_000;
/// Unchanged lines shown around a change.
const CONTEXT: usize = 1;
/// A printed key or text line is cut to this many characters.
const MAX_KEY_CHARS: usize = 80;
/// A key this long made only of base64/hex characters is taken for a secret.
const SECRET_BLOB_LEN: usize = 32;

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Keep,
    Del,
    Add,
}

fn ops<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(Op, &'a str)> {
    let width = new.len() + 1;
    let mut table = vec![0u32; (old.len() + 1) * width];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            table[i * width + j] = if old[i] == new[j] {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            out.push((Op::Keep, old[i]));
            i += 1;
            j += 1;
        } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
            out.push((Op::Del, old[i]));
            i += 1;
        } else {
            out.push((Op::Add, new[j]));
            j += 1;
        }
    }
    out.extend(old[i..].iter().map(|l| (Op::Del, *l)));
    out.extend(new[j..].iter().map(|l| (Op::Add, *l)));
    out
}

/// `- old` / `+ new` lines with one line of context, capped at `MAX_DIFF_LINES` plus a count of what is left.
pub(super) fn unified(old: &str, new: &str) -> Vec<String> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    if a.len() > MAX_DIFF_INPUT_LINES || b.len() > MAX_DIFF_INPUT_LINES {
        return vec![format!(
            "(too large to diff: {} -> {} bytes)",
            old.len(),
            new.len()
        )];
    }
    let all = ops(&a, &b);
    let near_change = |at: usize| {
        let from = at.saturating_sub(CONTEXT);
        all[from..(at + CONTEXT + 1).min(all.len())]
            .iter()
            .any(|(op, _)| *op != Op::Keep)
    };
    let mut lines = Vec::new();
    let mut skipped = false;
    for (at, (op, text)) in all.iter().enumerate() {
        if *op == Op::Keep && !near_change(at) {
            skipped = true;
            continue;
        }
        if skipped && !lines.is_empty() {
            lines.push("@@".to_string());
        }
        skipped = false;
        let mark = match op {
            Op::Keep => ' ',
            Op::Del => '-',
            Op::Add => '+',
        };
        lines.push(format!("{mark} {}", clean(text)));
    }
    if lines.is_empty() && old != new {
        return vec!["differs only in line endings or the final newline".to_string()];
    }
    if lines.len() > MAX_DIFF_LINES {
        let more = lines.len() - MAX_DIFF_LINES;
        lines.truncate(MAX_DIFF_LINES);
        lines.push(format!("... {more} more lines"));
    }
    lines
}

/// How deep below the top-level key the changed names are listed (`mcp.servers.<name>`, `mcpServers.<name>`).
fn depth_for(top: &str) -> usize {
    match top {
        "mcp" => 3,
        "mcpServers" => 2,
        _ => 1,
    }
}

/// A printed key or text line: control characters other than tab are shown as `\xNN` (or `\u{..}`) so nothing can move
/// the cursor or recolour the terminal, and a long one is cut.
pub(super) fn clean(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().take(MAX_KEY_CHARS + 1) {
        match c {
            '\t' => out.push(c),
            c if c.is_control() && (c as u32) < 0x100 => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    if text.chars().count() > MAX_KEY_CHARS {
        let cut: String = out.chars().take(MAX_KEY_CHARS).collect();
        return format!("{cut}...");
    }
    out
}

/// A key that looks like a token or a credential is never shown.
fn looks_secret(key: &str) -> bool {
    const PREFIXES: [&str; 4] = ["sk-", "ghp_", "xox", "eyJ"];
    let long_blob = key.len() >= SECRET_BLOB_LEN
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+/=_-".contains(c));
    long_blob || PREFIXES.iter().any(|p| key.starts_with(p))
}

fn segment(key: &str) -> String {
    if looks_secret(key) {
        "(redacted key)".to_string()
    } else {
        clean(key)
    }
}

fn walk(
    path: &mut Vec<String>,
    depth: usize,
    before: Option<&Value>,
    after: Option<&Value>,
    out: &mut Vec<String>,
) {
    if before == after {
        return;
    }
    // a missing side counts as an empty object, so a new `mcp` section lists the servers inside it
    let is_map = |v: Option<&Value>| v.is_none_or(Value::is_object);
    if is_map(before) && is_map(after) && path.len() < depth {
        let (b, a) = (
            before.and_then(Value::as_object),
            after.and_then(Value::as_object),
        );
        let mut keys: Vec<&String> = b.iter().chain(a.iter()).flat_map(|m| m.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            path.push(segment(key));
            walk(
                path,
                depth,
                b.and_then(|m| m.get(key)),
                a.and_then(|m| m.get(key)),
                out,
            );
            path.pop();
        }
        return;
    }
    let what = match (before, after) {
        (None, _) => "added",
        (_, None) => "removed",
        _ => "changed",
    };
    out.push(format!("{} ({what})", path.join(".")));
}

/// The value of `default_agent` as shown: only an agent this release ships, otherwise `(other)`.
fn agent_label(value: Option<&Value>) -> &str {
    let Some(value) = value else {
        return "(none)";
    };
    value
        .as_str()
        .and_then(|name| {
            super::AGENTS
                .files()
                .find(|f| f.path().file_stem().and_then(|s| s.to_str()) == Some(name))
                .and(Some(name))
        })
        .unwrap_or("(other)")
}

/// The keys that differ between two JSON documents, one line each. Values are never printed, except that a
/// `default_agent` that is a shipped agent name is shown as `default_agent: old -> new`.
pub(super) fn key_changes(before: &Value, after: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let (b, a) = (before.as_object(), after.as_object());
    let mut keys: Vec<&String> = b.iter().chain(a.iter()).flat_map(|m| m.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let (old, new) = (b.and_then(|m| m.get(key)), a.and_then(|m| m.get(key)));
        if key == "default_agent" && old != new {
            out.push(format!(
                "default_agent: {} -> {}",
                agent_label(old),
                agent_label(new)
            ));
            continue;
        }
        walk(&mut vec![segment(key)], depth_for(key), old, new, &mut out);
    }
    out
}
