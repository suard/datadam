//! The look of the window to find a saved query.

use iced::keyboard::{Modifiers, key::Named};
use iced::widget::{
    button, column, container, hover, mouse_area, row, rule, space, stack, text, text_input,
};
use iced::{Alignment, Border, Element, Fill, Theme};

use super::finding::{
    Choices, Doing, Elsewhere, FindMessage, FindStep, Finding, ROW_HEIGHT, Standing, find_input_id,
    visible_rows,
};
use super::view::{choices, failed, named, title};
use super::{SavedQueryMessage, is_name, is_too_long, query_name_id};
use crate::app::{App, Load, Message};
use crate::ui::driver_icon::driver_icon;
use crate::ui::place::{line, mode_sign, one_line};
use crate::ui::text_width::{shorten, shorten_middle};
use crate::ui::{anim, focus, style};
use datadam_core::domain::{DriverKind, MAX_QUERY_NAME, SavedQuery};

const WIDTH: f32 = 680.0;
const PADDING: f32 = 12.0;
const ROOM: f32 = WIDTH - 2.0 * PADDING;
const SPACING: f32 = 8.0;
/// The width of the columns with the connection and the database.
const CONNECTION: f32 = 190.0;
const DATABASE: f32 = 120.0;
/// The icon, the scrollbar and the padding of a row.
const BESIDE: f32 = 60.0;
const NAME: f32 = ROOM - CONNECTION - DATABASE - BESIDE;
/// The lines of the SQL below the list.
const LINES: usize = 5;
const LINE_HEIGHT: f32 = 16.0;
/// The most of it that is read for that.
const READ: usize = 600;

/// The key that macOS calls Cmd.
const COMMAND: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

fn send(message: FindMessage) -> Message {
    Message::SavedQueries(SavedQueryMessage::Finding(message))
}

pub(crate) fn finding<'a>(app: &'a App, finding: &'a Finding) -> Element<'a, Message> {
    match &finding.doing {
        Doing::Finding => list(app, finding),
        Doing::Elsewhere(elsewhere) => connections(app, elsewhere),
        Doing::Renaming {
            name,
            problem,
            saving,
            ..
        } => rename(app, name, problem.as_deref(), saving.is_some()),
        Doing::Deleting(id) => {
            let query = finding.chosen().filter(|query| query.id == *id);
            delete(app, query)
        }
    }
}

fn list<'a>(app: &'a App, finding: &'a Finding) -> Element<'a, Message> {
    let list = &finding.list;
    let (rows, note) = match &finding.queries {
        Load::Ready(queries) if queries.is_empty() => (
            Vec::new(),
            Some(text(format!(
                "There are no saved queries yet. Press {COMMAND}+S in an SQL tab to save its query."
            ))),
        ),
        Load::Ready(_) if list.found.is_empty() => {
            (Vec::new(), Some(text("No saved query has all of this.")))
        }
        Load::Ready(queries) => {
            let row = |at: usize| query_row(app, &queries[at]);
            (rows(app, list, row), None)
        }
        Load::Failed(e) => (
            Vec::new(),
            Some(failed(
                &format!("The saved queries could not be read: {e}"),
                ROOM,
            )),
        ),
        Load::Idle | Load::Loading => (Vec::new(), Some(text("Reading…"))),
    };
    let chosen = finding.chosen();
    let open = chosen.map(|_| send(FindMessage::Open));
    let of_chosen = |message| chosen.map(|_| send(message));
    let buttons = row![
        press("Open", style::primary, open.clone()),
        press(
            "Open on another connection…",
            style::secondary,
            of_chosen(FindMessage::OpenElsewhere)
        ),
        space().width(Fill),
        press("Rename…", style::secondary, of_chosen(FindMessage::Rename)),
        press("Delete…", style::secondary, of_chosen(FindMessage::Delete)),
    ]
    .spacing(SPACING);
    let hint = format!("Enter: open    {COMMAND}+Enter: open on another connection");
    let content = column![
        title("Saved queries".into()),
        search("Search by name, connection or database", list),
        rows_or(app, list, rows, note),
        rule::horizontal(1),
        preview(chosen),
        buttons,
        text(hint).size(style::size::SMALL).style(style::weak_text),
    ];
    // While the list is not there yet, Enter waits for it.
    let enter = match finding.queries {
        Load::Loading => Some(send(FindMessage::Open)),
        _ => open,
    };
    window(content, enter, Some(FindMessage::OpenElsewhere))
}

