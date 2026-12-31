//! Contents of the editor tabs: SQL editor, data viewer and structure.

use std::ops::Range;

use iced::keyboard::{Key, Modifiers, key};
use iced::widget::text_editor::{Binding, KeyPress};
use iced::widget::{
    button, center, column, container, pane_grid, responsive, row, rule, scrollable, space, table,
    text, text_editor, text_input,
};
use iced::{Alignment, Element, Fill, Font};

use crate::app::{
    Action, ActivePane, App, Clause, CompletionMessage, ConnState, ConnStatus, CopyTarget,
    CountState, DataTab, DbChoice, Doing, FillTarget, FromBefore, Load, Message, OpenCompletion,
    QueryState, SqlPane, SqlTab, StructureTab, StructureView, Tab, TabKind, loaded_before,
    outdated_reason,
};
use crate::ui::anim::{self, Motion};
use crate::ui::below::with_words_below;
use crate::ui::caret_popup::{Popup, caret_popup};
use crate::ui::clause_input::{clause_id, clause_input};
use crate::ui::driver_icon::driver_icon_on_primary;
use crate::ui::fill::filling;
use crate::ui::highlight::{self, SqlHighlighter};
use crate::ui::long_pick_list::long_pick_list;
use crate::ui::pane_click::{keep_panes, pane_click};
use crate::ui::place::one_line;
use crate::ui::query_error;
use crate::ui::results::{ROW_HEIGHT, result_grid};
use crate::ui::text_width::{shorten, shorten_middle, text_width};
use crate::ui::tip::{Side, Tip, Tips};
use crate::ui::widgets::enter_once;
use crate::ui::{completion, format, row_graph, style};
use crate::worker::TabId;
use datadam_core::domain::{ConnId, ConnectionMode, Dialect, DriverKind};
use datadam_core::domain::{IndexInfo, Sort, TableKind};
use datadam_core::usecase::transaction::CommitMode;

pub fn welcome<'a>(no_connections: bool) -> Element<'a, Message> {
    let mut content = column![
        text("Datadam").size(style::size::DISPLAY).font(style::BOLD),
        text("Database tool for MySQL, MariaDB and PostgreSQL").style(style::weak_text),
        space().height(20),
    ]
    .spacing(4)
    .align_x(Alignment::Center);

    if no_connections {
        content = content.push(
            row(DriverKind::ALL.into_iter().map(|kind| {
                let label = text(format!("New {} connection", kind.label()));
                let label = row![driver_icon_on_primary(kind), label].spacing(8);
                button(label.align_y(Alignment::Center))
                    .style(style::primary)
                    .on_press(Message::Do(Action::NewConnection(kind)))
                    .into()
            }))
            .spacing(10)
            // In a small window they do not fit next to each other.
            .wrap()
            .align_x(Alignment::Center),
        );
    } else {
        content = content.extend([
            text("Expand a connection on the left to connect.").into(),
            text("Double-click a table to view its data,").into(),
            text("or right-click for a SQL editor or its structure.").into(),
        ]);
    }
    center(content).into()
}

pub fn view<'a>(app: &'a App, tab: &'a Tab, conn: Option<&'a ConnState>) -> Element<'a, Message> {
    match &tab.kind {
        TabKind::Sql(t) => sql_tab(app, tab.id, app.dialect(tab.conn), t, conn),
        TabKind::Data(t) => data_tab(app, tab.id, t),
        TabKind::Relations(t) => column![
            above(outdated_line(app, tab.id, loaded_before)),
            row_graph::view(app, tab.id, tab.conn, t)
        ]
        .into(),
        TabKind::Structure(t) => structure_tab(app, tab.id, tab.conn, t),
    }
}

/// A button label with a spinner in front while `busy`.
fn busy_label<'a>(
    busy: bool,
    idle: &'a str,
    working: &'a str,
    motion: Motion,
) -> Element<'a, Message> {
    if busy {
        row![anim::spinner(14.0, motion), text(working)]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    } else {
        text(idle).into()
    }
}

/// A copy button that says "Copied" for a moment after it was used.
fn copy_button<'a>(
    app: &App,
    target: CopyTarget,
    label: &'a str,
    on_press: Message,
) -> Element<'a, Message> {
    // Feedback, not decoration: shown even with animations off.
    let just = app.copied.is_some_and(|(t, at)| {
        t == target && app.motion.now.saturating_duration_since(at).as_millis() < 1500
    });
    let (label, style): (&str, fn(&iced::Theme, button::Status) -> button::Style) = if just {
        ("✔ Copied", style::success)
    } else {
        (label, style::secondary)
    };
    button(text(label).size(style::size::BODY))
        .style(style)
        .padding([3, 8])
        .on_press(on_press)
        .into()
}

// ---------------------------------------------------------------------------
// SQL editor
// ---------------------------------------------------------------------------

/// The commit mode switch, and while a transaction is open its size with
/// Commit and Rollback.
fn transaction_controls<'a>(
    id: TabId,
    t: &'a SqlTab,
    motion: Motion,
    tips: &Tips,
) -> Element<'a, Message> {
    let busy = t.query.running || t.is_analysing() || t.ending.is_some();
    if t.tx.open {
        let (label, hint) = match t.tx.statements {
            0 => (
                "Transaction open".to_string(),
                "A transaction is open; nothing changed data yet.".to_string(),
            ),
            1 => (
                "Uncommitted: 1".to_string(),
                "A transaction is open; 1 statement changed data.".to_string(),
            ),
            n => (
                format!("Uncommitted: {n}"),
                format!("A transaction is open; {n} statements changed data."),
            ),
        };
        let count = tips.hint(
            text(label).style(style::caution_text),
            Tip::new(hint),
            Side::Below,
        );
        let commit = busy_label(t.ending == Some(true), "Commit", "Committing…", motion);
        let rollback = busy_label(t.ending == Some(false), "Rollback", "Rolling back…", motion);
        return row![
            count,
            button(commit)
                .style(style::primary)
                .on_press_maybe((!busy).then_some(Message::EndTransaction {
                    tab: id,
                    commit: true
                })),
            button(rollback)
                .style(style::secondary)
                .on_press_maybe((!busy).then_some(Message::EndTransaction {
                    tab: id,
                    commit: false
                })),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into();
    }
    let (label, hint) = match t.commit_mode {
        CommitMode::Manual => (
            "Manual commit",
            "Changes wait for Commit or Rollback. Click for auto-commit.",
        ),
        CommitMode::Auto => (
            "Auto-commit",
            "Every statement commits at once. Click for manual commit.",
        ),
    };
    tips.hint(
        button(label)
            .style(style::secondary)
            .on_press_maybe((!busy).then_some(Message::ToggleCommitMode(id))),
        Tip::new(hint),
        Side::Below,
    )
}

