//! The view: what is where in the window, and what lies over it.

pub mod anim;
pub mod below;
pub mod caret_popup;
pub mod clause_input;
pub(crate) mod column_list;
pub mod completion;
pub mod connection_dialog;
pub mod date_picker;
pub mod driver_icon;
pub mod export_dialog;
pub mod fill;
pub mod fk_peek;
pub mod focus;
pub mod footer;
pub mod format;
pub mod frozen;
pub mod highlight;
pub mod icon;
pub mod in_view;
pub mod log;
pub mod log_selection;
pub mod long_pick_list;
mod menus;
pub mod navigator;
pub mod pane_click;
pub mod place;
pub mod query_error;
pub(crate) mod question;
mod questions;
pub mod results;
pub mod row_editor;
mod row_field;
pub mod row_graph;
pub mod row_light;
pub mod rows_at;
pub mod scroll_at;
pub mod shaped_words;
pub mod sort_icon;
pub mod stays;
pub mod style;
pub mod tab_strip;
pub mod tabs;
pub mod text_width;
pub mod thin_scroll;
pub mod tip;
pub(crate) mod toasts;
pub mod updates;
pub mod widgets;

use iced::widget::{
    center, column, container, float, mouse_area, opaque, pane_grid, row, rule, space, stack, text,
};
use iced::{Alignment, Element, Fill, Vector};

use crate::app::{Action, ActivePane, App, FillTarget, MainPane, Message, PendingDiscard};
use crate::app::{large_copy, saved_queries};
use crate::ui::menus::{menu_bar, popup_menu};
use crate::ui::questions::{
    confirm_delete, confirm_discard, confirm_run, finishing_export, password_prompt,
};
use crate::ui::row_editor::RowEditorMessage;
use crate::ui::toasts::toasts;

pub fn view(app: &App) -> Element<'_, Message> {
    let panes = pane_grid(&app.panes, |_pane, kind, _maximized| {
        let body: Element<'_, Message> = match kind {
            MainPane::Navigator => pane_click::pane_click(
                navigator::view(app),
                Message::PaneClicked(ActivePane::Navigator),
            ),
            MainPane::Center => center_pane(app),
            MainPane::Log => log_pane(app),
        };
        let active = kind == &MainPane::Navigator && app.active_pane() == ActivePane::Navigator;
        let mut padding = iced::Padding::new(6.0);
        if kind == &MainPane::Center && !app.tabs.is_empty() {
            // The scrollbar of the tabs is right below the border.
            padding.top = 1.0;
        }
        pane_grid::Content::new(container(body).padding(padding).width(Fill).height(Fill)).style(
            if active {
                style::pane_active
            } else {
                style::pane
            },
        )
    })
    .on_resize(8, Message::PaneResized)
    .spacing(3);

    let mut layers = stack![column![menu_bar(app), updates::strip(app), panes]];
    // Always a layer, even when empty: widget state goes by position, so a
    // toast that comes or goes would reset the focus in an open dialog.
    layers = layers.push(if app.toasts.is_empty() {
        space().into()
    } else {
        toasts(app)
    });
    // Escape closes these from the last to the first: see `App::escape`.
    if let Some(dialog) = &app.dialog {
        let shown = app.motion.progress(app.dialog_opened, 260);
        layers = layers.push(modal(dialog.view(app.motion).map(Message::Dialog), shown));
    }
    if let Some(editor) = &app.row_editor {
        let shown = app.motion.progress(app.row_editor_opened, 260);
        let tips = app.dialog_tips();
        let on = app.tab(editor.tab).map(|t| app.named(t.conn));
        let view = editor.view(
            app.motion,
            on.unwrap_or_default(),
            app.pointer.bounds().height,
            &tips,
        );
        let view = view.map(|message| match message {
            RowEditorMessage::GoOnFilling(i, id) => {
                Message::GoOnFilling(FillTarget::RowField(i), id)
            }
            message => Message::RowEditor(message),
        });
        layers = layers.push(modal(view, shown));
        if let Some(picker) = editor.picker_view(&tips) {
            let shown = app.motion.progress(editor.picker_opened, 260);
            layers = layers.push(modal(picker.map(Message::RowEditor), shown));
        }
    }
    if let Some((dialog, _)) = app.export_source() {
        let shown = app.motion.progress(app.export_opened, 260);
        layers = layers.push(modal(dialog.view().map(Message::Export), shown));
    }
    if let Some(finding) = &app.queries.finding {
        let shown = app.motion.progress(Some(finding.opened), 220);
        layers = layers.push(modal(saved_queries::finding(app, finding), shown));
    }
    if let Some(naming) = &app.queries.naming {
        let shown = app.motion.progress(Some(naming.opened), 220);
        layers = layers.push(modal(saved_queries::name_window(app, naming), shown));
    }
    if let Some(asked) = &app.queries.question {
        let shown = app.motion.progress(Some(asked.asked), 220);
        layers = layers.push(modal(saved_queries::question(app, asked), shown));
    }
    if let Some(prompt) = &app.password_prompt {
        let shown = app.motion.progress(Some(prompt.opened), 220);
        layers = layers.push(modal(password_prompt(prompt), shown));
    }
    if let Some(asked) = &app.large_copy {
        layers = layers.push(modal(large_copy::view(app, asked), 1.0));
    }
    if let Some(run) = &app.confirm_run {
        let shown = app.motion.progress(Some(run.asked), 220);
        layers = layers.push(modal(confirm_run(app, run), shown));
    }
    if let Some((_, key, asked)) = &app.confirm_delete {
        let shown = app.motion.progress(Some(*asked), 220);
        layers = layers.push(modal(confirm_delete(app, key), shown));
    }
    if let Some(peek) = &app.fk_peek {
        layers = layers.push(fk_peek::view(app, peek));
    }
    if let Some(open) = &app.menu {
        layers = layers.push(popup_menu(app, open));
    }
    // Quitting can be asked at any moment, so its question is on top. Any other
    // question waits below what says that Datadam is about to close.
    let question = match (app.leave_question(), app.confirm_discard) {
        (Some(asked), _) => Some(modal(saved_queries::leave_question(app, asked), 1.0)),
        (None, Some(what)) => Some(modal(confirm_discard(app, what), 1.0)),
        (None, None) => None,
    };
    let finishing = app
        .finishing_export()
        .then(|| modal(finishing_export(app), 1.0));
    let last = if app.is_asked_before(PendingDiscard::Quit) {
        [finishing, question]
    } else {
        [question, finishing]
    };
    for layer in last.into_iter().flatten() {
        layers = layers.push(layer);
    }
    let in_window = app.queries.has_window();
    widgets::root(&app.pointer, in_window, Message::CopiedInField, layers)
}

