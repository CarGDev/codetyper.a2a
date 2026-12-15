//! Drawing: the dot graph (edges as braille lines, nodes as dots, labels where they help), the tree list, the detail
//! panel of the selected node and the attachment viewer. Pure functions of the state; nothing here reads the hub.
use super::hit::{cell_of, first_row, inside, label_fits, labelled, regions, viewer_area};
use super::input::KEYS;
use super::layout::Positions;
use super::model::{Graph, Kind, Node};
use super::{App, Mode};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    symbols::Marker,
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, Paragraph, Wrap,
        canvas::{Canvas, Line as Edge},
    },
};

/// The dark theme: one background for the whole screen, so the terminal's own colours never show through.
const BACKGROUND: Color = Color::Rgb(22, 22, 30);
const RAISED: Color = Color::Rgb(31, 35, 53);
const TEXT: Color = Color::Rgb(192, 202, 245);
const EDGE: Color = Color::Rgb(70, 74, 92);
const EDGE_LIT: Color = Color::Rgb(187, 154, 247);
const MUTED: Color = Color::Rgb(110, 115, 141);
const AGENT: Color = Color::Rgb(42, 195, 222);
const ATTACHMENT: Color = Color::Rgb(224, 175, 104);
const SELECTED: Color = Color::Rgb(255, 255, 255);
/// Body lines of a task or attachment previewed in the detail panel.
const PREVIEW_LINES: usize = 14;

pub fn colour(node: &Node) -> Color {
    match (node.kind, node.state.as_str()) {
        (Kind::Agent, _) => AGENT,
        (Kind::Attachment, _) => ATTACHMENT,
        (Kind::Session, "live") => Color::Rgb(158, 206, 106),
        (Kind::Session, _) => MUTED,
        (Kind::Task, "working") => Color::Rgb(224, 175, 104),
        (Kind::Task, "submitted") => Color::Rgb(122, 162, 247),
        (Kind::Task, "input-required" | "auth-required") => Color::Rgb(187, 154, 247),
        (Kind::Task, "completed") => Color::Rgb(158, 206, 106),
        (Kind::Task, "failed" | "rejected") => Color::Rgb(247, 118, 142),
        (Kind::Task, _) => MUTED,
    }
}

pub fn dot(kind: Kind) -> &'static str {
    match kind {
        Kind::Agent => "⬤",
        Kind::Session => "○",
        Kind::Task => "●",
        Kind::Attachment => "▪",
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Agent => "agent",
        Kind::Session => "session",
        Kind::Task => "task",
        Kind::Attachment => "attachment",
    }
}

fn panel(title: &str) -> Block<'_> {
    Block::default()
        .style(Style::default().bg(BACKGROUND).fg(TEXT))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(EDGE))
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(MUTED),
        ))
}

fn header(app: &App) -> Line<'static> {
    let g = &app.graph;
    let scope = match app.scope.dir.as_deref() {
        Some(dir) => dir.to_string(),
        None => "all projects".to_string(),
    };
    Line::from(vec![
        Span::styled(
            " a2a graph ",
            Style::default()
                .fg(Color::Black)
                .bg(AGENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!("⬤ {} agents", g.count(Kind::Agent)),
            Style::default().fg(AGENT),
        ),
        Span::styled(
            format!("  ○ {} sessions", g.count(Kind::Session)),
            Style::default().fg(Color::Rgb(158, 206, 106)),
        ),
        Span::styled(
            format!("  ● {} tasks", g.count(Kind::Task)),
            Style::default().fg(Color::Rgb(122, 162, 247)),
        ),
        Span::styled(
            format!("  ▪ {} attachments", g.count(Kind::Attachment)),
            Style::default().fg(ATTACHMENT),
        ),
        Span::styled(format!("   {scope}"), Style::default().fg(MUTED)),
    ])
}

