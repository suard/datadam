//! Main application: state, messages and update logic. The view is in [`crate::ui`].

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::{Duration, Instant};

use iced::keyboard::{self, key};
use iced::widget::operation::{self, AbsoluteOffset, RelativeOffset};
use iced::widget::pane_grid::{self, Axis, Configuration};
use iced::widget::{Id, scrollable, text_editor};
use iced::{Element, Event, Point, Subscription, Task, Theme, event, window};

use crate::config::{AppConfig, ConnId, ConnectionConfig, DriverKind};
use crate::db::{ResultSet, ServerInfo, TableInfo, TableStructure};
use crate::sql;
use crate::ui;
use crate::ui::connection_dialog::{ConnectionDialog, DialogAction, DialogMessage, TestState};
use crate::ui::results::{result_to_tsv, row_to_tsv};
use crate::ui::widgets::Pointer;
use crate::worker::{Request, Response, TabId, Worker};

pub const DEFAULT_MAX_ROWS: usize = 500;
pub const DEFAULT_DATA_LIMIT: usize = 200;
const MAX_ROW_LIMIT: usize = 1_000_000;
const MAX_LOG: usize = 500;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Default)]
pub enum ConnStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected(ServerInfo),
    Failed(String),
}

#[derive(Default)]
pub struct ConnState {
    pub status: ConnStatus,
    pub databases: Load<Vec<String>>,
    pub tables: HashMap<String, Load<Vec<TableInfo>>>,
    /// Requests waiting for the connection to be established.
    pending: Vec<Request>,
}

impl ConnState {
    pub fn database_names(&self) -> &[String] {
        match &self.databases {
            Load::Ready(v) => v,
            _ => &[],
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.status, ConnStatus::Connected(_))
    }
}

/// Scroll position of a result grid, so only the visible rows get drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct GridScroll {
    pub x: f32,
    pub y: f32,
    pub height: f32,
}

#[derive(Default)]
pub struct QueryState {
    pub running: bool,
    pub started: Option<Instant>,
    pub results: Vec<ResultSet>,
    pub selected: usize,
    pub error: Option<String>,
    pub last_sql: String,
    pub scroll: GridScroll,
}

impl QueryState {
    fn start(&mut self) {
        self.running = true;
        self.started = Some(Instant::now());
        self.error = None;
    }

