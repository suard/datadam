//! Short messages in the corner of the window, which go by themselves.

use iced::widget::{column, container, mouse_area, pin, row, space, stack, text};
use iced::{Alignment, Element, Fill};

use super::text_width::measure;
use super::{anim, style};
use crate::app::{App, Message, TOAST_EXIT_MS, Toast, ToastKind};

const TOAST_WIDTH: f32 = 340.0;
/// With a short text. A longer one makes it higher.
const TOAST_HEIGHT: f32 = 74.0;
const TOAST_GAP: f32 = 8.0;
/// Of a card, for what is next to or above and below its texts.
const PADDING: [f32; 2] = [8.0, 10.0];
const SPACING: f32 = 4.0;
const EDGE: f32 = 4.0;
const COUNTDOWN: f32 = 2.0;
/// Between the icon and the title.
const NEXT: f32 = 8.0;
/// So that two cards with a very long text fit in the smallest window.
const TITLE_LINES: f32 = 2.0;
const BODY_LINES: f32 = 9.0;

fn icon(kind: ToastKind) -> &'static str {
    match kind {
        ToastKind::Info => "ℹ",
        ToastKind::Success => "✔",
        ToastKind::Error => "✖",
    }
}

/// The texts of a toast as they are shown, and how high its card is for them.
pub(crate) fn fitted(kind: ToastKind, title: String, body: String) -> (String, String, f32) {
    let room = TOAST_WIDTH - EDGE - 2.0 * PADDING[1];
    let icon = measure(icon(kind), style::size::BODY, style::SANS, room).width;
    let (title, title_height) = fit(
        title,
        TITLE_LINES,
        room - icon - NEXT,
        style::size::BODY,
        style::BOLD,
    );
    let (body, body_height) = match body.is_empty() {
        true => (body, 0.0),
        false => {
            let (body, height) = fit(body, BODY_LINES, room, style::size::SMALL, style::SANS);
            (body, SPACING + height)
        }
    };
    let around = 2.0 * PADDING[0] + SPACING + COUNTDOWN;
    let height = (around + title_height + body_height).ceil();
    (title, body, height.max(TOAST_HEIGHT))
}

/// A text within this many lines, and how high it is then. What is too much goes
/// from the middle: the start says what happened and what to do, the end why.
fn fit(text: String, lines: f32, room: f32, size: f32, font: iced::Font) -> (String, f32) {
    // No letter is so narrow that more of them fit on a line.
    let most = (lines * room / size * 5.0) as usize;
    let high = measure("x", size, font, room).height * lines + 0.5;
    if text.len() <= most {
        let height = measure(&text, size, font, room).height;
        if height <= high {
            return (text, height);
        }
    }
    // An error can be megabytes long.
    let all = text.chars().count();
    let text = match all > 4 * most {
        true => without_middle(&text, all, 4 * most),
        false => text,
    };
    // Line breaks would leave little of it.
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let all = text.chars().count();
    let mut keep = all.min(most);
    loop {
        let shown = match keep < all {
            true => without_middle(&text, all, keep),
            false => text.clone(),
        };
        let height = measure(&shown, size, font, room).height;
        if height <= high || keep == 0 {
            return (shown, height);
        }
        keep = (keep as f32 * (high / height).min(0.95)) as usize;
    }
}

/// The start and the end of a text of `all` characters, `keep` together.
fn without_middle(text: &str, all: usize, keep: usize) -> String {
    let end = keep / 3;
    let at = |n: usize| text.char_indices().nth(n).map_or(text.len(), |(at, _)| at);
    format!("{}…{}", &text[..at(keep - end)], &text[at(all - end)..])
}

/// Toasts stack up from the bottom-right corner. They slide in from the
/// right, show a shrinking countdown bar, and slide out again.
pub(super) fn toasts(app: &App) -> Element<'_, Message> {
    let bounds = app.pointer.bounds();
    let mut layer = stack![];
    // How much room the ones below it take.
    let mut below = 0.0;
    for toast in app.toasts.iter().rev() {
        let enter = app.motion.progress(Some(toast.born), 300);
        let exit = toast
            .closing
            .map(|c| app.motion.progress(Some(c), TOAST_EXIT_MS))
            .unwrap_or(0.0);
        let shown = (enter * (1.0 - exit)).clamp(0.0, 1.0);
        let x = bounds.width - TOAST_WIDTH - 16.0 + (1.0 - shown) * (TOAST_WIDTH + 24.0);
        let room = toast.height + TOAST_GAP;
        let y = bounds.height - 16.0 - below - room;
        // Toasts above a leaving one slide down smoothly to fill the gap.
        below += anim::lerp(room, 0.0, exit);
        if y < 0.0 {
            break;
        }
        layer = layer.push(pin(toast_card(app, toast, shown)).x(x).y(y));
    }
    layer.into()
}

fn toast_card<'a>(app: &App, toast: &'a Toast, alpha: f32) -> Element<'a, Message> {
    let kind = toast.kind;
    let edge = container(space().width(EDGE).height(Fill))
        .style(move |t| style::strip(style::toast_color(t, kind).scale_alpha(alpha))(t));
    let mut body = column![
        row![
            text(icon(kind))
                .size(style::size::BODY)
                .style(move |t| text::Style {
                    color: Some(style::toast_color(t, kind).scale_alpha(alpha)),
                }),
            text(&toast.title).font(style::BOLD).size(style::size::BODY),
        ]
        .spacing(NEXT)
        .align_y(Alignment::Center),
    ]
    .spacing(SPACING)
    .width(Fill);
    if !toast.body.is_empty() {
        body = body.push(
            text(&toast.body)
                .size(style::size::SMALL)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    // Countdown: how long the toast stays (frozen when animations are off).
    let left = 1.0
        - app
            .motion
            .now
            .saturating_duration_since(toast.born)
            .as_secs_f32()
            / toast.ttl.as_secs_f32();
    let left = if app.motion.enabled {
        left.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let countdown = row![
        container(space().height(COUNTDOWN).width(Fill))
            .width(iced::Length::FillPortion((left * 1000.0) as u16 + 1))
            .style(move |t| style::strip(style::toast_color(t, kind).scale_alpha(0.6 * alpha))(t)),
        space().width(iced::Length::FillPortion(
            ((1.0 - left) * 1000.0) as u16 + 1
        )),
    ];

    let card = container(
        row![
            edge,
            column![container(body).height(Fill).clip(true), countdown]
                .spacing(SPACING)
                .padding(PADDING),
        ]
        .height(Fill),
    )
    .width(TOAST_WIDTH)
    .height(toast.height)
    .clip(true)
    .style(style::toast(alpha));

    mouse_area(card)
        .on_press(Message::DismissToast(toast.id))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}