fn footer(app: &App) -> Line<'static> {
    if app.mode == Mode::Search {
        return Line::from(vec![
            Span::styled(" search ", Style::default().fg(Color::Black).bg(EDGE_LIT)),
            Span::styled(format!(" {}", app.query), Style::default().fg(SELECTED)),
            Span::styled("█", Style::default().fg(EDGE_LIT)),
            Span::styled("   Enter keep   Esc clear", Style::default().fg(MUTED)),
        ]);
    }
    let keys = match app.mode {
        Mode::Viewer => "↑↓ PgUp PgDn wheel scroll   Esc or click outside closes   q quit",
        Mode::List => {
            "↑↓ move   Enter open   / search   v graph   a all projects   ? keys   q quit"
        }
        _ => {
            "←↑↓→ move   click select   Enter open   / search   v list   l labels   ? keys   q quit"
        }
    };
    let mut spans = vec![Span::styled(format!(" {keys}"), Style::default().fg(MUTED))];
    if !app.query.trim().is_empty() {
        let found = (0..app.graph.nodes.len())
            .filter(|&i| app.matches(i))
            .count();
        spans.push(Span::styled(
            format!("   /{} ({found})  n N next  Esc clear", app.query.trim()),
            Style::default().fg(EDGE_LIT),
        ));
    }
    if let Some(note) = app.note.as_deref() {
        spans.push(Span::styled(
            format!("   {note}"),
            Style::default().fg(Color::Rgb(247, 118, 142)),
        ));
    }
    Line::from(spans)
}

fn draw_graph(frame: &mut Frame, area: Rect, app: &App) {
    let (graph, positions): (&Graph, &Positions) = (&app.graph, &app.positions);
    let near: Vec<usize> = graph.neighbours(app.selected);
    let place = |index: usize| positions.get(&graph.nodes[index].id).copied();
    let inner = inside(area);
    let canvas = Canvas::default()
        .block(panel("graph"))
        .background_color(BACKGROUND)
        .marker(Marker::Braille)
        .x_bounds([0.0, 1.0])
        .y_bounds([0.0, 1.0])
        .paint(|ctx| {
            for lit in [false, true] {
                for &(a, b) in &graph.edges {
                    let touches = a == app.selected || b == app.selected;
                    if touches != lit {
                        continue;
                    }
                    if let (Some(from), Some(to)) = (place(a), place(b)) {
                        ctx.draw(&Edge {
                            x1: from.0,
                            y1: from.1,
                            x2: to.0,
                            y2: to.1,
                            color: if lit { EDGE_LIT } else { EDGE },
                        });
                    }
                }
                ctx.layer();
            }
            for (index, node) in graph.nodes.iter().enumerate() {
                let Some((x, y)) = place(index) else { continue };
                let is_selected = index == app.selected;
                let is_match = app.matches(index);
                let mut style = Style::default().fg(if is_match { colour(node) } else { EDGE });
                if is_selected {
                    style = style.fg(SELECTED).add_modifier(Modifier::BOLD);
                }
                // a task someone is working on, or that waits for an answer, pulses
                let is_active = matches!(node.state.as_str(), "working" | "input-required");
                if is_active && node.kind == Kind::Task && app.tick.is_multiple_of(2) {
                    style = style.add_modifier(Modifier::DIM);
                }
                let labelled = labelled(app, index, &near) && (is_match || is_selected);
                let glyph = Span::styled(dot(node.kind), style);
                if !labelled {
                    ctx.print(x, y, Line::from(glyph));
                    continue;
                }
                let label_style = match is_selected {
                    true => Style::default().fg(SELECTED).add_modifier(Modifier::BOLD),
                    false => Style::default().fg(MUTED),
                };
                let width = node.label.chars().count() as u16 + 1;
                if label_fits(inner, (x, y), width) {
                    let label = Span::styled(format!(" {}", node.label), label_style);
                    ctx.print(x, y, Line::from(vec![glyph, label]));
                    continue;
                }
                // no room on the right: the name goes on the left, ending at the dot
                let (column, _) = cell_of(inner, (x, y));
                let start = f64::from(column.saturating_sub(width).saturating_sub(inner.x))
                    / f64::from(inner.width.saturating_sub(1).max(1));
                let label = Span::styled(format!("{} ", node.label), label_style);
                ctx.print(start, y, Line::from(vec![label, glyph]));
            }
        });
    frame.render_widget(canvas, area);
}

fn draw_list(frame: &mut Frame, area: Rect, app: &App) {
    let height = area.height.saturating_sub(2) as usize;
    let first = first_row(app, height);
    let lines: Vec<Line> = app
        .graph
        .nodes
        .iter()
        .enumerate()
        .skip(first)
        .take(height)
        .map(|(index, node)| {
            let indent = "  ".repeat(node.depth as usize);
            let mut name = Style::default().fg(if app.matches(index) { TEXT } else { EDGE });
            if node.kind == Kind::Agent {
                name = name.add_modifier(Modifier::BOLD);
            }
            let mut line = Line::from(vec![
                Span::raw(format!(" {indent}")),
                Span::styled(dot(node.kind), Style::default().fg(colour(node))),
                Span::styled(format!(" {}", node.label), name),
                Span::styled(
                    format!("  {}", kind_name(node.kind)),
                    Style::default().fg(MUTED),
                ),
            ]);
            if index == app.selected {
                line = line.style(
                    Style::default()
                        .bg(Color::Rgb(41, 46, 66))
                        .add_modifier(Modifier::BOLD),
                );
            }
            line
        })
        .collect();
    frame.render_widget(
        Paragraph::new(lines).block(panel("agents, sessions, tasks, attachments")),
        area,
    );
}