    pub fn selected_result(&self) -> Option<&ResultSet> {
        self.results
            .get(self.selected.min(self.results.len().saturating_sub(1)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlPane {
    Editor,
    Results,
}

pub struct SqlTab {
    pub editor: text_editor::Content,
    pub database: Option<String>,
    pub max_rows: String,
    /// Split between the editor (top) and the results (bottom).
    pub split: pane_grid::State<SqlPane>,
    pub query: QueryState,
}

pub struct DataTab {
    pub database: String,
    pub table: String,
    pub filter: String,
    pub order_by: String,
    pub limit: String,
    pub query: QueryState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureView {
    Columns,
    Indexes,
    Ddl,
}

pub struct StructureTab {
    pub database: String,
    pub table: String,
    pub structure: Load<TableStructure>,
    pub view: StructureView,
    /// Read-only editor that shows the DDL (selectable, with highlighting).
    pub ddl: text_editor::Content,
}

pub enum TabKind {
    Sql(SqlTab),
    Data(DataTab),
    Structure(StructureTab),
}

impl TabKind {
    fn query_mut(&mut self) -> Option<&mut QueryState> {
        match self {
            TabKind::Sql(s) => Some(&mut s.query),
            TabKind::Data(d) => Some(&mut d.query),
            TabKind::Structure(_) => None,
        }
    }

    pub fn query(&self) -> Option<&QueryState> {
        match self {
            TabKind::Sql(s) => Some(&s.query),
            TabKind::Data(d) => Some(&d.query),
            TabKind::Structure(_) => None,
        }
    }
}

pub struct Tab {
    pub id: TabId,
    pub conn: ConnId,
    pub title: String,
    pub kind: TabKind,
}

/// Things the UI can ask for that change connections or tabs.
#[derive(Debug, Clone)]
pub enum Action {
    NewConnection(DriverKind),
    EditConnection(ConnId),
    DeleteConnection(ConnId),
    Connect(ConnId),
    Disconnect(ConnId),
    RefreshDatabases(ConnId),
    LoadTables(ConnId, String),
    OpenSql {
        conn: ConnId,
        database: Option<String>,
        sql: String,
    },
    OpenData {
        conn: ConnId,
        database: String,
        table: String,
    },
    OpenStructure {
        conn: ConnId,
        database: String,
        table: String,
    },
    ReloadData(TabId),
    ActivateTab(TabId),
    CloseTab(TabId),
}

/// A node in the navigator tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    Conn(ConnId),
    Db(ConnId, String),
    Table(ConnId, String, String),
}

/// A popup menu: from the menu bar, or a context menu (right-click).
#[derive(Debug, Clone)]
pub enum Menu {
    File,
    Sql,
    View,
    NewConnection,
    Conn(ConnId),
    Db(ConnId, String),
    Table(ConnId, String, String),
    Cell { tab: TabId, row: usize, col: usize },
}

pub struct OpenMenu {
    pub menu: Menu,
    pub at: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainPane {
    Navigator,
    Center,
    Log,
}

/// An entry in the "Database" pick list of a SQL editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbChoice(pub Option<String>);

impl fmt::Display for DbChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_deref().unwrap_or("(none)"))
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Worker(Response),
    /// Redraws while something is running (elapsed time).
    Tick,
    CloseRequested,
    Escape,
    Do(Action),
    /// Opens a context menu at the mouse cursor.
    ShowMenu(Menu),
    /// Opens a menu at a fixed position (menu bar).
    ShowMenuAt(Menu, Point),
    CloseMenu,
    SetTheme(ThemeChoice),
    Copy(String),
    CopyResult(TabId),
    PaneResized(pane_grid::ResizeEvent),
    Toggle(Node),
    Select(Node),
    Editor(TabId, text_editor::Action),
    Ddl(TabId, text_editor::Action),
    Run {
        tab: TabId,
        script: bool,
    },
    /// Ctrl+Enter / Ctrl+Shift+Enter outside the editor: runs in the active tab.
    RunActive {
        script: bool,
    },
    SetDatabase(TabId, DbChoice),
    MaxRows(TabId, String),
    Filter(TabId, String),
    OrderBy(TabId, String),
    Limit(TabId, String),
    SelectResult(TabId, usize),
    StructureView(TabId, StructureView),
    SplitResized(TabId, pane_grid::ResizeEvent),
    GridScrolled(TabId, scrollable::Viewport),
    Dialog(DialogMessage),
}

pub struct App {
    worker: Worker,
    /// Worker tasks queued during the current `update`.
    tasks: Vec<Task<Message>>,
    pub config: AppConfig,
    pub conns: HashMap<ConnId, ConnState>,
    pub tabs: Vec<Tab>,
    pub active_tab: Option<TabId>,
    next_tab_id: TabId,
    pub dialog: Option<ConnectionDialog>,
    pub log: Vec<String>,
    pub panes: pane_grid::State<MainPane>,
    pub expanded: HashSet<Node>,
    pub selected: Option<Node>,
    pub menu: Option<OpenMenu>,
    pub theme: ThemeChoice,
    pub pointer: Pointer,
}

pub fn grid_header_id(tab: TabId) -> Id {
    Id::from(format!("grid-header-{tab}"))
}

pub fn grid_body_id(tab: TabId) -> Id {
    Id::from(format!("grid-body-{tab}"))
}

fn parse_limit(text: &str, default: usize) -> usize {
    text.trim()
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .map(|n| n.min(MAX_ROW_LIMIT))
        .unwrap_or(default)
}

/// Keeps only the digits, so number fields cannot hold garbage.
fn digits(text: String) -> String {
    text.chars().filter(char::is_ascii_digit).take(7).collect()
}

impl App {
    pub fn new() -> Self {
        let panes = pane_grid::State::with_configuration(Configuration::Split {
            axis: Axis::Vertical,
            ratio: 0.22,
            a: Box::new(Configuration::Pane(MainPane::Navigator)),
            b: Box::new(Configuration::Split {
                axis: Axis::Horizontal,
                ratio: 0.84,
                a: Box::new(Configuration::Pane(MainPane::Center)),
                b: Box::new(Configuration::Pane(MainPane::Log)),
            }),
        });
        let mut app = Self {
            worker: Worker::new(),
            tasks: Vec::new(),
            config: AppConfig::load(),
            conns: HashMap::new(),
            tabs: Vec::new(),
            active_tab: None,
            next_tab_id: 1,
            dialog: None,
            log: Vec::new(),
            panes,
            expanded: HashSet::new(),
            selected: None,
            menu: None,
            theme: ThemeChoice::System,
            pointer: Pointer::default(),
        };
        if let Some(path) = AppConfig::path() {
            app.log(format!("Config: {}", path.display()));
        }
        app
    }

    pub fn title(&self) -> String {
        "Datadam".into()
    }

    pub fn theme(&self) -> Option<Theme> {
        match self.theme {
            ThemeChoice::System => None,
            ThemeChoice::Light => Some(Theme::Light),
            ThemeChoice::Dark => Some(Theme::Dark),
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        ui::view(self)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            window::close_requests().map(|_| Message::CloseRequested),
            event::listen_with(shortcut),
        ];
        if self.is_busy() {
            subs.push(iced::time::every(Duration::from_millis(100)).map(|_| Message::Tick));
        }
        Subscription::batch(subs)
    }

    fn is_busy(&self) -> bool {
        self.tabs
            .iter()
            .any(|t| t.kind.query().is_some_and(|q| q.running))
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.log.push(msg.into());
        if self.log.len() > MAX_LOG {
            self.log.remove(0);
        }
    }

    pub fn conn_name(&self, id: ConnId) -> String {
        self.config
            .get(id)
            .map(|c| c.display_name())
            .unwrap_or_else(|| format!("#{id}"))
    }

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn save_config(&mut self) {
        if let Err(e) = self.config.save() {
            self.log(format!("Saving failed: {e:#}"));
        }
    }

    /// Queues a request for the worker; it runs when `update` returns.
    fn send(&mut self, req: Request) {
        self.tasks
            .push(Task::perform(self.worker.run(req), Message::Worker));
    }

    /// Sends a request for a connection; connects first if needed.
    fn dispatch(&mut self, conn: ConnId, req: Request) {
        let state = self.conns.entry(conn).or_default();
        match state.status {
            ConnStatus::Connected(_) => self.send(req),
            ConnStatus::Connecting => state.pending.push(req),
            ConnStatus::Disconnected | ConnStatus::Failed(_) => {
                state.pending.push(req);
                self.start_connect(conn);
            }
        }
    }

    fn start_connect(&mut self, id: ConnId) {
        let Some(cfg) = self.config.get(id).cloned() else {
            return;
        };
        let state = self.conns.entry(id).or_default();
        if matches!(
            state.status,
            ConnStatus::Connecting | ConnStatus::Connected(_)
        ) {
            return;
        }
        state.status = ConnStatus::Connecting;
        self.log(format!("Connecting to {}…", cfg.display_name()));
        self.send(Request::Connect(cfg));
    }

    fn open_tab(&mut self, conn: ConnId, title: String, kind: TabKind) -> TabId {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            conn,
            title,
            kind,
        });
        self.active_tab = Some(id);
        id
    }

    fn fail_running_tabs(&mut self, conn: ConnId, err: &str) {
        for tab in self.tabs.iter_mut().filter(|t| t.conn == conn) {
            match &mut tab.kind {
                TabKind::Sql(SqlTab { query, .. }) | TabKind::Data(DataTab { query, .. })
                    if query.running =>
                {
                    query.running = false;
                    query.error = Some(err.to_string());
                }
                TabKind::Structure(s) if matches!(s.structure, Load::Loading) => {
                    s.structure = Load::Failed(err.to_string());
                }
                _ => {}
            }
        }
    }

    /// Connection for "New SQL editor" from the menu: that of the active tab,
    /// else the first connected one, else the first one in the list.
    pub fn default_conn(&self) -> Option<ConnId> {
        let active = self.active_tab.and_then(|id| self.tab(id)).map(|t| t.conn);
        active
            .or_else(|| {
                self.config
                    .connections
                    .iter()
                    .map(|c| c.id)
                    .find(|id| self.conns.get(id).is_some_and(ConnState::is_connected))
            })
            .or_else(|| self.config.connections.first().map(|c| c.id))
    }

    /// Disconnects everything, then quits.
    fn quit(&mut self) -> Task<Message> {
        let ids: Vec<ConnId> = self.conns.keys().copied().collect();
        let closing = ids
            .into_iter()
            .map(|id| Task::future(self.worker.run(Request::Disconnect(id))).discard());
        Task::batch(closing).chain(iced::exit())
    }

    // -----------------------------------------------------------------------
    // Update
    // -----------------------------------------------------------------------

    pub fn update(&mut self, message: Message) -> Task<Message> {
        // Choosing a menu entry closes the menu.
        if matches!(
            message,
            Message::Do(_)
                | Message::Copy(_)
                | Message::CopyResult(_)
                | Message::SetTheme(_)
                | Message::CloseRequested
        ) {
            self.menu = None;
        }

        let task = match message {
            Message::Worker(resp) => {
                self.handle_response(resp);
                Task::none()
            }
            Message::Tick => Task::none(),
            Message::CloseRequested => self.quit(),
            Message::Escape => {
                if self.menu.is_some() {
                    self.menu = None;
                } else if self.dialog.is_some() {
                    self.dialog = None;
                }
                Task::none()
            }
            Message::Do(action) => {
                self.handle_action(action);
                Task::none()
            }
            Message::ShowMenu(menu) => {
                if let Menu::Table(conn, db, table) = &menu {
                    self.selected = Some(Node::Table(*conn, db.clone(), table.clone()));
                }
                self.menu = Some(OpenMenu {
                    menu,
                    at: self.pointer.position(),
                });
                Task::none()
            }
            Message::ShowMenuAt(menu, at) => {
                self.menu = Some(OpenMenu { menu, at });
                Task::none()
            }
            Message::CloseMenu => {
                self.menu = None;
                Task::none()
            }
            Message::SetTheme(theme) => {
                self.theme = theme;
                Task::none()
            }
            Message::Copy(text) => iced::clipboard::write(text),
            Message::CopyResult(tab) => {
                match self
                    .tab(tab)
                    .and_then(|t| t.kind.query())
                    .and_then(QueryState::selected_result)
                {
                    Some(rs) => iced::clipboard::write(result_to_tsv(rs)),
                    None => Task::none(),
                }
            }
            Message::PaneResized(e) => {
                self.panes.resize(e.split, e.ratio);
                Task::none()
            }
            Message::Toggle(node) => {
                self.toggle(node);
                Task::none()
            }
            Message::Select(node) => {
                self.selected = Some(node);
                Task::none()
            }
            Message::Editor(tab, action) => {
                if let Some(Tab {
                    kind: TabKind::Sql(s),
                    ..
                }) = self.tab_mut(tab)
                {
                    s.editor.perform(action);
                }
                Task::none()
            }
            Message::Ddl(tab, action) => {
                // Read-only: allow selecting and copying, but no edits.
                if !action.is_edit()
                    && let Some(Tab {
                        kind: TabKind::Structure(s),
                        ..
                    }) = self.tab_mut(tab)
                {
                    s.ddl.perform(action);
                }
                Task::none()
            }
            Message::Run { tab, script } => self.run_sql(tab, script),
            Message::RunActive { script } => match self.active_tab {
                Some(tab) if self.dialog.is_none() => self.run_sql(tab, script),
                _ => Task::none(),
            },
            Message::SetDatabase(tab, choice) => {
                if let Some(Tab {
                    kind: TabKind::Sql(s),
                    ..
                }) = self.tab_mut(tab)
                {
                    s.database = choice.0;
                }
                Task::none()
            }
            Message::MaxRows(tab, v) => {
                if let Some(Tab {
                    kind: TabKind::Sql(s),
                    ..
                }) = self.tab_mut(tab)
                {
                    s.max_rows = digits(v);
                }
                Task::none()
            }
            Message::Filter(tab, v) => {
                if let Some(Tab {
                    kind: TabKind::Data(d),
                    ..
                }) = self.tab_mut(tab)
                {
                    d.filter = v;
                }
                Task::none()
            }
            Message::OrderBy(tab, v) => {
                if let Some(Tab {
                    kind: TabKind::Data(d),
                    ..
                }) = self.tab_mut(tab)
                {
                    d.order_by = v;
                }
                Task::none()
            }
            Message::Limit(tab, v) => {
                if let Some(Tab {
                    kind: TabKind::Data(d),
                    ..
                }) = self.tab_mut(tab)
                {
                    d.limit = digits(v);
                }
                Task::none()
            }
            Message::SelectResult(tab, i) => {
                if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
                    q.selected = i;
                    q.scroll = GridScroll::default();
                }
                reset_grid_scroll(tab)
            }
            Message::StructureView(tab, view) => {
                if let Some(Tab {
                    kind: TabKind::Structure(s),
                    ..
                }) = self.tab_mut(tab)
                {
                    s.view = view;
                }
                Task::none()
            }
            Message::SplitResized(tab, e) => {
                if let Some(Tab {
                    kind: TabKind::Sql(s),
                    ..
                }) = self.tab_mut(tab)
                {
                    s.split.resize(e.split, e.ratio);
                }
                Task::none()
            }
            Message::GridScrolled(tab, viewport) => {
                let offset = viewport.absolute_offset();
                let mut sync = Task::none();
                if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
                    if q.scroll.x != offset.x {
                        // Keep the header row aligned with the body.
                        sync = operation::scroll_to(
                            grid_header_id(tab),
                            AbsoluteOffset {
                                x: Some(offset.x),
                                y: None,
                            },
                        );
                    }
                    q.scroll = GridScroll {
                        x: offset.x,
                        y: offset.y,
                        height: viewport.bounds().height,
                    };
                }
                sync
            }
            Message::Dialog(msg) => {
                self.handle_dialog(msg);
                Task::none()
            }
        };

