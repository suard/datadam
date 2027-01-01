//! The data viewer.

use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Element};

use super::result::{TableBar, query_results};
use super::{busy_label, outdated_line};
use crate::app::{
    Action, ActivePane, App, Clause, DataTab, Message, loaded_before, outdated_reason,
};
use crate::ui::below::with_words_below;
use crate::ui::clause_input::{clause_id, clause_input};
use crate::ui::pane_click::pane_click;
use crate::ui::tip::{Side, Tip};
use crate::ui::widgets::enter_once;
use crate::ui::{anim, style};
use crate::worker::TabId;
use datadam_core::domain::Sort;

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

pub(super) fn data_tab<'a>(app: &'a App, id: TabId, t: &'a DataTab) -> Element<'a, Message> {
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