fn sql_tab<'a>(
    app: &'a App,
    id: TabId,
    dialect: Dialect,
    t: &'a SqlTab,
    conn: Option<&'a ConnState>,
) -> Element<'a, Message> {
    let motion = app.motion;
    let tips = app.pane_tips();
    let can_run = !(t.query.running || t.is_analysing() || t.is_filling());
    // Loading more rows is not something the user asked for.
    let busy = (t.query.running && !matches!(t.query.doing, Doing::More))
        || t.analysis_takes_long(motion.now);

    let mut toolbar = row![
        tips.hint(
            button(busy_label(busy, "▶ Run", "Running…", motion))
                .style(style::primary)
                .on_press_maybe(can_run.then_some(Message::Run {
                    tab: id,
                    script: false
                })),
            Tip::new("Selection or statement under the cursor").detail("Ctrl+Enter"),
            Side::Below,
        ),
        tips.hint(
            button("⏩ Script")
                .style(style::secondary)
                .on_press_maybe(can_run.then_some(Message::Run {
                    tab: id,
                    script: true
                })),
            Tip::new("Run all statements").detail("Ctrl+Shift+Enter"),
            Side::Below,
        ),
        rule::vertical(1),
        text(match dialect {
            Dialect::MySql => "Database:",
            Dialect::Postgres => "Schema:",
        }),
        long_pick_list(
            conn.map_or(&[DbChoice(None)], ConnState::database_choices),
            Some(DbChoice(t.database.clone())),
            170.0,
            move |c| Message::SetDatabase(id, c),
        ),
    ]
    .spacing(8)
    .height(32)
    .align_y(Alignment::Center);

    let conn_mode = app.tab(id).map(|tab| app.mode(tab.conn));
    if conn_mode.is_some_and(ConnectionMode::allows_writes) {
        toolbar = toolbar
            .push(rule::vertical(1))
            .push(transaction_controls(id, t, motion, &tips));
    }

    match conn.map(|c| &c.status) {
        Some(ConnStatus::Failed(e)) => {
            toolbar = toolbar.push(tips.hint(
                text("● not connected").style(style::error_text),
                Tip::new(e.as_str()),
                Side::Below,
            ));
        }
        Some(ConnStatus::Connecting) => {
            toolbar = toolbar.push(
                row![
                    anim::spinner(14.0, motion),
                    text("connecting…").style(style::weak_text)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        _ => {}
    }

    let split = pane_grid(&t.split, move |_pane, kind, _maximized| {
        let body: Element<'a, Message> = match kind {
            SqlPane::Editor => editor(app, id, dialect, t),
            SqlPane::Results => {
                let database = t.database.as_deref();
                let results = query_results(app, id, &t.query, database, t.query.sort, false, None);
                column![above(outdated_line(app, id, loaded_before)), results]
                    .padding(iced::Padding::ZERO.top(6))
                    .into()
            }
        };
        let active = match kind {
            SqlPane::Editor => app.active_pane() == ActivePane::Editor,
            SqlPane::Results => app.active_pane() == ActivePane::Grid,
        };
        let pane = match kind {
            SqlPane::Editor => ActivePane::Editor,
            SqlPane::Results => ActivePane::Grid,
        };
        pane_grid::Content::new(pane_click(
            container(body)
                .padding(2)
                .style(style::active_outline(active)),
            Message::PaneClicked(pane),
        ))
    })
    .on_resize(8, move |e| Message::SplitResized(id, e))
    .spacing(4);

    let toolbar = pane_click(toolbar, Message::PaneClicked(ActivePane::Editor));
    column![
        toolbar,
        anim::progress_line(busy, motion),
        keep_panes(split)
    ]
    .spacing(4)
    .into()
}

/// The keys that are for the list with suggestions, and not for the editor.
pub(super) fn completion_key(
    list: Option<&OpenCompletion>,
    press: &KeyPress,
) -> Option<CompletionMessage> {
    let modifiers = press.modifiers;
    let Key::Named(key) = &press.key else {
        return (press.key == Key::Character(" ".into()) && modifiers == Modifiers::CTRL)
            .then_some(CompletionMessage::Ask);
    };
    match key {
        key::Named::Space if modifiers == Modifiers::CTRL => return Some(CompletionMessage::Ask),
        // On macOS the other one often switches the keyboard layout.
        key::Named::Escape if modifiers == Modifiers::ALT => return Some(CompletionMessage::Ask),
        _ => {}
    }
    list.filter(|c| c.has_items() && modifiers.is_empty())?;
    match key {
        key::Named::ArrowDown => Some(CompletionMessage::Move { down: true }),
        key::Named::ArrowUp => Some(CompletionMessage::Move { down: false }),
        key::Named::PageDown => Some(CompletionMessage::Page { down: true }),
        key::Named::PageUp => Some(CompletionMessage::Page { down: false }),
        key::Named::Tab => Some(CompletionMessage::Insert),
        key::Named::Enter => list?.takes_enter().then_some(CompletionMessage::Insert),
        _ => None,
    }
}

/// What a key does in the SQL editor.
fn editor_binding(
    id: TabId,
    list: Option<&OpenCompletion>,
    press: KeyPress,
) -> Option<Binding<Message>> {
    // Ctrl+Enter runs the statement, Ctrl+Shift+Enter the whole script.
    if press.key == Key::Named(key::Named::Enter) && press.modifiers.command() {
        return Some(Binding::Custom(Message::Run {
            tab: id,
            script: press.modifiers.shift(),
        }));
    }
    // iced asks for every key press, also while the editor has no focus.
    let focused = matches!(press.status, text_editor::Status::Focused { .. });
    if focused && let Some(message) = completion_key(list, &press) {
        return Some(Binding::Custom(Message::Completion(id.into(), message)));
    }
    if focused && list.is_some() && press.key == Key::Named(key::Named::Escape) {
        // The app closes the list; the editor would lose its focus.
        return None;
    }
    if let Some(redo) = undo_key(&press) {
        return Some(Binding::Custom(Message::UndoEdit { tab: id, redo }));
    }
    if press.key == Key::Named(key::Named::Tab) {
        // Tab indents; Shift+Tab, and Tab while the editor has no focus, are
        // left to the app, which moves the pane.
        return (focused && press.modifiers.is_empty())
            .then(|| Binding::Sequence(vec![Binding::Insert(' '); 4]));
    }
    Binding::from_key_press(press)
}

/// Whether a key press in a text editor asks to undo (`false`) or redo (`true`).
pub(super) fn undo_key(press: &KeyPress) -> Option<bool> {
    let focused = matches!(press.status, text_editor::Status::Focused { .. });
    if !focused || !press.modifiers.command() || press.modifiers.alt() {
        return None;
    }
    let shift = press.modifiers.shift();
    match press.key.to_latin(press.physical_key) {
        Some('z') => Some(shift),
        Some('y') if !shift => Some(true),
        _ => None,
    }
}

/// The SQL editor of a tab, so Tab can give it the focus.
pub fn editor_id(tab: TabId) -> iced::widget::Id {
    iced::widget::Id::from(format!("sql-editor-{tab}"))
}

fn editor<'a>(app: &'a App, id: TabId, dialect: Dialect, t: &'a SqlTab) -> Element<'a, Message> {
    let list = app.completion.as_ref().filter(|c| c.at == id.into());
    let editor = text_editor(&t.editor)
        .id(editor_id(id))
        .placeholder("-- Type your SQL here. Ctrl+Enter runs the statement under the cursor.")
        .on_action(move |action| Message::Editor(id, action))
        .key_binding(move |press: KeyPress| editor_binding(id, list, press))
        .font(style::MONO)
        .size(style::size::BODY)
        .height(Fill)
        .highlight_with::<SqlHighlighter>(
            highlight::Settings {
                dialect,
                colours: t.colours(),
            },
            highlight::format,
        );
    let go_on = move |fill| Message::GoOnFilling(FillTarget::Sql(id), fill);
    filling(
        with_suggestions(editor, list, app.motion),
        t.editor.fill(),
        go_on,
    )
}

/// `editor`, in the size and font of the SQL editor, with the list at its caret.
pub(super) fn with_suggestions<'a>(
    editor: impl Into<Element<'a, Message>>,
    list: Option<&'a OpenCompletion>,
    motion: Motion,
) -> Element<'a, Message> {
    let popup = list.map(|list| {
        let at = list.at;
        Popup {
            content: completion::view(list, motion).map(move |m| Message::Completion(at, m)),
            back: text_width(&list.found.typed, style::size::BODY, style::MONO),
            max_height: completion::MAX_HEIGHT,
            shown: motion.progress(Some(list.opened), 100),
        }
    });
    caret_popup(editor, popup)
}

