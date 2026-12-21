//! Dependency rules for a new task (pure: no database, no clock).
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Most tasks one task may wait for.
pub const MAX_DEPS: usize = 20;
/// Longest chain of tasks waiting on tasks, counted in edges from the new task.
pub const MAX_DEPTH: usize = 50;
/// Longest accepted task id, in bytes.
pub const MAX_ID_LEN: usize = 128;
/// Most tasks the walk may look at before giving up, so a huge graph cannot stall task creation.
pub const MAX_VISITED: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepError {
    InvalidId,
    SelfDependency,
    Duplicate,
    TooMany,
    Cycle,
    TooDeep,
    GraphTooLarge,
}

impl fmt::Display for DepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            DepError::TooMany => return write!(f, "too many dependencies ({MAX_DEPS} at most)"),
            DepError::TooDeep => {
                return write!(
                    f,
                    "the dependency chain is too deep ({MAX_DEPTH} levels at most)"
                );
            }
            DepError::InvalidId => {
                "a task id is empty, too long or has characters that are not allowed"
            }
            DepError::SelfDependency => "a task cannot depend on itself",
            DepError::Duplicate => "the same dependency is listed twice",

            DepError::Cycle => "these dependencies would form a cycle",
            DepError::GraphTooLarge => "the dependency graph is too large to check",
        };
        f.write_str(text)
    }
}

impl std::error::Error for DepError {}

/// Checks that `task_id` may wait for `deps`. `existing_edges(id)` returns the ids `id` already waits for.
pub fn validate(
    task_id: &str,
    deps: &[String],
    existing_edges: impl Fn(&str) -> Vec<String>,
) -> Result<(), DepError> {
    check_shape(task_id, deps)?;
    walk(task_id, deps, existing_edges)
}

/// Ids are an allowlist of characters, never echoed back, so a hostile id cannot reach logs or queries.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// The cheap checks that need no graph: well-formed ids, the cap, no self-dependency, no duplicates.
pub fn check_shape(task_id: &str, deps: &[String]) -> Result<(), DepError> {
    if !valid_id(task_id) || !deps.iter().all(|d| valid_id(d)) {
        return Err(DepError::InvalidId);
    }
    if deps.len() > MAX_DEPS {
        return Err(DepError::TooMany);
    }
    if deps.iter().any(|d| d == task_id) {
        return Err(DepError::SelfDependency);
    }
    let unique: HashSet<&String> = deps.iter().collect();
    if unique.len() != deps.len() {
        return Err(DepError::Duplicate);
    }
    Ok(())
}

/// One node of the depth-first walk: its children and the longest chain found below it so far.
struct Frame {
    node: String,
    children: Vec<String>,
    next: usize,
    height: usize,
}

impl Frame {
    fn new(node: &str, children: Vec<String>) -> Self {
        Frame {
            node: node.to_owned(),
            children,
            next: 0,
            height: 0,
        }
    }
}

/// Iterative (no recursion, so a deep stored graph cannot overflow the stack) depth-first walk from the
/// new task over its dependencies. Reaching the new task or a node already on the path is a cycle.
/// Finished nodes keep their height, so shared dependencies (diamonds) are walked once.
fn walk(
    task_id: &str,
    deps: &[String],
    existing_edges: impl Fn(&str) -> Vec<String>,
) -> Result<(), DepError> {
    let mut frames = vec![Frame::new(task_id, deps.to_vec())];
    let mut on_path: HashSet<String> = HashSet::from([task_id.to_owned()]);
    let mut heights: HashMap<String, usize> = HashMap::new();
    let mut visited = 0_usize;
    while let Some(top) = frames.last_mut() {
        let Some(child) = top.children.get(top.next).cloned() else {
            let done = frames.pop().expect("frame was just borrowed");
            on_path.remove(&done.node);
            heights.insert(done.node, done.height);
            if let Some(parent) = frames.last_mut() {
                parent.height = parent.height.max(done.height + 1);
            }
            continue;
        };
        top.next += 1;
        if on_path.contains(&child) {
            return Err(DepError::Cycle);
        }
        let depth = frames.len();
        if let Some(known) = heights.get(&child).copied() {
            if depth + known > MAX_DEPTH {
                return Err(DepError::TooDeep);
            }
            let top = frames.last_mut().expect("frames is not empty");
            top.height = top.height.max(known + 1);
            continue;
        }
        if depth > MAX_DEPTH {
            return Err(DepError::TooDeep);
        }
        visited += 1;
        if visited > MAX_VISITED {
            return Err(DepError::GraphTooLarge);
        }
        on_path.insert(child.clone());
        let children = existing_edges(&child);
        frames.push(Frame::new(&child, children));
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/unit/hub/deps_tests.rs"]
mod tests;