fn draw_detail(frame: &mut Frame, area: Rect, app: &App) {
    let Some(node) = app.graph.nodes.get(app.selected) else {
        let empty =
            "Nothing here yet: no session or task in this project.\nPress a to see every project.";
        frame.render_widget(
            Paragraph::new(empty)
                .style(Style::default().fg(MUTED))
                .block(panel("details")),
            area,
        );
        return;
    };
    let mut lines = vec![
        Line::from(vec![
            Span::styled(dot(node.kind), Style::default().fg(colour(node))),
            Span::styled(
                format!(" {}", node.label),
                Style::default().fg(SELECTED).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::raw(""),
    ];
    for (name, value) in &node.facts {
        lines.push(Line::from(vec![
            Span::styled(format!("{name:<15}"), Style::default().fg(MUTED)),
            Span::raw(value.clone()),
        ]));
    }
    let linked = app.graph.neighbours(app.selected);
    if !linked.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::styled("linked", Style::default().fg(MUTED)));
        for &index in &linked {
            let other = &app.graph.nodes[index];
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {} ", dot(other.kind)),
                    Style::default().fg(colour(other)),
                ),
                Span::raw(other.label.clone()),
                Span::styled(
                    format!("  {}", kind_name(other.kind)),
                    Style::default().fg(MUTED),
                ),
            ]));
        }
    }
    if !node.body.is_empty() {
        let title = match node.kind {
            Kind::Attachment => "content (Enter opens it)",
            _ => "latest message",
        };
        lines.push(Line::raw(""));
        lines.push(Line::styled(title, Style::default().fg(MUTED)));
        lines.extend(
            node.body
                .lines()
                .take(PREVIEW_LINES)
                .map(|l| Line::raw(l.to_string())),
        );
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(panel("details")),
        area,
    );
}

fn draw_viewer(frame: &mut Frame, area: Rect, app: &App) {
    let Some(node) = app.viewer.and_then(|index| app.graph.nodes.get(index)) else {
        return;
    };
    let margin = viewer_area(area);
    frame.render_widget(Clear, margin);
    let title = format!("{} {}", kind_name(node.kind), node.label);
    let text = Paragraph::new(node.body.clone())
        .wrap(Wrap { trim: false })
        .scroll((app.scroll, 0))
        .block(
            panel(&title)
                .style(Style::default().bg(RAISED).fg(TEXT))
                .border_style(Style::default().fg(ATTACHMENT)),
        );
    frame.render_widget(text, margin);
}

fn draw_help(frame: &mut Frame, area: Rect) {
    let width = 78.min(area.width);
    let height = (KEYS.len() as u16 + 4).min(area.height);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    let mut lines = vec![Line::raw("")];
    lines.extend(KEYS.iter().map(|(keys, what)| {
        Line::from(vec![
            Span::styled(
                format!("  {keys:<20}"),
                Style::default().fg(AGENT).add_modifier(Modifier::BOLD),
            ),
            Span::styled((*what).to_string(), Style::default().fg(TEXT)),
        ])
    }));
    frame.render_widget(Clear, popup);
    let block = panel("keys and mouse (any key closes)")
        .style(Style::default().bg(RAISED).fg(TEXT))
        .border_style(Style::default().fg(EDGE_LIT));
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let parts = regions(area);
    frame.render_widget(
        Block::default().style(Style::default().bg(BACKGROUND).fg(TEXT)),
        area,
    );
    frame.render_widget(Paragraph::new(header(app)), parts.top);
    // an overlay is drawn over the view it was opened from
    let is_list = app.mode == Mode::List || (app.mode != Mode::Graph && app.back == Mode::List);
    match is_list {
        true => draw_list(frame, parts.main, app),
        false => draw_graph(frame, parts.main, app),
    }
    draw_detail(frame, parts.side, app);
    match app.mode {
        Mode::Viewer => draw_viewer(frame, parts.body, app),
        Mode::Help => draw_help(frame, parts.body),
        _ => {}
    }
    frame.render_widget(Paragraph::new(footer(app)), parts.bottom);
}