// ---------------------------------------------------------------------------
// Data viewer
// ---------------------------------------------------------------------------

/// The header-click sort of a data tab, as a column of the shown result.
fn data_sort(t: &DataTab) -> Option<Sort> {
    let (name, descending) = t.sort.as_ref()?;
    let column = t
        .query
        .selected_result()?
        .columns
        .iter()
        .position(|c| &c.name == name)?;
    Some(Sort {
        column,
        descending: *descending,
    })
}

/// "+ Add row", or why rows of this table can't be edited.
fn edit_controls<'a>(
    app: &App,
    id: TabId,
    t: &DataTab,
    writes: bool,
    busy: bool,
) -> Element<'a, Message> {
    let editable = match app.rows_editable(id) {
        Ok(()) => Ok(!busy),
        // Most tables have a key: the button has its place already.
        Err(_) if writes && t.awaits_key() => Ok(false),
        Err(reason) => Err(reason),
    };
    match editable {
        Ok(now) => app.pane_tips().hint(
            button(text("+ Add row"))
                .style(style::secondary)
                .on_press_maybe(now.then_some(Message::Do(Action::AddRow(id)))),
            Tip::new("Double-click a row to edit it; right-click for more"),
            Side::Below,
        ),
        Err(reason) => text(reason)
            .size(style::size::SMALL)
            .style(style::weak_text)
            .wrapping(text::Wrapping::None)
            .into(),
    }
}

/// The most room for the connection's name in the line about old rows.
const OLD_NAME: f32 = 120.0;

/// Says that the rows are from before other settings, on a line of its own:
/// next to the filters or the toolbar there is no room to read it. `say` makes
/// the text from the name of the connection.
fn outdated_line<'a>(
    app: &App,
    id: TabId,
    say: fn(&str) -> String,
) -> Option<Element<'a, Message>> {
    let conn = app.tab(id).filter(|_| app.rows_outdated(id))?.conn;
    let size = style::size::SMALL;
    let name = one_line(&app.conn_name(conn));
    let (name, _) = shorten_middle(&name, 1, OLD_NAME, size, style::SANS);
    Some(
        text(say(&name))
            .size(size)
            .style(style::caution_text)
            .into(),
    )
}

