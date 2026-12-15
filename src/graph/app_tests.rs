//! The keys, the options and what is drawn, against a graph built by hand: no terminal and no hub.
use super::model::Node;
use super::*;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::style::Color;
use ratatui::{Terminal, backend::TestBackend};

const WIDTH: u16 = 140;
const HEIGHT: u16 = 40;

fn node(id: &str, kind: Kind, state: &str, body: &str, depth: u16) -> Node {
    Node {
        id: id.to_string(),
        kind,
        label: id.split(':').next_back().unwrap_or(id).to_string(),
        state: state.to_string(),
        facts: vec![("state".to_string(), state.to_string())],
        body: body.to_string(),
        depth,
    }
}

fn app() -> App {
    let graph = Graph {
        nodes: vec![
            node("agent:orchestrator", Kind::Agent, "", "", 0),
            node("session:tab1", Kind::Session, "live", "", 1),
            node("task:t1", Kind::Task, "working", "do the thing", 1),
            node("att:report", Kind::Attachment, "", "line one\nline two", 2),
            node("agent:build", Kind::Agent, "", "", 0),
        ],
        edges: vec![(0, 1), (1, 2), (2, 3), (2, 4)],
    };
    let scope = Scope {
        dir: Some("/p".to_string()),
        task_limit: 40,
    };
    let mut app = App::new(scope, graph);
    app.screen = Rect::new(0, 0, WIDTH, HEIGHT);
    app
}

fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
    app.mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

fn click(app: &mut App, column: u16, row: u16) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), column, row);
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        press(app, KeyCode::Char(c));
    }
}

/// A screen cell the graph draws node `index` at.
fn cell_of_node(app: &App, index: usize) -> (u16, u16) {
    (0..HEIGHT)
        .flat_map(|row| (0..WIDTH).map(move |column| (column, row)))
        .find(|&(column, row)| hit::node_at(app, column, row) == Some(index))
        .expect("the node is on the screen")
}

fn press(app: &mut App, code: KeyCode) -> bool {
    app.key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn screen(app: &App) -> String {
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
    terminal.draw(|frame| view::draw(frame, app)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    buffer
        .content()
        .chunks(WIDTH as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|a| a.to_string()).collect()
}

#[test]
fn the_graph_shows_the_counts_every_agent_and_the_selected_details() {
    let app = app();
    let text = screen(&app);
    for needed in [
        "a2a graph",
        "2 agents",
        "1 sessions",
        "1 tasks",
        "1 attachments",
        "orchestrator",
        "build",
        "details",
        "/p",
    ] {
        assert!(text.contains(needed), "missing '{needed}' in\n{text}");
    }
}

#[test]
fn tab_walks_every_node_and_wraps() {
    let mut app = app();
    for expected in [1, 2, 3, 4, 0] {
        assert!(press(&mut app, KeyCode::Tab));
        assert_eq!(app.selected, expected);
    }
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.selected, 4);
}

#[test]
fn enter_on_a_task_opens_its_attachment_and_escape_returns() {
    let mut app = app();
    app.selected = 2;
    press(&mut app, KeyCode::Enter);
    assert_eq!((app.mode, app.viewer), (Mode::Viewer, Some(3)));
    let text = screen(&app);
    assert!(
        text.contains("line one") && text.contains("line two"),
        "{text}"
    );
    press(&mut app, KeyCode::Down);
    assert_eq!(app.scroll, 1);
    assert!(
        press(&mut app, KeyCode::Esc),
        "escape closes the viewer, not the program"
    );
    assert_eq!(app.mode, Mode::Graph);
}

#[test]
fn enter_on_a_node_without_text_says_so_and_opens_nothing() {
    let mut app = app();
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.mode, Mode::Graph);
    assert!(app.note.as_deref().unwrap().contains("nothing to open"));
}

#[test]
fn v_switches_to_the_list_where_the_arrows_walk_the_tree() {
    let mut app = app();
    press(&mut app, KeyCode::Char('v'));
    assert_eq!(app.mode, Mode::List);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    assert_eq!(app.selected, 2);
    let text = screen(&app);
    for needed in [
        "agents, sessions, tasks, attachments",
        "tab1",
        "report",
        "attachment",
    ] {
        assert!(text.contains(needed), "missing '{needed}' in\n{text}");
    }
    press(&mut app, KeyCode::Char('v'));
    assert_eq!(app.mode, Mode::Graph);
}

#[test]
fn q_and_escape_quit_outside_the_viewer() {
    assert!(!press(&mut app(), KeyCode::Char('q')));
    assert!(!press(&mut app(), KeyCode::Esc));
    let mut app = app();
    assert!(!app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
}

#[test]
fn the_options_are_checked_and_all_drops_the_project_filter() {
    let all = parse(&args(&["--all", "--limit", "5", "--once"])).unwrap();
    assert!(all.scope.dir.is_none() && all.once);
    assert_eq!(all.scope.task_limit, 5);
    assert!(
        parse(&args(&[])).unwrap().scope.dir.is_some(),
        "the current project by default"
    );
    for bad in [
        &["--limit", "0"][..],
        &["--limit", "9999"],
        &["--limit"],
        &["--dir"],
        &["--bogus"],
    ] {
        assert!(parse(&args(bad)).is_err(), "{bad:?}");
    }
    assert!(parse(&args(&["--dir", "/no/such/folder/here"])).is_err());
}

#[test]
fn the_text_tree_indents_children_and_shows_states() {
    let text = tree(&app().graph);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5);
    assert!(lines[0].starts_with("⬤ orchestrator"), "{text}");
    assert!(
        lines[1].starts_with("  ○ tab1") && lines[1].ends_with("[live]"),
        "{text}"
    );
    assert!(lines[3].starts_with("    ▪ report"), "{text}");
}

