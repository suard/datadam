//! Main application: state, messages and update logic. The view is in [`crate::ui`].
//!
//! [`App::update`] is the only place UI state changes. It hands each message
//! to a method in the module for its topic; the business rules those call
//! live in `datadam_core::usecase`.
//!
//! - `message`: all messages; `state`: the types that every topic uses. The others are with their topic
//! - `shell`: view, subscriptions, toasts, log, menus, clipboard, quitting
//! - `keys`: panes, arrow keys and shortcuts
//! - `navigator`: the tree on the left; `tree`: its rows and their places; `filter`: the field above it
//! - `connections`: connecting, passwords, the connection dialog; `clipboard`: what it pastes
//! - `query`: the SQL editor; `edit_history`: undo and redo in it; `data`: the data viewer and row edits;
//!   `clause`: the text of its `WHERE` and `ORDER BY` fields;
//!   `completion`: suggestions while typing; `structure`: the Structure tab; `grid`: the result grid;
//!   `result`: the rows that a tab shows, and the run that goes on for them
//! - `row_graph`: the drawing of a row and the rows related to it
//! - `history`: the back and forward buttons of the mouse
//! - `peek`: foreign keys and the peek window; `exporting`: the export dialog
//! - `saved_queries`: saving queries under a name, and opening them
//! - `large_copy`: asking first before a very large copy
//! - `updates`: updating Datadam itself
//! - `leaving`: what quitting and restarting wait for
//! - `responses`: worker responses; `actions`: menu and button actions
//!
//! The topic modules share the imports below through `use super::*`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::keyboard::{self, key};
use iced::widget::operation;
use iced::widget::pane_grid::{self, Axis, Configuration};
use iced::widget::{Id, text_editor};
use iced::{Point, Task, Theme, window};

use crate::platform::Logout;
use crate::ui;
use crate::ui::anim::Motion;
use crate::ui::connection_dialog::{ConnectionDialog, DialogMessage};
use crate::ui::export_dialog::{ExportDialog, ExportMessage};
use crate::ui::fill::Editor;
use crate::ui::fk_peek::FkPeek;
use crate::ui::log::LogView;
use crate::ui::log_selection::LogSelect;
use crate::ui::row_editor::{RowEditor, RowEditorMessage, Status};
use crate::ui::tip::Tips;
use crate::ui::widgets::Pointer;
pub use crate::worker::LoadedExport;
use crate::worker::{EditError, Request, Response, Results, SessionDatabase, Start, TabId, Worker};
use datadam_core::domain::FoundSettings;
pub use datadam_core::domain::ThemeChoice;
use datadam_core::domain::export::{self, Block};
use datadam_core::domain::failure::Failure;
use datadam_core::domain::{AppConfig, ConnId, ConnectionConfig, Dialect, DriverKind, FirstRows};
use datadam_core::domain::{
    ColumnMeta, ResultSet, RowKey, Rows, Script, ServerInfo, TableInfo, TableProps,
};
use datadam_core::usecase::export_all::{ExportJob, Exported};
use datadam_core::usecase::paging::MAX_ROWS;
use datadam_core::usecase::rows;

mod actions;
mod clause;
mod clipboard;
mod completion;
mod connections;
mod data;
mod edit_history;
mod exporting;
mod filter;
mod grid;
mod history;
mod keys;
pub(crate) mod large_copy;
mod late;
mod leaving;
mod message;
mod navigator;
mod peek;
mod query;
mod responses;
mod result;
mod row_graph;
pub(crate) mod saved_queries;
mod shell;
mod state;
mod structure;
mod transactions;
mod tree;
pub mod updates;

use late::Wait;
use leaving::{ABOUT_TO_CLOSE, ExportsOut, Leaving};
use updates::{UpdateMessage, Updates};

pub use clause::{Clause, ClauseEdit, ClauseText};
pub use completion::{CompletionMessage, OpenCompletion, TypedIn};
pub use connections::{ConnState, ConnStatus, DbChoice, PasswordPrompt, password_prompt_id};
pub use data::{DataTab, FromBefore, Unapplied, loaded_before, outdated_reason};
pub(crate) use edit_history::EditHistory;
pub use grid::{GridScroll, GridSelection, grid_body_id, grid_header_id};
pub use large_copy::{LargeCopy, LargeCopyMessage};
pub use late::Sent;
pub use message::*;
use navigator::parent_of;
pub use query::{Again, NotAgain, PendingRun, SavedIn, SqlPane, SqlTab};
pub use result::{Doing, Exporting, QueryState};
pub use row_graph::{RelationsMessage, RelationsTab, Spot};
pub use saved_queries::{
    AfterSave, FindMessage, FindStep, LeaveQuestion, SavedQueries, SavedQueryMessage,
};
pub use state::*;
pub use structure::{CountState, StructureTab, StructureView};
pub use transactions::PendingDiscard;
pub use tree::{Fold, Line, NodeRef, ROW, RowKind, Tree, TreeRow};

