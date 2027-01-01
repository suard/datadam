//! The questions that wait for an answer, each over the rest of the window. What
//! they share is in `question.rs`.

use iced::widget::{button, column, container, row, space, text};
use iced::{Alignment, Element, Fill};

use super::question::{QUESTION_PADDING, caution_note, on_table, question};
use super::{anim, focus, place, style, widgets};
use crate::app::{App, Message, PendingDiscard, PendingRun};
use datadam_core::domain::ConnectionMode;

/// Asks for a password the keychain could not provide.
pub(super) fn password_prompt(prompt: &crate::app::PasswordPrompt) -> Element<'_, Message> {
    let content = column![
        text(format!("Password for {}", prompt.name))
            .size(style::size::TITLE)
            .font(style::BOLD),
        text(&prompt.reason).style(style::weak_text),
        widgets::enter_once(
            iced::widget::text_input("Password", &prompt.input)
                .id(crate::app::password_prompt_id())
                .secure(true)
                .on_input(Message::PromptInput)
                .on_submit(Message::PromptSubmit),
        ),
        row![
            space().width(Fill),
            button("Connect")
                .style(style::primary)
                .on_press(Message::PromptSubmit),
            button("Cancel")
                .style(style::secondary)
                .on_press(Message::PromptCancel),
        ]
        .spacing(8),
    ]
    .spacing(10);
    container(content)
        .padding(16)
        .width(420)
        .style(style::popup)
        .into()
}

/// Asks before a row is deleted.
pub(super) fn confirm_delete<'a>(
    app: &'a App,
    key: &'a datadam_core::domain::RowKey,
) -> Element<'a, Message> {
    const WIDTH: f32 = 420.0;
    let room = WIDTH - 2.0 * QUESTION_PADDING;
    let tab = app
        .confirm_delete
        .as_ref()
        .and_then(|(tab, ..)| app.tab(*tab));
    let sentence = tab.map(|tab| {
        let row = format!("Row {}", key.label());
        let row = place::limited(&row, 2, room, style::size::BODY, style::SANS);
        on_table(app, tab, vec![row, text("will be deleted from")], WIDTH)
    });
    let cautious = tab.is_some_and(|t| app.mode(t.conn) == ConnectionMode::Cautious);
    let busy = app.deleting.is_some();
    let delete_label: Element<'a, Message> = if busy {
        row![anim::spinner(14.0, app.motion), text("Deleting…")]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    } else {
        text("Delete").into()
    };
    let body = column![
        text("Delete row?")
            .size(style::size::TITLE)
            .font(style::BOLD),
        anim::progress_line(busy, app.motion),
        sentence,
        cautious.then(|| caution_note("This changes data.".into())),
        text("This can't be undone.").style(style::weak_text),
    ]
    .spacing(10);
    let buttons = row![
        space().width(Fill),
        button(delete_label)
            .style(if cautious {
                style::caution_button
            } else {
                style::danger
            })
            .on_press_maybe((!busy).then_some(Message::ConfirmDelete)),
        // The server may never answer.
        button(if busy { "Close" } else { "Cancel" })
            .style(style::secondary)
            .on_press(Message::CancelDelete),
    ]
    .spacing(8);
    question(app, body.into(), buttons.into(), WIDTH)
}

/// How many writing statements the run confirmation lists.
const CONFIRM_RUN_SHOWN: usize = 5;

/// Asks before SQL runs that changes data on a cautious connection, or that
/// has an `UPDATE` or `DELETE` without a `WHERE` (on any connection).
pub(super) fn confirm_run<'a>(app: &'a App, run: &'a PendingRun) -> Element<'a, Message> {
    const WIDTH: f32 = 560.0;
    let unbounded = !run.unbounded.is_empty();
    let title = if unbounded {
        "Change every row?"
    } else {
        "Change data?"
    };
    let room = WIDTH - 2.0 * QUESTION_PADDING;
    let mut content = column![
        text(title).size(style::size::TITLE).font(style::BOLD),
        place::on_connection(
            vec![place::limited(
                &app.run_target(run),
                2,
                room,
                style::size::BODY,
                style::SANS,
            )],
            app.named(run.conn),
            "",
            room,
        ),
    ]
    .spacing(10);
    if unbounded {
        let note = match run.unbounded.len() {
            1 => "No WHERE: this statement changes or deletes every row in its table.".to_string(),
            _ => {
                "No WHERE: these statements change or delete every row in their table.".to_string()
            }
        };
        content = content
            .push(caution_note(note))
            .push(statement_list(&run.unbounded));
    }
    // A cautious connection lists the writing statements unless they are all in
    // the list above already. On a normal connection `writes` holds only the
    // unbounded ones.
    if app.mode(run.conn) == ConnectionMode::Cautious {
        content = content.push(caution_note("You are about to change data.".into()));
        if run.writes.len() > run.unbounded.len() {
            let count = match run.writes.len() {
                1 => "This statement may change data:".to_string(),
                n => format!("These {n} statements may change data:"),
            };
            content = content.push(text(count)).push(statement_list(&run.writes));
        }
    }
    let buttons = row![
        space().width(Fill),
        button("Run anyway")
            .style(style::caution_button)
            .on_press(Message::ConfirmRun),
        button("Cancel")
            .style(style::secondary)
            .on_press(Message::CancelRun),
    ]
    .spacing(8);
    question(app, content.into(), buttons.into(), WIDTH)
}

