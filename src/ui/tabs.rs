//! Contents of the editor tabs: SQL editor, data viewer and structure.

use iced::keyboard::{Key, key};
use iced::widget::text_editor::{Binding, KeyPress};
use iced::widget::{
    button, center, column, container, pane_grid, pick_list, row, rule, scrollable, space, table,
    text, text_editor, text_input, tooltip,
};
use iced::{Alignment, Element, Fill};

use crate::app::{
    Action, ConnState, ConnStatus, DataTab, DbChoice, Load, Message, QueryState, SqlPane, SqlTab,
    StructureTab, StructureView, Tab, TabKind,
};
use crate::config::DriverKind;
use crate::db::{ColumnInfo, IndexInfo};
use crate::ui::highlight::{self, SqlHighlighter};
use crate::ui::navigator::tip;
use crate::ui::results::result_grid;
use crate::ui::style;
use crate::worker::TabId;

const SPINNER: [&str; 4] = ["◐", "◓", "◑", "◒"];

pub fn welcome<'a>(no_connections: bool) -> Element<'a, Message> {
    let mut content = column![
        text("Datadam").size(32).font(style::BOLD),
        text("Database tool for MySQL and MariaDB").style(style::weak_text),
        space().height(20),
    ]
    .spacing(4)
    .align_x(Alignment::Center);

    if no_connections {
        content = content.push(
            row(DriverKind::ALL.into_iter().map(|kind| {
                button(text(format!("+ New {} connection", kind.label())))
                    .on_press(Message::Do(Action::NewConnection(kind)))
                    .into()
            }))
            .spacing(10),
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

pub fn view<'a>(tab: &'a Tab, conn: Option<&'a ConnState>) -> Element<'a, Message> {
    match &tab.kind {
        TabKind::Sql(t) => sql_tab(tab.id, t, conn),
        TabKind::Data(t) => data_tab(tab.id, t),
        TabKind::Structure(t) => structure_tab(tab.id, t),
    }
}

// ---------------------------------------------------------------------------
// SQL editor
// ---------------------------------------------------------------------------

fn sql_tab<'a>(id: TabId, t: &'a SqlTab, conn: Option<&'a ConnState>) -> Element<'a, Message> {
    let busy = t.query.running;

    let databases: Vec<DbChoice> = std::iter::once(DbChoice(None))
        .chain(
            conn.map(|c| c.database_names())
                .unwrap_or_default()
                .iter()
                .map(|d| DbChoice(Some(d.clone()))),
        )
        .collect();

    let mut toolbar = row![
        tooltip(
            button("▶ Run").on_press_maybe((!busy).then_some(Message::Run {
                tab: id,
                script: false
            })),
            tip("Selection or statement under the cursor (Ctrl+Enter)"),
            tooltip::Position::Bottom,
        ),
        tooltip(
            button("⏩ Script")
                .style(button::secondary)
                .on_press_maybe((!busy).then_some(Message::Run {
                    tab: id,
                    script: true
                })),
            tip("Run all statements (Ctrl+Shift+Enter)"),
            tooltip::Position::Bottom,
        ),
        rule::vertical(1),
        text("Database:"),
        pick_list(databases, Some(DbChoice(t.database.clone())), move |c| {
            Message::SetDatabase(id, c)
        })
        .width(200),
        text("Max rows:"),
        text_input("", &t.max_rows)
            .on_input(move |v| Message::MaxRows(id, v))
            .width(90),
    ]
    .spacing(8)
    .height(32)
    .align_y(Alignment::Center);

    if let Some(ConnStatus::Failed(e)) = conn.map(|c| &c.status) {
        toolbar = toolbar.push(tooltip(
            text("● not connected").style(style::error_text),
            tip(e.as_str()),
            tooltip::Position::Bottom,
        ));
    }

    let split = pane_grid(&t.split, move |_pane, kind, _maximized| {
        let body: Element<'a, Message> = match kind {
            SqlPane::Editor => editor(id, t),
            SqlPane::Results => container(query_results(id, &t.query))
                .padding(iced::Padding::ZERO.top(6))
                .into(),
        };
        pane_grid::Content::new(body)
    })
    .on_resize(8, move |e| Message::SplitResized(id, e))
    .spacing(4);

    column![toolbar, split].spacing(6).into()
}

fn editor(id: TabId, t: &SqlTab) -> Element<'_, Message> {
    text_editor(&t.editor)
        .placeholder("-- Type your SQL here. Ctrl+Enter runs the statement under the cursor.")
        .on_action(move |action| Message::Editor(id, action))
        .key_binding(move |press: KeyPress| {
            // Ctrl+Enter runs the statement, Ctrl+Shift+Enter the whole script.
            if press.key == Key::Named(key::Named::Enter) && press.modifiers.command() {
                return Some(Binding::Custom(Message::Run {
                    tab: id,
                    script: press.modifiers.shift(),
                }));
            }
            Binding::from_key_press(press)
        })
        .font(style::MONO)
        .size(14)
        .height(Fill)
        .highlight_with::<SqlHighlighter>((), highlight::format)
        .into()
}

// ---------------------------------------------------------------------------
// Data viewer
// ---------------------------------------------------------------------------

fn data_tab(id: TabId, t: &DataTab) -> Element<'_, Message> {
    let reload = Message::Do(Action::ReloadData(id));
    let filters = row![
        text("WHERE"),
        text_input("e.g. id > 10 AND name LIKE 'a%'", &t.filter)
            .font(style::MONO)
            .on_input(move |v| Message::Filter(id, v))
            .on_submit(reload.clone())
            .width(300),
        text("ORDER BY"),
        text_input("e.g. id DESC", &t.order_by)
            .font(style::MONO)
            .on_input(move |v| Message::OrderBy(id, v))
            .on_submit(reload.clone())
            .width(160),
        text("Limit"),
        text_input("", &t.limit)
            .on_input(move |v| Message::Limit(id, v))
            .on_submit(reload.clone())
            .width(90),
        button("⟳ Refresh").on_press_maybe((!t.query.running).then_some(reload)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut content = column![filters].spacing(6);
    if !t.query.last_sql.is_empty() {
        content = content.push(
            text(&t.query.last_sql)
                .size(12)
                .font(style::MONO)
                .style(style::weak_text),
        );
    }
    content.push(query_results(id, &t.query)).into()
}

// ---------------------------------------------------------------------------
// Results (shared by the SQL editor and the data viewer)
// ---------------------------------------------------------------------------

fn query_results(id: TabId, q: &QueryState) -> Element<'_, Message> {
    if q.running {
        let elapsed = q.started.map(|s| s.elapsed()).unwrap_or_default();
        let frame = SPINNER[(elapsed.as_millis() / 150) as usize % SPINNER.len()];
        return text(format!("{frame} Running… {:.1}s", elapsed.as_secs_f32())).into();
    }
    if let Some(e) = &q.error {
        return container(text(e).font(style::MONO).size(13).style(style::error_text))
            .padding(8)
            .width(Fill)
            .style(style::error_box)
            .into();
    }
    let Some(rs) = q.selected_result() else {
        return text("No results yet.").style(style::weak_text).into();
    };

    let mut bar = row![].spacing(8).align_y(Alignment::Center);
    if q.results.len() > 1 {
        let selected = q.selected.min(q.results.len() - 1);
        for i in 0..q.results.len() {
            bar = bar.push(
                button(text(format!("Result {}", i + 1)).size(13))
                    .style(style::toggle(i == selected))
                    .padding([3, 8])
                    .on_press(Message::SelectResult(id, i)),
            );
        }
        bar = bar.push(rule::vertical(1));
    }
    if rs.has_rows() {
        let mut status = format!("{} row(s)", rs.rows.len());
        if rs.truncated {
            status.push_str(" (truncated — raise 'Max rows' or use LIMIT)");
        }
        bar = bar.push(text(status));
    }
    bar = bar.push(text(format!("{} ms", rs.elapsed.as_millis())).style(style::weak_text));
    if rs.has_rows() {
        bar = bar.push(
            button(text("Copy as TSV").size(13))
                .style(button::secondary)
                .padding([3, 8])
                .on_press(Message::CopyResult(id)),
        );
    }

    column![bar.height(28), result_grid(id, rs, q.scroll)]
        .spacing(4)
        .into()
}

// ---------------------------------------------------------------------------
// Structure
// ---------------------------------------------------------------------------

fn structure_tab(id: TabId, t: &StructureTab) -> Element<'_, Message> {
    let s = match &t.structure {
        Load::Idle | Load::Loading => return text("Loading…").into(),
        Load::Failed(e) => return text(e).style(style::error_text).into(),
        Load::Ready(s) => s,
    };

    let views = row([
        ("Columns", StructureView::Columns),
        ("Indexes", StructureView::Indexes),
        ("DDL", StructureView::Ddl),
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
            let columns = [
                table::column(header("Column"), |c: &ColumnInfo| {
                    text(&c.name).font(style::BOLD)
                }),
                table::column(header("Type"), |c: &ColumnInfo| {
                    text(&c.column_type).font(style::MONO)
                }),
                table::column(header("Null"), |c: &ColumnInfo| {
                    text(if c.nullable { "YES" } else { "NO" })
                }),
                table::column(header("Key"), |c: &ColumnInfo| text(&c.key)),
                table::column(header("Default"), |c: &ColumnInfo| match &c.default {
                    Some(d) => text(d),
                    None => text("NULL").font(style::ITALIC).style(style::weak_text),
                }),
                table::column(header("Extra"), |c: &ColumnInfo| text(&c.extra)),
                table::column(header("Comment"), |c: &ColumnInfo| {
                    text(&c.comment).style(style::weak_text)
                }),
            ];
            scrollable(table(columns, &s.columns).padding_x(10).padding_y(5))
                .direction(scrollable::Direction::Both {
                    vertical: scrollable::Scrollbar::default(),
                    horizontal: scrollable::Scrollbar::default(),
                })
                .height(Fill)
                .into()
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
            button(text("Copy DDL").size(13))
                .style(button::secondary)
                .on_press(Message::Copy(s.ddl.clone())),
            text_editor(&t.ddl)
                .on_action(move |action| Message::Ddl(id, action))
                .font(style::MONO)
                .size(14)
                .height(Fill)
                .highlight_with::<SqlHighlighter>((), highlight::format),
        ]
        .spacing(6)
        .into(),
    };

    column![views, rule::horizontal(1), body].spacing(6).into()
}

fn header<'a>(label: &'a str) -> Element<'a, Message> {
    text(label).font(style::BOLD).into()
}