/// The place of that line. It is there without one too: what is below it would
/// lose its scrolling when the line comes.
fn above(line: Option<Element<'_, Message>>) -> Element<'_, Message> {
    match line {
        Some(line) => container(line)
            .padding(iced::Padding::ZERO.bottom(4))
            .into(),
        None => space().into(),
    }
}

/// The same for a data tab, with a button: the one next to the filters can be
/// outside a small window.
fn outdated_rows<'a>(app: &App, id: TabId, busy: bool) -> Option<Element<'a, Message>> {
    let writes = app.mode(app.tab(id)?.conn).allows_writes();
    let say = if writes {
        outdated_reason
    } else {
        loaded_before
    };
    let line = outdated_line(app, id, say)?;
    let refresh = button(text("⟳ Refresh").size(style::size::SMALL))
        .style(style::secondary)
        .padding([2, 8])
        .on_press_maybe((!busy).then_some(Message::Do(Action::ReloadData(id))));
    let line = row![refresh, line].spacing(8).align_y(Alignment::Center);
    Some(line.into())
}

/// The fields of a data tab, in the order Tab goes through them.
pub fn data_fields(tab: TabId) -> [iced::widget::Id; 3] {
    [
        clause_id(tab, Clause::Where),
        clause_id(tab, Clause::OrderBy),
        limit_id(tab),
    ]
}

fn limit_id(tab: TabId) -> iced::widget::Id {
    iced::widget::Id::from(format!("limit-{tab}"))
}

/// Below a field with something in it that nobody asked for yet.
const NOT_APPLIED: &str = "not applied yet, press Enter";

fn data_tab<'a>(app: &'a App, id: TabId, t: &'a DataTab) -> Element<'a, Message> {
    let reload = Message::Do(Action::ReloadData(id));
    let busy = t.query.shows_busy(app.motion.now);
    // A wider button can make the row higher, and move the rows in view.
    let loading = busy && !t.query.shows_rows();
    let outdated = outdated_rows(app, id, t.query.running);
    // The line about other settings goes first: it has this place, and says
    // what to do.
    let unapplied = t.unapplied();
    let mark = |not_run: bool, words| (not_run && outdated.is_none()).then_some(words);
    let filters = row![
        with_words_below(
            clause_input(app, id, Clause::Where, t, reload.clone()),
            mark(unapplied.filter, NOT_APPLIED),
        ),
        with_words_below(
            clause_input(app, id, Clause::OrderBy, t, reload.clone()),
            mark(unapplied.order_by, NOT_APPLIED),
        ),
        text("Limit"),
        with_words_below(
            enter_once(
                text_input("", &t.limit)
                    .id(limit_id(id))
                    .on_input(move |v| Message::Limit(id, v))
                    .on_submit(reload.clone())
                    .width(90),
            ),
            mark(unapplied.limit, "not applied yet"),
        ),
        button(busy_label(loading, "⟳ Refresh", "Loading…", app.motion))
            .style(style::primary)
            .on_press_maybe((!busy).then_some(reload)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    // That line says why there is nothing to add then.
    let editable = app.rows_editable(id).is_ok();
    let writes = app
        .tab(id)
        .is_some_and(|tab| app.mode(tab.conn).allows_writes());
    let filters = if outdated.is_some() && writes {
        filters
    } else {
        filters.push(edit_controls(app, id, t, writes, busy))
    };

    let from_before = t.from_before().filter(|_| outdated.is_none());
    let content = column![filters]
        .push(outdated)
        .push(anim::progress_line(busy, app.motion))
        .spacing(6);
    let grid = query_results(
        app,
        id,
        &t.query,
        Some(&t.database),
        data_sort(t),
        editable,
        Some(TableBar {
            in_table: app
                .tab(id)
                .and_then(|tab| app.table_estimate(tab.conn, &t.database, &t.table)),
            from_before: from_before.map(|f| (f, t.note_shown(app.motion))),
        }),
    );
    let content = content.push(
        container(grid)
            .padding(2)
            .style(style::active_outline(app.active_pane() == ActivePane::Grid)),
    );
    pane_click(content, Message::PaneClicked(ActivePane::Grid))
}

// ---------------------------------------------------------------------------
// Results (shared by the SQL editor and the data viewer)
// ---------------------------------------------------------------------------

/// The line above a grid.
const RESULT_BAR: f32 = 28.0;

/// The place of a grid that is about to come, so that nothing moves then.
fn empty_grid<'a>() -> Element<'a, Message> {
    let header = container(space()).width(Fill).height(ROW_HEIGHT);
    column![
        space().height(RESULT_BAR),
        header.style(style::grid_header),
        space().height(Fill),
    ]
    .spacing(4)
    .into()
}

/// What the line above the rows of a table has more than that of a query.
#[derive(Clone, Copy)]
struct TableBar {
    /// About how many rows there are.
    in_table: Option<u64>,
    /// That these are not the rows of the fields, and how much that is there
    /// already.
    from_before: Option<(FromBefore, f32)>,
}

/// Between what is in that line.
const BAR_GAP: f32 = 8.0;

/// Something in that line.
struct Part<'a> {
    width: f32,
    /// Else it is left out when there is no room for it.
    needed: bool,
    view: Element<'a, Message>,
}

impl<'a> Part<'a> {
    fn text(words: String, needed: bool, bold: bool) -> Self {
        let font = if bold { style::BOLD } else { style::SANS };
        let view = text(words.clone()).font(font);
        Self {
            width: text_width(&words, style::size::BODY, font),
            needed,
            view: if bold {
                view.into()
            } else {
                view.style(style::weak_text).into()
            },
        }
    }

    /// Weak text with numbers that change all the time. Every digit has a box
    /// that fits any digit, so nothing moves until a number gets longer.
    fn counting(words: &str) -> Self {
        let boxes = digit_boxes(words);
        Self {
            width: boxes.iter().map(|(_, width)| width).sum(),
            needed: false,
            view: row(boxes.into_iter().map(|(words, width)| {
                text(words.to_owned())
                    .style(style::weak_text)
                    .wrapping(text::Wrapping::None)
                    .width(width)
                    .align_x(Alignment::Center)
                    .into()
            }))
            .into(),
        }
    }
}

/// That of the widest digit.
fn digit_width(font: Font) -> f32 {
    ('0'..='9')
        .map(|d| text_width(d.encode_utf8(&mut [0; 4]), style::size::BODY, font))
        .fold(0.0, f32::max)
}

/// The room for a text whose numbers count up to these: also for wider digits.
fn counted_width(words: &str, font: Font) -> f32 {
    let digits = words.chars().filter(char::is_ascii_digit).count();
    let others: String = words.chars().filter(|c| !c.is_ascii_digit()).collect();
    digits as f32 * digit_width(font) + text_width(&others, style::size::BODY, font)
}

/// Every digit of `words`, and what is between them, with the width of its box.
/// What comes after the last digit is in the box of that digit, close to it.
fn digit_boxes(words: &str) -> Vec<(&str, f32)> {
    let width = |s: &str| text_width(s, style::size::BODY, style::SANS);
    let digit = digit_width(style::SANS);
    let last = words.rfind(|c: char| c.is_ascii_digit());
    let (words, end) = words.split_at(last.unwrap_or(words.len()));
    let mut boxes = Vec::new();
    for piece in words.split_inclusive(|c: char| c.is_ascii_digit()) {
        let at = piece.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (between, number) = piece.split_at(at);
        if !between.is_empty() {
            boxes.push((between, width(between)));
        }
        if !number.is_empty() {
            boxes.push((number, digit));
        }
    }
    if !end.is_empty() {
        boxes.push((end, digit + width(&end[1..])));
    }
    boxes
}

impl TableBar {
    /// The line, `width` wide, with `parts` from the left and the note at the
    /// right. The room for a note is always kept, so nothing moves when it comes.
    fn view(self, width: f32, parts: Vec<Part<'_>>) -> Element<'_, Message> {
        let note = |f: FromBefore| text_width(f.note(), style::size::SMALL, style::SANS);
        let note = note(FromBefore::Loading)
            .max(note(FromBefore::NotApplied))
            .max(note(FromBefore::Changed));
        let needed = parts.iter().filter(|p| p.needed);
        // The space before the note has a gap at both sides.
        let mut left = width - note - BAR_GAP - needed.map(|p| p.width + BAR_GAP).sum::<f32>();
        let mut bar = row![].spacing(BAR_GAP).align_y(Alignment::Center);
        if left >= 0.0 || self.from_before.is_none() {
            for part in parts {
                if !part.needed {
                    let after = left - part.width - BAR_GAP;
                    if after < 0.0 {
                        continue;
                    }
                    left = after;
                }
                bar = bar.push(part.view);
            }
        }
        let note = self.from_before.map(|(from_before, shown)| {
            text(from_before.note())
                .size(style::size::SMALL)
                .wrapping(text::Wrapping::None)
                .style(move |theme| style::faded(style::caution_text(theme), shown))
        });
        bar.push(space().width(Fill)).push(note).height(Fill).into()
    }
}

const EXPORT: &str = "Export…";

/// A button in that line, as wide as [`bar_button_width`].
fn bar_button(label: &str) -> button::Button<'_, Message> {
    button(text(label).size(style::size::BODY)).padding([3, 8])
}

fn bar_button_width(label: &str) -> f32 {
    text_width(label, style::size::BODY, style::SANS) + 16.0
}

/// What the line above the grid says of a result.
struct AboutResult {
    /// How many rows it has, when it can have any.
    rows: Option<String>,
    took: String,
}

/// The buttons for one of several results.
#[derive(Clone, Copy)]
struct ResultChoice {
    tab: TabId,
    count: usize,
    selected: usize,
}

impl ResultChoice {
    /// The results around the selected one that have a button in `room`. That one
    /// always has.
    fn around(self, room: f32) -> Range<usize> {
        let width = |i: usize| bar_button_width(&result_label(i)) + BAR_GAP;
        let mut left = room - width(self.selected);
        let mut takes = |i: usize| {
            let fits = width(i) <= left;
            if fits {
                left -= width(i);
            }
            fits
        };
        let mut shown = self.selected..self.selected + 1;
        loop {
            let before = shown.start > 0 && takes(shown.start - 1);
            shown.start -= usize::from(before);
            let after = shown.end < self.count && takes(shown.end);
            shown.end += usize::from(after);
            if !before && !after {
                return shown;
            }
        }
    }

    /// The line, `width` wide. The selected result and Export are always in it.
    /// `last` is what `about` says when its numbers have counted up: room is kept
    /// for that, so no button moves meanwhile.
    fn view<'a>(
        self,
        width: f32,
        about: AboutResult,
        last: &AboutResult,
        tips: &Tips,
    ) -> Element<'a, Message> {
        let wide = |s: &str, font| counted_width(s, font) + BAR_GAP;
        let rows_width = last.rows.as_deref().map_or(0.0, |s| wide(s, style::BOLD));
        let took_width = wide(&last.took, style::SANS);
        let export = match about.rows {
            Some(_) => bar_button_width(EXPORT) + BAR_GAP,
            None => 0.0,
        };
        // Also for the line between the buttons and the rest.
        let room = width - export - 1.0 - BAR_GAP;

        let all = self.around(room - rows_width - took_width);
        let all_fit = all.len() == self.count;
        // Steps to the others, and an "…" on both sides.
        let steps = ["«", "‹", "›", "»"].map(|s| bar_button_width(s) + BAR_GAP);
        let around = steps.iter().sum::<f32>() + 2.0 * wide("…", style::SANS);
        let room = if all_fit { room } else { room - around };
        // The time goes first when there is too little room, and then the end of
        // what is said about the rows.
        let selected = bar_button_width(&result_label(self.selected)) + BAR_GAP;
        let with_time = selected + rows_width + took_width <= room;
        let took_width = if with_time { took_width } else { 0.0 };
        let rows_width = rows_width.min((room - selected - took_width).max(0.0));
        let shown = match all_fit {
            true => all,
            false => self.around(room - rows_width - took_width),
        };

        let mut bar = row![].spacing(BAR_GAP).align_y(Alignment::Center);
        if !all_fit {
            // Before the results, so they stay under the mouse.
            let (before, after) = (shown.start > 0, shown.end < self.count);
            let step = |sign, says, goes: bool, to| {
                let step = bar_button(sign)
                    .style(style::secondary)
                    .on_press_maybe(goes.then_some(Message::SelectResult(self.tab, to)));
                tips.hint(step, Tip::new(says), Side::Below)
            };
            bar = bar
                .push(step("«", "First result", before, 0))
                .push(step(
                    "‹",
                    "Earlier results",
                    before,
                    shown.start.saturating_sub(1),
                ))
                .push(step("›", "Later results", after, shown.end))
                .push(step("»", "Last result", after, self.count - 1));
        }
        let dots = || text("…").style(style::weak_text);
        bar = bar.push((shown.start > 0).then(dots));
        for i in shown.clone() {
            let label = text(result_label(i)).size(style::size::BODY);
            bar = bar.push(
                button(label)
                    .style(style::toggle(i == self.selected))
                    .padding([3, 8])
                    .on_press(Message::SelectResult(self.tab, i)),
            );
        }
        bar = bar.push((shown.end < self.count).then(dots));
        bar = bar.push(rule::vertical(1));
        if let Some(rows) = about.rows {
            let room = (rows_width - BAR_GAP).max(0.0);
            let (words, cut) = shorten(&rows, room, style::size::BODY, style::BOLD);
            let words = text(words)
                .font(style::BOLD)
                .wrapping(text::Wrapping::None)
                .width(room);
            bar = bar.push(match cut {
                true => tips.hint(words, Tip::new(rows), Side::Below),
                false => Element::from(words),
            });
        }
        if with_time {
            let words = text(about.took).wrapping(text::Wrapping::None);
            let words = words.style(style::weak_text);
            bar = bar.push(words.width(took_width - BAR_GAP));
        }
        bar.push((export > 0.0).then(|| export_button(self.tab)))
            .height(Fill)
            .into()
    }
}