/// SQL statements on one line each, the first `CONFIRM_RUN_SHOWN` of them.
fn statement_list<'a>(statements: &'a [String]) -> Element<'a, Message> {
    let mut list = column![].spacing(4);
    for stmt in statements.iter().take(CONFIRM_RUN_SHOWN) {
        list = list.push(
            text(crate::app::one_line(stmt, 90))
                .font(style::MONO)
                .size(style::size::SMALL),
        );
    }
    if statements.len() > CONFIRM_RUN_SHOWN {
        list = list.push(
            text(format!(
                "… and {} more",
                statements.len() - CONFIRM_RUN_SHOWN
            ))
            .size(style::size::SMALL)
            .style(style::weak_text),
        );
    }
    container(list)
        .padding(8)
        .width(Fill)
        .style(style::pane)
        .into()
}

/// Asks before closing a tab, disconnecting, deleting or changing a connection,
/// quitting or restarting rolls back open transactions.
pub(super) fn confirm_discard<'a>(app: &'a App, what: PendingDiscard) -> Element<'a, Message> {
    let tabs = app.open_transactions(what);
    let (title, roll_back, action) = match what {
        PendingDiscard::CloseTab(_) => ("Close the tab?", "Roll back and close", "Close"),
        PendingDiscard::Disconnect(_) => ("Disconnect?", "Roll back and disconnect", "Disconnect"),
        PendingDiscard::Delete(_) => ("Delete the connection?", "Roll back and delete", "Delete"),
        PendingDiscard::Save(_) => ("Save the changes?", "Roll back and save", "Save"),
        PendingDiscard::Quit => ("Quit Datadam?", "Roll back and quit", "Quit"),
        PendingDiscard::Restart => ("Restart Datadam?", "Roll back and restart", "Restart"),
    };
    // A name can be one very long word.
    let breaking = |line: String| text(line).wrapping(text::Wrapping::WordOrGlyph);
    let mut body = column![text(title).size(style::size::TITLE).font(style::BOLD)].spacing(10);
    // What happens, where the title does not say it all.
    match what {
        PendingDiscard::Delete(id) => {
            body = body.push(breaking(format!(
                "The connection {} is deleted and its tabs are closed.",
                app.conn_name(id)
            )));
        }
        PendingDiscard::Save(id) => {
            body = body.push(breaking(format!(
                "Saving disconnects from {}: the changes need a new connection.",
                app.conn_name(id)
            )));
        }
        _ => {}
    }
    let note = match tabs.len() {
        // The last one ended while the question was open.
        0 => None,
        1 => Some(
            "A transaction is still open. Its changes are lost unless you commit first.".into(),
        ),
        n => Some(format!(
            "{n} transactions are still open. Their changes are lost unless you commit first."
        )),
    };
    let action = if note.is_some() { roll_back } else { action };
    if let Some(note) = note {
        let mut list = column![].spacing(4);
        for t in tabs.iter().filter_map(|id| app.tab(*id)) {
            let statements = match &t.kind {
                crate::app::TabKind::Sql(s) => s.tx.statements,
                _ => 0,
            };
            let count = match statements {
                1 => "1 statement".to_string(),
                n => format!("{n} statements"),
            };
            let line = format!("{} · {count}", app.tab_label(t));
            list = list.push(breaking(line).size(style::size::SMALL));
        }
        let list = container(list).padding(8).width(Fill).style(style::pane);
        body = body.push(caution_note(note)).push(list);
    }
    let buttons = row![
        space().width(Fill),
        focus::button(
            button(action)
                .style(style::caution_button)
                .on_press(Message::ConfirmDiscard),
            Some(Message::ConfirmDiscard),
        ),
        // Enter by habit must not lose work.
        focus::default_button(
            button("Cancel")
                .style(style::secondary)
                .on_press(Message::CancelDiscard),
            Message::CancelDiscard,
        ),
    ]
    .spacing(8);
    // The body is one child, so that the buttons keep their focus when the
    // warning goes away: widget state goes by position.
    let dialog = container(column![body, buttons].spacing(10))
        .padding(16)
        .width(560)
        .style(style::popup);
    focus::question(dialog, app.questions_asked)
}

/// Says what quitting, or a restart for an update, waits for.
pub(super) fn finishing_export(app: &App) -> Element<'_, Message> {
    /// Enter that was held for the question before this must not press the
    /// button, so this is another one than all questions.
    const NUMBER: u64 = u64::MAX;
    let line = row![
        anim::spinner(16.0, app.motion),
        text("Finishing export…").font(style::BOLD),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let quit = focus::button(
        button("Quit anyway")
            .style(style::secondary)
            .on_press(Message::QuitAnyway),
        Some(Message::QuitAnyway),
    );
    let dialog = container(column![line, row![space().width(Fill), quit]].spacing(16))
        .padding(16)
        .width(320)
        .style(style::popup);
    focus::question(dialog, NUMBER)
}
