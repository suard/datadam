//! The navigator tree on the left.

use super::*;
use crate::ui::navigator::{ROW_HEIGHT, run_height, scroll_id, scroll_to_show};

/// Lines of the navigator, in the order it shows them. There can be a great
/// many, so a list of names is one run, and no name is copied. One function
/// gives them, [`App::navigator_runs`], so what is drawn, where a line is and
/// where an arrow goes are always the same.
pub enum Run<'a> {
    Connection(&'a ConnectionConfig),
    /// A line that only says something. An arrow passes it.
    Status {
        conn: ConnId,
        /// Given when it is about its tables.
        database: Option<&'a str>,
        status: Said<'a>,
    },
    Databases {
        conn: ConnId,
        /// Where in the list of all databases the first of these is.
        first: usize,
        names: &'a [String],
        /// The last one is: its tables, or a line about them, are the next run.
        open: bool,
        loaded: Option<Instant>,
    },
    Tables {
        conn: ConnId,
        database: &'a str,
        tables: &'a [TableInfo],
        loaded: Option<Instant>,
    },
}

/// What a line says that is not an item.
#[derive(Clone, Copy)]
pub enum Said<'a> {
    Connecting,
    ConnectFailed(&'a str, Option<Instant>),
    TryAgain,
    Server(&'a ServerInfo),
    LoadingDatabases,
    DatabasesFailed(&'a str, Option<Instant>),
    LoadingTables,
    TablesFailed(&'a str, Option<Instant>),
    NoTables,
}

/// Where the navigator is scrolled to, and how much of it there is.
#[derive(Clone, Copy, Debug, Default)]
pub struct NavigatorScroll {
    pub y: f32,
    pub height: f32,
    pub width: f32,
    /// That of all lines.
    content: f32,
}

impl Run<'_> {
    pub fn lines(&self) -> usize {
        match self {
            Run::Connection(_) | Run::Status { .. } => 1,
            Run::Databases { names, .. } => names.len(),
            Run::Tables { tables, .. } => tables.len(),
        }
    }

    /// The item on a line. None for a line that only says something.
    fn node(&self, line: usize) -> Option<Node> {
        match self {
            Run::Connection(cfg) => Some(Node::Conn(cfg.id)),
            Run::Status { .. } => None,
            Run::Databases { conn, names, .. } => {
                names.get(line).map(|name| Node::Db(*conn, name.clone()))
            }
            Run::Tables {
                conn,
                database,
                tables,
                ..
            } => {
                let table = tables.get(line)?;
                Some(Node::Table(*conn, (*database).into(), table.name.clone()))
            }
        }
    }

    /// The line that an item is on.
    fn line_of(&self, node: &Node) -> Option<usize> {
        match (self, node) {
            (Run::Connection(cfg), Node::Conn(id)) => (cfg.id == *id).then_some(0),
            (Run::Databases { conn, names, .. }, Node::Db(id, name)) if conn == id => {
                names.iter().position(|n| n == name)
            }
            (
                Run::Tables {
                    conn,
                    database,
                    tables,
                    ..
                },
                Node::Table(id, db, name),
            ) if conn == id && database == db => tables.iter().position(|t| t.name == *name),
            _ => None,
        }
    }

    fn has_items(&self) -> bool {
        !matches!(self, Run::Status { .. }) && self.lines() > 0
    }
}

/// The run and the line in it that an item is on.
fn place_of(runs: &[Run<'_>], node: &Node) -> Option<(usize, usize)> {
    let mut runs = runs.iter().enumerate();
    runs.find_map(|(i, run)| Some((i, run.line_of(node)?)))
}

/// The item before the one at a place.
fn before(runs: &[Run<'_>], (run, line): (usize, usize)) -> Option<Node> {
    if line > 0 {
        return runs[run].node(line - 1);
    }
    let above = runs[..run].iter().rfind(|r| r.has_items())?;
    above.node(above.lines() - 1)
}

/// The item after the one at a place.
fn after(runs: &[Run<'_>], (run, line): (usize, usize)) -> Option<Node> {
    if line + 1 < runs[run].lines() {
        return runs[run].node(line + 1);
    }
    let below = runs[run + 1..].iter().find(|r| r.has_items())?;
    below.node(0)
}

/// The item one level up in the navigator tree.
pub(super) fn parent_of(node: &Node) -> Option<Node> {
    match node {
        Node::Conn(_) => None,
        Node::Db(c, _) => Some(Node::Conn(*c)),
        Node::Table(c, d, _) => Some(Node::Db(*c, d.clone())),
    }
}

impl App {
    pub(super) fn on_toggle(&mut self, node: Node) -> Task<Message> {
        self.toggle(node);
        Task::none()
    }

    pub(super) fn on_select(&mut self, node: Node) -> Task<Message> {
        self.select(node);
        Task::none()
    }

    pub(super) fn select(&mut self, node: Node) {
        if self.selected.as_ref() != Some(&node) {
            self.selected = Some(node);
            self.selected_at = Some(self.motion.now);
            self.animate(200);
        }
    }

    pub(super) fn toggle(&mut self, node: Node) {
        self.select(node.clone());
        self.toggled.insert(node.clone(), self.motion.now);
        self.animate(200);
        if self.expanded.remove(&node) {
            return;
        }
        self.expanded.insert(node.clone());
        match node {
            Node::Conn(id) => {
                let state = self.conns.entry(id).or_default();
                match state.status {
                    // Expanding a connection connects it.
                    ConnStatus::Disconnected => self.start_connect(id),
                    ConnStatus::Connected(_) if matches!(state.databases, Load::Idle) => {
                        self.handle_action(Action::RefreshDatabases(id))
                    }
                    _ => {}
                }
            }
            Node::Db(id, db) => {
                let needs_load = self
                    .conns
                    .get(&id)
                    .and_then(|s| s.tables.get(&db))
                    .is_none_or(|l| matches!(l, Load::Idle));
                if needs_load {
                    self.handle_action(Action::LoadTables(id, db));
                }
            }
            Node::Table(..) => {}
        }
    }

    /// All lines of the navigator: connections, the databases of an expanded
    /// connection, the tables of an expanded database, and what is to be said
    /// about them.
    pub fn navigator_runs(&self) -> Vec<Run<'_>> {
        // Looking for each database among the open ones would copy its name.
        let mut open: HashMap<ConnId, HashSet<&str>> = HashMap::new();
        for node in &self.expanded {
            if let Node::Db(conn, name) = node {
                open.entry(*conn).or_default().insert(name);
            }
        }
        let mut runs = Vec::new();
        for cfg in &self.config.connections {
            runs.push(Run::Connection(cfg));
            let Some(state) = self.conns.get(&cfg.id) else {
                continue;
            };
            if !self.expanded.contains(&Node::Conn(cfg.id)) {
                continue;
            }
            let says = |status| Run::Status {
                conn: cfg.id,
                database: None,
                status,
            };
            match &state.status {
                ConnStatus::Disconnected => {}
                ConnStatus::Connecting => runs.push(says(Said::Connecting)),
                ConnStatus::Failed(e) => runs.extend([
                    says(Said::ConnectFailed(e, state.since)),
                    says(Said::TryAgain),
                ]),
                ConnStatus::Connected(info) => {
                    runs.push(says(Said::Server(info)));
                    database_runs(&mut runs, cfg.id, state, open.get(&cfg.id));
                }
            }
        }
        runs
    }

    /// The navigator's items in the order it shows them. Lines that only say
    /// something (loading, errors) are not items. For tests: it copies every name.
    pub fn navigator_nodes(&self) -> Vec<Node> {
        let runs = self.navigator_runs();
        let nodes = runs.iter().flat_map(|run| {
            let lines = 0..run.lines();
            lines.filter_map(|line| run.node(line))
        });
        nodes.collect()
    }

    /// An arrow or Enter in the navigator.
    pub(super) fn navigator_key(&mut self, key: key::Named) -> Task<Message> {
        let runs = self.navigator_runs();
        let selected = self.selected.as_ref();
        let Some((node, at)) = selected.and_then(|s| Some((s.clone(), place_of(&runs, s)?))) else {
            // Nothing (visible) selected: any key starts at the top.
            let Some(first) = runs.first().and_then(|run| run.node(0)) else {
                return Task::none();
            };
            self.select(first);
            return self.reveal_selected();
        };
        let expandable = !matches!(node, Node::Table(..));
        let open = self.expanded.contains(&node);
        match key {
            key::Named::ArrowUp => {
                let to = before(&runs, at);
                self.select(to.unwrap_or(node));
            }
            key::Named::ArrowDown => {
                let to = after(&runs, at);
                self.select(to.unwrap_or(node));
            }
            key::Named::ArrowRight if expandable && !open => self.toggle(node),
            key::Named::ArrowRight => {
                // Into the first child, if it is shown.
                let next = after(&runs, at);
                if let Some(next) = next.filter(|n| parent_of(n).as_ref() == Some(&node)) {
                    self.select(next);
                }
            }
            key::Named::ArrowLeft if expandable && open => self.toggle(node),
            key::Named::ArrowLeft => {
                if let Some(p) = parent_of(&node) {
                    self.select(p);
                }
            }
            key::Named::Enter => match node {
                Node::Table(conn, database, table) => self.handle_action(Action::OpenData {
                    conn,
                    database,
                    table,
                }),
                other => self.toggle(other),
            },
            _ => {}
        }
        // Rows can come or go (expanding), so look where it is now.
        self.reveal_selected()
    }

    /// Scrolls the navigator so the selected line is in view (not before the
    /// navigator was measured: until then all of it fits).
    fn reveal_selected(&mut self) -> Task<Message> {
        let scroll = self.navigator_scroll;
        if scroll.height <= 0.0 {
            return Task::none();
        }
        let runs = self.navigator_runs();
        let selected = self.selected.as_ref();
        let Some((run, line)) = selected.and_then(|node| place_of(&runs, node)) else {
            return Task::none();
        };
        let height = |run| run_height(run, scroll.width);
        let top = runs[..run].iter().map(height).sum::<f32>() + line as f32 * ROW_HEIGHT;
        let all = runs.iter().map(height).sum::<f32>();
        let y = scroll.y.min((all - scroll.height).max(0.0));
        let Some(y) = scroll_to_show(top, top + ROW_HEIGHT, y, scroll.height) else {
            return Task::none();
        };
        self.navigator_scroll.y = y;
        let to = AbsoluteOffset {
            x: None,
            y: Some(y),
        };
        operation::scroll_to(scroll_id(), to)
    }

    pub(super) fn navigator_scrolled(&mut self, viewport: scrollable::Viewport) -> Task<Message> {
        let before = self.navigator_scroll;
        let view = viewport.bounds();
        let content = viewport.content_bounds().height;
        let mut y = viewport.absolute_offset().y;
        // With fewer lines it is at the end. It goes back to where it was when
        // they return, which the scrollable does not tell until the next frame.
        if content < before.content && y < before.y {
            y = before.y;
        }
        self.navigator_scroll = NavigatorScroll {
            y,
            height: view.height,
            width: view.width,
            content,
        };
        Task::none()
    }

    /// The server's row estimate of a table, if the navigator loaded it.
    pub fn table_estimate(&self, conn: ConnId, database: &str, table: &str) -> Option<u64> {
        match self.conns.get(&conn)?.tables.get(database)? {
            Load::Ready(tables) => tables.iter().find(|t| t.name == table)?.rows_estimate,
            _ => None,
        }
    }
}

fn database_runs<'a>(
    runs: &mut Vec<Run<'a>>,
    conn: ConnId,
    state: &'a ConnState,
    open: Option<&HashSet<&str>>,
) {
    let says = |status| Run::Status {
        conn,
        database: None,
        status,
    };
    let names = match &state.databases {
        Load::Idle | Load::Loading => return runs.push(says(Said::LoadingDatabases)),
        Load::Failed(e) => {
            let failed = Said::DatabasesFailed(e, state.databases_loaded);
            return runs.push(says(failed));
        }
        Load::Ready(names) => names,
    };
    let is_open = |name: &String| open.is_some_and(|open| open.contains(name.as_str()));
    let mut first = 0;
    // Each part ends with an open one, but maybe not the last.
    for names in names.split_inclusive(is_open) {
        let last = names.last().filter(|name| is_open(name));
        runs.push(Run::Databases {
            conn,
            first,
            names,
            open: last.is_some(),
            loaded: state.databases_loaded,
        });
        first += names.len();
        if let Some(database) = last {
            runs.push(table_run(conn, database, state));
        }
    }
}

fn table_run<'a>(conn: ConnId, database: &'a str, state: &'a ConnState) -> Run<'a> {
    let loaded = state.tables_loaded.get(database).copied();
    let status = match state.tables.get(database) {
        None | Some(Load::Idle | Load::Loading) => Said::LoadingTables,
        Some(Load::Failed(e)) => Said::TablesFailed(e, loaded),
        Some(Load::Ready(tables)) if tables.is_empty() => Said::NoTables,
        Some(Load::Ready(tables)) => {
            return Run::Tables {
                conn,
                database,
                tables,
                loaded,
            };
        }
    };
    Run::Status {
        conn,
        database: Some(database),
        status,
    }
}