fn result_label(i: usize) -> String {
    format!("Result {}", i + 1)
}

fn export_button<'a>(tab: TabId) -> Element<'a, Message> {
    bar_button(EXPORT)
        .style(style::secondary)
        .on_press(Message::OpenExport(tab))
        .into()
}

fn query_results<'a>(
    app: &'a App,
    id: TabId,
    q: &'a QueryState,
    database: Option<&'a str>,
    sort: Option<Sort>,
    editable: bool,
    table: Option<TableBar>,
) -> Element<'a, Message> {
    let motion = app.motion;
    if !q.shows_rows() {
        if !q.shows_busy(motion.now) {
            return empty_grid();
        }
        // A big, calm "working" panel, so it is obvious the query runs.
        let elapsed = q.started.map(|s| s.elapsed()).unwrap_or_default();
        let pulse = motion.pulse(1400);
        let target = database
            .map(|d| format!("on {d}"))
            .unwrap_or_else(|| "without a default database".into());
        return center(
            column![
                anim::spinner(36.0, motion),
                text("Running query…").size(style::size::HEADING),
                text(format!("{:.1} s", elapsed.as_secs_f32()))
                    .size(style::size::TITLE)
                    .font(style::MONO),
                text(target)
                    .size(style::size::SMALL)
                    .style(move |t| style::faded(style::weak_text(t), 0.6 + 0.4 * pulse)),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .into();
    }

    // Everything below animates relative to the moment the query finished.
    let appear = motion.progress(q.finished, 350);
    let flash = 1.0 - motion.progress(q.finished, 1200);

    if let Some(e) = &q.error {
        let shake = motion.shake(q.finished, 500);
        let error_flash = 1.0 - motion.progress(q.finished, 900);
        return container(query_error::view(e, error_flash))
            .padding(iced::Padding {
                top: 0.0,
                bottom: 0.0,
                left: 8.0 + shake,
                right: 8.0 - shake,
            })
            .into();
    }
    let Some(rs) = q.selected_result() else {
        return text("No results yet. Run a query to see its results here.")
            .style(style::weak_text)
            .into();
    };

    let with_grid = move |bar: Element<'a, Message>| -> Element<'a, Message> {
        let bar = container(bar)
            .height(RESULT_BAR)
            .align_y(Alignment::Center)
            .padding([0, 6])
            .width(Fill)
            .style(style::flash(flash));

        // The grid fades in and rises a few pixels.
        let scroll = q.scroll;
        let selection = app.selection_block(id);
        let font = app.grid_font();
        let sorting = q.sort_takes_long(motion.now).then_some(motion);
        let tips = app.pane_tips();
        let grid = container(responsive(move |size| {
            result_grid(
                id,
                rs,
                q.columns(),
                scroll,
                sort,
                sorting,
                editable,
                selection.clone(),
                q.links(),
                font,
                size,
                &tips,
            )
        }))
        .padding(iced::Padding::ZERO.top(anim::lerp(10.0, 0.0, appear)))
        .style(style::fade_in(appear));

        column![bar, grid].spacing(4).into()
    };

    // `parts` can be asked for more than once: with every new width.
    let bar_of = move |parts: Box<dyn Fn() -> Vec<Part<'a>> + 'a>| -> Element<'a, Message> {
        match table {
            Some(table) => responsive(move |size| table.view(size.width, parts())).into(),
            None => row(parts().into_iter().map(|p| p.view))
                .spacing(BAR_GAP)
                .align_y(Alignment::Center)
                .into(),
        }
    };

    // The numbers count up from zero, which makes a fresh result stand out.
    let count = motion.progress(q.finished, 600);
    if q.shows_busy(motion.now) {
        let elapsed = q.started.map(|s| motion.now.saturating_duration_since(s));
        let elapsed = elapsed.unwrap_or_default();
        let since = |doing: &str| format!("{doing}… {:.1} s", elapsed.as_secs_f32());
        let doing = match &q.doing {
            // "0 rows" tells nothing.
            Doing::Export(export) if export.rows == 0 => since("exporting"),
            Doing::Export(export) => format!(
                "exporting… {} · {:.1} s",
                format::count(export.rows, "row"),
                elapsed.as_secs_f32()
            ),
            Doing::Reload { .. } => since("loading"),
            _ => since("loading more"),
        };
        // A table tab has all that was asked for.
        let part = if matches!(q.doing, Doing::Reload { .. }) {
            ""
        } else {
            "First "
        };
        let count = format!("{part}{}", format::count(rs.rows.len() as u64, "row"));
        let counts = matches!(&q.doing, Doing::Export(e) if e.rows > 0);
        return with_grid(bar_of(Box::new(move || {
            vec![
                Part {
                    width: 14.0,
                    needed: true,
                    view: anim::spinner(14.0, motion),
                },
                Part::text(count.clone(), true, true),
                if counts {
                    Part::counting(&doing)
                } else {
                    Part::text(doing.clone(), false, false)
                },
            ]
        })));
    }
    let about_more = app.about_more(id);
    let about = move |count: f32| {
        let rows = rs.has_rows().then(|| {
            // A part does not count up: more of it comes while scrolling. And
            // "0 rows" is wider than "1 row".
            let still = rs.truncated || rs.rows.len() == 1;
            let count = if still { 1.0 } else { count };
            let shown = (rs.rows.len() as f32 * count).round() as u64;
            let rows = format::count(shown, "row");
            if rs.truncated {
                format!("First {rows}{about_more}")
            } else {
                rows
            }
        });
        let took = (rs.elapsed.as_millis() as f32 * count).round() as u64;
        let took = format!("{took} ms");
        AboutResult { rows, took }
    };
    if q.results.len() > 1 {
        let choice = ResultChoice {
            tab: id,
            count: q.results.len(),
            selected: q.selected.min(q.results.len() - 1),
        };
        let tips = app.pane_tips();
        let bar = responsive(move |size| choice.view(size.width, about(count), &about(1.0), &tips));
        return with_grid(bar.into());
    }
    let in_table = table.and_then(|t| t.in_table).filter(|_| rs.has_rows());
    let in_table = in_table.map(|n| format!("· ≈ {} in table", format::thousands(n)));
    with_grid(bar_of(Box::new(move || {
        let AboutResult { rows, took } = about(count);
        let has_rows = rows.is_some();
        let mut parts = Vec::new();
        parts.extend(rows.map(|s| Part::text(s, true, true)));
        parts.extend(in_table.clone().map(|s| Part::text(s, false, true)));
        parts.push(Part::text(took, false, false));
        parts.extend(has_rows.then(|| Part {
            width: bar_button_width(EXPORT),
            needed: true,
            view: export_button(id),
        }));
        parts
    })))
}