/// A list with a field above it. What `enter` does is for the chosen row, wherever
/// the keyboard is, except on another button.
fn window<'a>(
    content: iced::widget::Column<'a, Message>,
    enter: Option<Message>,
    with_command: Option<FindMessage>,
) -> Element<'a, Message> {
    let content = container(content.spacing(SPACING))
        .padding(PADDING)
        .width(WIDTH)
        .style(style::popup);
    focus::keys_first(focus::scope(content, enter), move |key, modifiers| {
        let step = match key {
            Named::ArrowUp => FindStep::Up,
            Named::ArrowDown => FindStep::Down,
            Named::PageUp => FindStep::PageUp,
            Named::PageDown => FindStep::PageDown,
            Named::Enter if modifiers == Modifiers::COMMAND => {
                return with_command.clone().map(send);
            }
            _ => return None,
        };
        modifiers.is_empty().then(|| send(FindMessage::Move(step)))
    })
}

fn search<'a>(hint: &'a str, list: &'a Choices) -> Element<'a, Message> {
    text_input(hint, &list.typed)
        .id(find_input_id())
        .on_input(|typed| send(FindMessage::Typed(typed)))
        .into()
}

fn press<'a>(
    label: &'a str,
    look: fn(&Theme, button::Status) -> button::Style,
    message: Option<Message>,
) -> Element<'a, Message> {
    focus::button(
        button(label).style(look).on_press_maybe(message.clone()),
        message,
    )
}

/// The rows in view.
fn rows<'a>(
    app: &'a App,
    list: &'a Choices,
    row: impl Fn(usize) -> Element<'a, Message>,
) -> Vec<Element<'a, Message>> {
    let visible = visible_rows(app.pointer.bounds().height);
    let found = list.found.iter().enumerate();
    let found = found.skip(list.first()).take(visible);
    found
        .map(|(i, at)| {
            let chosen = if i == list.chosen { 1.0 } else { 0.0 };
            let content = container(row(*at))
                .padding([0, 6])
                .height(ROW_HEIGHT)
                .width(Fill)
                .align_y(Alignment::Center)
                .style(style::selected_row(chosen));
            let lit = container(space()).width(Fill).height(Fill);
            mouse_area(hover(content, lit.style(style::lit_row)))
                .on_press(send(FindMessage::Choose(i)))
                .on_double_click(send(FindMessage::Open))
                .into()
        })
        .collect()
}

/// As high as all rows that fit, so that the window stays as it is while typing.
fn rows_or<'a>(
    app: &App,
    list: &Choices,
    rows: Vec<Element<'a, Message>>,
    note: Option<text::Text<'a>>,
) -> Element<'a, Message> {
    let visible = visible_rows(app.pointer.bounds().height);
    let height = visible as f32 * ROW_HEIGHT;
    let content: Element<'a, Message> = match note {
        Some(note) => container(note).padding(6).into(),
        None => {
            let rows = stack![column(rows), scroll_bar(list, visible)];
            mouse_area(rows)
                .on_scroll(|delta| send(FindMessage::Scroll(delta)))
                .into()
        }
    };
    container(content).width(Fill).height(height).into()
}

/// Where in the list the rows in view are.
fn scroll_bar<'a>(list: &Choices, visible: usize) -> Element<'a, Message> {
    let len = list.found.len();
    if len <= visible {
        return space().into();
    }
    let room = ROW_HEIGHT * visible as f32;
    let height = (room * visible as f32 / len as f32).max(20.0);
    let above = (room - height) * list.first() as f32 / (len - visible) as f32;
    let bar = container(space().width(3).height(height)).style(|theme: &Theme| {
        let color = theme.extended_palette().background.strong.color;
        container::Style::default()
            .background(color)
            .border(Border::default().rounded(2))
    });
    row![
        space().width(Fill),
        column![space().height(above), bar],
        space().width(1),
    ]
    .into()
}

fn cell<'a>(s: &str, room: f32) -> text::Text<'a> {
    let size = style::size::BODY;
    let (shown, _) = shorten(&one_line(s), room, size, style::SANS);
    line(shown, size, style::SANS)
}

/// Names of connections often differ at the end.
fn connection_cell<'a>(s: &str, room: f32) -> text::Text<'a> {
    let size = style::size::BODY;
    let (shown, _) = shorten_middle(&one_line(s), 1, room, size, style::SANS);
    line(shown, size, style::SANS)
}

fn cells<'a>(
    driver: DriverKind,
    name: text::Text<'a>,
    connection: Element<'a, Message>,
    last: text::Text<'a>,
) -> Element<'a, Message> {
    row![
        driver_icon(driver),
        container(name).width(Fill).clip(true),
        container(connection).width(CONNECTION).clip(true),
        container(last.style(style::weak_text))
            .width(DATABASE)
            .clip(true),
    ]
    .spacing(SPACING)
    .align_y(Alignment::Center)
    .into()
}