fn center_pane(app: &App) -> Element<'_, Message> {
    if app.tabs.is_empty() {
        return tabs::welcome(app.config.connections.is_empty());
    }
    let tabs = app.tabs.iter().map(|tab| {
        // New tabs grow into place.
        let grow = app.motion.progress(Some(tab.opened), 250);
        let label = float(place::tab_button(app, tab)).scale(anim::lerp(0.7, 1.0, grow));
        mouse_area(label)
            .on_middle_press(Message::Do(Action::CloseTab(tab.id)))
            .into()
    });
    let active = app.active_tab.and_then(|id| {
        let at = app.tabs.iter().position(|t| t.id == id)?;
        Some(tab_strip::Active {
            at,
            id,
            shown: app.tab_shown,
        })
    });
    let tab_bar = tab_strip::tab_strip(tabs.collect(), active, app.motion.enabled);

    let (bar, content) = match app.active_tab.and_then(|id| app.tab(id)) {
        Some(tab) => (
            place::bar(app, tab),
            tabs::view(app, tab, app.conns.get(&tab.conn)),
        ),
        None => (space().into(), space().into()),
    };

    column![tab_bar, rule::horizontal(1), bar, content]
        .spacing(6)
        .into()
}

fn log_pane(app: &App) -> Element<'_, Message> {
    let header = row![
        text("Log").font(style::BOLD).size(style::size::HEADING),
        text(format::count(app.tabs.len() as u64, "tab"))
            .size(style::size::SMALL)
            .style(style::weak_text),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    column![header, log::view(app)].spacing(4).into()
}

/// A dialog over a dimmed backdrop. `shown` (0 → 1) fades the backdrop in
/// and lets the dialog drop into place.
fn modal<'a>(content: Element<'a, Message>, shown: f32) -> Element<'a, Message> {
    let dialog = float(content)
        .scale(anim::lerp(0.94, 1.0, shown))
        .translate(move |_, _| Vector::new(0.0, anim::lerp(-24.0, 0.0, shown)));
    // `opaque` keeps clicks and hovers from reaching the UI behind the dialog,
    // `trap` does the same for keys.
    focus::trap(opaque(center(dialog).style(style::backdrop(shown))))
}

#[cfg(test)]
mod tests {
    use datadam_core::domain::DriverKind;
    use iced::keyboard::key::Named;
    use iced_test::simulator;

    use super::*;

    /// What Enter, Space and a letter send when `top` covers a connection dialog.
    pub(super) fn keys_over_a_dialog(top: Element<'_, Message>) -> Vec<Message> {
        let dialog = connection_dialog::ConnectionDialog::new(
            datadam_core::domain::ConnectionConfig::new(DriverKind::MySql),
            true,
            false,
        );
        let below = modal(
            dialog.view(anim::Motion::new(false)).map(Message::Dialog),
            1.0,
        );
        let mut ui = simulator(stack![below, top]);
        ui.tap_key(Named::Enter);
        ui.tap_key(Named::Tab);
        ui.typewrite("a");
        ui.into_messages().collect()
    }

    #[test]
    fn keys_do_not_reach_a_dialog_below_the_password_prompt() {
        let prompt = crate::app::PasswordPrompt {
            conn: 1,
            name: "prod".into(),
            reason: String::new(),
            nothing_saved: false,
            input: String::new(),
            opened: std::time::Instant::now(),
        };
        let sent = keys_over_a_dialog(modal(password_prompt(&prompt), 1.0));
        assert!(
            !sent.iter().any(|m| matches!(m, Message::Dialog(_))),
            "{sent:?}"
        );
    }

    #[test]
    fn keys_do_not_reach_what_is_below_a_foreign_key_window() {
        let sent = keys_over_a_dialog(fk_peek::layer(text("row")));
        assert!(sent.is_empty(), "{sent:?}");
    }
}