pub const DEFAULT_DATA_LIMIT: usize = 200;

const MAX_LOG: usize = 500;
/// The most characters of a line in the log. An error or a `WHERE` in it can be
/// megabytes long.
const LOG_LINE: usize = 2_000;

const MAX_TOASTS: usize = 5;

/// How long a toast slides out before it is removed.
pub const TOAST_EXIT_MS: u64 = 250;

pub struct App {
    worker: Worker,
    /// Worker tasks queued during the current `update`.
    tasks: Vec<Task<Message>>,
    /// See [`App::next_number`].
    last_number: u64,
    pub config: AppConfig,
    pub updates: Updates,
    /// This Datadam has a file with the licenses of the software in it.
    pub has_licenses: bool,
    pub conns: HashMap<ConnId, ConnState>,
    pub tabs: Vec<Tab>,
    pub active_tab: Option<TabId>,
    /// How often the user went to a tab that was there already. That brings it
    /// into view, also when it is the active one.
    pub(crate) tab_shown: u64,
    next_tab_id: TabId,
    /// The number of what each tab waits for: see [`late`].
    waiting: HashMap<(late::Wait, TabId), u64>,
    pub dialog: Option<ConnectionDialog>,
    pub row_editor: Option<RowEditor>,
    pub row_editor_opened: Option<Instant>,
    pub export_dialog: Option<ExportDialog>,
    pub fk_peek: Option<FkPeek>,
    pub peek_opened: Option<Instant>,
    pub export_opened: Option<Instant>,
    /// A delete waiting for confirmation: tab, row key, and when it was asked.
    pub confirm_delete: Option<(TabId, RowKey, Instant)>,
    /// The number of the change that deletes it, while that is running.
    pub deleting: Option<u64>,
    /// Asks for a connection's password when the keychain can't provide it.
    pub password_prompt: Option<PasswordPrompt>,
    /// Connections that need a password while that of another is being asked
    /// for: told at the end of the current `update`.
    refused_prompts: Vec<ConnId>,
    /// Connections without a saved password that can be used: it was not found,
    /// can't be opened anymore or could not be saved. Until one is saved.
    lost_passwords: HashSet<ConnId>,
    /// How many times a connection's password was saved or removed: only the
    /// answer to the last time counts.
    password_changes: HashMap<ConnId, u64>,
    /// How many times a connection got settings that need a new session.
    settings_changes: HashMap<ConnId, u64>,
    /// [`Self::last_number`] when a connection's sessions last ended. An answer to
    /// what was asked before says nothing of the sessions there are now.
    sessions_ended: HashMap<ConnId, u64>,
    pub confirm_run: Option<PendingRun>,
    /// Closing a tab, disconnecting or quiting would roll back open
    /// transactions: waiting for the user's go-ahead.
    pub confirm_discard: Option<PendingDiscard>,
    /// The very large copy that waits for an answer.
    pub large_copy: Option<LargeCopy>,
    pub queries: SavedQueries,
    /// How many times this or [`Self::large_copy`] was asked: each question starts with its own focus.
    pub questions_asked: u64,
    /// macOS holds up a logout until this gets its answer.
    logout: Option<Logout>,
    /// Quitting has been agreed to and is under way.
    quitting: bool,
    /// How this Datadam is about to end, while that waits.
    leaving: Option<Leaving>,
    /// The saves that were asked for and not answered yet.
    saves_out: usize,
    /// The exports that leaving waits for.
    exports: ExportsOut,
    /// Shift/Cmd state, for Shift+click in the result grid.
    modifiers: keyboard::Modifiers,
    /// Whether the first `update` came: what macOS needs once the application
    /// has launched is then done.
    launched: bool,
    pub log: Vec<String>,
    pub log_view: LogView,
    pub panes: pane_grid::State<MainPane>,
    /// What is open without a filter. With one, see [`App::is_open`].
    pub expanded: HashSet<Node>,
    /// As typed in the field above the navigator.
    pub nav_filter: String,
    /// Folded by hand since the filter last changed.
    pub filter_folded: HashSet<Node>,
    /// Opened by hand since then, also when folded again, and those that were open
    /// and still loading then. These stay visible, so a database that loads without
    /// a match does not go from under the user.
    pub filter_opened: HashSet<Node>,
    pub selected: Option<Node>,
    pub nav_view: NavView,
    nav_place: Option<navigator::Place>,
    /// Another number after each change of that or of a list.
    nav_places: u64,
    pub menu: Option<OpenMenu>,
    pub theme: ThemeChoice,
    /// Whether a result is in the monospaced font.
    pub mono_grid: bool,
    pub pointer: Pointer,
    pub tips: Tips,
    /// The time for animations, and whether they are on.
    pub motion: Motion,
    /// Keep drawing frames until this moment (one-shot animations).
    animate_until: Instant,
    pub toasts: Vec<Toast>,
    next_toast_id: u64,
    /// The nodes of the tree that open or close now, or just did.
    pub folds: HashMap<Node, Fold>,
    pub selected_at: Option<Instant>,
    pub dialog_opened: Option<Instant>,
    pub copied: Option<(CopyTarget, Instant)>,
    /// The suggestions at the caret of the SQL editor.
    pub completion: Option<OpenCompletion>,
    /// The word (its tab and where it starts) for which they were closed.
    dismissed: Option<(TypedIn, usize)>,
    /// How often each suggestion was inserted.
    inserted: HashMap<String, u32>,
    /// Number of the last copy that was asked for.
    copies: u64,
    /// The buttons of the copies that are not ready yet, which say so once the
    /// text is there.
    copy_targets: HashMap<u64, CopyTarget>,
    /// The newest copy of cells whose text is not there yet, and its number.
    making: Option<(u64, exporting::MakingBlock)>,
    /// Number of the copy on the clipboard: an older one that is ready later
    /// must not replace it.
    on_clipboard: u64,
    /// The exports and copies for which a query runs again, by its tab.
    whole_exports: HashMap<TabId, exporting::WholeExport>,
    /// All exports that closing a tab or a connection has to stop, also those
    /// for which the user still chooses a file.
    stoppable: Vec<exporting::Stoppable>,
    /// When the newest log line arrived (highlight).
    pub log_at: Option<Instant>,
    /// Where the keyboard works; see [`App::active_pane`].
    pane: ActivePane,
    /// Where the back and forward buttons of the mouse lead.
    history: history::History,
}

