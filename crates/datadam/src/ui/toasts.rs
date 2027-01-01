//! Short messages in the corner of the window, which go by themselves.

use iced::widget::{column, container, mouse_area, pin, row, space, stack, text};
use iced::{Alignment, Element, Fill};

use super::{anim, style};
use crate::app::{App, Message, TOAST_EXIT_MS, Toast};

const TOAST_WIDTH: f32 = 340.0;
const TOAST_HEIGHT: f32 = 74.0;
const TOAST_GAP: f32 = 8.0;

/// Toasts stack up from the bottom-right corner. They slide in from the
/// right, show a shrinking countdown bar, and slide out again.
pub(super) fn toasts(app: &App) -> Element<'_, Message> {
    let bounds = app.pointer.bounds();
    let mut layer = stack![];
    let mut slot = 0.0;
    for toast in app.toasts.iter().rev() {
        let enter = app.motion.progress(Some(toast.born), 300);
        let exit = toast
            .closing
            .map(|c| app.motion.progress(Some(c), TOAST_EXIT_MS))
            .unwrap_or(0.0);
        let shown = (enter * (1.0 - exit)).clamp(0.0, 1.0);
        let x = bounds.width - TOAST_WIDTH - 16.0 + (1.0 - shown) * (TOAST_WIDTH + 24.0);
        let y = bounds.height - 16.0 - (slot + 1.0) * (TOAST_HEIGHT + TOAST_GAP);
        // Toasts above a leaving one slide down smoothly to fill the gap.
        slot += anim::lerp(1.0, 0.0, exit);
        if y < 0.0 {
            break;
        }
        layer = layer.push(pin(toast_card(app, toast, shown)).x(x).y(y));
    }
    layer.into()
}

fn toast_card<'a>(app: &App, toast: &'a Toast, alpha: f32) -> Element<'a, Message> {
    let kind = toast.kind;
    let icon = match kind {
        crate::app::ToastKind::Info => "ℹ",
        crate::app::ToastKind::Success => "✔",
        crate::app::ToastKind::Error => "✖",
    };
    let edge = container(space().width(4).height(Fill))
        .style(move |t| style::strip(style::toast_color(t, kind).scale_alpha(alpha))(t));
    let mut body = column![
        row![
            text(icon)
                .size(style::size::BODY)
                .style(move |t| text::Style {
                    color: Some(style::toast_color(t, kind).scale_alpha(alpha)),
                }),
            text(&toast.title).font(style::BOLD).size(style::size::BODY),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(4)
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
        container(space().height(2).width(Fill))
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
                .spacing(4)
                .padding([8, 10]),
        ]
        .height(Fill),
    )
    .width(TOAST_WIDTH)
    .height(TOAST_HEIGHT)
    .clip(true)
    .style(style::toast(alpha));

    mouse_area(card)
        .on_press(Message::DismissToast(toast.id))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}
