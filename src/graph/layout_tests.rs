//! The layout is deterministic, stays inside the picture, keeps linked dots closer than unlinked ones and lets the
//! arrow keys walk from dot to dot.
use super::super::model::Node;
use super::*;

fn node(id: &str, kind: Kind) -> Node {
    Node {
        id: id.to_string(),
        kind,
        label: id.to_string(),
        state: String::new(),
        facts: Vec::new(),
        body: String::new(),
        depth: 0,
    }
}

/// Two agents, each with three children; nothing joins the two groups.
fn two_groups() -> Graph {
    let mut graph = Graph::default();
    for agent in ["a", "b"] {
        let parent = graph.nodes.len();
        graph
            .nodes
            .push(node(&format!("agent:{agent}"), Kind::Agent));
        for child in 0..3 {
            graph
                .nodes
                .push(node(&format!("task:{agent}{child}"), Kind::Task));
            graph.edges.push((parent, graph.nodes.len() - 1));
        }
    }
    graph
}

fn distance(positions: &Positions, a: &str, b: &str) -> f64 {
    let (p, q) = (positions[a], positions[b]);
    ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt()
}

#[test]
fn the_same_graph_always_gets_the_same_picture() {
    let graph = two_groups();
    let (mut first, mut second) = (Positions::new(), Positions::new());
    relax(&graph, &mut first, PASSES);
    relax(&graph, &mut second, PASSES);
    assert_eq!(first, second);
}

#[test]
fn every_dot_stays_inside_the_picture_and_no_two_share_a_place() {
    let graph = two_groups();
    let mut positions = Positions::new();
    relax(&graph, &mut positions, PASSES);
    assert_eq!(positions.len(), graph.nodes.len());
    for (id, &(x, y)) in &positions {
        assert!(
            (MARGIN..=1.0 - MARGIN).contains(&x) && (MARGIN..=1.0 - MARGIN).contains(&y),
            "{id}"
        );
    }
    let ids: Vec<&String> = positions.keys().collect();
    for (n, a) in ids.iter().enumerate() {
        for b in &ids[n + 1..] {
            assert!(distance(&positions, a, b) > 0.01, "{a} and {b} overlap");
        }
    }
}

#[test]
fn a_dot_sits_closer_to_what_it_is_linked_to() {
    let graph = two_groups();
    let mut positions = Positions::new();
    relax(&graph, &mut positions, PASSES);
    for child in 0..3 {
        let own = distance(&positions, "agent:a", &format!("task:a{child}"));
        let other = distance(&positions, "agent:b", &format!("task:a{child}"));
        assert!(own < other, "task a{child}: {own} vs {other}");
    }
}

#[test]
fn a_node_that_left_the_graph_loses_its_place_and_a_new_one_starts_by_its_neighbour() {
    let mut graph = two_groups();
    let mut positions = Positions::new();
    relax(&graph, &mut positions, PASSES);
    let kept = positions["agent:a"];
    graph.nodes.retain(|n| n.id != "task:b2");
    graph.edges.retain(|&(_, b)| b < graph.nodes.len());
    graph.nodes.push(node("att:new", Kind::Attachment));
    graph.edges.push((1, graph.nodes.len() - 1));
    relax(&graph, &mut positions, 0);
    assert!(!positions.contains_key("task:b2"));
    assert_eq!(positions["agent:a"], kept, "no pass, no move");
    assert!(distance(&positions, "att:new", "task:a0") <= CHILD_OFFSET + 1e-9);
}

#[test]
fn an_arrow_key_moves_to_the_nearest_dot_in_that_direction() {
    let mut graph = Graph::default();
    let mut positions = Positions::new();
    for (id, place) in [
        ("mid", (0.5, 0.5)),
        ("right", (0.8, 0.52)),
        ("far-right", (0.95, 0.5)),
        ("up", (0.5, 0.9)),
        ("left", (0.1, 0.45)),
    ] {
        graph.nodes.push(node(id, Kind::Task));
        positions.insert(id.to_string(), place);
    }
    let go = |direction| step(&graph, &positions, 0, direction).map(|i| graph.nodes[i].id.as_str());
    assert_eq!(go(Direction::Right), Some("right"));
    assert_eq!(go(Direction::Up), Some("up"));
    assert_eq!(go(Direction::Left), Some("left"));
    assert_eq!(go(Direction::Down), None, "nothing below");
}

#[test]
fn an_empty_or_single_graph_needs_no_layout() {
    let mut positions = Positions::new();
    relax(&Graph::default(), &mut positions, PASSES);
    assert!(positions.is_empty());
    let mut one = Graph::default();
    one.nodes.push(node("agent:a", Kind::Agent));
    relax(&one, &mut positions, PASSES);
    assert_eq!(positions.len(), 1);
}