fn query_row<'a>(app: &'a App, query: &'a SavedQuery) -> Element<'a, Message> {
    /// For a sign or a word after the name.
    const SIGN: f32 = 24.0;
    const WORD: f32 = 70.0;
    let word = |s| text(s).size(style::size::SMALL).style(style::error_text);
    let (name, room, after) = match app.standing(query) {
        Standing::Here(mode) => (app.conn_name(query.conn), SIGN, mode_sign(mode)),
        Standing::Deleted => (query.conn_name.clone(), WORD, Some(word("deleted"))),
        Standing::Unknown => (query.conn_name.clone(), WORD, Some(word("not found"))),
    };
    let connection = row![connection_cell(&name, CONNECTION - room), after]
        .spacing(6)
        .align_y(Alignment::Center);
    let database = query.database.as_deref().unwrap_or_default();
    cells(
        query.driver,
        cell(&query.name, NAME),
        connection.into(),
        cell(database, DATABASE),
    )
}

/// The first lines of the SQL.
fn preview<'a>(query: Option<&SavedQuery>) -> Element<'a, Message> {
    let start: String = query.map_or(String::new(), |q| q.sql.chars().take(READ).collect());
    let lines: Vec<String> = start
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(LINES)
        .map(|line| one_line(&line.replace('\t', "  ")))
        .collect();
    let sql = text(lines.join("\n"))
        .font(style::MONO)
        .size(style::size::SMALL)
        .line_height(text::LineHeight::Absolute(LINE_HEIGHT.into()))
        .wrapping(text::Wrapping::None);
    container(sql)
        .width(Fill)
        .height(LINES as f32 * LINE_HEIGHT)
        .clip(true)
        .into()
}

/// The other connections to open a query on.
fn connections<'a>(app: &'a App, elsewhere: &'a Elsewhere) -> Element<'a, Message> {
    let list = &elsewhere.list;
    let connection = |at: usize| match app.config.get(elsewhere.conns[at]) {
        Some(config) => cells(
            config.driver,
            connection_cell(&config.display_name(), NAME),
            row![
                connection_cell(&config.address(), CONNECTION - 24.0),
                mode_sign(config.mode)
            ]
            .spacing(6)
            .into(),
            cell(config.driver.label(), DATABASE),
        ),
        None => space().into(),
    };
    let note = if elsewhere.conns.is_empty() {
        Some(text("There is no other connection."))
    } else if list.found.is_empty() {
        Some(text("No other connection has all of this."))
    } else {
        None
    };
    let open = list.at().map(|_| send(FindMessage::Open));
    let why = elsewhere
        .why
        .unwrap_or("The query keeps its own connection: saving it there only changes its text.");
    let content = column![
        title("Open on another connection".into()),
        named(&elsewhere.query.name, ROOM).font(style::BOLD),
        text(why).style(style::weak_text),
        search("Search by name or server", list),
        rows_or(app, list, rows(app, list, connection), note),
        row![
            space().width(Fill),
            press("Open", style::primary, open.clone()),
            press("Back", style::secondary, Some(send(FindMessage::Back))),
        ]
        .spacing(SPACING),
    ];
    window(content, open, None)
}

fn rename<'a>(
    app: &'a App,
    name: &'a str,
    problem: Option<&str>,
    busy: bool,
) -> Element<'a, Message> {
    let problem = match is_too_long(name) {
        true => Some(format!("A name has at most {MAX_QUERY_NAME} characters.")),
        false => problem.map(str::to_string),
    };
    let save = (is_name(name) && !busy).then(|| send(FindMessage::SaveRename));
    let cancel = (!busy).then(|| send(FindMessage::Back));
    let content = column![
        title("Rename the saved query".into()),
        text_input("Name of the query", name)
            .id(query_name_id())
            .on_input_maybe((!busy).then_some(|name| send(FindMessage::RenameTo(name)))),
        problem.map(|problem| failed(&problem, ROOM)),
        row![
            busy.then(|| anim::spinner(14.0, app.motion)),
            space().width(Fill),
            press("Rename", style::primary, save.clone()),
            press("Cancel", style::secondary, cancel),
        ]
        .spacing(SPACING),
    ];
    let content = container(content.spacing(10))
        .padding(PADDING)
        .width(WIDTH)
        .style(style::popup);
    focus::scope(content, save)
}

fn delete<'a>(app: &'a App, query: Option<&SavedQuery>) -> Element<'a, Message> {
    let name = query.map_or("", |query| &query.name);
    let connection = query.map_or(String::new(), |query| match app.standing(query) {
        Standing::Here(_) => app.conn_name(query.conn),
        Standing::Deleted | Standing::Unknown => query.conn_name.clone(),
    });
    let body = column![
        title("Delete the saved query?".into()),
        named(name, ROOM).font(style::BOLD),
        named(&format!("Saved for {connection}."), ROOM),
        text("This can't be undone. A tab that has it open keeps its text.")
            .style(style::weak_text),
    ]
    .spacing(10);
    let now = SavedQueryMessage::Finding(FindMessage::DeleteNow);
    let back = SavedQueryMessage::Finding(FindMessage::Back);
    choices(app, body.into(), [("Delete", now)], back)
}
