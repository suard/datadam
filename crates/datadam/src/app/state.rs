//! The UI state that all topics share: tabs, menus, toasts and panes.

use super::*;

#[derive(Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Load<T> {
    pub(super) fn fail_loading(&mut self, why: &str) {
        if matches!(self, Load::Loading) {
            *self = Load::Failed(why.into());
        }
    }
}

impl<T> From<Result<T, String>> for Load<T> {
    fn from(result: Result<T, String>) -> Self {
        match result {
            Ok(v) => Load::Ready(v),
            Err(e) => Load::Failed(e),
        }
    }
}

/// What the navigator last said about its place in the tree. The view can be
/// further by now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavView {
    pub top: f32,
    /// Zero until it is known.
    pub size: iced::Size,
}

pub enum TabKind {
    Sql(SqlTab),
    Data(DataTab),
    Structure(StructureTab),
    Relations(Box<RelationsTab>),
}

impl TabKind {
    pub(super) fn query_mut(&mut self) -> Option<&mut QueryState> {
        match self {
            TabKind::Sql(s) => Some(&mut s.query),
            TabKind::Data(d) => Some(&mut d.query),
            TabKind::Structure(_) | TabKind::Relations(_) => None,
        }
    }

    pub fn query(&self) -> Option<&QueryState> {
        match self {
            TabKind::Sql(s) => Some(&s.query),
            TabKind::Data(d) => Some(&d.query),
            TabKind::Structure(_) | TabKind::Relations(_) => None,
        }
    }

    /// The database and the name of the table whose rows or structure it shows.
    pub fn table(&self) -> Option<(&str, &str)> {
        match self {
            TabKind::Data(d) => Some((&d.database, &d.table)),
            TabKind::Structure(s) => Some((&s.database, &s.table)),
            TabKind::Sql(_) | TabKind::Relations(_) => None,
        }
    }

    /// Waiting for the worker: also for a sort, or for SQL to be read.
    pub fn is_busy(&self) -> bool {
        self.is_loading()
            || self.query().is_some_and(|q| q.sort_out.is_some())
            || matches!(self, TabKind::Sql(s) if s.is_analysing())
    }

    /// Waiting for the server: a query, the structure or related rows.
    pub fn is_loading(&self) -> bool {
        match self {
            TabKind::Structure(s) => s.is_loading(),
            TabKind::Relations(r) => r.is_loading(),
            _ => self.query().is_some_and(|q| q.running),
        }
    }

    /// Whether the tab shows that it waits for the server.
    pub fn shows_busy(&self, now: Instant) -> bool {
        self.is_loading() && self.query().is_none_or(|q| q.shows_busy(now))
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

/// A node in the navigator tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Node {
    Conn(ConnId),
    Db(ConnId, String),
    Table(ConnId, String, String),
}

/// A popup menu: from the menu bar, or a context menu (right-click).
#[derive(Debug, Clone, PartialEq)]
pub enum Menu {
    File,
    Sql,
    View,
    Help,
    NewConnection,
    Conn(ConnId),
    Db(ConnId, String),
    Table(ConnId, String, String),
    Cell {
        tab: TabId,
        row: usize,
        col: usize,
    },
    /// A value in the drawing of related rows, as it is copied.
    Value(String),
}

pub struct OpenMenu {
    pub menu: Menu,
    pub at: Point,
    pub opened: Instant,
    /// Opened with the keyboard, which then goes on in it.
    pub focus: bool,
    pub submenu: Option<OpenSubmenu>,
    /// In a menu that leads to a submenu: which other entry the mouse is on.
    pub over: Option<usize>,
    /// Where the mouse was when a key put this menu under it. It opens no
    /// submenu until it moves.
    pub resting: Option<Point>,
}

/// The menu next to the entry of [`OpenMenu`] that leads to it.
pub struct OpenSubmenu {
    pub menu: Menu,
    /// Opened with the keyboard, which then goes on in it.
    pub focus: bool,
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
    /// A very long one without its middle: the log has all of it.
    pub body: String,
    /// How high it has to be for all of these texts.
    pub(crate) height: f32,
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
pub enum MainPane {
    Navigator,
    Center,
    Log,
}

/// The pane the keyboard works in: Tab and Shift+Tab move between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivePane {
    Navigator,
    /// The SQL editor of the active (SQL) tab.
    Editor,
    /// The result grid of the active tab.
    Grid,
    /// The drawing of related rows of the active tab.
    Drawing,
}
