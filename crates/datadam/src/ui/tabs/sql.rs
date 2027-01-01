//! The SQL editor of a tab.

use iced::keyboard::{Key, Modifiers, key};
use iced::widget::text_editor::{Binding, KeyPress};
use iced::widget::{button, column, container, pane_grid, row, rule, text, text_editor};
use iced::{Alignment, Element, Fill};

use super::result::query_results;
use super::{above, busy_label, outdated_line};
use crate::app::{
    ActivePane, App, CompletionMessage, ConnState, ConnStatus, DbChoice, Doing, FillTarget,
    Message, OpenCompletion, SqlPane, SqlTab, loaded_before,
};
use crate::ui::anim::{self, Motion};
use crate::ui::caret_popup::{Popup, caret_popup};
use crate::ui::fill::filling;
use crate::ui::highlight::{self, SqlHighlighter};
use crate::ui::long_pick_list::long_pick_list;
use crate::ui::pane_click::{keep_panes, pane_click};
use crate::ui::text_width::text_width;
use crate::ui::tip::{Side, Tip, Tips};
use crate::ui::{completion, style};
use crate::worker::TabId;
use datadam_core::domain::{ConnectionMode, Dialect};
use datadam_core::usecase::transaction::CommitMode;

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

pub(super) fn sql_tab<'a>(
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
pub(in crate::ui) fn completion_key(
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
pub(in crate::ui) fn undo_key(press: &KeyPress) -> Option<bool> {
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
pub(in crate::ui) fn with_suggestions<'a>(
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

#[cfg(test)]
mod tests {
    use iced::keyboard::{Key, Modifiers, key};
    use iced::widget::text_editor::{Binding, KeyPress, Status};

    use super::editor_binding;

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