fn parse_limit(text: &str, default: usize) -> usize {
    text.trim()
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0)
        .map(|n| n.min(MAX_ROWS))
        .unwrap_or(default)
}

/// Keeps only the digits, so number fields cannot hold garbage.
fn digits(text: String) -> String {
    text.chars().filter(char::is_ascii_digit).take(7).collect()
}

impl App {
    pub fn new(worker: Worker, start: Start) -> Self {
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
        let updates = Updates::new(&start);
        let FoundSettings { settings, problem } = start.settings;
        let mut app = Self {
            updates,
            has_licenses: start.licenses,
            on_clipboard: 0,
            waiting: HashMap::new(),
            whole_exports: HashMap::new(),
            stoppable: Vec::new(),
            worker,
            tasks: Vec::new(),
            last_number: 0,
            config: start.config,
            conns: HashMap::new(),
            tabs: Vec::new(),
            active_tab: None,
            tab_shown: 0,
            next_tab_id: 1,
            dialog: None,
            row_editor: None,
            row_editor_opened: None,
            export_dialog: None,
            fk_peek: None,
            peek_opened: None,
            export_opened: None,
            confirm_delete: None,
            deleting: None,
            launched: false,
            password_prompt: None,
            refused_prompts: Vec::new(),
            lost_passwords: HashSet::new(),
            password_changes: HashMap::new(),
            settings_changes: HashMap::new(),
            sessions_ended: HashMap::new(),
            confirm_run: None,
            confirm_discard: None,
            large_copy: None,
            queries: SavedQueries::default(),
            questions_asked: 0,
            logout: None,
            quitting: false,
            leaving: None,
            saves_out: 0,
            exports: ExportsOut::default(),
            modifiers: keyboard::Modifiers::default(),
            log: Vec::new(),
            log_view: LogView::default(),
            panes,
            expanded: HashSet::new(),
            nav_filter: String::new(),
            filter_folded: HashSet::new(),
            filter_opened: HashSet::new(),
            selected: None,
            nav_view: NavView::default(),
            nav_place: None,
            nav_places: 0,
            menu: None,
            theme: settings.view.theme,
            mono_grid: settings.view.mono_grid,
            pointer: Pointer::default(),
            tips: Tips::default(),
            motion: Motion::new(settings.view.animations),
            animate_until: Instant::now(),
            toasts: Vec::new(),
            next_toast_id: 1,
            folds: HashMap::new(),
            selected_at: None,
            dialog_opened: None,
            copied: None,
            completion: None,
            dismissed: None,
            inserted: HashMap::new(),
            copies: 0,
            copy_targets: HashMap::new(),
            making: None,
            log_at: None,
            pane: ActivePane::Navigator,
            history: history::History::default(),
        };
        if let Some(location) = start.config_location {
            app.log(format!("Config: {location}"));
        }
        if let Some(problem) = problem {
            app.say_settings_problem(&problem);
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

    /// Goes to a tab that is there already.
    fn show_tab(&mut self, id: TabId) {
        self.active_tab = Some(id);
        self.tab_shown += 1;
    }

    /// Tells what is asked for, and its answer, apart from all others: a connect, a
    /// save, a paste, a row editor, or anything that a tab asks for. A later one is
    /// higher.
    fn next_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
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

    pub fn update(&mut self, message: Message) -> Task<Message> {
        if !self.launched {
            // Done here rather than at startup: macOS would reset an icon set
            // before the application finished launching, and winit must have
            // started before quitting can be watched.
            crate::platform::set_app_icon();
            if !crate::platform::watch_quitting() && cfg!(target_os = "macos") {
                self.log(
                    "Cmd+Q and logging out will not ask about open transactions; \
                     File > Quit does",
                );
            }
            self.launched = true;
        }
        let in_view = self.active_tab;
        self.motion.now = match message {
            Message::Frame(at) => at,
            // These come while a frame is made. With another time a list that folds
            // would have another height, which would be told again.
            Message::NavigatorView(_)
            | Message::NavigatorScrolled(_)
            | Message::NavigatorSettled(_) => self.motion.now,
            _ => Instant::now(),
        };
        crate::ui::shaped_words::forget_old();

        // Choosing a menu entry closes the menu.
        if matches!(
            message,
            Message::Do(_)
                | Message::Copy(..)
                | Message::CopyDdl(_)
                | Message::CopyCell { .. }
                | Message::CopyRow { .. }
                | Message::CopyResult(_)
                | Message::OpenExport(_)
                | Message::CopySelection
                | Message::CopyBlock(_)
                | Message::PeekCell { .. }
                | Message::ToggleAnimations
                | Message::ToggleMonoGrid
                | Message::SetTheme(_)
                | Message::OpenLicenses
                | Message::CloseRequested
                | Message::QuitRequested(_)
                | Message::SavedQueries(_)
                | Message::Update(
                    UpdateMessage::CheckNow
                        | UpdateMessage::SetCheck(_)
                        | UpdateMessage::SetAuto(_)
                )
        ) {
            self.menu = None;
        }

        let navigating = matches!(message, Message::Navigate { .. });
        let before = self.whereabouts();
        let task = self.handle(message);
        let task = if self.active_tab == in_view {
            task
        } else {
            Task::batch([self.restore_grid_scroll(), task])
        };
        self.close_stale_completion();
        if !navigating {
            self.remember(before);
        }
        self.load_more_rows();
        self.keep_columns();
        self.keep_peek_links();
        self.release_logout();
        // An export dialog whose rows changed (new result, sort, closed tab)
        // would export the wrong cells: close it.
        if self.export_dialog.is_some() && self.export_source().is_none() {
            self.export_dialog = None;
        }
        self.close_stale_large_copy();
        task
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        let changes_query = matches!(
            message,
            Message::Editor(..)
                | Message::UndoEdit { .. }
                | Message::Completion(..)
                | Message::SetDatabase(..)
                | Message::SavedQueries(_)
        );
        if changes_query && self.is_closing() {
            return Task::none();
        }
        let task = match message {
            Message::Worker(resp) => self.on_response(resp),
            Message::ConnectAnswered {
                sent,
                attempt,
                no_password,
                response,
            } => self.connect_answered(&sent, attempt, no_password, response),
            Message::Answered { sent, response } => self.answered(*sent, response),
            Message::PasswordAnswered {
                number,
                name,
                response,
            } => self.password_answered(number, name, response),
            Message::Frame(_) => self.on_frame(),
            Message::DismissToast(id) => self.dismiss_toast(id),
            Message::ToggleAnimations => self.toggle_animations(),
            Message::ToggleMonoGrid => self.toggle_mono_grid(),
            Message::CloseRequested => self.request_quit(),
            Message::QuitRequested(logout) => self.system_quit(logout),
            // What was changed while closing is saved first.
            Message::Exit => self.leave(Leaving::Exit),
            Message::NavKey { key, shift } => self.nav_key(key, shift),
            Message::NavigatorKey { key, in_filter } => self.on_navigator_key(key, in_filter),
            Message::NavigatorFilter(text) => self.set_filter(text),
            Message::FocusNavigatorFilter => self.focus_filter(),
            Message::PaneClicked(pane) => self.pane_clicked(pane),
            Message::Escape => self.escape(),
            Message::CellPress { tab, row, col } => self.cell_press(tab, row, col),
            Message::CellEnter { tab, row, col } => self.cell_enter(tab, row, col),
            Message::MouseReleased => self.mouse_released(),
            Message::RowPress { tab, row } => self.row_press(tab, row),
            Message::ModifiersChanged(m) => self.set_modifiers(m),
            Message::SelectAll if self.modal_open() => Task::none(),
            Message::CopySelection if self.modal_open() => Task::none(),
            Message::SelectAll => self.select_all(),
            Message::CopySelection => self.copy_selection(),
            Message::CopyBlock(tab) => self.copy_block(tab),
            Message::Do(action) => self.on_action(action),
            Message::ShowMenu(menu) => self.show_menu(menu),
            Message::ShowMenuAt(menu, at) => self.show_menu_at(menu, at),
            Message::MoveToMenu { menu, at, focus } => self.move_to_menu(menu, at, focus),
            Message::CloseMenu => self.close_menu(),
            Message::OpenSubmenu { menu, focus } => self.open_submenu(menu, focus),
            Message::HoverSubmenu(menu) => self.hover_submenu(menu),
            Message::CloseSubmenu => self.close_submenu(),
            Message::OverMenuEntry { index, on } => self.over_menu_entry(index, on),
            Message::SetTheme(theme) => self.set_theme(theme),
            Message::OpenLicenses => {
                self.send(Request::OpenLicenses);
                Task::none()
            }
            Message::Copy(text, what) => self.copy(text, &what),
            Message::CountRows(tab) => self.count_rows(tab),
            Message::CopyDdl(tab) => self.copy_ddl(tab),
            Message::CopyResult(tab) => self.copy_result(tab),
            Message::CopiedInField => self.copied_in_field(),
            Message::CopyCell { tab, row, col } => self.copy_cell(tab, row, col),
            Message::CopyRow { tab, row } => self.copy_row(tab, row),
            Message::WindowFocused => self.window_focused(),
            Message::TestAnswered { number, response } => self.test_answered(number, response),
            Message::PeekCell { tab, row, col } => self.peek_cell(tab, row, col),
            Message::PeekFollow(col) => self.peek_follow(col),
            Message::Navigate { forward } => self.navigate(forward),
            Message::PeekBack => self.peek_back(),
            Message::PeekClose => self.peek_close(),
            Message::PeekOpenTable => self.peek_open_table(),
            Message::OpenExport(tab) => self.open_export_dialog(tab),
            Message::Export(msg) => self.export_message(msg),
            Message::ExportLoadedTo(export) => self.export_loaded(export),
            Message::ExportAnswered { stop, response } => self.export_answered(&stop, response),
            Message::QuitAnyway => self.quit_anyway(),
            Message::PaneResized(e) => self.resize_panes(e),
            Message::Toggle(node) => self.on_toggle(node),
            Message::Select(node) => self.on_select(node),
            Message::NavigatorView(view) => self.navigator_view(view),
            Message::NavigatorScrolled(top) => self.navigator_scrolled(top),
            Message::NavigatorSettled(id) => self.navigator_settled(id),
            Message::Editor(tab, action) => self.editor_action(tab, action),
            Message::UndoEdit { tab, redo } => self.undo_edit(tab, redo),
            Message::Completion(at, msg) => self.completion_message(at, msg),
            Message::Ddl(tab, action) => self.ddl_action(tab, action),
            Message::GoOnFilling(target, id) => self.go_on_filling(target, &id),
            Message::Run { tab, script } => self.run_sql(tab, script),
            Message::RunActive { script } => match self.active_tab {
                Some(tab) if !self.modal_open() => self.run_sql(tab, script),
                _ => Task::none(),
            },
            Message::SetDatabase(tab, choice) => self.set_database(tab, choice),
            Message::ExportTo { tab, job } => self.export_all(tab, job),
            Message::TabInData { tab, field, back } => self.tab_in_data(tab, field, back),
            Message::Clause { tab, clause, edit } => self.edit_clause(tab, clause, edit),
            Message::Limit(tab, v) => self.set_limit(tab, v),
            Message::SelectResult(tab, i) => self.select_result(tab, i),
            Message::RowEditor(msg) => self.row_editor_message(msg),
            Message::PromptInput(v) => self.prompt_input(v),
            Message::PromptSubmit => self.prompt_submit(),
            Message::PromptCancel => self.prompt_cancel(),
            Message::ConfirmDelete => self.delete_confirmed(),
            Message::CancelDelete => self.delete_cancelled(),
            Message::ConfirmRun => self.run_confirmed(),
            Message::ToggleCommitMode(tab) => self.toggle_commit_mode(tab),
            Message::EndTransaction { tab, commit } => self.end_transaction(tab, commit),
            Message::ConfirmDiscard => self.discard_confirmed(),
            Message::CancelDiscard => self.discard_cancelled(),
            Message::CancelRun => self.run_cancelled(),
            Message::LargeCopy(msg) => self.large_copy_message(msg),
            Message::SavedQueries(msg) => self.saved_query_message(msg),
            Message::SortColumn(tab, column) => self.sort_column(tab, column),
            Message::StructureView(tab, view) => self.set_structure_view(tab, view),
            Message::SplitResized(tab, e) => self.resize_split(tab, e),
            Message::GridHeaderScrolled(tab, x) => self.grid_header_scrolled(tab, x),
            Message::GridScrolled(tab, viewport) => self.grid_scrolled(tab, viewport),
            Message::LogScrolled(from_end) => self.log_scrolled(from_end),
            Message::LogSelect(select) => self.log_select(select),
            Message::StructureScrolled(tab, y) => self.structure_scrolled(tab, y),
            Message::PeekScrolled(y) => self.peek_scrolled(y),
            Message::Dialog(msg) => self.dialog_message(msg),
            Message::Relations(tab, msg) => self.relations_message(tab, msg),
            Message::Update(msg) => self.update_message(msg),
        };

        self.ask_about_runs();
        self.refuse_prompts();
        let worker = Task::batch(std::mem::take(&mut self.tasks));
        Task::batch([task, worker])
    }
}

/// The most characters that [`one_line`] reads.
const READ_FOR_A_LINE: usize = 10_000;

/// `s` on one line, cut to about `max` characters.
pub fn one_line(s: &str, max: usize) -> String {
    let mut line = String::new();
    let mut left = max;
    let mut space = false;
    // It can be a script of megabytes: only its start is read, also of blanks.
    let mut chars = s.chars();
    for c in chars.by_ref().take(READ_FOR_A_LINE) {
        if c.is_whitespace() {
            space = !line.is_empty();
            continue;
        }
        let space = std::mem::take(&mut space).then_some(' ');
        for c in space.into_iter().chain([c]) {
            if left == 0 {
                line.push('…');
                return line;
            }
            left -= 1;
            line.push(c);
        }
    }
    if chars.next().is_some() {
        line.push('…');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::one_line;

    #[test]
    fn a_text_on_one_line_is_cut_at_its_length() {
        for (text, max, expect) in [
            ("", 3, ""),
            (" a\n\tb ", 3, "a b"),
            ("a  bc", 3, "a b…"),
            ("ab cd", 2, "ab…"),
            ("ab cd", 3, "ab …"),
            ("ééé", 3, "ééé"),
            ("ab  ", 2, "ab"),
        ] {
            assert_eq!(one_line(text, max), expect, "{text:?}");
        }
    }

    #[test]
    fn many_blanks_are_not_all_read() {
        let blanks = " \n".repeat(1_000_000);
        assert_eq!(one_line(&format!("{blanks}SELECT 1"), 9), "…");
        assert_eq!(one_line(&format!("a{blanks}b"), 9), "a…");
        assert_eq!(one_line(&format!("{}b", &blanks[..1_000]), 9), "b");
    }
}
