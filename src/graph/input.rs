//! What the keyboard and the mouse do. Every action is a method on the state, so the tests drive them without a
//! terminal.
use super::layout::{self, Direction};
use super::model::Kind;
use super::{App, Mode, hit};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

/// Lines one page key scrolls.
const PAGE_LINES: u16 = 15;
/// Lines one notch of the wheel scrolls.
const WHEEL_LINES: u16 = 3;
/// Longest search text, in characters.
const QUERY_MAX_CHARS: usize = 60;

/// The keys, as the help overlay lists them: `(keys, what they do)`.
pub(super) const KEYS: [(&str, &str); 14] = [
    (
        "← ↑ ↓ →  h j k l",
        "move to the nearest dot that way (list: up and down)",
    ),
    ("Tab  Shift+Tab", "next or previous node in tree order"),
    (
        "Enter",
        "open the attachment (or the latest message) to read",
    ),
    ("v", "switch between the graph and the list"),
    ("/", "search: type, Enter keeps it, Esc clears it"),
    ("n  N", "next or previous match"),
    ("l", "show or hide every label"),
    ("a", "this project or every project"),
    ("r", "read the hub again now (it reloads every 2 s)"),
    ("?", "this list"),
    ("q  Esc  Ctrl+C", "quit (Esc first closes what is open)"),
    ("click", "select a dot or a row; click it again to open it"),
    ("wheel", "scroll the open attachment, or walk the nodes"),
    ("PgUp PgDn Home", "scroll the open attachment"),
];

