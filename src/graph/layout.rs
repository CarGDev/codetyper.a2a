//! Where the dots go. A small force-directed layout in the unit square: every pair of nodes pushes apart, every edge
//! pulls together. It is deterministic (no random numbers), and a node that already has a place keeps it as the start
//! of the next pass, so the picture does not jump when the hub changes.
use super::model::{Graph, Kind};
use std::collections::HashMap;
use std::f64::consts::TAU;

pub type Positions = HashMap<String, (f64, f64)>;

/// Nodes stay this far from the border, so a label has room.
const MARGIN: f64 = 0.05;
const CENTER: (f64, f64) = (0.5, 0.5);
/// Radius of the ring the agents start on.
const AGENT_RING: f64 = 0.34;
/// How far a new node starts from the node it hangs off.
const CHILD_OFFSET: f64 = 0.07;
/// Passes of one relaxation; enough for a few hundred nodes to settle.
pub const PASSES: usize = 220;
const START_TEMPERATURE: f64 = 0.08;
/// Pull towards the centre, so parts that are not connected do not drift to the corners.
const GRAVITY: f64 = 0.02;
const MIN_DISTANCE: f64 = 1e-4;
/// A neighbour counts as "in that direction" inside this half angle (radians).
const CONE: f64 = 1.1;

fn angle_of(id: &str) -> f64 {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    (hash % 3600) as f64 / 3600.0 * TAU
}

fn clamp(p: (f64, f64)) -> (f64, f64) {
    (
        p.0.clamp(MARGIN, 1.0 - MARGIN),
        p.1.clamp(MARGIN, 1.0 - MARGIN),
    )
}

/// Give every node without a place one: agents on a ring, everything else next to a neighbour that has one.
fn seed(graph: &Graph, positions: &mut Positions) {
    let agents: Vec<usize> = (0..graph.nodes.len())
        .filter(|&i| graph.nodes[i].kind == Kind::Agent)
        .collect();
    for (slot, &index) in agents.iter().enumerate() {
        let angle = slot as f64 / agents.len().max(1) as f64 * TAU;
        let place = (
            CENTER.0 + AGENT_RING * angle.cos(),
            CENTER.1 + AGENT_RING * angle.sin(),
        );
        positions
            .entry(graph.nodes[index].id.clone())
            .or_insert(place);
    }
    // parents come before their children in tree order, so one pass places everything
    for index in 0..graph.nodes.len() {
        let id = &graph.nodes[index].id;
        if positions.contains_key(id) {
            continue;
        }
        let anchor = graph
            .neighbours(index)
            .into_iter()
            .find_map(|n| positions.get(&graph.nodes[n].id).copied())
            .unwrap_or(CENTER);
        let angle = angle_of(id);
        let place = (
            anchor.0 + CHILD_OFFSET * angle.cos(),
            anchor.1 + CHILD_OFFSET * angle.sin(),
        );
        positions.insert(id.clone(), clamp(place));
    }
}

/// Settle the layout. Places of nodes that left the graph are dropped; the others move from where they were.
pub fn relax(graph: &Graph, positions: &mut Positions, passes: usize) {
    positions.retain(|id, _| graph.index_of(id).is_some());
    seed(graph, positions);
    let count = graph.nodes.len();
    if count < 2 {
        return;
    }
    let mut at: Vec<(f64, f64)> = graph.nodes.iter().map(|n| positions[&n.id]).collect();
    let ideal = (1.0 / count as f64).sqrt() * 0.75;
    for pass in 0..passes {
        let temperature = START_TEMPERATURE * (1.0 - pass as f64 / passes as f64);
        let mut push = vec![(0.0_f64, 0.0_f64); count];
        for a in 0..count {
            for b in (a + 1)..count {
                let (dx, dy) = (at[a].0 - at[b].0, at[a].1 - at[b].1);
                let distance = (dx * dx + dy * dy).sqrt().max(MIN_DISTANCE);
                let force = ideal * ideal / distance;
                let (fx, fy) = (dx / distance * force, dy / distance * force);
                push[a] = (push[a].0 + fx, push[a].1 + fy);
                push[b] = (push[b].0 - fx, push[b].1 - fy);
            }
        }
        for &(a, b) in &graph.edges {
            let (dx, dy) = (at[a].0 - at[b].0, at[a].1 - at[b].1);
            let distance = (dx * dx + dy * dy).sqrt().max(MIN_DISTANCE);
            let force = distance * distance / ideal;
            let (fx, fy) = (dx / distance * force, dy / distance * force);
            push[a] = (push[a].0 - fx, push[a].1 - fy);
            push[b] = (push[b].0 + fx, push[b].1 + fy);
        }
        for index in 0..count {
            let (gx, gy) = (CENTER.0 - at[index].0, CENTER.1 - at[index].1);
            let (fx, fy) = (push[index].0 + gx * GRAVITY, push[index].1 + gy * GRAVITY);
            let size = (fx * fx + fy * fy).sqrt().max(MIN_DISTANCE);
            let step = size.min(temperature);
            at[index] = clamp((
                at[index].0 + fx / size * step,
                at[index].1 + fy / size * step,
            ));
        }
    }
    for (node, place) in graph.nodes.iter().zip(at) {
        positions.insert(node.id.clone(), place);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    /// The direction as an angle, with y growing upwards like the canvas.
    fn angle(self) -> f64 {
        match self {
            Self::Right => 0.0,
            Self::Up => TAU / 4.0,
            Self::Left => TAU / 2.0,
            Self::Down => TAU * 3.0 / 4.0,
        }
    }
}

/// The node to move the selection to: the nearest one inside a cone in that direction; `None` at the edge.
pub fn step(
    graph: &Graph,
    positions: &Positions,
    from: usize,
    direction: Direction,
) -> Option<usize> {
    let origin = *positions.get(&graph.nodes.get(from)?.id)?;
    let mut best: Option<(usize, f64)> = None;
    for (index, node) in graph.nodes.iter().enumerate() {
        let Some(&(x, y)) = positions.get(&node.id).filter(|_| index != from) else {
            continue;
        };
        let (dx, dy) = (x - origin.0, y - origin.1);
        let distance = (dx * dx + dy * dy).sqrt();
        let mut off = (dy.atan2(dx) - direction.angle()).rem_euclid(TAU);
        if off > TAU / 2.0 {
            off = TAU - off;
        }
        if distance < MIN_DISTANCE || off > CONE {
            continue;
        }
        // a node straight ahead beats a slightly nearer one off to the side
        let cost = distance * (1.0 + off);
        if best.is_none_or(|(_, least)| cost < least) {
            best = Some((index, cost));
        }
    }
    best.map(|(index, _)| index)
}

#[cfg(test)]
#[path = "../../tests/unit/graph/layout_tests.rs"]
mod tests;