#[test]
fn the_whole_screen_is_painted_with_the_dark_background() {
    let app = app();
    let mut terminal = Terminal::new(TestBackend::new(WIDTH, HEIGHT)).unwrap();
    terminal.draw(|frame| view::draw(frame, &app)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let not_painted = buffer
        .content()
        .iter()
        .filter(|cell| cell.bg == Color::Reset)
        .count();
    assert_eq!(not_painted, 0, "a cell shows the terminal's own background");
}

#[test]
fn a_click_selects_the_dot_and_a_second_click_opens_it() {
    let mut app = app();
    let (column, row) = cell_of_node(&app, 2);
    click(&mut app, column, row);
    assert_eq!((app.selected, app.mode), (2, Mode::Graph));
    let (column, row) = cell_of_node(&app, 2);
    click(&mut app, column, row);
    assert_eq!(
        (app.mode, app.viewer),
        (Mode::Viewer, Some(3)),
        "the task's attachment"
    );
    click(&mut app, 0, 5);
    assert_eq!(
        app.mode,
        Mode::Graph,
        "a click outside the attachment closes it"
    );
}

#[test]
fn a_click_on_empty_space_changes_nothing() {
    let mut app = app();
    app.selected = 1;
    click(&mut app, WIDTH - 1, 0);
    assert_eq!(app.selected, 1);
}

#[test]
fn a_click_on_a_list_row_selects_that_node() {
    let mut app = app();
    press(&mut app, KeyCode::Char('v'));
    click(&mut app, 6, 2 + 3);
    assert_eq!(
        app.selected, 3,
        "the fourth row: header line, border, then rows"
    );
}

#[test]
fn the_wheel_walks_the_nodes_and_scrolls_an_open_attachment() {
    let mut app = app();
    mouse(&mut app, MouseEventKind::ScrollDown, 10, 10);
    assert_eq!(app.selected, 1);
    mouse(&mut app, MouseEventKind::ScrollUp, 10, 10);
    assert_eq!(app.selected, 0);
    app.selected = 3;
    press(&mut app, KeyCode::Enter);
    mouse(&mut app, MouseEventKind::ScrollDown, 60, 10);
    assert_eq!(app.scroll, 3);
    mouse(&mut app, MouseEventKind::ScrollUp, 60, 10);
    mouse(&mut app, MouseEventKind::ScrollUp, 60, 10);
    assert_eq!(app.scroll, 0, "never above the first line");
}

#[test]
fn the_search_box_takes_text_and_enter_jumps_to_the_first_match() {
    let mut app = app();
    press(&mut app, KeyCode::Char('/'));
    assert_eq!(app.mode, Mode::Search);
    type_text(&mut app, "qrep");
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Backspace);
    type_text(&mut app, "report");
    assert_eq!(app.query, "report", "q and v are text here, not commands");
    assert!(screen(&app).contains("search"));
    press(&mut app, KeyCode::Enter);
    assert_eq!((app.mode, app.selected), (Mode::Graph, 3));
    assert!(screen(&app).contains("/report (1)"));
}

#[test]
fn n_and_shift_n_walk_the_matches_and_escape_clears_the_search_before_it_quits() {
    let mut app = app();
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "agent:");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.selected, 0);
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.selected, 4);
    press(&mut app, KeyCode::Char('n'));
    assert_eq!(app.selected, 0, "it wraps");
    press(&mut app, KeyCode::Char('N'));
    assert_eq!(app.selected, 4);
    assert!(
        press(&mut app, KeyCode::Esc),
        "the first escape clears the search"
    );
    assert!(app.query.is_empty());
    assert!(!press(&mut app, KeyCode::Esc), "the second one quits");
}

#[test]
fn a_search_without_a_match_says_so_and_stays_where_it_was() {
    let mut app = app();
    app.selected = 2;
    press(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "zzz");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.selected, 2);
    assert!(
        app.note
            .as_deref()
            .unwrap()
            .contains("nothing matches \"zzz\"")
    );
}

#[test]
fn the_question_mark_lists_every_key_and_any_key_closes_it() {
    let mut app = app();
    press(&mut app, KeyCode::Char('?'));
    assert_eq!(app.mode, Mode::Help);
    let text = screen(&app);
    for needed in [
        "keys and mouse",
        "search",
        "click",
        "wheel",
        "Shift+Tab",
        "every project",
    ] {
        assert!(text.contains(needed), "missing '{needed}' in\n{text}");
    }
    assert!(
        press(&mut app, KeyCode::Char('q')),
        "a key closes the list, it does not quit"
    );
    assert_eq!(app.mode, Mode::Graph);
}

#[test]
fn a_label_at_the_right_edge_is_written_to_the_left_of_its_dot() {
    let mut app = app();
    app.positions.insert("agent:build".to_string(), (0.99, 0.5));
    assert!(screen(&app).contains("build ⬤"), "{}", screen(&app));
    let (column, row) = cell_of_node(&app, 4);
    click(&mut app, column, row);
    assert_eq!(
        app.selected, 4,
        "the label is part of the dot wherever it is written"
    );
}
