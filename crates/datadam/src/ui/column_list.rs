//! The columns of a table in its Structure tab. Only the lines in view are made, so how
//! wide and how high everything is has to be known before.

use iced::widget::{scrollable, table, text};
use iced::{Element, Fill, Font};

use crate::app::Message;
use crate::ui::text_width::{measure, text_width};
use crate::ui::{in_view, style};
use crate::worker::TabId;
use datadam_core::domain::ColumnInfo;

const PADDING_X: f32 = 10.0;
const PADDING_Y: f32 = 5.0;
/// Between the texts of two lines: the padding of both, and the line between them.
const SPACING: f32 = 2.0 * PADDING_Y + 1.0;
const LINE_HEIGHT: f32 = style::size::BODY * 1.3;

const HEADERS: [&str; 7] = [
    "Column", "Type", "Null", "Key", "Default", "Extra", "Comment",
];

/// What a line shows in one of the [`HEADERS`].
fn shown(column: &ColumnInfo, at: usize) -> (&str, Font) {
    match at {
        0 => (&column.name, style::BOLD),
        1 => (&column.column_type, style::MONO),
        2 => (if column.nullable { "YES" } else { "NO" }, style::SANS),
        3 => (&column.key, style::SANS),
        4 => match &column.default {
            Some(default) => (default, style::SANS),
            None => ("NULL", style::ITALIC),
        },
        5 => (&column.extra, style::SANS),
        _ => (&column.comment, style::SANS),
    }
}

/// Where the lines are. Worked out once, when the structure arrives.
#[derive(Default)]
pub(crate) struct ColumnList {
    /// Of each of the [`HEADERS`].
    widths: [f32; HEADERS.len()],
    /// Of each column of the table.
    heights: Vec<f32>,
}

impl ColumnList {
    pub(crate) fn new(columns: &[ColumnInfo]) -> Self {
        let widths = std::array::from_fn(|at| {
            let texts = columns.iter().map(|column| shown(column, at));
            let mut widest = (HEADERS[at], style::BOLD);
            let mut width = 0.0;
            for (text, font) in std::iter::once(widest).chain(texts) {
                for line in text.lines() {
                    let wide = text_width(line, style::size::BODY, font);
                    if wide > width {
                        (widest, width) = ((line, font), wide);
                    }
                }
            }
            // Its letters can be shaped together.
            let (text, font) = widest;
            measure(text, style::size::BODY, font, f32::INFINITY).width
        });
        let height = |column: &ColumnInfo| {
            let breaks = (0..HEADERS.len()).map(|at| breaks(shown(column, at).0));
            (1 + breaks.max().unwrap_or(0)) as f32 * LINE_HEIGHT
        };
        Self {
            widths,
            heights: columns.iter().map(height).collect(),
        }
    }

    /// The list in a tab, `scrolled` this far. It is at most `most` high.
    pub(crate) fn view<'a>(
        &self,
        tab: TabId,
        columns: &'a [ColumnInfo],
        scrolled: f32,
        most: f32,
    ) -> Element<'a, Message> {
        let part = in_view::part(self.heights.iter().copied(), SPACING, scrolled, most);
        let before = &self.heights[..part.start];
        let height = |heights: &[f32]| heights.iter().map(|height| height + SPACING).sum::<f32>();
        // The header is above the first line in the part, where it is out of view
        // unless that is the first of all.
        let list = table(
            (0..HEADERS.len()).map(|at| {
                let header = text(HEADERS[at]).font(style::BOLD);
                table::column(header, move |column: &ColumnInfo| {
                    let (shown, font) = shown(column, at);
                    let missing = at == 4 && column.default.is_none();
                    text(shown).font(font).wrapping(text::Wrapping::None).style(
                        if missing || at == 6 {
                            style::weak_text
                        } else {
                            text::default
                        },
                    )
                })
                .width(self.widths[at])
            }),
            &columns[part.clone()],
        )
        .padding_x(PADDING_X)
        .padding_y(PADDING_Y);
        let on_scroll = in_view::OnScroll {
            made_for: scrolled,
            tell: Box::new(move |y| Message::StructureScrolled(tab, y)),
        };
        let all = LINE_HEIGHT + SPACING + height(&self.heights) - 1.0;
        scrollable(in_view::part_at(
            all,
            height(before),
            list.into(),
            on_scroll,
        ))
        .direction(scrollable::Direction::Both {
            vertical: scrollable::Scrollbar::default(),
            horizontal: scrollable::Scrollbar::default(),
        })
        .height(Fill)
        .into()
    }
}

/// How often a new line starts in a text.
fn breaks(text: &str) -> usize {
    let bytes = text.as_bytes();
    let alone = |at: usize| bytes[at] == b'\r' && bytes.get(at + 1) != Some(&b'\n');
    let ends = |&at: &usize| bytes[at] == b'\n' || alone(at);
    (0..bytes.len()).filter(ends).count()
}
