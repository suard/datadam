//! The structure of a table, and its properties.

use iced::widget::{
    button, center, column, container, row, rule, scrollable, table, text, text_editor,
};
use iced::{Alignment, Element, Fill};

use crate::app::{
    App, CopyTarget, CountState, FillTarget, Load, Message, StructureTab, StructureView,
};
use crate::ui::fill::filling;
use crate::ui::highlight::{self, SqlHighlighter};
use crate::ui::{anim, format, style};
use crate::worker::TabId;
use datadam_core::domain::{ConnId, IndexInfo, TableKind};

pub(super) fn structure_tab<'a>(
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
