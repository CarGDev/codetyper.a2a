//! `codetypera2a graph` (also `oc graph`): a terminal view of the hub. Agents, their sessions, the tasks between them
//! and the attachments of those tasks are dots joined by lines, laid out by a small force simulation; the selected
//! dot shows its details, and Enter opens an attachment to read. Read-only: it opens the hub database read-only and
//! never writes, prompts or switches anything.
mod hit;
mod input;
mod layout;
mod model;
mod view;

use crate::hub::db;
use crate::paths;
use layout::Positions;
use model::{Graph, Kind, Scope};
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::Rect;
use std::io::IsTerminal;
use std::time::{Duration, Instant};

const USAGE: &str = "usage: codetypera2a graph [--all | --dir <folder>] [--limit <tasks>] [--once]

  A live, read-only view of the hub: agents, sessions, tasks and their attachments as a graph of dots.

  --all            every project (default: the project of the current folder)
  --dir <folder>   the project of that folder
  --limit <n>      the newest n tasks (default 40, at most 500)
  --once           print the same tree as text and exit (no terminal needed)

  Keys:  arrows or hjkl move between dots, Tab next, Enter opens an attachment, v switches graph and list,
         / searches (n and N walk the matches), l labels, a all projects, r reload, ? all keys, q quit.
  Mouse: click a dot or a row to select it, click it again to open it, the wheel scrolls.
";
const DEFAULT_TASK_LIMIT: usize = 40;
const MAX_TASK_LIMIT: usize = 500;
/// How often the hub is read again.
const RELOAD_EVERY: Duration = Duration::from_secs(2);
/// How long one wait for a key lasts; also the pulse of the active tasks.
const TICK: Duration = Duration::from_millis(400);
/// Passes after a reload: the picture only has to absorb what changed.
const SETTLE_PASSES: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Graph,
    List,
    Viewer,
    /// Typing into the search box.
    Search,
    /// The list of keys.
    Help,
}

pub(crate) struct App {
    pub graph: Graph,
    pub positions: Positions,
    pub scope: Scope,
    pub selected: usize,
    pub mode: Mode,
    /// The view an overlay (attachment, search, keys) returns to.
    pub back: Mode,
    /// The node whose body the viewer shows.
    pub viewer: Option<usize>,
    pub scroll: u16,
    pub labels: bool,
    pub tick: u64,
    /// The last thing that went wrong, shown in the footer.
    pub note: Option<String>,
    /// The folder `a` switches back to.
    home: Option<String>,
    /// What the search box holds; nodes that match stay bright, `n` and `N` walk them.
    pub query: String,
    /// The whole screen as last drawn, so a mouse position can be told apart.
    pub screen: Rect,
}

struct Options {
    scope: Scope,
    once: bool,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let cwd = std::env::current_dir()
        .map(|d| d.display().to_string())
        .map_err(|e| e.to_string())?;
    let (mut dir, mut limit, mut once) = (Some(cwd), DEFAULT_TASK_LIMIT, false);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--all" => dir = None,
            "--once" => once = true,
            "--dir" => {
                let folder = it.next().ok_or("--dir needs a folder")?;
                let real = std::fs::canonicalize(folder)
                    .map_err(|_| format!("no such folder: {folder}"))?;
                dir = Some(real.display().to_string());
            }
            "--limit" => {
                let text = it.next().ok_or("--limit needs a number")?;
                limit = text
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=MAX_TASK_LIMIT).contains(n))
                    .ok_or(format!("--limit takes 1 to {MAX_TASK_LIMIT}"))?;
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(Options {
        scope: Scope {
            dir,
            task_limit: limit,
        },
        once,
    })
}

fn read(scope: &Scope) -> Result<Graph, String> {
    let path = paths::db_path();
    if !path.is_file() {
        return Err(format!(
            "no hub database at {} yet: start `oc` once",
            path.display()
        ));
    }
    let (conn, _) = db::open_read_compat(&path)?;
    model::load(&conn, scope)
}

