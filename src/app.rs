//! Main application: state, messages and update logic. The view is in [`crate::ui`].

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::{Duration, Instant};

use iced::keyboard::{self, key};
use iced::widget::operation::{self, AbsoluteOffset, RelativeOffset};
use iced::widget::pane_grid::{self, Axis, Configuration};
use iced::widget::{Id, scrollable, text_editor};
use iced::{Element, Event, Point, Subscription, Task, Theme, event, window};

use crate::config::{AppConfig, ConnId, ConnectionConfig, ConnectionMode, DriverKind};
use crate::db::{
    Cell, ColumnMeta, ForeignKey, ResultSet, RowKey, ServerInfo, TableInfo, TableProps,
    TableStructure,
};
use crate::export::{self, Block};
use crate::fk::{ColumnLink, link_columns};
use crate::sql;
use crate::ui;
use crate::ui::anim::Motion;
use crate::ui::connection_dialog::{
    ConnectionDialog, DialogAction, DialogMessage, TestState, name_input_id,
};
use crate::ui::export_dialog::{ExportAction, ExportDialog, ExportMessage};
use crate::ui::fk_peek::{FkPeek, PeekState};
use crate::ui::results::{result_to_tsv, row_to_tsv};
use crate::ui::row_editor::{FieldSpec, Mode, RowEditor, RowEditorAction, RowEditorMessage};
use crate::ui::widgets::Pointer;
use crate::worker::{Request, Response, TabId, Worker};

pub const DEFAULT_MAX_ROWS: usize = 500;
pub const DEFAULT_DATA_LIMIT: usize = 200;
const MAX_ROW_LIMIT: usize = 1_000_000;
const MAX_LOG: usize = 500;
const MAX_TOASTS: usize = 5;
/// How long a toast slides out before it is removed.
pub const TOAST_EXIT_MS: u64 = 250;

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
    /// When `status` last changed (drives the "ping" on the status dot).
    pub since: Option<Instant>,
    /// When the database list arrived, and each table list (fade-in).
    pub databases_loaded: Option<Instant>,
    pub tables_loaded: HashMap<String, Instant>,
    /// Foreign keys per database, loaded when a result needs them.
    pub fks: HashMap<String, Load<Vec<ForeignKey>>>,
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

    /// Connecting, or loading databases or tables.
    pub fn is_busy(&self) -> bool {
        matches!(self.status, ConnStatus::Connecting)
            || matches!(self.databases, Load::Loading)
            || self.tables.values().any(|t| matches!(t, Load::Loading))
    }

    fn set_status(&mut self, status: ConnStatus, at: Instant) {
        self.status = status;
        self.since = Some(at);
    }
}

/// Scroll position of a result grid, so only the visible rows get drawn.
#[derive(Clone, Copy, Debug, Default)]
pub struct GridScroll {
    pub x: f32,
    pub y: f32,
    pub height: f32,
    pub width: f32,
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
    /// When the last run finished (flash, count-up, fade-in, shake).
    pub finished: Option<Instant>,
    /// Client-side sort of the selected result (SQL tabs).
    pub sort: Option<Sort>,
    /// Rows of the selected result in the order the server sent them, kept
    /// while it is sorted so the sort can be undone.
    natural: Option<Vec<Vec<Cell>>>,
    /// Selected block of cells in the shown result.
    pub selection: Option<GridSelection>,
    /// Changes whenever the shown rows change (new run, result, sort), so
    /// anything holding row/column positions can tell it is out of date.
    pub generation: u64,
}

/// A block of selected cells: from where it started to where it ends now,
/// as (row, column) of the shown (possibly sorted) result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridSelection {
    pub anchor: (usize, usize),
    pub focus: (usize, usize),
    /// The mouse button is still down: entering a cell moves the focus.
    pub dragging: bool,
}

impl GridSelection {
    pub fn block(&self) -> Block {
        Block::spanning(self.anchor, self.focus)
    }
}

/// Sort on one result column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

/// Next step when a column header is clicked: ascending → descending → off.
fn next_sort(current: Option<Sort>, column: usize) -> Option<Sort> {
    match current {
        Some(s) if s.column == column && !s.descending => Some(Sort {
            column,
            descending: true,
        }),
        Some(s) if s.column == column => None,
        _ => Some(Sort {
            column,
            descending: false,
        }),
    }
}

impl QueryState {
    fn start(&mut self) {
        self.running = true;
        self.started = Some(Instant::now());
        self.error = None;
        self.changed();
    }

    /// The shown rows changed: positions held elsewhere are no longer valid.
    fn changed(&mut self) {
        self.selection = None;
        self.generation += 1;
    }

    /// Shows result set `i` of a script, in server order.
    fn show_result(&mut self, i: usize) {
        self.clear_sort();
        self.selected = i;
        self.changed();
    }

    /// Replaces the results with those of a finished run.
    fn set_results(&mut self, sets: Vec<ResultSet>) {
        self.results = sets;
        self.changed();
    }

    /// Index of the result that is shown.
    fn selected_index(&self) -> usize {
        self.selected.min(self.results.len().saturating_sub(1))
    }

    /// Sorts the shown result on the client, or restores the server order.
    fn sort_by(&mut self, sort: Option<Sort>) {
        let i = self.selected_index();
        let Some(rs) = self.results.get_mut(i) else {
            return;
        };
        let natural = self.natural.get_or_insert_with(|| rs.rows.clone());
        rs.rows = natural.clone();
        if let Some(s) = sort {
            rs.rows.sort_by(|a, b| {
                let ord = match (a.get(s.column), b.get(s.column)) {
                    (Some(x), Some(y)) => x.sort_cmp(y),
                    _ => std::cmp::Ordering::Equal,
                };
                if s.descending { ord.reverse() } else { ord }
            });
        } else {
            self.natural = None;
        }
        self.sort = sort;
        self.changed();
    }

    /// Forgets the client-side sort, putting the shown result back in server order.
    fn clear_sort(&mut self) {
        if self.sort.is_some() {
            self.sort_by(None);
        }
        self.sort = None;
        self.natural = None;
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
    /// Column (by name) and direction picked by clicking a header; `None` when
    /// ORDER BY was typed by hand or is empty.
    pub sort: Option<(String, bool)>,
    pub limit: String,
    pub query: QueryState,
    /// Columns and keys, to know whether and how rows can be edited.
    pub structure: Load<TableStructure>,
}

impl DataTab {
    /// Indexes (in the shown result) of the primary key columns, or why rows
    /// of this table can't be edited.
    pub fn key_columns(&self) -> Result<Vec<usize>, String> {
        let structure = match &self.structure {
            Load::Ready(s) => s,
            Load::Failed(e) => {
                return Err(format!("Read-only: loading the structure failed ({e})"));
            }
            Load::Idle | Load::Loading => return Err("Loading structure…".into()),
        };
        let Some(primary) = structure.indexes.iter().find(|i| i.name == "PRIMARY") else {
            return Err("Read-only: this table has no primary key".into());
        };
        let rs = self
            .query
            .selected_result()
            .ok_or_else(|| "Load the data first".to_string())?;
        primary
            .columns
            .iter()
            .map(|name| {
                let i = rs
                    .columns
                    .iter()
                    .position(|c| &c.name == name)
                    .ok_or_else(|| {
                        format!("Read-only: key column `{name}` is not in the result")
                    })?;
                if rs
                    .rows
                    .iter()
                    .any(|r| matches!(r.get(i), Some(Cell::Binary { .. })))
                {
                    return Err(format!("Read-only: key column `{name}` is binary"));
                }
                Ok(i)
            })
            .collect()
    }

    pub fn editable(&self) -> bool {
        self.key_columns().is_ok()
    }

