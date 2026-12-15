//! Where things are on the screen: the regions of the layout, the cell a dot is drawn in, and which node a mouse
//! position means. The drawing and the mouse use the same functions, so a click always lands on what is shown.
use super::App;
use super::model::Kind;
use ratatui::layout::{Constraint, Layout, Rect};

/// Share of the width the graph (or the list) takes; the rest is the detail panel.
const MAIN_PERCENT: u16 = 66;
/// Farthest a click may land from a dot and still mean it, in cells (a row counts double: cells are tall).
const CLICK_REACH: i32 = 3;

/// Is the node's name written next to its dot? Agents always; the selected node and what it links to; a search hit.
pub(super) fn labelled(app: &App, index: usize, near: &[usize]) -> bool {
    index == app.selected
        || app.graph.nodes[index].kind == Kind::Agent
        || app.labels
        || near.contains(&index)
        || !app.query.trim().is_empty()
}

/// The cell a canvas point is drawn in: x grows to the right, y upwards.
pub(super) fn cell_of(inner: Rect, place: (f64, f64)) -> (u16, u16) {
    let column = f64::from(inner.x) + place.0 * f64::from(inner.width.saturating_sub(1));
    let row = f64::from(inner.y) + (1.0 - place.1) * f64::from(inner.height.saturating_sub(1));
    (column.round() as u16, row.round() as u16)
}

/// Does a label of `width` cells fit to the right of the dot at `place`?
pub(super) fn label_fits(inner: Rect, place: (f64, f64), width: u16) -> bool {
    let (column, _) = cell_of(inner, place);
    column + width < inner.x + inner.width
}

/// The parts of the screen: header, main view, detail panel, footer; `body` is main and side together.
pub(super) struct Regions {
    pub top: Rect,
    pub main: Rect,
    pub side: Rect,
    pub bottom: Rect,
    pub body: Rect,
}

pub(super) fn regions(area: Rect) -> Regions {
    let [top, body, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .areas(area);
    let [main, side] = Layout::horizontal([
        Constraint::Percentage(MAIN_PERCENT),
        Constraint::Percentage(100 - MAIN_PERCENT),
    ])
    .areas(body);
    Regions {
        top,
        main,
        side,
        bottom,
        body,
    }
}

/// A bordered panel without its border.
pub(super) fn inside(area: Rect) -> Rect {
    Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

/// The node drawn at (or next to) a screen cell of the graph: its dot, or its label when that is shown.
pub(super) fn node_at(app: &App, column: u16, row: u16) -> Option<usize> {
    let inner = inside(regions(app.screen).main);
    let near = app.graph.neighbours(app.selected);
    let mut best: Option<(usize, i32)> = None;
    for (index, node) in app.graph.nodes.iter().enumerate() {
        let Some(&place) = app.positions.get(&node.id) else {
            continue;
        };
        let (dot_column, dot_row) = cell_of(inner, place);
        let label =
            match labelled(app, index, &near) && (app.matches(index) || index == app.selected) {
                true => node.label.chars().count() as i32 + 1,
                false => 0,
            };
        let across = i32::from(column) - i32::from(dot_column);
        let down = (i32::from(row) - i32::from(dot_row)).abs();
        // on the label counts as on the dot; the label is on the left when the right has no room
        let on_label = match label_fits(inner, place, label as u16) {
            true => (0..=label).contains(&across),
            false => (-label..=0).contains(&across),
        };
        let across = if on_label && down == 0 {
            0
        } else {
            across.abs()
        };
        let reach = across + down * 2;
        if reach <= CLICK_REACH && best.is_none_or(|(_, least)| reach < least) {
            best = Some((index, reach));
        }
    }
    best.map(|(index, _)| index)
}

/// The first node the list shows, so the selected one stays in view.
pub(super) fn first_row(app: &App, height: usize) -> usize {
    app.selected.saturating_sub(height.saturating_sub(1) / 2)
}

/// The node on a screen row of the list.
pub(super) fn row_at(app: &App, column: u16, row: u16) -> Option<usize> {
    let inner = inside(regions(app.screen).main);
    let is_inside = (inner.x..inner.x + inner.width).contains(&column)
        && (inner.y..inner.y + inner.height).contains(&row);
    let index = first_row(app, inner.height as usize) + usize::from(row.saturating_sub(inner.y));
    (is_inside && index < app.graph.nodes.len()).then_some(index)
}

/// Where an open attachment is drawn, inside the body.
pub(super) fn viewer_area(body: Rect) -> Rect {
    Rect {
        x: body.x + body.width / 12,
        y: body.y + 1,
        width: body.width - body.width / 6,
        height: body.height.saturating_sub(2),
    }
}

/// Is a screen cell inside the open attachment?
pub(super) fn in_viewer(app: &App, column: u16, row: u16) -> bool {
    let area = viewer_area(regions(app.screen).body);
    (area.x..area.x + area.width).contains(&column) && (area.y..area.y + area.height).contains(&row)
}