/// The tree as plain text: what `--once` prints.
fn tree(graph: &Graph) -> String {
    let mut out = String::new();
    for node in &graph.nodes {
        let state = match node.state.is_empty() {
            true => String::new(),
            false => format!("  [{}]", node.state),
        };
        let label = match node.kind {
            Kind::Task => node.label.split(' ').next().unwrap_or_default().to_string(),
            _ => node.label.clone(),
        };
        out.push_str(&format!(
            "{}{} {label}{state}\n",
            "  ".repeat(node.depth as usize),
            view::dot(node.kind)
        ));
    }
    out
}

impl App {
    fn new(scope: Scope, graph: Graph) -> App {
        let mut app = App {
            home: scope.dir.clone(),
            graph,
            positions: Positions::new(),
            scope,
            selected: 0,
            mode: Mode::Graph,
            back: Mode::Graph,
            viewer: None,
            scroll: 0,
            labels: false,
            tick: 0,
            note: None,
            query: String::new(),
            screen: Rect::default(),
        };
        layout::relax(&app.graph, &mut app.positions, layout::PASSES);
        app
    }

    /// Read the hub again; the selection follows its node, and the layout moves on from where it was.
    fn reload(&mut self) {
        let kept = self.graph.nodes.get(self.selected).map(|n| n.id.clone());
        let viewed = self
            .viewer
            .and_then(|i| self.graph.nodes.get(i))
            .map(|n| n.id.clone());
        match read(&self.scope) {
            Ok(graph) => {
                self.graph = graph;
                self.note = None;
            }
            Err(err) => {
                self.note = Some(err);
                return;
            }
        }
        self.selected = kept
            .and_then(|id| self.graph.index_of(&id))
            .unwrap_or(0)
            .min(self.graph.nodes.len().saturating_sub(1));
        self.viewer = viewed.and_then(|id| self.graph.index_of(&id));
        if self.mode == Mode::Viewer && self.viewer.is_none() {
            self.mode = self.back;
        }
        layout::relax(&self.graph, &mut self.positions, SETTLE_PASSES);
    }
}

fn interactive(scope: Scope, graph: Graph) -> std::io::Result<()> {
    let mut app = App::new(scope, graph);
    let mut terminal = ratatui::init();
    // without the capture the terminal keeps the mouse for itself; a failure only costs the mouse
    let has_mouse = execute!(std::io::stdout(), EnableMouseCapture).is_ok();
    let mut loaded = Instant::now();
    let result = loop {
        match terminal.draw(|frame| view::draw(frame, &app)) {
            Ok(done) => app.screen = done.area,
            Err(err) => break Err(err),
        }
        match event::poll(TICK) {
            Ok(true) => match event::read() {
                Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                    if !app.key(key) {
                        break Ok(());
                    }
                }
                Ok(Event::Mouse(mouse)) => app.mouse(mouse),
                Ok(_) => {}
                Err(err) => break Err(err),
            },
            Ok(false) => app.tick += 1,
            Err(err) => break Err(err),
        }
        // a reload while typing or reading would move things under the user's hands
        let is_busy = matches!(app.mode, Mode::Search | Mode::Help);
        if loaded.elapsed() >= RELOAD_EVERY && !is_busy {
            app.reload();
            loaded = Instant::now();
        }
    };
    if has_mouse {
        let _ = execute!(std::io::stdout(), DisableMouseCapture);
    }
    ratatui::restore();
    result
}

pub fn run(args: &[String]) -> i32 {
    if args
        .iter()
        .any(|a| matches!(a.as_str(), "help" | "--help" | "-h"))
    {
        print!("{USAGE}");
        return 0;
    }
    let options = match parse(args) {
        Ok(options) => options,
        Err(err) => {
            eprintln!("graph: {err}\n\n{USAGE}");
            return 2;
        }
    };
    let graph = match read(&options.scope) {
        Ok(graph) => graph,
        Err(err) => {
            eprintln!("graph: {err}");
            return 1;
        }
    };
    if options.once {
        print!("{}", tree(&graph));
        return 0;
    }
    if !std::io::stdout().is_terminal() {
        eprintln!("graph: not a terminal; use --once for the text tree");
        return 1;
    }
    match interactive(options.scope, graph) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("graph: {err}");
            1
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/graph/app_tests.rs"]
mod tests;