// ---------------------------------------------------------------------------
// Structure
// ---------------------------------------------------------------------------

fn structure_tab<'a>(
    app: &'a App,
    id: TabId,
    conn: ConnId,
    t: &'a StructureTab,
) -> Element<'a, Message> {
    let motion = app.motion;
    let s = match &t.structure {
        Load::Idle | Load::Loading => {
            return center(
                column![
                    anim::spinner(32.0, motion),
                    text(format!("Loading structure of {}.{}…", t.database, t.table)),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .into();
        }
        Load::Failed(e) => {
            let shake = motion.shake(t.loaded, 500);
            return container(
                container(text(e).style(style::error_text))
                    .padding(8)
                    .width(Fill)
                    .style(style::error_box(1.0 - motion.progress(t.loaded, 900))),
            )
            .padding(iced::Padding {
                top: 0.0,
                bottom: 0.0,
                left: 8.0 + shake,
                right: 8.0 - shake,
            })
            .into();
        }
        Load::Ready(s) => s,
    };

    let views = row([
        ("Columns", StructureView::Columns),
        ("Indexes", StructureView::Indexes),
        ("DDL", StructureView::Ddl),
        ("Info", StructureView::Info),
    ]
    .into_iter()
    .map(|(label, view)| {
        button(label)
            .style(style::toggle(t.view == view))
            .on_press(Message::StructureView(id, view))
            .into()
    }))
    .spacing(4);

    let body: Element<'_, Message> = match t.view {
        StructureView::Columns => {
            let most = app.pointer.bounds().height;
            t.columns.view(id, &s.columns, t.scrolled, most)
        }
        StructureView::Indexes => {
            let columns = [
                table::column(header("Index"), |x: &IndexInfo| {
                    text(&x.name).font(style::BOLD)
                }),
                table::column(header("Unique"), |x: &IndexInfo| {
                    text(if x.unique { "✔" } else { "" })
                }),
                table::column(header("Type"), |x: &IndexInfo| text(&x.index_type)),
                table::column(header("Columns"), |x: &IndexInfo| {
                    text(x.columns.join(", ")).font(style::MONO)
                }),
            ];
            scrollable(table(columns, &s.indexes).padding_x(10).padding_y(5))
                .height(Fill)
                .into()
        }
        StructureView::Ddl => column![
            copy_button(app, CopyTarget::Ddl(id), "Copy DDL", Message::CopyDdl(id)),
            filling(
                text_editor(&t.ddl)
                    .on_action(move |action| Message::Ddl(id, action))
                    .font(style::MONO)
                    .size(style::size::BODY)
                    .height(Fill)
                    .highlight_with::<SqlHighlighter>(
                        highlight::Settings {
                            dialect: app.dialect(conn),
                            colours: highlight::Colours::of_new(&s.ddl),
                        },
                        highlight::format,
                    ),
                t.ddl.fill(),
                move |fill| Message::GoOnFilling(FillTarget::Ddl(id), fill),
            ),
        ]
        .spacing(6)
        .into(),
        StructureView::Info => info_view(app, id, t),
    };

    // Switching views (and the first load) fades the content in.
    let appear = motion.progress(t.loaded, 300);
    let body = container(body)
        .padding(iced::Padding::ZERO.top(anim::lerp(8.0, 0.0, appear)))
        .style(style::fade_in(appear));

    column![views, rule::horizontal(1), body].spacing(6).into()
}