    /// The primary key of a shown row.
    pub fn row_key(&self, row: usize) -> Option<RowKey> {
        let keys = self.key_columns().ok()?;
        let rs = self.query.selected_result()?;
        let cells = rs.rows.get(row)?;
        keys.into_iter()
            .map(|i| match cells.get(i)? {
                Cell::Text(v) => Some((rs.columns[i].name.clone(), v.clone())),
                Cell::Null | Cell::Binary { .. } => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(RowKey)
    }

    /// The row editor's view of the table's columns.
    fn field_specs(&self) -> Option<Vec<FieldSpec>> {
        match &self.structure {
            Load::Ready(s) => Some(s.columns.iter().map(FieldSpec::from_column).collect()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureView {
    Columns,
    Indexes,
    Ddl,
    Info,
}

/// The exact row count of a Structure tab's table.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum CountState {
    #[default]
    Idle,
    Counting,
    /// `at` is the local time of the count, `HH:MM`.
    Done {
        rows: u64,
        at: String,
    },
    Failed(String),
}

pub struct StructureTab {
    pub database: String,
    pub table: String,
    pub structure: Load<TableStructure>,
    pub props: Load<TableProps>,
    pub count: CountState,
    pub view: StructureView,
    /// Read-only editor that shows the DDL (selectable, with highlighting).
    pub ddl: text_editor::Content,
    /// When the structure arrived (fade-in).
    pub loaded: Option<Instant>,
}

impl StructureTab {
    /// Something is still on its way: the structure, the properties or the
    /// exact count (so the tab shows a spinner and animations keep running).
    pub fn is_loading(&self) -> bool {
        matches!(self.structure, Load::Idle | Load::Loading)
            || matches!(self.props, Load::Loading)
            || self.count == CountState::Counting
    }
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

    /// Waiting for the worker: a query, or the structure.
    pub fn is_busy(&self) -> bool {
        match self {
            TabKind::Structure(s) => s.is_loading(),
            _ => self.query().is_some_and(|q| q.running),
        }
    }
}

pub struct Tab {
    pub id: TabId,
    pub conn: ConnId,
    pub title: String,
    pub kind: TabKind,
    pub opened: Instant,
    /// Finished work the user has not looked at yet (tab is in the background).
    pub unseen: bool,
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
    EditRow(TabId, usize),
    DuplicateRow(TabId, usize),
    AddRow(TabId),
    DeleteRow(TabId, usize),
    ActivateTab(TabId),
    CloseTab(TabId),
}

/// The item one level up in the navigator tree.
fn parent_of(node: &Node) -> Option<Node> {
    match node {
        Node::Conn(_) => None,
        Node::Db(c, _) => Some(Node::Conn(*c)),
        Node::Table(c, d, _) => Some(Node::Db(*c, d.clone())),
    }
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

pub struct PasswordPrompt {
    pub conn: ConnId,
    pub name: String,
    /// Why the password is asked.
    pub reason: String,
    pub input: String,
    pub opened: Instant,
}

pub struct OpenMenu {
    pub menu: Menu,
    pub at: Point,
    pub opened: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

/// A short notification in the bottom-right corner.
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub title: String,
    pub body: String,
    pub born: Instant,
    pub ttl: Duration,
    /// Set when the toast starts sliding out.
    pub closing: Option<Instant>,
}

/// Buttons that briefly show "Copied".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyTarget {
    Result(TabId),
    Ddl(TabId),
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

/// The pane the keyboard works in: Tab and Shift+Tab move between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivePane {
    Navigator,
    /// The SQL editor of the active (SQL) tab.
    Editor,
    /// The result grid of the active tab.
    Grid,
}

#[derive(Debug, Clone)]
pub enum Message {
    Worker(Response),
    /// Tab, an arrow key or Enter that no widget used.
    NavKey {
        key: key::Named,
        shift: bool,
    },
    /// A click somewhere in a pane.
    PaneClicked(ActivePane),
    /// Redraws while something moves; carries the frame time.
    Frame(Instant),
    DismissToast(u64),
    ToggleAnimations,
    CloseRequested,
    Escape,
    Do(Action),
    /// Opens a context menu at the mouse cursor.
    ShowMenu(Menu),
    /// Opens a menu at a fixed position (menu bar).
    ShowMenuAt(Menu, Point),
    CloseMenu,
    SetTheme(ThemeChoice),
    /// Copies text; the second field says what, for the notification.
    Copy(String, String),
    CopyDdl(TabId),
    /// Count the rows of a Structure tab's table exactly.
    CountRows(TabId),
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
    /// Click on a result column header: sort ascending, descending, then off.
    SortColumn(TabId, usize),
    StructureView(TabId, StructureView),
    SplitResized(TabId, pane_grid::ResizeEvent),
    GridScrolled(TabId, scrollable::Viewport),
    /// The header row of a grid was scrolled (horizontal offset).
    GridHeaderScrolled(TabId, f32),
    Dialog(DialogMessage),
    RowEditor(RowEditorMessage),
    PromptInput(String),
    PromptSubmit,
    PromptCancel,
    /// The user confirmed deleting the row in `App::confirm_delete`.
    ConfirmDelete,
    CancelDelete,
    /// Mouse down on a result cell: starts (or with Shift extends) a selection.
    CellPress {
        tab: TabId,
        row: usize,
        col: usize,
    },
    /// The mouse entered a result cell (extends a selection while dragging).
    CellEnter {
        tab: TabId,
        row: usize,
        col: usize,
    },
    /// The left mouse button went up anywhere.
    MouseReleased,
    /// Click on a row number: selects the whole row.
    RowPress {
        tab: TabId,
        row: usize,
    },
    ModifiersChanged(keyboard::Modifiers),
    /// Cmd/Ctrl+A outside text fields: select the whole result.
    SelectAll,
    /// Cmd/Ctrl+C outside text fields: copy the selection as TSV.
    CopySelection,
    /// Shows the row a foreign key cell refers to.
    PeekCell {
        tab: TabId,
        row: usize,
        col: usize,
    },
    /// Follows the foreign key in column `n` of the row shown in the peek.
    PeekFollow(usize),
    PeekBack,
    PeekClose,
    /// Opens the peeked row's table, filtered on that row.
    PeekOpenTable,
    /// Opens the export dialog for a tab's shown result.
    OpenExport(TabId),
    Export(ExportMessage),
    /// The export file was written (`None`: the save dialog was cancelled).
    ExportSaved(Result<Option<std::path::PathBuf>, String>),
    /// Run the SQL in `App::confirm_run` (cautious connection).
    ConfirmRun,
    CancelRun,
}

/// SQL that changes data on a cautious connection, waiting for "Run anyway".
pub struct PendingRun {
    pub tab: TabId,
    pub conn: ConnId,
    pub database: Option<String>,
    pub sql: String,
    pub max_rows: usize,
    /// The statements that write, for the confirmation.
    pub writes: Vec<String>,
    pub asked: Instant,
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
    pub row_editor: Option<RowEditor>,
    pub row_editor_opened: Option<Instant>,
    pub export_dialog: Option<ExportDialog>,
    pub fk_peek: Option<FkPeek>,
    pub peek_opened: Option<Instant>,
    pub export_opened: Option<Instant>,
    /// A delete waiting for confirmation: tab, row key, and when it was asked.
    pub confirm_delete: Option<(TabId, RowKey, Instant)>,
    /// A delete that is running.
    pub deleting: bool,
    /// Asks for a connection's password when the keychain can't provide it.
    pub password_prompt: Option<PasswordPrompt>,
    pub confirm_run: Option<PendingRun>,
    /// Shift/Cmd state, for Shift+click in the result grid.
    modifiers: keyboard::Modifiers,
    /// Whether the Dock icon has been set (macOS; done once the app runs).
    icon_set: bool,
    pub log: Vec<String>,
    pub panes: pane_grid::State<MainPane>,
    pub expanded: HashSet<Node>,
    pub selected: Option<Node>,
    pub menu: Option<OpenMenu>,
    pub theme: ThemeChoice,
    pub pointer: Pointer,
    /// The time for animations, and whether they are on.
    pub motion: Motion,
    /// Keep drawing frames until this moment (one-shot animations).
    animate_until: Instant,
    pub toasts: Vec<Toast>,
    next_toast_id: u64,
    /// When each tree node was last opened or closed (arrow rotation).
    pub toggled: HashMap<Node, Instant>,
    pub selected_at: Option<Instant>,
    pub dialog_opened: Option<Instant>,
    pub copied: Option<(CopyTarget, Instant)>,
    /// When the newest log line arrived (highlight).
    pub log_at: Option<Instant>,
    /// Where the keyboard works; see [`App::active_pane`].
    pane: ActivePane,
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
            row_editor: None,
            row_editor_opened: None,
            export_dialog: None,
            fk_peek: None,
            peek_opened: None,
            export_opened: None,
            confirm_delete: None,
            deleting: false,
            icon_set: false,
            password_prompt: None,
            confirm_run: None,
            modifiers: keyboard::Modifiers::default(),
            log: Vec::new(),
            panes,
            expanded: HashSet::new(),
            selected: None,
            menu: None,
            theme: ThemeChoice::System,
            pointer: Pointer::default(),
            motion: Motion::new(true),
            animate_until: Instant::now(),
            toasts: Vec::new(),
            next_toast_id: 1,
            toggled: HashMap::new(),
            selected_at: None,
            dialog_opened: None,
            copied: None,
            log_at: None,
            pane: ActivePane::Navigator,
        };
        if let Some(path) = AppConfig::path() {
            app.log(format!("Config: {}", path.display()));
        }
        app.migrate_passwords();
        app
    }

    /// Plain-text passwords from an older config: use them this session and
    /// move them to the keychain. They leave the config file only once stored.
    fn migrate_passwords(&mut self) {
        let mut legacy = Vec::new();
        for cfg in &mut self.config.connections {
            if let Some(p) = &cfg.legacy_password {
                cfg.password = p.clone();
                if cfg.save_password {
                    legacy.push((cfg.id, p.clone()));
                }
            }
        }
        if !legacy.is_empty() {
            self.send(Request::MigratePasswords(legacy));
        }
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
        let waiting = self.is_busy() || !self.toasts.is_empty();
        if self.motion.enabled && (waiting || self.motion.now < self.animate_until) {
            // Draw every frame while something moves.
            subs.push(window::frames().map(Message::Frame));
        } else if waiting {
            // Still update elapsed times and expire toasts, just less often.
            subs.push(iced::time::every(Duration::from_millis(200)).map(Message::Frame));
        }
        Subscription::batch(subs)
    }

    /// Something is waiting for the worker (spinners need frames).
    fn is_busy(&self) -> bool {
        self.tabs.iter().any(|t| t.kind.is_busy())
            || self.conns.values().any(ConnState::is_busy)
            || self
                .dialog
                .as_ref()
                .is_some_and(|d| matches!(d.test, TestState::Running))
    }

    /// Keeps frames coming for a one-shot animation of `ms` milliseconds.
    fn animate(&mut self, ms: u64) {
        let until = self.motion.now + Duration::from_millis(ms);
        self.animate_until = self.animate_until.max(until);
    }

    fn toast(&mut self, kind: ToastKind, title: impl Into<String>, body: impl Into<String>) {
        let mut body: String = body.into();
        if body.chars().count() > 220 {
            body = body.chars().take(220).collect::<String>() + "…";
        }
        let ttl = match kind {
            ToastKind::Error => Duration::from_secs(8),
            _ => Duration::from_millis(3500),
        };
        self.toasts.push(Toast {
            id: self.next_toast_id,
            kind,
            title: title.into(),
            body,
            born: self.motion.now,
            ttl,
            closing: None,
        });
        self.next_toast_id += 1;
        // Too many: let the oldest one leave.
        let open: Vec<usize> = (0..self.toasts.len())
            .filter(|&i| self.toasts[i].closing.is_none())
            .collect();
        if open.len() > MAX_TOASTS {
            self.toasts[open[0]].closing = Some(self.motion.now);
        }
    }

    /// Starts the exit of expired toasts and drops the ones that are gone.
    fn expire_toasts(&mut self) {
        let now = self.motion.now;
        for t in &mut self.toasts {
            if t.closing.is_none() && now.saturating_duration_since(t.born) >= t.ttl {
                t.closing = Some(now);
            }
        }
        let exit = Duration::from_millis(TOAST_EXIT_MS);
        let animated = self.motion.enabled;
        self.toasts.retain(|t| match t.closing {
            Some(c) => animated && now.saturating_duration_since(c) < exit,
            None => true,
        });
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.log_at = Some(self.motion.now);
        self.animate(1500);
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

    pub fn mode(&self, id: ConnId) -> ConnectionMode {
        self.config.get(id).map(|c| c.mode).unwrap_or_default()
    }

    /// Whether rows of a data tab can be edited, or why not.
    pub fn rows_editable(&self, tab: TabId) -> Result<(), String> {
        let t = self.tab(tab).ok_or_else(String::new)?;
        let TabKind::Data(d) = &t.kind else {
            return Err(String::new());
        };
        if self.mode(t.conn) == ConnectionMode::ReadOnly {
            return Err("Read-only: the connection is read only".into());
        }
        d.key_columns().map(|_| ())
    }

    fn open_export(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else { return };
        let Some(rs) = t.kind.query().and_then(QueryState::selected_result) else {
            return;
        };
        if !rs.has_rows() {
            return;
        }
        let (table, stem) = match &t.kind {
            TabKind::Data(d) => (
                format!(
                    "{}.{}",
                    crate::db::mysql::quote_ident(&d.database),
                    crate::db::mysql::quote_ident(&d.table)
                ),
                d.table.clone(),
            ),
            _ => ("`result`".to_string(), "result".to_string()),
        };
        let generation = t.kind.query().map_or(0, |q| q.generation);
        let mut dialog =
            ExportDialog::new(tab, self.selection_block(tab), Block::all(rs), table, stem);
        dialog.generation = generation;
        self.export_dialog = Some(dialog);
        self.export_opened = Some(self.motion.now);
        self.animate(300);
    }

    /// The result the export dialog works on, while it is still shown.
    pub fn export_source(&self) -> Option<(&ExportDialog, &ResultSet)> {
        let dialog = self.export_dialog.as_ref()?;
        let q = self.tab(dialog.tab)?.kind.query()?;
        if q.generation != dialog.generation {
            return None;
        }
        Some((dialog, q.selected_result()?))
    }

    /// A dialog or confirmation is open: shortcuts for the main window wait.
    fn modal_open(&self) -> bool {
        self.dialog.is_some()
            || self.row_editor.is_some()
            || self.export_dialog.is_some()
            || self.password_prompt.is_some()
            || self.confirm_run.is_some()
            || self.confirm_delete.is_some()
    }

    /// The selected cells of a tab's shown result, if any.
    pub fn selection_block(&self, tab: TabId) -> Option<Block> {
        let q = self.tab(tab)?.kind.query()?;
        let block = q.selection?.block().clamp(q.selected_result()?);
        (!block.is_empty()).then_some(block)
    }

    /// The panes Tab moves through, in order: the navigator, the SQL editor
    /// (SQL tab) and the result grid (when the active tab shows rows).
    pub fn pane_order(&self) -> Vec<ActivePane> {
        let mut order = vec![ActivePane::Navigator];
        let Some(tab) = self.active_tab.and_then(|id| self.tab(id)) else {
            return order;
        };
        if matches!(tab.kind, TabKind::Sql(_)) {
            order.push(ActivePane::Editor);
        }
        if tab
            .kind
            .query()
            .and_then(QueryState::selected_result)
            .is_some_and(|rs| rs.has_rows() && !rs.rows.is_empty())
        {
            order.push(ActivePane::Grid);
        }
        order
    }

    /// Where the keyboard works: the navigator when the pane last chosen is
    /// not there (anymore) in the active tab.
    pub fn active_pane(&self) -> ActivePane {
        if self.pane_order().contains(&self.pane) {
            self.pane
        } else {
            ActivePane::Navigator
        }
    }

    /// Tab / Shift+Tab: the next or previous pane. Takes the text focus away
    /// from any field, and gives it to the editor when that is the new pane.
    fn move_pane(&mut self, back: bool) -> Task<Message> {
        let order = self.pane_order();
        let at = order
            .iter()
            .position(|p| *p == self.active_pane())
            .unwrap_or(0);
        let next = if back {
            (at + order.len() - 1) % order.len()
        } else {
            (at + 1) % order.len()
        };
        self.pane = order[next];
        let unfocus = iced::advanced::widget::operate(
            iced::advanced::widget::operation::focusable::unfocus(),
        );
        match (self.pane, self.active_tab) {
            (ActivePane::Editor, Some(tab)) => {
                unfocus.chain(operation::focus(ui::tabs::editor_id(tab)))
            }
            _ => unfocus,
        }
    }

    fn nav_key(&mut self, key: key::Named, shift: bool) -> Task<Message> {
        match key {
            key::Named::Tab => self.move_pane(shift),
            _ if self.active_pane() == ActivePane::Grid => self.grid_key(key, shift),
            _ if self.active_pane() == ActivePane::Navigator => self.navigator_key(key),
            _ => Task::none(),
        }
    }

    /// The navigator's items in the order it shows them: connections, the
    /// databases of an expanded connection, the tables of an expanded
    /// database. Lines that only say something (loading, errors) are not items.
    pub fn navigator_nodes(&self) -> Vec<Node> {
        let mut nodes = Vec::new();
        for cfg in &self.config.connections {
            let conn = Node::Conn(cfg.id);
            let open = self.expanded.contains(&conn);
            nodes.push(conn);
            let Some(state) = self.conns.get(&cfg.id) else {
                continue;
            };
            if !open || !matches!(state.status, ConnStatus::Connected(_)) {
                continue;
            }
            let Load::Ready(dbs) = &state.databases else {
                continue;
            };
            for db in dbs {
                let node = Node::Db(cfg.id, db.clone());
                let open = self.expanded.contains(&node);
                nodes.push(node);
                if let (true, Some(Load::Ready(tables))) = (open, state.tables.get(db)) {
                    nodes.extend(
                        tables
                            .iter()
                            .map(|t| Node::Table(cfg.id, db.clone(), t.name.clone())),
                    );
                }
            }
        }
        nodes
    }

    /// An arrow or Enter in the navigator.
    fn navigator_key(&mut self, key: key::Named) -> Task<Message> {
        let nodes = self.navigator_nodes();
        if nodes.is_empty() {
            return Task::none();
        }
        let at = self
            .selected
            .as_ref()
            .and_then(|s| nodes.iter().position(|n| n == s));
        let Some(at) = at else {
            // Nothing (visible) selected: any key starts at the top.
            self.select(nodes[0].clone());
            return ui::navigator::reveal_selected();
        };
        let node = nodes[at].clone();
        let parent = parent_of(&node);
        let expandable = !matches!(node, Node::Table(..));
        let open = self.expanded.contains(&node);
        match key {
            key::Named::ArrowUp => self.select(nodes[at.saturating_sub(1)].clone()),
            key::Named::ArrowDown => self.select(nodes[(at + 1).min(nodes.len() - 1)].clone()),
            key::Named::ArrowRight if expandable && !open => self.toggle(node),
            key::Named::ArrowRight => {
                // Into the first child, if it is shown.
                if let Some(next) = nodes.get(at + 1)
                    && parent_of(next).as_ref() == Some(&node)
                {
                    self.select(next.clone());
                }
            }
            key::Named::ArrowLeft if expandable && open => self.toggle(node),
            key::Named::ArrowLeft => {
                if let Some(p) = parent {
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
        // Rows can come or go (expanding), so look where it is after the view.
        ui::navigator::reveal_selected()
    }

    /// An arrow in the grid: moves the selected cell (Shift: only the focus
    /// of the block) and scrolls it into view.
    fn grid_key(&mut self, key: key::Named, shift: bool) -> Task<Message> {
        use crate::ui::results::{NUMBER_WIDTH, ROW_HEIGHT, column_widths};
        let Some(tab) = self.active_tab else {
            return Task::none();
        };
        let Some(q) = self.active_query_mut() else {
            return Task::none();
        };
        let Some(rs) = q.selected_result() else {
            return Task::none();
        };
        let (rows, cols) = (rs.rows.len(), rs.columns.len());
        if rows == 0 || cols == 0 {
            return Task::none();
        }
        let widths = column_widths(rs);
        let Some(sel) = q.selection else {
            if matches!(
                key,
                key::Named::ArrowUp
                    | key::Named::ArrowDown
                    | key::Named::ArrowLeft
                    | key::Named::ArrowRight
            ) {
                q.selection = Some(GridSelection {
                    anchor: (0, 0),
                    focus: (0, 0),
                    dragging: false,
                });
            }
            return Task::none();
        };
        let (row, col) = sel.focus;
        let focus = match key {
            key::Named::ArrowUp => (row.saturating_sub(1), col),
            key::Named::ArrowDown => ((row + 1).min(rows - 1), col),
            key::Named::ArrowLeft => (row, col.saturating_sub(1)),
            key::Named::ArrowRight => (row, (col + 1).min(cols - 1)),
            _ => return Task::none(),
        };
        q.selection = Some(GridSelection {
            anchor: if shift { sel.anchor } else { focus },
            focus,
            dragging: false,
        });

        // Scroll the focus cell into view (not before the grid was measured).
        let scroll = q.scroll;
        let mut y = scroll.y;
        if scroll.height > 0.0 {
            let top = focus.0 as f32 * ROW_HEIGHT;
            if top < y {
                y = top;
            } else if top + ROW_HEIGHT > y + scroll.height {
                y = top + ROW_HEIGHT - scroll.height;
            }
        }
        let mut x = scroll.x;
        if scroll.width > 0.0 {
            let left = NUMBER_WIDTH + widths[..focus.1].iter().sum::<f32>();
            let right = left + widths[focus.1];
            // The row numbers stay in view at the left edge.
            if left - NUMBER_WIDTH < x {
                x = left - NUMBER_WIDTH;
            } else if right > x + scroll.width {
                x = right - scroll.width;
            }
        }
        if (x, y) == (scroll.x, scroll.y) {
            return Task::none();
        }
        q.scroll.x = x;
        q.scroll.y = y;
        Task::batch([
            operation::scroll_to(
                grid_body_id(tab),
                AbsoluteOffset {
                    x: Some(x),
                    y: Some(y),
                },
            ),
            operation::scroll_to(
                grid_header_id(tab),
                AbsoluteOffset {
                    x: Some(x),
                    y: None,
                },
            ),
        ])
    }

    fn active_query_mut(&mut self) -> Option<&mut QueryState> {
        let id = self.active_tab?;
        self.tab_mut(id)?.kind.query_mut()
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
        if cfg.password.is_empty() && !cfg.save_password {
            self.ask_password(id, "The password for this connection is not saved.".into());
            return;
        }
        state.set_status(ConnStatus::Connecting, self.motion.now);
        self.log(format!("Connecting to {}…", cfg.display_name()));
        let from_keychain = cfg.password.is_empty();
        self.send(Request::Connect { cfg, from_keychain });
    }

    fn ask_password(&mut self, conn: ConnId, reason: String) {
        self.password_prompt = Some(PasswordPrompt {
            conn,
            name: self.conn_name(conn),
            reason,
            input: String::new(),
            opened: self.motion.now,
        });
        self.menu = None;
        self.tasks.push(operation::focus(password_prompt_id()));
        self.animate(300);
    }

    fn open_tab(&mut self, conn: ConnId, title: String, kind: TabKind) -> TabId {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            conn,
            title,
            kind,
            opened: self.motion.now,
            unseen: false,
        });
        self.animate(300);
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
                TabKind::Structure(s) => {
                    if matches!(s.structure, Load::Loading) {
                        s.structure = Load::Failed(err.to_string());
                    }
                    if matches!(s.props, Load::Loading) {
                        s.props = Load::Failed(err.to_string());
                    }
                    if s.count == CountState::Counting {
                        s.count = CountState::Failed(err.to_string());
                    }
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
        if !self.icon_set {
            // Done here rather than at startup: macOS would reset an icon set
            // before the application finished launching.
            crate::platform::set_app_icon();
            self.icon_set = true;
        }
        self.motion.now = match message {
            Message::Frame(at) => at,
            _ => Instant::now(),
        };

        // Choosing a menu entry closes the menu.
        if matches!(
            message,
            Message::Do(_)
                | Message::Copy(..)
                | Message::CopyDdl(_)
                | Message::CopyResult(_)
                | Message::OpenExport(_)
                | Message::CopySelection
                | Message::PeekCell { .. }
                | Message::ToggleAnimations
                | Message::SetTheme(_)
                | Message::CloseRequested
        ) {
            self.menu = None;
        }

        let task = self.handle(message);
        // An export dialog whose rows changed (new result, sort, closed tab)
        // would export the wrong cells: close it.
        if self.export_dialog.is_some() && self.export_source().is_none() {
            self.export_dialog = None;
        }
        task
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        let task = match message {
            Message::Worker(resp) => {
                self.handle_response(resp);
                Task::none()
            }
            Message::Frame(_) => {
                self.expire_toasts();
                Task::none()
            }
            Message::DismissToast(id) => {
                if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
                    t.closing.get_or_insert(self.motion.now);
                }
                self.expire_toasts();
                Task::none()
            }
            Message::ToggleAnimations => {
                self.motion.enabled = !self.motion.enabled;
                let state = if self.motion.enabled { "on" } else { "off" };
                self.toast(ToastKind::Info, format!("Animations {state}"), "");
                Task::none()
            }
            Message::CloseRequested => self.quit(),
            Message::NavKey { key, shift } => self.nav_key(key, shift),
            Message::PaneClicked(pane) => {
                self.pane = pane;
                Task::none()
            }
            Message::Escape => {
                if self.menu.is_some() {
                    self.menu = None;
                } else if self.fk_peek.is_some() {
                    self.fk_peek = None;
                } else if self.dialog.is_some() {
                    self.dialog = None;
                } else if self.password_prompt.is_some() {
                    return self.update(Message::PromptCancel);
                } else if self.confirm_run.is_some() {
                    self.confirm_run = None;
                } else if self.export_dialog.is_some() {
                    self.export_dialog = None;
                } else if self.confirm_delete.is_some() && !self.deleting {
                    self.confirm_delete = None;
                } else if self
                    .row_editor
                    .as_ref()
                    .is_some_and(|e| !matches!(e.status, crate::ui::row_editor::Status::Saving))
                {
                    self.row_editor = None;
                } else if self.active_pane() == ActivePane::Grid
                    && let Some(q) = self.active_query_mut()
                {
                    q.selection = None;
                }
                Task::none()
            }
            Message::CellPress { tab, row, col } => {
                if self.modifiers.command() && self.cell_key(tab, row, col).is_some() {
                    return self.update(Message::PeekCell { tab, row, col });
                }
                self.fk_peek = None;
                let extend = self.modifiers.shift();
                if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
                    let anchor = match q.selection {
                        Some(sel) if extend => sel.anchor,
                        _ => (row, col),
                    };
                    q.selection = Some(GridSelection {
                        anchor,
                        focus: (row, col),
                        dragging: true,
                    });
                }
                Task::none()
            }
            Message::CellEnter { tab, row, col } => {
                if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut())
                    && let Some(sel) = &mut q.selection
                    && sel.dragging
                {
                    sel.focus = (row, col);
                }
                Task::none()
            }
            Message::MouseReleased => {
                for t in &mut self.tabs {
                    if let Some(sel) = t.kind.query_mut().and_then(|q| q.selection.as_mut()) {
                        sel.dragging = false;
                    }
                }
                Task::none()
            }
            Message::RowPress { tab, row } => {
                let extend = self.modifiers.shift();
                if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
                    let last_col = q
                        .selected_result()
                        .map_or(0, |rs| rs.columns.len().saturating_sub(1));
                    let first_row = match q.selection {
                        Some(sel) if extend => sel.anchor.0,
                        _ => row,
                    };
                    q.selection = Some(GridSelection {
                        anchor: (first_row, 0),
                        focus: (row, last_col),
                        dragging: false,
                    });
                }
                Task::none()
            }
            Message::ModifiersChanged(m) => {
                self.modifiers = m;
                Task::none()
            }
            Message::SelectAll if self.modal_open() => Task::none(),
            Message::CopySelection if self.modal_open() => Task::none(),
            Message::SelectAll => {
                if let Some(q) = self.active_query_mut()
                    && let Some(rs) = q.selected_result()
                    && !rs.rows.is_empty()
                    && !rs.columns.is_empty()
                {
                    let end = (rs.rows.len() - 1, rs.columns.len() - 1);
                    q.selection = Some(GridSelection {
                        anchor: (0, 0),
                        focus: end,
                        dragging: false,
                    });
                }
                Task::none()
            }
            Message::CopySelection => {
                let Some(tab) = self.active_tab else {
                    return Task::none();
                };
                let Some(block) = self.selection_block(tab) else {
                    return Task::none();
                };
                let Some(rs) = self
                    .tab(tab)
                    .and_then(|t| t.kind.query()?.selected_result())
                else {
                    return Task::none();
                };
                let text = export::export(
                    rs,
                    &block,
                    export::Format::Tsv,
                    &export::Options {
                        header: false,
                        table: String::new(),
                    },
                );
                let what = format!("{} as TSV", block.size_label());
                self.copy(text, &what)
            }
            Message::Do(action) => {
                self.handle_action(action);
                Task::none()
            }
            Message::ShowMenu(menu) => {
                self.fk_peek = None;
                if let Menu::Table(conn, db, table) = &menu {
                    self.selected = Some(Node::Table(*conn, db.clone(), table.clone()));
                }
                // Right-click outside the selection selects that cell instead.
                if let Menu::Cell { tab, row, col } = menu
                    && self
                        .selection_block(tab)
                        .is_none_or(|b| !b.contains(row, col))
                    && let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut())
                {
                    q.selection = Some(GridSelection {
                        anchor: (row, col),
                        focus: (row, col),
                        dragging: false,
                    });
                }
                let at = self.pointer.position();
                self.open_menu(menu, at);
                Task::none()
            }
            Message::ShowMenuAt(menu, at) => {
                self.open_menu(menu, at);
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
            Message::Copy(text, what) => self.copy(text, &what),
            Message::CountRows(tab) => {
                let Some(t) = self.tab_mut(tab) else {
                    return Task::none();
                };
                let conn = t.conn;
                let TabKind::Structure(s) = &mut t.kind else {
                    return Task::none();
                };
                if s.count == CountState::Counting {
                    return Task::none();
                }
                s.count = CountState::Counting;
                let request = Request::CountRows {
                    conn,
                    tab,
                    database: s.database.clone(),
                    table: s.table.clone(),
                };
                self.dispatch(conn, request);
                self.animate(600);
                Task::none()
            }
            Message::CopyDdl(tab) => {
                let ddl = match self.tab(tab).map(|t| &t.kind) {
                    Some(TabKind::Structure(StructureTab {
                        structure: Load::Ready(s),
                        ..
                    })) => s.ddl.clone(),
                    _ => return Task::none(),
                };
                self.copied = Some((CopyTarget::Ddl(tab), self.motion.now));
                self.animate(1500);
                self.copy(ddl, "DDL")
            }
            Message::CopyResult(tab) => {
                let Some(rs) = self
                    .tab(tab)
                    .and_then(|t| t.kind.query())
                    .and_then(QueryState::selected_result)
                else {
                    return Task::none();
                };
                let (text, rows) = (result_to_tsv(rs), rs.rows.len());
                self.copied = Some((CopyTarget::Result(tab), self.motion.now));
                self.animate(1500);
                self.copy(text, &format!("{rows} row(s) as TSV, with header"))
            }
            Message::PeekCell { tab, row, col } => {
                let Some((link, key)) = self.cell_key(tab, row, col) else {
                    return Task::none();
                };
                let Some(conn) = self.tab(tab).map(|t| t.conn) else {
                    return Task::none();
                };
                let fk = link.fk;
                let (peek, id) = FkPeek::open(
                    conn,
                    self.pointer.position(),
                    fk.ref_database.clone(),
                    fk.ref_table.clone(),
                    key.clone(),
                );
                self.fk_peek = Some(peek);
                self.peek_opened = Some(self.motion.now);
                self.animate(300);
                self.fetch_referenced(conn, id, fk.ref_database, fk.ref_table, key);
                Task::none()
            }
            Message::PeekFollow(col) => {
                let Some(peek) = &self.fk_peek else {
                    return Task::none();
                };
                let conn = peek.conn;
                let PeekState::Ready { columns, cells } = &peek.current().state else {
                    return Task::none();
                };
                let Some(link) = self.links_for(conn, columns).swap_remove_opt(col) else {
                    return Task::none();
                };
                let Some(key) = link.key(cells) else {
                    return Task::none();
                };
                let fk = link.fk;
                let id = self.fk_peek.as_mut().expect("checked above").follow(
                    fk.ref_database.clone(),
                    fk.ref_table.clone(),
                    key.clone(),
                );
                self.fetch_referenced(conn, id, fk.ref_database, fk.ref_table, key);
                Task::none()
            }
            Message::PeekBack => {
                if let Some(peek) = &mut self.fk_peek {
                    peek.back();
                }
                Task::none()
            }
            Message::PeekClose => {
                self.fk_peek = None;
                Task::none()
            }
            Message::PeekOpenTable => {
                if let Some(peek) = self.fk_peek.take() {
                    let e = peek.current();
                    let filter = key_filter(&e.key);
                    self.open_data(peek.conn, e.database.clone(), e.table.clone(), Some(filter));
                }
                Task::none()
            }
            Message::OpenExport(tab) => {
                self.open_export(tab);
                Task::none()
            }
            Message::Export(msg) => {
                let Some(dialog) = &mut self.export_dialog else {
                    return Task::none();
                };
                let Some(rs) = self
                    .tabs
                    .iter()
                    .find(|t| t.id == dialog.tab)
                    .and_then(|t| t.kind.query())
                    .filter(|q| q.generation == dialog.generation)
                    .and_then(QueryState::selected_result)
                else {
                    // The tab is gone or shows other rows now.
                    self.export_dialog = None;
                    return Task::none();
                };
                match dialog.update(msg, rs) {
                    ExportAction::None => Task::none(),
                    ExportAction::Cancel => {
                        self.export_dialog = None;
                        Task::none()
                    }
                    ExportAction::Copy(text, what) => {
                        self.export_dialog = None;
                        self.copy(text, &what)
                    }
                    ExportAction::Save {
                        text,
                        file_name,
                        format,
                    } => {
                        self.export_dialog = None;
                        Task::perform(save_export(text, file_name, format), Message::ExportSaved)
                    }
                }
            }
            Message::ExportSaved(result) => {
                match result {
                    Ok(None) => {}
                    Ok(Some(path)) => {
                        self.log(format!("Exported to {}", path.display()));
                        self.toast(ToastKind::Success, "Exported", path.display().to_string());
                    }
                    Err(e) => {
                        self.log(format!("Export failed: {e}"));
                        self.toast(ToastKind::Error, "Export failed", e);
                    }
                }
                Task::none()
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
                self.select(node);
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
                Some(tab) if !self.modal_open() => self.run_sql(tab, script),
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
                    d.sort = None;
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
                let now = self.motion.now;
                if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
                    q.show_result(i);
                    q.scroll = GridScroll::default();
                    q.finished = Some(now);
                }
                self.animate(1200);
                reset_grid_scroll(tab)
            }
            Message::RowEditor(msg) => {
                let Some(editor) = &mut self.row_editor else {
                    return Task::none();
                };
                match editor.update(msg) {
                    RowEditorAction::None => {}
                    RowEditorAction::Cancel => self.row_editor = None,
                    RowEditorAction::Save(edit) => {
                        let tab = editor.tab;
                        if let Some(conn) = self.tab(tab).map(|t| t.conn) {
                            self.dispatch(conn, Request::ApplyEdit { conn, tab, edit });
                        }
                    }
                }
                Task::none()
            }
            Message::PromptInput(v) => {
                if let Some(p) = &mut self.password_prompt {
                    p.input = v;
                }
                Task::none()
            }
            Message::PromptSubmit => {
                if let Some(p) = self.password_prompt.take() {
                    let id = p.conn;
                    let Some(mut cfg) = self.config.get(id).cloned() else {
                        return Task::none();
                    };
                    // Kept for this session only; never written to disk.
                    cfg.password = p.input;
                    self.config.upsert(cfg.clone());
                    let now = self.motion.now;
                    let state = self.conns.entry(id).or_default();
                    state.set_status(ConnStatus::Connecting, now);
                    self.log(format!("Connecting to {}…", cfg.display_name()));
                    self.send(Request::Connect {
                        cfg,
                        from_keychain: false,
                    });
                }
                Task::none()
            }
            Message::PromptCancel => {
                if let Some(p) = self.password_prompt.take() {
                    self.drop_pending(p.conn, "No password given");
                    let state = self.conns.entry(p.conn).or_default();
                    let now = self.motion.now;
                    state.set_status(ConnStatus::Disconnected, now);
                    self.fail_running_tabs(p.conn, "No password given");
                }
                Task::none()
            }
            Message::ConfirmDelete => {
                if let Some((tab, key, _)) = &self.confirm_delete
                    && !self.deleting
                    && let Some(t) = self.tab(*tab)
                    && let TabKind::Data(d) = &t.kind
                {
                    let conn = t.conn;
                    let edit = crate::db::RowEdit::Delete {
                        database: d.database.clone(),
                        table: d.table.clone(),
                        key: key.clone(),
                    };
                    let tab = *tab;
                    self.deleting = true;
                    self.dispatch(conn, Request::ApplyEdit { conn, tab, edit });
                }
                Task::none()
            }
            Message::CancelDelete => {
                if !self.deleting {
                    self.confirm_delete = None;
                }
                Task::none()
            }
            Message::ConfirmRun => {
                if let Some(p) = self.confirm_run.take() {
                    self.start_run(p.tab, p.conn, p.database, p.sql, p.max_rows);
                }
                Task::none()
            }
            Message::CancelRun => {
                self.confirm_run = None;
                Task::none()
            }
            Message::SortColumn(tab, column) => {
                let Some(t) = self.tab_mut(tab) else {
                    return Task::none();
                };
                match &mut t.kind {
                    TabKind::Data(d) => {
                        if d.query.running {
                            return Task::none();
                        }
                        let Some(name) = d
                            .query
                            .selected_result()
                            .and_then(|rs| rs.columns.get(column))
                            .map(|c| c.name.clone())
                        else {
                            return Task::none();
                        };
                        // Sort on the server, so it also holds beyond the row limit.
                        let current = d.sort.as_ref().map(|(n, desc)| Sort {
                            column: if *n == name { column } else { usize::MAX },
                            descending: *desc,
                        });
                        match next_sort(current, column) {
                            Some(s) => {
                                d.order_by = format!(
                                    "{} {}",
                                    crate::db::mysql::quote_ident(&name),
                                    if s.descending { "DESC" } else { "ASC" }
                                );
                                d.sort = Some((name, s.descending));
                            }
                            None => {
                                d.order_by.clear();
                                d.sort = None;
                            }
                        }
                        self.handle_action(Action::ReloadData(tab));
                    }
                    TabKind::Sql(s) => {
                        let q = &mut s.query;
                        if q.running {
                            return Task::none();
                        }
                        let sort = next_sort(q.sort, column);
                        q.sort_by(sort);
                        q.scroll = GridScroll::default();
                        return reset_grid_scroll(tab);
                    }
                    TabKind::Structure(_) => {}
                }
                Task::none()
            }
            Message::StructureView(tab, view) => {
                let now = self.motion.now;
                if let Some(Tab {
                    kind: TabKind::Structure(s),
                    ..
                }) = self.tab_mut(tab)
                {
                    s.view = view;
                    s.loaded = Some(now);
                }
                self.animate(300);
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
            Message::GridHeaderScrolled(tab, x) => {
                // Scrolled with the mouse over the header: the body follows.
                match self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
                    Some(q) if q.scroll.x != x => {
                        q.scroll.x = x;
                        operation::scroll_to(
                            grid_body_id(tab),
                            AbsoluteOffset {
                                x: Some(x),
                                y: None,
                            },
                        )
                    }
                    _ => Task::none(),
                }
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
                        width: viewport.bounds().width,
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

    fn open_menu(&mut self, menu: Menu, at: Point) {
        self.menu = Some(OpenMenu {
            menu,
            at,
            opened: self.motion.now,
        });
        self.animate(200);
    }

    fn select(&mut self, node: Node) {
        if self.selected.as_ref() != Some(&node) {
            self.selected = Some(node);
            self.selected_at = Some(self.motion.now);
            self.animate(200);
        }
    }

    fn copy(&mut self, text: String, what: &str) -> Task<Message> {
        let chars = text.chars().count();
        self.toast(
            ToastKind::Info,
            "Copied to clipboard",
            format!("{what} · {chars} characters"),
        );
        iced::clipboard::write(text)
    }

    fn toggle(&mut self, node: Node) {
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

    fn open_dialog(&mut self, cfg: ConnectionConfig, is_new: bool) {
        self.dialog = Some(ConnectionDialog::new(cfg, is_new));
        self.dialog_opened = Some(self.motion.now);
        // Also takes the focus from inputs behind the dialog.
        self.tasks.push(operation::focus(name_input_id()));
        self.animate(300);
    }

    fn handle_dialog(&mut self, msg: DialogMessage) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        match dialog.update(msg) {
            DialogAction::None => {}
            DialogAction::Cancel => self.dialog = None,
            DialogAction::Test { cfg, from_keychain } => {
                self.send(Request::TestConnection { cfg, from_keychain })
            }
            DialogAction::Save {
                mut cfg,
                typed,
                was_saving,
            } => {
                let id = cfg.id;
                let name = cfg.display_name();
                let was_connected = self.conns.get(&id).is_some_and(ConnState::is_connected);
                // The password in memory: what was typed, else what we had.
                let session = self.config.get(id).map(|c| c.password.clone());
                cfg.password = typed.clone().or(session).unwrap_or_default();
                if cfg.save_password {
                    let store = match typed {
                        Some(p) => Some(p),
                        // Saving was just turned on: store what we know.
                        None if !was_saving && !cfg.password.is_empty() => {
                            Some(cfg.password.clone())
                        }
                        None => None,
                    };
                    // A plain-text copy from an old config only goes once a new
                    // password is on its way to the keychain; an untouched one
                    // stays until the migration succeeds.
                    if let Some(p) = store {
                        cfg.legacy_password = None;
                        self.send(Request::SavePassword(id, Some(p)));
                    }
                } else {
                    self.send(Request::SavePassword(id, None));
                    cfg.legacy_password = None;
                }
                self.config.upsert(cfg);
                self.save_config();
                self.dialog = None;
                self.log(format!("Connection {name} saved"));
                self.toast(ToastKind::Success, "Connection saved", name);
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
        let database = s.database.clone();
        let max_rows = parse_limit(&s.max_rows, DEFAULT_MAX_ROWS);
        let writes: Vec<String> = sql::write_statements(&sql)
            .into_iter()
            .map(str::to_string)
            .collect();
        match self.mode(conn) {
            ConnectionMode::ReadOnly if !writes.is_empty() => {
                // Refuse the whole run: nothing is sent to the server.
                if let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                    s.query.start();
                }
                let e = format!(
                    "Connection is read only; nothing was run. This statement may change data: {}",
                    one_line(&writes[0], 120)
                );
                self.handle_response(Response::QueryDone {
                    tab,
                    sql,
                    result: Err(e),
                });
            }
            ConnectionMode::Cautious if !writes.is_empty() => {
                self.confirm_run = Some(PendingRun {
                    tab,
                    conn,
                    database,
                    sql,
                    max_rows,
                    writes,
                    asked: self.motion.now,
                });
                self.animate(300);
            }
            _ => self.start_run(tab, conn, database, sql, max_rows),
        }
        Task::none()
    }

    fn start_run(
        &mut self,
        tab: TabId,
        conn: ConnId,
        database: Option<String>,
        sql: String,
        max_rows: usize,
    ) {
        let Some(TabKind::Sql(s)) = self.tab_mut(tab).map(|t| &mut t.kind) else {
            return;
        };
        if s.query.running {
            return;
        }
        s.query.start();
        let req = Request::Execute {
            conn,
            tab,
            database,
            sql,
            max_rows,
        };
        self.dispatch(conn, req);
    }

    // -----------------------------------------------------------------------
    // Worker responses
    // -----------------------------------------------------------------------

    fn handle_response(&mut self, resp: Response) {
        match resp {
            Response::ForeignKeys(conn, database, result) => {
                let load = match result {
                    Ok(keys) => Load::Ready(keys),
                    Err(e) => {
                        self.log(format!("Loading foreign keys of {database} failed: {e}"));
                        Load::Failed(e)
                    }
                };
                self.conns
                    .entry(conn)
                    .or_default()
                    .fks
                    .insert(database, load);
            }
            Response::Referenced(id, result) => {
                if let Some(peek) = &mut self.fk_peek {
                    peek.loaded(id, result);
                    self.animate(300);
                }
            }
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
                self.toast(
                    ToastKind::Success,
                    "Connected",
                    format!("{name} · {}", info.label()),
                );
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.set_status(ConnStatus::Connected(info), now);
                state.databases = Load::Loading;
                let pending = std::mem::take(&mut state.pending);
                self.send(Request::ListDatabases(id));
                for req in pending {
                    self.send(req);
                }
            }
            Response::NeedPassword(id, reason) => {
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.set_status(ConnStatus::Disconnected, now);
                self.log(format!("{reason}; asking for the password"));
                self.ask_password(
                    id,
                    format!("{reason}. The password is kept for this session only."),
                );
            }
            Response::PasswordSaved(id, result) => {
                if let Err(e) = result {
                    let name = self.conn_name(id);
                    self.log(format!("Password for {name} not saved: {e}"));
                    self.toast(
                        ToastKind::Error,
                        "Password not saved",
                        format!("{e}. It is kept for this session only."),
                    );
                }
            }
            Response::PasswordsMigrated(results) => {
                let mut moved = 0;
                let mut failed = None;
                for (id, result) in results {
                    match result {
                        Ok(()) => {
                            if let Some(mut cfg) = self.config.get(id).cloned() {
                                cfg.legacy_password = None;
                                self.config.upsert(cfg);
                            }
                            moved += 1;
                        }
                        Err(e) => failed = Some(e),
                    }
                }
                if moved > 0 {
                    self.save_config();
                    self.log(format!(
                        "Moved {moved} password(s) from the config file to the keychain"
                    ));
                    self.toast(
                        ToastKind::Success,
                        "Passwords moved to the keychain",
                        format!("{moved} password(s) are no longer stored in plain text"),
                    );
                }
                if let Some(e) = failed {
                    self.log(format!("Passwords stay in the config file: {e}"));
                    self.toast(
                        ToastKind::Error,
                        "Passwords still in plain text",
                        format!("{e}. They are moved as soon as a keychain is available."),
                    );
                }
            }
            Response::Connected(id, Err(e)) => {
                let name = self.conn_name(id);
                self.log(format!("Connecting to {name} failed: {e}"));
                self.toast(
                    ToastKind::Error,
                    format!("Could not connect to {name}"),
                    e.clone(),
                );
                self.animate(900);
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.set_status(ConnStatus::Failed(e.clone()), now);
                self.drop_pending(id, &e);
                self.fail_running_tabs(id, &e);
            }
            Response::Disconnected(id) => {
                let name = self.conn_name(id);
                self.log(format!("Disconnected from {name}"));
                self.toast(ToastKind::Info, "Disconnected", name);
                self.conns.insert(id, ConnState::default());
                self.expanded.retain(|n| match n {
                    Node::Conn(c) | Node::Db(c, _) | Node::Table(c, ..) => *c != id,
                });
            }
            Response::TestResult(result) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.tested_at = Some(self.motion.now);
                    self.animate_until = self
                        .animate_until
                        .max(self.motion.now + Duration::from_millis(600));
                    dialog.test = match result {
                        Ok(info) => TestState::Ok(info.label()),
                        Err(e) => TestState::Failed(e),
                    };
                }
            }
            Response::Databases(id, result) => {
                if let Err(e) = &result {
                    self.log(format!("Loading databases failed: {e}"));
                    self.toast(ToastKind::Error, "Loading databases failed", e.clone());
                }
                self.animate(800);
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.databases_loaded = Some(now);
                state.databases = match result {
                    Ok(v) => Load::Ready(v),
                    Err(e) => Load::Failed(e),
                };
            }
            Response::Tables(id, db, result) => {
                if let Err(e) = &result {
                    self.log(format!("Loading tables of {db} failed: {e}"));
                    self.toast(
                        ToastKind::Error,
                        format!("Loading tables of {db} failed"),
                        e.clone(),
                    );
                }
                self.animate(800);
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.tables_loaded.insert(db.clone(), now);
                state.tables.insert(
                    db,
                    match result {
                        Ok(v) => Load::Ready(v),
                        Err(e) => Load::Failed(e),
                    },
                );
            }
            Response::TableProps(tab, result) => {
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Structure(s) = &mut t.kind
                {
                    s.props = match result {
                        Ok(p) => Load::Ready(*p),
                        Err(e) => Load::Failed(e),
                    };
                }
            }
            Response::RowCount(tab, result) => {
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Structure(s) = &mut t.kind
                {
                    s.count = match result {
                        Ok(rows) => CountState::Done {
                            rows,
                            at: jiff::ZonedDateTime::now().strftime("%H:%M").to_string(),
                        },
                        Err(e) => CountState::Failed(e),
                    };
                }
                self.animate(600);
            }
            Response::Structure(tab, result) => {
                let now = self.motion.now;
                let active = self.active_tab == Some(tab);
                let mut failed = None;
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Data(d) = &mut t.kind
                {
                    d.structure = match result {
                        Ok(v) => Load::Ready(v),
                        Err(e) => Load::Failed(e),
                    };
                    return;
                }
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Structure(s) = &mut t.kind
                {
                    t.unseen = !active;
                    s.loaded = Some(now);
                    s.structure = match result {
                        Ok(v) => {
                            s.ddl = text_editor::Content::with_text(&v.ddl);
                            Load::Ready(v)
                        }
                        Err(e) => {
                            failed = Some((t.title.clone(), e.clone()));
                            Load::Failed(e)
                        }
                    };
                }
                if let Some((title, e)) = failed {
                    self.toast(ToastKind::Error, format!("Loading {title} failed"), e);
                }
                self.animate(600);
            }
            Response::RowFetched(tab, result) => {
                let now = self.motion.now;
                if let Some(editor) = &mut self.row_editor
                    && editor.tab == tab
                {
                    editor.loaded(result, now);
                    self.animate(900);
                }
            }
            Response::EditDone { tab, edit, result } => {
                let now = self.motion.now;
                let was_delete = matches!(edit, crate::db::RowEdit::Delete { .. });
                match result {
                    Ok(_) => {
                        let summary = edit.describe();
                        self.log(summary.clone());
                        if was_delete {
                            self.confirm_delete = None;
                            self.deleting = false;
                        } else if self.row_editor.as_ref().is_some_and(|e| e.tab == tab) {
                            self.row_editor = None;
                        }
                        self.toast(ToastKind::Success, "Saved", summary);
                        self.handle_action(Action::ReloadData(tab));
                    }
                    Err(e) => {
                        self.log(format!("Saving failed: {e}"));
                        if was_delete {
                            self.confirm_delete = None;
                            self.deleting = false;
                            self.toast(ToastKind::Error, "Delete failed", e);
                        } else if let Some(editor) = &mut self.row_editor
                            && editor.tab == tab
                        {
                            editor.save_failed(e, now);
                        } else {
                            self.toast(ToastKind::Error, "Saving failed", e);
                        }
                    }
                }
                self.animate(900);
            }
            Response::QueryDone { tab, sql, result } => {
                let now = self.motion.now;
                let active = self.active_tab == Some(tab);
                let Some(t) = self.tab_mut(tab) else {
                    return;
                };
                let title = t.title.clone();
                t.unseen = !active;
                // A data tab in view shows its new rows itself (e.g. after a
                // sort click), so a success toast would only be noise.
                let quiet = active && matches!(t.kind, TabKind::Data(_));
                let Some(query) = t.kind.query_mut() else {
                    return;
                };
                query.running = false;
                query.finished = Some(now);
                query.last_sql = sql;
                query.scroll = GridScroll::default();
                let elapsed = query.started.map(|s| s.elapsed()).unwrap_or_default();
                let ms = elapsed.as_millis();
                let (log_line, toast) = match result {
                    Ok(sets) => {
                        // Prefer showing the first set that has rows.
                        query.selected = sets
                            .iter()
                            .position(|s| s.has_rows())
                            .unwrap_or(sets.len().saturating_sub(1));
                        let rows: usize = sets.iter().map(|s| s.rows.len()).sum();
                        let affected: u64 = sets.iter().map(|s| s.affected_rows).sum();
                        let summary = if sets.iter().any(|s| s.has_rows()) {
                            format!("{rows} row(s)")
                        } else {
                            format!("{affected} row(s) affected")
                        };
                        let n = sets.len();
                        query.sort = None;
                        query.natural = None;
                        query.set_results(sets);
                        query.error = None;
                        (
                            format!("[{title}] {n} statement(s) executed in {ms} ms"),
                            (
                                ToastKind::Success,
                                format!("Done: {title}"),
                                format!("{n} statement(s) · {summary} · {ms} ms"),
                            ),
                        )
                    }
                    Err(e) => {
                        query.error = Some(e.clone());
                        query.set_results(Vec::new());
                        (
                            format!("[{title}] Error: {e}"),
                            (ToastKind::Error, format!("Failed: {title}"), e),
                        )
                    }
                };
                self.tasks.push(reset_grid_scroll(tab));
                self.log(log_line);
                if !(quiet && toast.0 == ToastKind::Success) {
                    self.toast(toast.0, toast.1, toast.2);
                }
                self.animate(1200);
                self.load_fks_for_tab(tab);
            }
        }
    }

    /// Opens (or shows) a table's data tab; `filter` replaces its WHERE.
    fn open_data(&mut self, conn: ConnId, database: String, table: String, filter: Option<String>) {
        let existing = self.tabs.iter_mut().find(|t| {
            t.conn == conn
                && matches!(&t.kind, TabKind::Data(d) if d.database == database && d.table == table)
        });
        if let Some(t) = existing {
            let id = t.id;
            if let (Some(filter), TabKind::Data(d)) = (filter, &mut t.kind) {
                d.filter = filter;
                self.active_tab = Some(id);
                self.handle_action(Action::ReloadData(id));
            } else {
                self.active_tab = Some(id);
            }
            return;
        }
        let (database_name, table_name) = (database.clone(), table.clone());
        let id = self.open_tab(
            conn,
            format!("{database}.{table}"),
            TabKind::Data(DataTab {
                database,
                table,
                filter: filter.unwrap_or_default(),
                order_by: String::new(),
                sort: None,
                limit: DEFAULT_DATA_LIMIT.to_string(),
                query: QueryState::default(),
                structure: Load::Loading,
            }),
        );
        self.dispatch(
            conn,
            Request::LoadStructure {
                conn,
                tab: id,
                database: database_name,
                table: table_name,
            },
        );
        self.handle_action(Action::ReloadData(id));
    }

    /// The foreign key of a result cell and the key of the row it refers to.
    pub fn cell_key(&self, tab: TabId, row: usize, col: usize) -> Option<(ColumnLink, RowKey)> {
        let cells = self
            .tab(tab)?
            .kind
            .query()?
            .selected_result()?
            .rows
            .get(row)?;
        let link = self.links(tab).swap_remove_opt(col)?;
        let key = link.key(cells)?;
        Some((link, key))
    }

    fn fetch_referenced(
        &mut self,
        conn: ConnId,
        peek: u64,
        database: String,
        table: String,
        key: RowKey,
    ) {
        // So the keys in the fetched row can be followed too.
        self.load_fks(conn, [database.clone()]);
        self.dispatch(
            conn,
            Request::FetchReferenced {
                conn,
                peek,
                database,
                table,
                key,
            },
        );
    }

    /// Requests queued for a connection that failed will never be answered:
    /// forget them, and what was waiting for them.
    fn drop_pending(&mut self, conn: ConnId, reason: &str) {
        let state = self.conns.entry(conn).or_default();
        state.pending.clear();
        state.fks.retain(|_, load| !matches!(load, Load::Loading));
        if let Some(peek) = self.fk_peek.as_mut().filter(|p| p.conn == conn) {
            peek.fail_loading(reason);
        }
    }

    /// Loads the foreign keys of every database a tab's result comes from.
    fn load_fks_for_tab(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else { return };
        let conn = t.conn;
        let databases: Vec<String> = t
            .kind
            .query()
            .into_iter()
            .flat_map(|q| &q.results)
            .flat_map(|rs| &rs.columns)
            .filter_map(|c| c.origin.as_ref().map(|o| o.database.clone()))
            .collect();
        self.load_fks(conn, databases);
    }

    /// Asks for the foreign keys of databases not known (or asked for) yet.
    fn load_fks(&mut self, conn: ConnId, databases: impl IntoIterator<Item = String>) {
        for database in databases {
            let state = self.conns.entry(conn).or_default();
            if database.is_empty() || state.fks.contains_key(&database) {
                continue;
            }
            state.fks.insert(database.clone(), Load::Loading);
            self.dispatch(conn, Request::ForeignKeys { conn, database });
        }
    }

    /// The server's row estimate of a table, if the navigator loaded it.
    pub fn table_estimate(&self, conn: ConnId, database: &str, table: &str) -> Option<u64> {
        match self.conns.get(&conn)?.tables.get(database)? {
            Load::Ready(tables) => tables.iter().find(|t| t.name == table)?.rows_estimate,
            _ => None,
        }
    }

    /// Foreign key link of each column of a tab's shown result.
    pub fn links(&self, tab: TabId) -> Vec<Option<ColumnLink>> {
        let Some(t) = self.tab(tab) else {
            return Vec::new();
        };
        let Some(rs) = t.kind.query().and_then(QueryState::selected_result) else {
            return Vec::new();
        };
        self.links_for(t.conn, &rs.columns)
    }

    /// Foreign key link of each of `columns` (of a result on `conn`).
    pub fn links_for(&self, conn: ConnId, columns: &[ColumnMeta]) -> Vec<Option<ColumnLink>> {
        let Some(state) = self.conns.get(&conn) else {
            return vec![None; columns.len()];
        };
        link_columns(columns, |db| match state.fks.get(db) {
            Some(Load::Ready(keys)) => Some(keys.as_slice()),
            _ => None,
        })
    }

    // -----------------------------------------------------------------------
    // Actions from the UI
    // -----------------------------------------------------------------------

    fn handle_action(&mut self, action: Action) {
        match action {
            Action::NewConnection(kind) => {
                self.open_dialog(ConnectionConfig::new(kind), true);
            }
            Action::EditConnection(id) => {
                if let Some(cfg) = self.config.get(id).cloned() {
                    self.open_dialog(cfg, false);
                }
            }
            Action::DeleteConnection(id) => {
                let name = self.conn_name(id);
                self.send(Request::Disconnect(id));
                self.send(Request::SavePassword(id, None));
                self.config.remove(id);
                self.conns.remove(&id);
                self.tabs.retain(|t| t.conn != id);
                if self.active_tab.is_some_and(|a| self.tab(a).is_none()) {
                    self.active_tab = self.tabs.last().map(|t| t.id);
                }
                self.save_config();
                self.log(format!("Connection {name} deleted"));
                self.toast(ToastKind::Info, "Connection deleted", name);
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
                state.fks.clear();
                self.dispatch(id, Request::ListDatabases(id));
                // Grids on screen keep their links.
                let tabs: Vec<TabId> = self
                    .tabs
                    .iter()
                    .filter(|t| t.conn == id)
                    .map(|t| t.id)
                    .collect();
                for tab in tabs {
                    self.load_fks_for_tab(tab);
                }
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
            } => self.open_data(conn, database, table, None),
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
                        props: Load::Loading,
                        count: CountState::Idle,
                        view: StructureView::Columns,
                        ddl: text_editor::Content::new(),
                        loaded: None,
                    }),
                );
                self.dispatch(
                    conn,
                    Request::LoadStructure {
                        conn,
                        tab: id,
                        database: database.clone(),
                        table: table.clone(),
                    },
                );
                self.dispatch(
                    conn,
                    Request::TableProps {
                        conn,
                        tab: id,
                        database,
                        table,
                    },
                );
            }
            Action::ReloadData(tab) => {
                let read_only = self
                    .tab(tab)
                    .is_some_and(|t| self.mode(t.conn) == ConnectionMode::ReadOnly);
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
                    read_only,
                };
                self.dispatch(conn, req);
            }
            Action::EditRow(tab, row) | Action::DuplicateRow(tab, row) => {
                let duplicate = matches!(action, Action::DuplicateRow(..));
                let Some(key) = self.data_tab(tab).and_then(|d| d.row_key(row)) else {
                    return;
                };
                let mode = if duplicate {
                    Mode::Insert { from: Some(key) }
                } else {
                    Mode::Edit(key)
                };
                self.open_row_editor(tab, mode);
            }
            Action::AddRow(tab) => self.open_row_editor(tab, Mode::Insert { from: None }),
            Action::DeleteRow(tab, row) => {
                if self.rows_editable(tab).is_err() {
                    return;
                }
                if let Some(key) = self.data_tab(tab).and_then(|d| d.row_key(row)) {
                    self.confirm_delete = Some((tab, key, self.motion.now));
                    self.animate(300);
                }
            }
            Action::ActivateTab(id) => {
                self.fk_peek = None;
                self.active_tab = Some(id);
                if let Some(t) = self.tab_mut(id) {
                    t.unseen = false;
                }
            }
            Action::CloseTab(id) => {
                self.fk_peek = None;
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
    pub fn data_tab(&self, tab: TabId) -> Option<&DataTab> {
        match &self.tab(tab)?.kind {
            TabKind::Data(d) => Some(d),
            _ => None,
        }
    }

    fn open_row_editor(&mut self, tab: TabId, mode: Mode) {
        let Some(t) = self.tab(tab) else { return };
        let conn = t.conn;
        let TabKind::Data(d) = &t.kind else { return };
        if self.rows_editable(tab).is_err() {
            return;
        }
        let Some(specs) = d.field_specs() else { return };
        let cautious = (self.mode(conn) == ConnectionMode::Cautious).then(|| self.conn_name(conn));
        let editor = RowEditor::new(tab, d.database.clone(), d.table.clone(), specs, mode)
            .with_caution(cautious);
        if let Some(key) = editor.fetch_key() {
            let req = Request::FetchRow {
                conn,
                tab,
                database: d.database.clone(),
                table: d.table.clone(),
                key: key.clone(),
            };
            self.dispatch(conn, req);
        }
        self.row_editor = Some(editor);
        self.row_editor_opened = Some(self.motion.now);
        self.menu = None;
        self.animate(400);
    }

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
pub fn password_prompt_id() -> Id {
    Id::from("password-prompt")
}

fn reset_grid_scroll(tab: TabId) -> Task<Message> {
    Task::batch([
        operation::snap_to(grid_body_id(tab), RelativeOffset::START),
        operation::snap_to(grid_header_id(tab), RelativeOffset::START),
    ])
}

/// Global keyboard shortcuts, for keys no focused widget used.
fn shortcut(event: Event, status: event::Status, _window: window::Id) -> Option<Message> {
    let (key, modifiers) = match event {
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => (key, modifiers),
        Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
            return Some(Message::ModifiersChanged(m));
        }
        Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
            return Some(Message::MouseReleased);
        }
        _ => return None,
    };
    let free = status == event::Status::Ignored;
    match key.as_ref() {
        keyboard::Key::Character("a") if modifiers.command() && free => {
            return Some(Message::SelectAll);
        }
        keyboard::Key::Character("c") if modifiers.command() && free => {
            return Some(Message::CopySelection);
        }
        _ => {}
    }
    match key {
        keyboard::Key::Named(key::Named::Escape) => Some(Message::Escape),
        keyboard::Key::Named(
            named @ (key::Named::Tab
            | key::Named::ArrowUp
            | key::Named::ArrowDown
            | key::Named::ArrowLeft
            | key::Named::ArrowRight
            | key::Named::Enter),
        ) if free && !modifiers.command() && !modifiers.control() && !modifiers.alt() => {
            Some(Message::NavKey {
                key: named,
                shift: modifiers.shift(),
            })
        }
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

/// Asks where to save an export and writes it there. `Ok(None)`: cancelled.
async fn save_export(
    text: String,
    file_name: String,
    format: export::Format,
) -> Result<Option<std::path::PathBuf>, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(&file_name)
        .add_filter(format.label(), &[format.extension()])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_path_buf();
    let target = path.clone();
    tokio::task::spawn_blocking(move || std::fs::write(&target, text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(path))
}

/// A WHERE condition matching exactly this key, for the data viewer.
fn key_filter(key: &RowKey) -> String {
    use crate::db::mysql::{literal, quote_ident};
    key.0
        .iter()
        .map(|(c, v)| {
            format!(
                "{} = {}",
                quote_ident(c),
                literal(&crate::db::EditValue::Text(v.clone()))
            )
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Takes element `i` out of a vector of options.
trait TakeAt<T> {
    fn swap_remove_opt(self, i: usize) -> Option<T>;
}

impl<T> TakeAt<T> for Vec<Option<T>> {
    fn swap_remove_opt(mut self, i: usize) -> Option<T> {
        if i < self.len() {
            self.swap_remove(i)
        } else {
            None
        }
    }
}

/// `s` on one line, cut to about `max` characters.
pub fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        format!("{}…", flat.chars().take(max).collect::<String>())
    } else {
        flat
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_block_any_direction() {
        let sel = GridSelection {
            anchor: (5, 3),
            focus: (1, 1),
            dragging: false,
        };
        assert_eq!(
            sel.block(),
            Block {
                rows: 1..6,
                cols: 1..4
            }
        );
    }

    #[test]
    fn sorting_clears_selection() {
        let mut q = QueryState {
            results: vec![ResultSet {
                columns: vec![crate::db::ColumnMeta {
                    name: "a".into(),
                    type_name: "INT".into(),
                    origin: None,
                }],
                rows: vec![vec![Cell::Text("2".into())], vec![Cell::Text("1".into())]],
                truncated: false,
                affected_rows: 0,
                last_insert_id: None,
                elapsed: Default::default(),
            }],
            selection: Some(GridSelection {
                anchor: (0, 0),
                focus: (1, 0),
                dragging: false,
            }),
            ..QueryState::default()
        };
        q.sort_by(Some(Sort {
            column: 0,
            descending: false,
        }));
        assert_eq!(q.selection, None);
        q.selection = Some(GridSelection {
            anchor: (0, 0),
            focus: (0, 0),
            dragging: false,
        });
        q.start();
        assert_eq!(q.selection, None, "a new run clears it too");
    }

    #[test]
    fn every_result_change_bumps_the_generation() {
        let mut q = QueryState {
            results: vec![ResultSet {
                columns: vec![crate::db::ColumnMeta {
                    name: "a".into(),
                    type_name: "INT".into(),
                    origin: None,
                }],
                rows: vec![vec![Cell::Text("1".into())]],
                truncated: false,
                affected_rows: 0,
                last_insert_id: None,
                elapsed: Default::default(),
            }],
            ..QueryState::default()
        };
        let mut seen = vec![q.generation];
        q.sort_by(Some(Sort {
            column: 0,
            descending: true,
        }));
        seen.push(q.generation);
        q.clear_sort();
        seen.push(q.generation);
        q.start();
        seen.push(q.generation);
        q.show_result(0);
        seen.push(q.generation);
        q.set_results(Vec::new());
        seen.push(q.generation);
        let mut unique = seen.clone();
        unique.dedup();
        assert_eq!(unique, seen, "each change gets a new generation: {seen:?}");
    }

    #[test]
    fn header_click_cycles_ascending_descending_off() {
        let asc = Some(Sort {
            column: 1,
            descending: false,
        });
        let desc = Some(Sort {
            column: 1,
            descending: true,
        });
        assert_eq!(next_sort(None, 1), asc);
        assert_eq!(next_sort(asc, 1), desc);
        assert_eq!(next_sort(desc, 1), None);
        // Another column starts over at ascending.
        assert_eq!(
            next_sort(desc, 2),
            Some(Sort {
                column: 2,
                descending: false
            })
        );
    }
}
