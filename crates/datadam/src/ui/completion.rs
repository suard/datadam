//! The look of the list with suggestions in the SQL editor.

use datadam_core::usecase::complete::{Kind, Suggestion};
use iced::widget::{
    button, column, container, mouse_area, rich_text, row, rule, space, span, stack, text,
};
use iced::{Alignment, Background, Border, Color, Element, Fill, Theme};

use crate::app::{CompletionMessage, OpenCompletion, one_line};
use crate::ui::anim::{self, Motion};
use crate::ui::style;

pub const WIDTH: f32 = 460.0;
pub const ROW_HEIGHT: f32 = 26.0;
pub const VISIBLE_ROWS: usize = 8;
const FOOTER_HEIGHT: f32 = 30.0;
/// Of the whole list, so the popup knows whether it fits below the line.
pub const MAX_HEIGHT: f32 = ROW_HEIGHT * VISIBLE_ROWS as f32 + FOOTER_HEIGHT + 11.0;
/// An `ENUM` can have a very long type.
const DETAIL_LENGTH: usize = 34;

pub fn view(list: &OpenCompletion, motion: Motion) -> Element<'_, CompletionMessage> {
    let items = &list.found.items;
    let first = list.top.round() as usize;
    let lines = items
        .iter()
        .enumerate()
        .skip(first)
        .take(VISIBLE_ROWS)
        .map(|(i, item)| {
            let chosen = (i == list.chosen).then(|| list.takes_enter());
            line(i, item, chosen)
        });
    let mut content = column![].width(WIDTH);
    if list.has_items() {
        let lines = container(column(lines)).padding(4);
        let lines = stack![lines, scroll_bar(first, items.len())];
        content = content
            .push(mouse_area(lines).on_scroll(CompletionMessage::Scroll))
            .push(rule::horizontal(1));
    }
    container(content.push(footer(list, motion)))
        .padding(1)
        .style(style::popup)
        .into()
}

/// What the chosen one is, or how the loading goes.
fn footer(list: &OpenCompletion, motion: Motion) -> Element<'_, CompletionMessage> {
    let small = |s| {
        text(s)
            .size(style::size::SMALL)
            .wrapping(text::Wrapping::None)
    };
    let about = list.found.items.get(list.chosen);
    let about: Element<'_, _> = match &list.error {
        Some(e) => small(format!("No names: {}", one_line(e, 200)))
            .style(text::danger)
            .into(),
        None if list.loading => row![
            anim::spinner(12.0, motion),
            small("Loading names…".to_string()).style(style::weak_text)
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into(),
        None => small(about.map(|s| s.about.clone()).unwrap_or_default())
            .style(style::weak_text)
            .into(),
    };
    let mut footer = row![container(about).width(Fill).clip(true)];
    // A field has one line: there Enter loads the rows.
    let enter = match list.at.clause {
        Some(_) => "run",
        None => "new line",
    };
    let keys: &[_] = if !list.has_items() {
        &[]
    } else if list.takes_enter() {
        &[("Enter or Tab", "insert")]
    } else {
        &[("Tab", "insert"), ("Arrows", "choose"), ("Enter", enter)]
    };
    for (key, does) in keys {
        let key = small(key.to_string()).font(style::BOLD);
        footer = footer
            .push(key.style(style::weak_text))
            .push(small(does.to_string()).style(style::weak_text));
    }
    footer
        .spacing(6)
        .height(FOOTER_HEIGHT)
        .padding([0, 8])
        .align_y(Alignment::Center)
        .into()
}

/// Where in the list the lines in view are.
fn scroll_bar<'a>(first: usize, len: usize) -> Element<'a, CompletionMessage> {
    if len <= VISIBLE_ROWS {
        return space().into();
    }
    let room = ROW_HEIGHT * VISIBLE_ROWS as f32;
    let height = (room * VISIBLE_ROWS as f32 / len as f32).max(20.0);
    let above = (room - height) * first as f32 / (len - VISIBLE_ROWS) as f32;
    let bar = container(space().width(3).height(height)).style(|theme: &Theme| {
        let color = theme.extended_palette().background.strong.color;
        container::Style::default()
            .background(color)
            .border(Border::default().rounded(2))
    });
    row![
        space().width(Fill),
        column![space().height(4.0 + above), bar],
        space().width(1),
    ]
    .into()
}

/// `chosen`: whether Enter inserts it too, or only Tab.
fn line(at: usize, item: &Suggestion, chosen: Option<bool>) -> Element<'_, CompletionMessage> {
    let mut spans = Vec::new();
    let mut end = 0;
    for part in &item.matched {
        spans.push(span(&item.label[end..part.start]));
        spans.push(span(&item.label[part.clone()]).color(MATCH));
        end = part.end;
    }
    spans.push(span(&item.label[end..]));
    let label = rich_text::<(), CompletionMessage, Theme, iced::Renderer>(spans)
        .font(style::MONO)
        .size(style::size::BODY)
        .wrapping(text::Wrapping::None);
    let content = row![
        tile(item.kind),
        container(label).width(Fill).clip(true),
        text(one_line(&item.detail, DETAIL_LENGTH))
            .size(style::size::SMALL)
            .style(style::weak_text)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(8)
    .height(Fill)
    .align_y(Alignment::Center);
    button(content)
        .on_press(CompletionMessage::Click(at))
        .padding([0, 6])
        .height(ROW_HEIGHT)
        .width(Fill)
        .style(move |theme, status| {
            let alpha = match status {
                _ if chosen == Some(true) => 1.0,
                button::Status::Hovered | button::Status::Pressed => 0.4,
                _ => 0.0,
            };
            let mut look = style::selected_row(alpha)(theme);
            if chosen == Some(false) {
                let color = theme.extended_palette().primary.weak.color;
                look.border = look.border.color(color).width(1);
            }
            button::Style {
                background: look.background,
                border: look.border,
                text_color: theme.palette().text,
                ..button::Style::default()
            }
        })
        .into()
}

const MATCH: Color = iced::color!(0x4c8dff);

/// A letter on a coloured tile, as for the types of databases.
fn tile<'a>(kind: Kind) -> Element<'a, CompletionMessage> {
    let (letter, color) = match kind {
        Kind::Table => ("T", iced::color!(0x0f766e)),
        Kind::View => ("V", iced::color!(0x0e7490)),
        Kind::Column => ("C", iced::color!(0x475569)),
        Kind::PrimaryKey => ("PK", iced::color!(0x8f5b0c)),
        Kind::ForeignKey => ("FK", iced::color!(0x6d4bc3)),
        Kind::Alias => ("A", iced::color!(0xb03a6b)),
        Kind::Join => ("J", iced::color!(0x6d4bc3)),
        Kind::Function => ("F", iced::color!(0x3f7d20)),
        Kind::Keyword => ("K", iced::color!(0x2f5fb3)),
        Kind::Database => ("D", iced::color!(0x9a3412)),
    };
    container(text(letter).size(11.0).font(style::BOLD))
        .center_x(24)
        .center_y(17)
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            text_color: Some(Color::WHITE),
            border: Border::default().rounded(4),
            ..container::Style::default()
        })
        .into()
}