impl App {
    pub(super) fn move_by(&mut self, delta: isize) {
        let count = self.graph.nodes.len() as isize;
        if count > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        }
    }

    fn move_towards(&mut self, direction: Direction) {
        if let Some(next) = layout::step(&self.graph, &self.positions, self.selected, direction) {
            self.selected = next;
        }
    }

    /// Does the node match the search text (label, id or any fact)? Everything matches an empty search.
    pub(super) fn matches(&self, index: usize) -> bool {
        let needle = self.query.trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        let node = &self.graph.nodes[index];
        node.label.to_lowercase().contains(&needle)
            || node.id.to_lowercase().contains(&needle)
            || node
                .facts
                .iter()
                .any(|(_, value)| value.to_lowercase().contains(&needle))
    }

    /// Move the selection to the next (or previous) node that matches the search, starting after the current one.
    fn jump_to_match(&mut self, forward: bool, include_current: bool) {
        let count = self.graph.nodes.len();
        if count == 0 || self.query.trim().is_empty() {
            return;
        }
        let first = if include_current { 0 } else { 1 };
        let found = (first..=count).find_map(|offset| {
            let index = match forward {
                true => (self.selected + offset) % count,
                false => (self.selected + count - offset % count) % count,
            };
            self.matches(index).then_some(index)
        });
        match found {
            Some(index) => self.selected = index,
            None => self.note = Some(format!("nothing matches \"{}\"", self.query.trim())),
        }
    }

    /// Open the selected node's text: an attachment itself, a task's first attachment, else its latest message.
    pub(super) fn open(&mut self) {
        let Some(node) = self.graph.nodes.get(self.selected) else {
            return;
        };
        let target = match node.kind {
            Kind::Task => self
                .graph
                .neighbours(self.selected)
                .into_iter()
                .find(|&i| self.graph.nodes[i].kind == Kind::Attachment)
                .unwrap_or(self.selected),
            _ => self.selected,
        };
        if self.graph.nodes[target].body.is_empty() {
            self.note = Some("nothing to open here: pick a task or an attachment".to_string());
            return;
        }
        self.enter(Mode::Viewer);
        self.viewer = Some(target);
        self.scroll = 0;
    }

    /// Go to an overlay mode and remember where to come back to.
    fn enter(&mut self, mode: Mode) {
        if matches!(self.mode, Mode::Graph | Mode::List) {
            self.back = self.mode;
        }
        self.mode = mode;
    }

    fn toggle_scope(&mut self) {
        self.scope.dir = match self.scope.dir {
            Some(_) => None,
            None => self.home.clone(),
        };
        self.positions.clear();
        self.selected = 0;
        self.reload();
        layout::relax(&self.graph, &mut self.positions, layout::PASSES);
    }

    fn scroll_by(&mut self, lines: i32) {
        self.scroll = (i32::from(self.scroll) + lines).clamp(0, i32::from(u16::MAX)) as u16;
    }

    fn viewer_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc | KeyCode::Enter => self.mode = self.back,
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(1),
            KeyCode::PageUp => self.scroll_by(-i32::from(PAGE_LINES)),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_by(i32::from(PAGE_LINES)),
            KeyCode::Home => self.scroll = 0,
            _ => {}
        }
    }

    /// The search box: printable keys are text, never commands.
    fn search_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.query.clear();
                self.mode = self.back;
            }
            KeyCode::Enter => {
                self.mode = self.back;
                self.jump_to_match(true, true);
            }
            KeyCode::Backspace => {
                self.query.pop();
            }
            KeyCode::Char(c) if !c.is_control() && self.query.chars().count() < QUERY_MAX_CHARS => {
                self.query.push(c);
            }
            _ => {}
        }
    }

    /// Apply one key; `false` ends the program.
    pub(super) fn key(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        self.note = None;
        match self.mode {
            Mode::Search => {
                self.search_key(key.code);
                return true;
            }
            Mode::Help => {
                self.mode = self.back;
                return true;
            }
            Mode::Viewer if key.code != KeyCode::Char('q') => {
                self.viewer_key(key.code);
                return true;
            }
            _ => {}
        }
        let in_graph = self.mode == Mode::Graph;
        match key.code {
            KeyCode::Char('q') => return false,
            KeyCode::Esc if !self.query.is_empty() => self.query.clear(),
            KeyCode::Esc => return false,
            KeyCode::Tab => self.move_by(1),
            KeyCode::BackTab => self.move_by(-1),
            KeyCode::Up | KeyCode::Char('k') if in_graph => self.move_towards(Direction::Up),
            KeyCode::Down | KeyCode::Char('j') if in_graph => self.move_towards(Direction::Down),
            KeyCode::Left | KeyCode::Char('h') if in_graph => self.move_towards(Direction::Left),
            KeyCode::Right if in_graph => self.move_towards(Direction::Right),
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::Enter => self.open(),
            KeyCode::Char('/') => {
                self.query.clear();
                self.enter(Mode::Search);
            }
            KeyCode::Char('n') => self.jump_to_match(true, false),
            KeyCode::Char('N') => self.jump_to_match(false, false),
            KeyCode::Char('?') => self.enter(Mode::Help),
            KeyCode::Char('v') => self.mode = if in_graph { Mode::List } else { Mode::Graph },
            KeyCode::Char('l') => self.labels = !self.labels,
            KeyCode::Char('a') => self.toggle_scope(),
            KeyCode::Char('r') => self.reload(),
            _ => {}
        }
        true
    }

    /// Select what was clicked; a click on what is already selected opens it.
    fn click(&mut self, column: u16, row: u16) {
        let hit = match self.mode {
            Mode::Graph => hit::node_at(self, column, row),
            Mode::List => hit::row_at(self, column, row),
            _ => None,
        };
        match hit {
            Some(index) if index == self.selected => self.open(),
            Some(index) => self.selected = index,
            None => {}
        }
    }

    pub(super) fn mouse(&mut self, event: MouseEvent) {
        let wheel = match event.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            _ => 0,
        };
        match (self.mode, event.kind) {
            (Mode::Viewer, MouseEventKind::Down(MouseButton::Left))
                if !hit::in_viewer(self, event.column, event.row) =>
            {
                self.mode = self.back;
            }
            (Mode::Viewer, _) if wheel != 0 => self.scroll_by(wheel * i32::from(WHEEL_LINES)),
            (Mode::Help, MouseEventKind::Down(_)) => self.mode = self.back,
            (Mode::Graph | Mode::List, MouseEventKind::Down(MouseButton::Left)) => {
                self.note = None;
                self.click(event.column, event.row);
            }
            (Mode::Graph | Mode::List, _) if wheel != 0 => self.move_by(wheel as isize),
            _ => {}
        }
    }
}
