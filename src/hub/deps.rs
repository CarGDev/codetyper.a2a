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
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn graph(edges: &[(&str, &[&str])]) -> impl Fn(&str) -> Vec<String> {
        let map: HashMap<String, Vec<String>> = edges
            .iter()
            .map(|(from, to)| (from.to_string(), ids(to)))
            .collect();
        move |id| map.get(id).cloned().unwrap_or_default()
    }

    #[test]
    fn no_dependencies_is_valid() {
        assert_eq!(validate("a", &[], graph(&[])), Ok(()));
    }

    #[test]
    fn a_two_node_cycle_is_rejected() {
        // b already waits for a; a may not wait for b.
        let edges = graph(&[("b", &["a"])]);
        assert_eq!(validate("a", &ids(&["b"]), edges), Err(DepError::Cycle));
    }

    #[test]
    fn a_three_node_cycle_is_rejected() {
        let edges = graph(&[("b", &["c"]), ("c", &["a"])]);
        assert_eq!(validate("a", &ids(&["b"]), edges), Err(DepError::Cycle));
    }

    #[test]
    fn a_cycle_through_a_longer_existing_graph_is_rejected() {
        let edges = graph(&[("d1", &["d2", "x"]), ("d2", &["d3"]), ("d3", &["a"])]);
        assert_eq!(
            validate("a", &ids(&["y", "d1"]), edges),
            Err(DepError::Cycle)
        );
    }

    #[test]
    fn a_self_dependency_is_rejected() {
        assert_eq!(
            validate("a", &ids(&["a"]), graph(&[])),
            Err(DepError::SelfDependency)
        );
    }

    #[test]
    fn duplicate_dependencies_are_rejected() {
        assert_eq!(
            validate("a", &ids(&["b", "c", "b"]), graph(&[])),
            Err(DepError::Duplicate)
        );
    }

    #[test]
    fn the_twentieth_dependency_is_allowed_and_the_twenty_first_is_not() {
        let twenty: Vec<String> = (0..MAX_DEPS).map(|n| format!("d{n}")).collect();
        assert_eq!(validate("a", &twenty, graph(&[])), Ok(()));
        let mut twenty_one = twenty;
        twenty_one.push("d20".into());
        assert_eq!(
            validate("a", &twenty_one, graph(&[])),
            Err(DepError::TooMany)
        );
    }

    fn chain(len: usize) -> impl Fn(&str) -> Vec<String> {
        move |id: &str| match id.strip_prefix('n').and_then(|n| n.parse::<usize>().ok()) {
            Some(n) if n < len => vec![format!("n{}", n + 1)],
            _ => vec![],
        }
    }

    #[test]
    fn a_chain_of_fifty_levels_is_allowed_and_fifty_one_is_not() {
        // a -> n1 -> ... -> n50 is 50 edges; n51 adds the 51st.
        assert_eq!(validate("a", &ids(&["n1"]), chain(50)), Ok(()));
        assert_eq!(
            validate("a", &ids(&["n1"]), chain(51)),
            Err(DepError::TooDeep)
        );
    }

    #[test]
    fn malformed_ids_are_rejected_without_being_echoed() {
        let long = "x".repeat(MAX_ID_LEN + 1);
        for bad in ["", " ", "a b", "a/b", "../x", "x\ny", "x;y", long.as_str()] {
            assert_eq!(
                validate("a", &ids(&[bad]), graph(&[])),
                Err(DepError::InvalidId),
                "{bad:?}"
            );
        }
        assert_eq!(
            validate("", &ids(&["b"]), graph(&[])),
            Err(DepError::InvalidId)
        );
        assert!(!DepError::InvalidId.to_string().contains("x;y"));
    }

    #[test]
    fn a_diamond_is_a_valid_graph() {
        let edges = graph(&[("b", &["d"]), ("c", &["d"])]);
        assert_eq!(validate("a", &ids(&["b", "c"]), edges), Ok(()));
    }

    #[test]
    fn a_cycle_already_in_the_stored_graph_is_reported_not_looped_on() {
        let edges = graph(&[("b", &["c"]), ("c", &["b"])]);
        assert_eq!(validate("a", &ids(&["b"]), edges), Err(DepError::Cycle));
    }

    #[test]
    fn a_huge_graph_is_refused_instead_of_walked_forever() {
        let wide = |id: &str| -> Vec<String> {
            if id == "root" {
                (0..200).map(|n| format!("m{n}")).collect()
            } else if let Some(n) = id.strip_prefix('m') {
                (0..200).map(|k| format!("l{n}-{k}")).collect()
            } else {
                vec![]
            }
        };
        assert_eq!(
            validate("a", &ids(&["root"]), wide),
            Err(DepError::GraphTooLarge)
        );
    }

    #[test]
    fn every_error_has_a_message() {
        for err in [
            DepError::InvalidId,
            DepError::SelfDependency,
            DepError::Duplicate,
            DepError::TooMany,
            DepError::Cycle,
            DepError::TooDeep,
            DepError::GraphTooLarge,
        ] {
            assert!(!err.to_string().is_empty());
        }
    }
}
