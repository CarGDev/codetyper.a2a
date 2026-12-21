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