        let worker = Task::batch(std::mem::take(&mut self.tasks));
        Task::batch([task, worker])
    }

    fn toggle(&mut self, node: Node) {
        self.selected = Some(node.clone());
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

    fn handle_dialog(&mut self, msg: DialogMessage) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        match dialog.update(msg) {
            DialogAction::None => {}
            DialogAction::Cancel => self.dialog = None,
            DialogAction::Test(cfg) => self.send(Request::TestConnection(cfg)),
            DialogAction::Save(cfg) => {
                let id = cfg.id;
                let name = cfg.display_name();
                let was_connected = self.conns.get(&id).is_some_and(ConnState::is_connected);
                self.config.upsert(cfg);
                self.save_config();
                self.dialog = None;
                self.log(format!("Connection {name} saved"));
                if was_connected {
                    // New settings only apply after reconnecting.
                    self.send(Request::Disconnect(id));
                }
            }
        }
    }

    fn run_sql(&mut self, tab: TabId, script: bool) -> Task<Message> {
        let Some(t) = self.tab_mut(tab) else {
            return Task::none();
        };
        let conn = t.conn;
        let TabKind::Sql(s) = &mut t.kind else {
            return Task::none();
        };
        if s.query.running {
            return Task::none();
        }
        let Some(sql) = sql_to_run(&s.editor, script) else {
            return Task::none();
        };
        s.query.start();
        let req = Request::Execute {
            conn,
            tab,
            database: s.database.clone(),
            sql,
            max_rows: parse_limit(&s.max_rows, DEFAULT_MAX_ROWS),
        };
        self.dispatch(conn, req);
        Task::none()
    }

    // -----------------------------------------------------------------------
    // Worker responses
    // -----------------------------------------------------------------------

    fn handle_response(&mut self, resp: Response) {
        match resp {
            Response::Connected(id, Ok(info)) => {
                let name = self.conn_name(id);
                self.log(format!("Connected to {name} ({})", info.label()));
                if let Some(cfg) = self.config.get(id)
                    && cfg.driver != info.flavor
                {
                    let msg = format!(
                        "Note: {name} is configured as {} but the server is {}",
                        cfg.driver.label(),
                        info.flavor.label()
                    );
                    self.log(msg);
                }
                let state = self.conns.entry(id).or_default();
                state.status = ConnStatus::Connected(info);
                state.databases = Load::Loading;
                let pending = std::mem::take(&mut state.pending);
                self.send(Request::ListDatabases(id));
                for req in pending {
                    self.send(req);
                }
            }
            Response::Connected(id, Err(e)) => {
                let name = self.conn_name(id);
                self.log(format!("Connecting to {name} failed: {e}"));
                let state = self.conns.entry(id).or_default();
                state.status = ConnStatus::Failed(e.clone());
                state.pending.clear();
                self.fail_running_tabs(id, &e);
            }
            Response::Disconnected(id) => {
                let name = self.conn_name(id);
                self.log(format!("Disconnected from {name}"));
                self.conns.insert(id, ConnState::default());
                self.expanded.retain(|n| match n {
                    Node::Conn(c) | Node::Db(c, _) | Node::Table(c, ..) => *c != id,
                });
            }
            Response::TestResult(result) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.test = match result {
                        Ok(info) => TestState::Ok(info.label()),
                        Err(e) => TestState::Failed(e),
                    };
                }
            }
            Response::Databases(id, result) => {
                if let Err(e) = &result {
                    self.log(format!("Loading databases failed: {e}"));
                }
                let state = self.conns.entry(id).or_default();
                state.databases = match result {
                    Ok(v) => Load::Ready(v),
                    Err(e) => Load::Failed(e),
                };
            }
            Response::Tables(id, db, result) => {
                if let Err(e) = &result {
                    self.log(format!("Loading tables of {db} failed: {e}"));
                }
                let state = self.conns.entry(id).or_default();
                state.tables.insert(
                    db,
                    match result {
                        Ok(v) => Load::Ready(v),
                        Err(e) => Load::Failed(e),
                    },
                );
            }
            Response::Structure(tab, result) => {
                if let Some(Tab {
                    kind: TabKind::Structure(s),
                    ..
                }) = self.tab_mut(tab)
                {
                    s.structure = match result {
                        Ok(v) => {
                            s.ddl = text_editor::Content::with_text(&v.ddl);
                            Load::Ready(v)
                        }
                        Err(e) => Load::Failed(e),
                    };
                }
            }
            Response::QueryDone { tab, sql, result } => {
                let mut log_line = None;
                if let Some(t) = self.tab_mut(tab) {
                    let title = t.title.clone();
                    let Some(query) = t.kind.query_mut() else {
                        return;
                    };
                    query.running = false;
                    query.last_sql = sql;
                    query.scroll = GridScroll::default();
                    let elapsed = query.started.map(|s| s.elapsed()).unwrap_or_default();
                    match result {
                        Ok(sets) => {
                            // Prefer showing the first set that has rows.
                            query.selected = sets
                                .iter()
                                .position(|s| s.has_rows())
                                .unwrap_or(sets.len().saturating_sub(1));
                            log_line = Some(format!(
                                "[{title}] {} statement(s) executed in {} ms",
                                sets.len(),
                                elapsed.as_millis()
                            ));
                            query.results = sets;
                            query.error = None;
                        }
                        Err(e) => {
                            log_line = Some(format!("[{title}] Error: {e}"));
                            query.error = Some(e);
                            query.results.clear();
                        }
                    }
                    self.tasks.push(reset_grid_scroll(tab));
                }
                if let Some(l) = log_line {
                    self.log(l);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Actions from the UI
    // -----------------------------------------------------------------------

    fn handle_action(&mut self, action: Action) {
        match action {
            Action::NewConnection(kind) => {
                self.dialog = Some(ConnectionDialog::new(ConnectionConfig::new(kind), true));
            }
            Action::EditConnection(id) => {
                if let Some(cfg) = self.config.get(id).cloned() {
                    self.dialog = Some(ConnectionDialog::new(cfg, false));
                }
            }
            Action::DeleteConnection(id) => {
                let name = self.conn_name(id);
                self.send(Request::Disconnect(id));
                self.config.remove(id);
                self.conns.remove(&id);
                self.tabs.retain(|t| t.conn != id);
                if self.active_tab.is_some_and(|a| self.tab(a).is_none()) {
                    self.active_tab = self.tabs.last().map(|t| t.id);
                }
                self.save_config();
                self.log(format!("Connection {name} deleted"));
            }
            Action::Connect(id) => {
                self.expanded.insert(Node::Conn(id));
                self.start_connect(id);
            }
            Action::Disconnect(id) => self.send(Request::Disconnect(id)),
            Action::RefreshDatabases(id) => {
                let state = self.conns.entry(id).or_default();
                state.databases = Load::Loading;
                state.tables.clear();
                self.dispatch(id, Request::ListDatabases(id));
            }
            Action::LoadTables(id, database) => {
                let state = self.conns.entry(id).or_default();
                state.tables.insert(database.clone(), Load::Loading);
                self.dispatch(id, Request::ListTables { conn: id, database });
            }
            Action::OpenSql {
                conn,
                database,
                sql,
            } => {
                let database =
                    database.or_else(|| self.config.get(conn).and_then(|c| c.database.clone()));
                let title = format!(
                    "SQL: {}{}",
                    self.conn_name(conn),
                    database
                        .as_ref()
                        .map(|d| format!(" / {d}"))
                        .unwrap_or_default()
                );
                let split = pane_grid::State::with_configuration(Configuration::Split {
                    axis: Axis::Horizontal,
                    ratio: 0.4,
                    a: Box::new(Configuration::Pane(SqlPane::Editor)),
                    b: Box::new(Configuration::Pane(SqlPane::Results)),
                });
                self.open_tab(
                    conn,
                    title,
                    TabKind::Sql(SqlTab {
                        editor: text_editor::Content::with_text(&sql),
                        database,
                        max_rows: DEFAULT_MAX_ROWS.to_string(),
                        split,
                        query: QueryState::default(),
                    }),
                );
                // Make sure the connection (and so the database list) is there.
                self.start_connect(conn);
            }
            Action::OpenData {
                conn,
                database,
                table,
            } => {
                let existing = self.tabs.iter().find(|t| {
                    t.conn == conn
                        && matches!(&t.kind, TabKind::Data(d) if d.database == database && d.table == table)
                });
                if let Some(t) = existing {
                    self.active_tab = Some(t.id);
                    return;
                }
                let id = self.open_tab(
                    conn,
                    format!("{database}.{table}"),
                    TabKind::Data(DataTab {
                        database,
                        table,
                        filter: String::new(),
                        order_by: String::new(),
                        limit: DEFAULT_DATA_LIMIT.to_string(),
                        query: QueryState::default(),
                    }),
                );
                self.handle_action(Action::ReloadData(id));
            }
            Action::OpenStructure {
                conn,
                database,
                table,
            } => {
                let existing = self.tabs.iter().find(|t| {
                    t.conn == conn
                        && matches!(&t.kind, TabKind::Structure(s) if s.database == database && s.table == table)
                });
                if let Some(t) = existing {
                    self.active_tab = Some(t.id);
                    return;
                }
                let id = self.open_tab(
                    conn,
                    format!("⚙ {database}.{table}"),
                    TabKind::Structure(StructureTab {
                        database: database.clone(),
                        table: table.clone(),
                        structure: Load::Loading,
                        view: StructureView::Columns,
                        ddl: text_editor::Content::new(),
                    }),
                );
                self.dispatch(
                    conn,
                    Request::LoadStructure {
                        conn,
                        tab: id,
                        database,
                        table,
                    },
                );
            }
            Action::ReloadData(tab) => {
                let Some(t) = self.tab_mut(tab) else { return };
                let conn = t.conn;
                let TabKind::Data(d) = &mut t.kind else {
                    return;
                };
                if d.query.running {
                    return;
                }
                d.query.start();
                let req = Request::SelectTable {
                    conn,
                    tab,
                    database: d.database.clone(),
                    table: d.table.clone(),
                    filter: d.filter.clone(),
                    order_by: d.order_by.clone(),
                    limit: parse_limit(&d.limit, DEFAULT_DATA_LIMIT),
                };
                self.dispatch(conn, req);
            }
            Action::ActivateTab(id) => self.active_tab = Some(id),
            Action::CloseTab(id) => {
                if let Some(pos) = self.tabs.iter().position(|t| t.id == id) {
                    self.tabs.remove(pos);
                    if self.active_tab == Some(id) {
                        self.active_tab = self
                            .tabs
                            .get(pos.min(self.tabs.len().saturating_sub(1)))
                            .map(|t| t.id);
                    }
                }
            }
        }
    }

    /// Text for the context menu of a result cell: (value, row as TSV).
    pub fn cell_texts(&self, tab: TabId, row: usize, col: usize) -> Option<(String, String)> {
        let rs = self.tab(tab)?.kind.query()?.selected_result()?;
        let cells = rs.rows.get(row)?;
        Some((cells.get(col)?.to_clipboard(), row_to_tsv(cells)))
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

/// Scrolls a result grid (body and header) back to the top-left.
fn reset_grid_scroll(tab: TabId) -> Task<Message> {
    Task::batch([
        operation::snap_to(grid_body_id(tab), RelativeOffset::START),
        operation::snap_to(grid_header_id(tab), RelativeOffset::START),
    ])
}

/// Global keyboard shortcuts, for keys no focused widget used.
fn shortcut(event: Event, status: event::Status, _window: window::Id) -> Option<Message> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    match key {
        keyboard::Key::Named(key::Named::Escape) => Some(Message::Escape),
        keyboard::Key::Named(key::Named::Enter)
            if modifiers.command() && status == event::Status::Ignored =>
        {
            Some(Message::RunActive {
                script: modifiers.shift(),
            })
        }
        _ => None,
    }
}

/// Decides which SQL to run (like DBeaver):
/// selection > statement under the cursor > everything (for a script).
fn sql_to_run(editor: &text_editor::Content, script: bool) -> Option<String> {
    let text = editor.text();
    let picked = if script {
        text
    } else if let Some(selection) = editor.selection().filter(|s| !s.trim().is_empty()) {
        selection
    } else {
        let range = sql::statement_at(&text, cursor_offset(editor))?;
        text[range].to_string()
    };
    // Run nothing if there are only comments or whitespace.
    if sql::split_statements(&picked).is_empty() {
        return None;
    }
    Some(picked.trim().to_string())
}

/// Byte offset of the editor cursor in `editor.text()`.
fn cursor_offset(editor: &text_editor::Content) -> usize {
    use iced::advanced::text::editor::LineEnding;

    let position = editor.cursor().position;
    let mut offset = 0;
    for (i, line) in editor.lines().enumerate() {
        if i == position.line {
            return offset + position.column.min(line.text.len());
        }
        let ending = if line.ending == LineEnding::None {
            LineEnding::default()
        } else {
            line.ending
        };
        offset += line.text.len() + ending.as_str().len();
    }
    offset
}