const INFO_LABEL_WIDTH: f32 = 170.0;

/// A table's properties, and its exact row count on request.
fn info_view<'a>(app: &'a App, id: TabId, t: &'a StructureTab) -> Element<'a, Message> {
    let p = match &t.props {
        Load::Idle | Load::Loading => {
            return row![anim::spinner(16.0, app.motion), text("Loading properties…")]
                .spacing(8)
                .align_y(Alignment::Center)
                .into();
        }
        Load::Failed(e) => return text(format!("✖ {e}")).style(style::error_text).into(),
        Load::Ready(p) => p,
    };
    let dash = || "—".to_string();
    let size = |n: Option<u64>| n.map(format::human_size).unwrap_or_else(dash);
    let opt = |s: &Option<String>| s.clone().filter(|s| !s.is_empty()).unwrap_or_else(dash);
    let estimate = p
        .rows_estimate
        .map(|n| format!("≈ {} (estimate)", format::thousands(n)))
        .unwrap_or_else(dash);
    let props: Vec<(&str, String)> = vec![
        (
            "Type",
            match p.kind {
                TableKind::Table => "Table",
                TableKind::View => "View",
                TableKind::SystemView => "System view",
            }
            .to_string(),
        ),
        ("Rows", estimate),
        ("Data size", size(p.data_length)),
        ("Index size", size(p.index_length)),
        ("Average row", size(p.avg_row_length)),
        (
            "Next auto increment",
            p.auto_increment.map(|n| n.to_string()).unwrap_or_else(dash),
        ),
        ("Engine", opt(&p.engine)),
        ("Row format", opt(&p.row_format)),
        ("Collation", opt(&p.collation)),
        ("Created", opt(&p.created)),
        ("Last updated", opt(&p.updated)),
        (
            "Comment",
            if p.comment.is_empty() {
                dash()
            } else {
                p.comment.clone()
            },
        ),
    ];
    let as_text = props
        .iter()
        .map(|(k, v)| format!("{k}\t{v}"))
        .collect::<Vec<_>>()
        .join("\n");

    // The rows line has the estimate, then the count on request.
    let count: Element<'a, Message> = match &t.count {
        CountState::Idle => button(text("Count exactly").size(style::size::SMALL))
            .style(style::secondary)
            .padding([2, 8])
            .on_press(Message::CountRows(id))
            .into(),
        CountState::Counting => row![
            anim::spinner(12.0, app.motion),
            text("Counting…")
                .size(style::size::SMALL)
                .style(style::weak_text),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into(),
        CountState::Done { rows, at } => row![
            text(format!("{} (counted at {at})", format::thousands(*rows))).font(style::BOLD),
            button(text("Count again").size(style::size::SMALL))
                .style(style::secondary)
                .padding([2, 8])
                .on_press(Message::CountRows(id)),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
        CountState::Failed(e) => row![
            text(format!("✖ {e}")).style(style::error_text),
            button(text("Try again").size(style::size::SMALL))
                .style(style::secondary)
                .padding([2, 8])
                .on_press(Message::CountRows(id)),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
    };

    // The rows line gets the count next to the estimate.
    let mut count = Some(count);
    let mut list = column![].spacing(10);
    for (name, value) in props {
        let weak = value == "—";
        let mut shown = row![if weak {
            text(value).style(style::weak_text)
        } else {
            text(value)
        }]
        .spacing(12)
        .align_y(Alignment::Center);
        if name == "Rows"
            && let Some(count) = count.take()
        {
            shown = shown.push(count);
        }
        list = list.push(
            row![
                text(name).style(style::weak_text).width(INFO_LABEL_WIDTH),
                shown,
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    column![
        button(text("Copy all").size(style::size::SMALL))
            .style(style::secondary)
            .padding([2, 8])
            .on_press(Message::Copy(as_text, "Table properties".into())),
        scrollable(list.padding(iced::Padding::ZERO.right(12))).height(Fill),
    ]
    .spacing(10)
    .into()
}

fn header<'a>(label: &'a str) -> Element<'a, Message> {
    text(label).font(style::BOLD).into()
}

#[cfg(test)]
mod tests {
    use iced::keyboard::{Key, Modifiers, key};
    use iced::widget::text_editor::{Binding, KeyPress, Status};

    use super::{digit_boxes, editor_binding};

    fn press(named: key::Named, modifiers: Modifiers) -> KeyPress {
        KeyPress {
            status: Status::Focused { is_hovered: false },
            ..unfocused(named, modifiers)
        }
    }

    fn unfocused(named: key::Named, modifiers: Modifiers) -> KeyPress {
        KeyPress {
            key: Key::Named(named),
            modified_key: Key::Named(named),
            physical_key: key::Physical::Code(key::Code::Tab),
            modifiers,
            text: Some("\t".into()),
            status: Status::Active,
        }
    }

    #[test]
    fn numbers_that_count_do_not_move_what_is_beside_them() {
        let boxes = digit_boxes("exporting… 1,111 rows · 12.5 s");
        let words: Vec<_> = boxes.iter().map(|(words, _)| *words).collect();
        let expected = [
            "exporting… ",
            "1",
            ",",
            "1",
            "1",
            "1",
            " rows · ",
            "1",
            "2",
            ".",
            "5 s",
        ];
        assert_eq!(words, expected);
        let widths = |s| -> Vec<f32> { digit_boxes(s).iter().map(|(_, w)| *w).collect() };
        assert_eq!(
            widths("exporting… 1,111 rows · 12.5 s"),
            widths("exporting… 8,406 rows · 48.1 s")
        );
    }

    #[test]
    fn tab_in_the_editor_indents_four_spaces() {
        let binding = editor_binding(1, None, press(key::Named::Tab, Modifiers::empty()));
        let Some(Binding::Sequence(steps)) = binding else {
            panic!("not a sequence: {binding:?}");
        };
        assert_eq!(steps.len(), 4);
        assert!(steps.iter().all(|b| matches!(b, Binding::Insert(' '))));
    }

    /// iced asks the binding for every key press, also without focus.
    #[test]
    fn tab_is_left_to_the_app_when_the_editor_has_no_focus() {
        let binding = editor_binding(1, None, unfocused(key::Named::Tab, Modifiers::empty()));
        assert!(binding.is_none(), "{binding:?}");
    }

    #[test]
    fn shift_tab_is_left_to_the_app() {
        let binding = editor_binding(1, None, press(key::Named::Tab, Modifiers::SHIFT));
        assert!(binding.is_none(), "{binding:?}");
    }
}
