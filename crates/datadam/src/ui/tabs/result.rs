//! Results, shared by the SQL editor and the data viewer.

use std::ops::Range;
use std::time::Instant;

use iced::widget::{button, center, column, container, responsive, row, rule, space, text};
use iced::{Alignment, Element, Fill, Font};

use crate::app::{App, Doing, FromBefore, Message, QueryState};
use crate::ui::anim::{self, Motion};
use crate::ui::results::{ROW_HEIGHT, result_grid};
use crate::ui::text_width::{shorten, text_width};
use crate::ui::tip::{Side, Tip, Tips};
use crate::ui::{format, query_error, style};
use crate::worker::TabId;
use datadam_core::domain::failure::Failure;
use datadam_core::domain::{ResultSet, Sort};

/// The line above a grid.
const RESULT_BAR: f32 = 28.0;

/// The place of a grid that is about to come, so that nothing moves then.
fn empty_grid<'a>() -> Element<'a, Message> {
    let header = container(space()).width(Fill).height(ROW_HEIGHT);
    column![
        space().height(RESULT_BAR),
        header.style(style::grid_header),
        space().height(Fill),
    ]
    .spacing(4)
    .into()
}

/// What the line above the rows of a table has more than that of a query.
#[derive(Clone, Copy)]
pub(super) struct TableBar {
    /// About how many rows there are.
    pub(super) in_table: Option<u64>,
    /// That these are not the rows of the fields, and how much that is there
    /// already.
    pub(super) from_before: Option<(FromBefore, f32)>,
}

/// Between what is in that line.
const BAR_GAP: f32 = 8.0;

/// Something in that line.
struct Part<'a> {
    width: f32,
    /// Else it is left out when there is no room for it.
    needed: bool,
    view: Element<'a, Message>,
}

impl<'a> Part<'a> {
    fn text(words: String, needed: bool, bold: bool) -> Self {
        let font = if bold { style::BOLD } else { style::SANS };
        let view = text(words.clone()).font(font);
        Self {
            width: text_width(&words, style::size::BODY, font),
            needed,
            view: if bold {
                view.into()
            } else {
                view.style(style::weak_text).into()
            },
        }
    }

    /// Weak text with numbers that change all the time. Every digit has a box
    /// that fits any digit, so nothing moves until a number gets longer.
    fn counting(words: &str) -> Self {
        let boxes = digit_boxes(words);
        Self {
            width: boxes.iter().map(|(_, width)| width).sum(),
            needed: false,
            view: row(boxes.into_iter().map(|(words, width)| {
                text(words.to_owned())
                    .style(style::weak_text)
                    .wrapping(text::Wrapping::None)
                    .width(width)
                    .align_x(Alignment::Center)
                    .into()
            }))
            .into(),
        }
    }
}

/// That of the widest digit.
fn digit_width(font: Font) -> f32 {
    ('0'..='9')
        .map(|d| text_width(d.encode_utf8(&mut [0; 4]), style::size::BODY, font))
        .fold(0.0, f32::max)
}

/// The room for a text whose numbers count up to these: also for wider digits.
fn counted_width(words: &str, font: Font) -> f32 {
    let digits = words.chars().filter(char::is_ascii_digit).count();
    let others: String = words.chars().filter(|c| !c.is_ascii_digit()).collect();
    digits as f32 * digit_width(font) + text_width(&others, style::size::BODY, font)
}

/// Every digit of `words`, and what is between them, with the width of its box.
/// What comes after the last digit is in the box of that digit, close to it.
fn digit_boxes(words: &str) -> Vec<(&str, f32)> {
    let width = |s: &str| text_width(s, style::size::BODY, style::SANS);
    let digit = digit_width(style::SANS);
    let last = words.rfind(|c: char| c.is_ascii_digit());
    let (words, end) = words.split_at(last.unwrap_or(words.len()));
    let mut boxes = Vec::new();
    for piece in words.split_inclusive(|c: char| c.is_ascii_digit()) {
        let at = piece.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (between, number) = piece.split_at(at);
        if !between.is_empty() {
            boxes.push((between, width(between)));
        }
        if !number.is_empty() {
            boxes.push((number, digit));
        }
    }
    if !end.is_empty() {
        boxes.push((end, digit + width(&end[1..])));
    }
    boxes
}

impl TableBar {
    /// The line, `width` wide, with `parts` from the left and the note at the
    /// right. The room for a note is always kept, so nothing moves when it comes.
    fn view(self, width: f32, parts: Vec<Part<'_>>) -> Element<'_, Message> {
        let note = |f: FromBefore| text_width(f.note(), style::size::SMALL, style::SANS);
        let note = note(FromBefore::Loading)
            .max(note(FromBefore::NotApplied))
            .max(note(FromBefore::Changed));
        let needed = parts.iter().filter(|p| p.needed);
        // The space before the note has a gap at both sides.
        let mut left = width - note - BAR_GAP - needed.map(|p| p.width + BAR_GAP).sum::<f32>();
        let mut bar = row![].spacing(BAR_GAP).align_y(Alignment::Center);
        if left >= 0.0 || self.from_before.is_none() {
            for part in parts {
                if !part.needed {
                    let after = left - part.width - BAR_GAP;
                    if after < 0.0 {
                        continue;
                    }
                    left = after;
                }
                bar = bar.push(part.view);
            }
        }
        let note = self.from_before.map(|(from_before, shown)| {
            text(from_before.note())
                .size(style::size::SMALL)
                .wrapping(text::Wrapping::None)
                .style(move |theme| style::faded(style::caution_text(theme), shown))
        });
        bar.push(space().width(Fill)).push(note).height(Fill).into()
    }
}

const EXPORT: &str = "Export…";

/// A button in that line, as wide as [`bar_button_width`].
fn bar_button(label: &str) -> button::Button<'_, Message> {
    button(text(label).size(style::size::BODY)).padding([3, 8])
}

fn bar_button_width(label: &str) -> f32 {
    text_width(label, style::size::BODY, style::SANS) + 16.0
}

/// What the line above the grid says of a result.
struct AboutResult {
    /// How many rows it has, when it can have any.
    rows: Option<String>,
    took: String,
}

impl AboutResult {
    /// With numbers that have counted up to `count`, from 0 to 1. `about_more`
    /// is what there is to say when these are not all rows.
    fn new(rs: &ResultSet, about_more: &str, count: f32) -> Self {
        let rows = rs.has_rows().then(|| {
            // A part does not count up: more of it comes while scrolling. And
            // "0 rows" is wider than "1 row".
            let still = rs.truncated || rs.rows.len() == 1;
            let count = if still { 1.0 } else { count };
            let shown = (rs.rows.len() as f32 * count).round() as u64;
            let rows = format::count(shown, "row");
            if rs.truncated {
                format!("First {rows}{about_more}")
            } else {
                rows
            }
        });
        let took = (rs.elapsed.as_millis() as f32 * count).round() as u64;
        let took = format!("{took} ms");
        Self { rows, took }
    }
}

/// The buttons for one of several results.
#[derive(Clone, Copy)]
struct ResultChoice {
    tab: TabId,
    count: usize,
    selected: usize,
}

impl ResultChoice {
    /// The results around the selected one that have a button in `room`. That one
    /// always has.
    fn around(self, room: f32) -> Range<usize> {
        let width = |i: usize| bar_button_width(&result_label(i)) + BAR_GAP;
        let mut left = room - width(self.selected);
        let mut takes = |i: usize| {
            let fits = width(i) <= left;
            if fits {
                left -= width(i);
            }
            fits
        };
        let mut shown = self.selected..self.selected + 1;
        loop {
            let before = shown.start > 0 && takes(shown.start - 1);
            shown.start -= usize::from(before);
            let after = shown.end < self.count && takes(shown.end);
            shown.end += usize::from(after);
            if !before && !after {
                return shown;
            }
        }
    }

    /// The line, `width` wide. The selected result and Export are always in it.
    /// `last` is what `about` says when its numbers have counted up: room is kept
    /// for that, so no button moves meanwhile.
    fn view<'a>(
        self,
        width: f32,
        about: AboutResult,
        last: &AboutResult,
        tips: &Tips,
    ) -> Element<'a, Message> {
        let wide = |s: &str, font| counted_width(s, font) + BAR_GAP;
        let rows_width = last.rows.as_deref().map_or(0.0, |s| wide(s, style::BOLD));
        let took_width = wide(&last.took, style::SANS);
        let export = match about.rows {
            Some(_) => bar_button_width(EXPORT) + BAR_GAP,
            None => 0.0,
        };
        // Also for the line between the buttons and the rest.
        let room = width - export - 1.0 - BAR_GAP;

        let all = self.around(room - rows_width - took_width);
        let all_fit = all.len() == self.count;
        // Steps to the others, and an "…" on both sides.
        let steps = ["«", "‹", "›", "»"].map(|s| bar_button_width(s) + BAR_GAP);
        let around = steps.iter().sum::<f32>() + 2.0 * wide("…", style::SANS);
        let room = if all_fit { room } else { room - around };
        // The time goes first when there is too little room, and then the end of
        // what is said about the rows.
        let selected = bar_button_width(&result_label(self.selected)) + BAR_GAP;
        let with_time = selected + rows_width + took_width <= room;
        let took_width = if with_time { took_width } else { 0.0 };
        let rows_width = rows_width.min((room - selected - took_width).max(0.0));
        let shown = match all_fit {
            true => all,
            false => self.around(room - rows_width - took_width),
        };

        let mut bar = row![].spacing(BAR_GAP).align_y(Alignment::Center);
        if !all_fit {
            // Before the results, so they stay under the mouse.
            let (before, after) = (shown.start > 0, shown.end < self.count);
            let step = |sign, says, goes: bool, to| {
                let step = bar_button(sign)
                    .style(style::secondary)
                    .on_press_maybe(goes.then_some(Message::SelectResult(self.tab, to)));
                tips.hint(step, Tip::new(says), Side::Below)
            };
            bar = bar
                .push(step("«", "First result", before, 0))
                .push(step(
                    "‹",
                    "Earlier results",
                    before,
                    shown.start.saturating_sub(1),
                ))
                .push(step("›", "Later results", after, shown.end))
                .push(step("»", "Last result", after, self.count - 1));
        }
        let dots = || text("…").style(style::weak_text);
        bar = bar.push((shown.start > 0).then(dots));
        for i in shown.clone() {
            let label = text(result_label(i)).size(style::size::BODY);
            bar = bar.push(
                button(label)
                    .style(style::toggle(i == self.selected))
                    .padding([3, 8])
                    .on_press(Message::SelectResult(self.tab, i)),
            );
        }
        bar = bar.push((shown.end < self.count).then(dots));
        bar = bar.push(rule::vertical(1));
        if let Some(rows) = about.rows {
            let room = (rows_width - BAR_GAP).max(0.0);
            let (words, cut) = shorten(&rows, room, style::size::BODY, style::BOLD);
            let words = text(words)
                .font(style::BOLD)
                .wrapping(text::Wrapping::None)
                .width(room);
            bar = bar.push(match cut {
                true => tips.hint(words, Tip::new(rows), Side::Below),
                false => Element::from(words),
            });
        }
        if with_time {
            let words = text(about.took).wrapping(text::Wrapping::None);
            let words = words.style(style::weak_text);
            bar = bar.push(words.width(took_width - BAR_GAP));
        }
        bar.push((export > 0.0).then(|| export_button(self.tab)))
            .height(Fill)
            .into()
    }
}

fn result_label(i: usize) -> String {
    format!("Result {}", i + 1)
}

fn export_button<'a>(tab: TabId) -> Element<'a, Message> {
    bar_button(EXPORT)
        .style(style::secondary)
        .on_press(Message::OpenExport(tab))
        .into()
}

pub(super) fn query_results<'a>(
    app: &'a App,
    id: TabId,
    q: &'a QueryState,
    database: Option<&'a str>,
    sort: Option<Sort>,
    editable: bool,
    table: Option<TableBar>,
) -> Element<'a, Message> {
    let motion = app.motion;
    if !q.shows_rows() {
        return no_rows_yet(q, database, motion);
    }
    if let Some(e) = &q.error {
        return failed(e, q.finished, motion);
    }
    let Some(rs) = q.selected_result() else {
        return text("No results yet. Run a query to see its results here.")
            .style(style::weak_text)
            .into();
    };

    let bar = if q.shows_busy(motion.now) {
        busy_bar(q, rs, table, motion)
    } else {
        about_bar(app, id, q, rs, table)
    };
    with_grid(app, id, q, rs, sort, editable, bar)
}

/// The place of the rows while there are none: with a sign that the query runs
/// when that takes a while.
fn no_rows_yet<'a>(q: &QueryState, database: Option<&str>, motion: Motion) -> Element<'a, Message> {
    if !q.shows_busy(motion.now) {
        return empty_grid();
    }
    // A big, calm "working" panel, so it is obvious the query runs.
    let elapsed = q.started.map(|s| s.elapsed()).unwrap_or_default();
    let pulse = motion.pulse(1400);
    let target = database
        .map(|d| format!("on {d}"))
        .unwrap_or_else(|| "without a default database".into());
    center(
        column![
            anim::spinner(36.0, motion),
            text("Running query…").size(style::size::HEADING),
            text(format!("{:.1} s", elapsed.as_secs_f32()))
                .size(style::size::TITLE)
                .font(style::MONO),
            text(target)
                .size(style::size::SMALL)
                .style(move |t| style::faded(style::weak_text(t), 0.6 + 0.4 * pulse)),
        ]
        .spacing(8)
        .align_x(Alignment::Center),
    )
    .into()
}

/// What went wrong. It shakes for a moment after the query `finished`.
fn failed(e: &Failure, finished: Option<Instant>, motion: Motion) -> Element<'_, Message> {
    let shake = motion.shake(finished, 500);
    let error_flash = 1.0 - motion.progress(finished, 900);
    container(query_error::view(e, error_flash))
        .padding(iced::Padding {
            top: 0.0,
            bottom: 0.0,
            left: 8.0 + shake,
            right: 8.0 - shake,
        })
        .into()
}

/// The rows, with `bar` above them.
fn with_grid<'a>(
    app: &'a App,
    id: TabId,
    q: &'a QueryState,
    rs: &'a ResultSet,
    sort: Option<Sort>,
    editable: bool,
    bar: Element<'a, Message>,
) -> Element<'a, Message> {
    let motion = app.motion;
    // Everything here animates relative to the moment the query finished.
    let appear = motion.progress(q.finished, 350);
    let flash = 1.0 - motion.progress(q.finished, 1200);

    let bar = container(bar)
        .height(RESULT_BAR)
        .align_y(Alignment::Center)
        .padding([0, 6])
        .width(Fill)
        .style(style::flash(flash));

    // The grid fades in and rises a few pixels.
    let scroll = q.scroll;
    let selection = app.selection_block(id);
    let font = app.grid_font();
    let sorting = q.sort_takes_long(motion.now).then_some(motion);
    let tips = app.pane_tips();
    let grid = container(responsive(move |size| {
        result_grid(
            id,
            rs,
            q.columns(),
            scroll,
            sort,
            sorting,
            editable,
            selection.clone(),
            q.links(),
            font,
            size,
            &tips,
        )
    }))
    .padding(iced::Padding::ZERO.top(anim::lerp(10.0, 0.0, appear)))
    .style(style::fade_in(appear));

    column![bar, grid].spacing(4).into()
}

/// The line above the grid with these parts. They can be asked for more than
/// once: with every new width.
fn bar_of<'a>(
    table: Option<TableBar>,
    parts: impl Fn() -> Vec<Part<'a>> + 'a,
) -> Element<'a, Message> {
    match table {
        Some(table) => responsive(move |size| table.view(size.width, parts())).into(),
        None => row(parts().into_iter().map(|p| p.view))
            .spacing(BAR_GAP)
            .align_y(Alignment::Center)
            .into(),
    }
}

/// That line while the query does something with the rows that are there.
fn busy_bar<'a>(
    q: &QueryState,
    rs: &ResultSet,
    table: Option<TableBar>,
    motion: Motion,
) -> Element<'a, Message> {
    let elapsed = q.started.map(|s| motion.now.saturating_duration_since(s));
    let elapsed = elapsed.unwrap_or_default();
    let since = |doing: &str| format!("{doing}… {:.1} s", elapsed.as_secs_f32());
    let doing = match &q.doing {
        // "0 rows" tells nothing.
        Doing::Export(export) if export.rows == 0 => since("exporting"),
        Doing::Export(export) => format!(
            "exporting… {} · {:.1} s",
            format::count(export.rows, "row"),
            elapsed.as_secs_f32()
        ),
        Doing::Reload { .. } => since("loading"),
        _ => since("loading more"),
    };
    // A table tab has all that was asked for.
    let part = if matches!(q.doing, Doing::Reload { .. }) {
        ""
    } else {
        "First "
    };
    let count = format!("{part}{}", format::count(rs.rows.len() as u64, "row"));
    let counts = matches!(&q.doing, Doing::Export(e) if e.rows > 0);
    bar_of(table, move || {
        vec![
            Part {
                width: 14.0,
                needed: true,
                view: anim::spinner(14.0, motion),
            },
            Part::text(count.clone(), true, true),
            if counts {
                Part::counting(&doing)
            } else {
                Part::text(doing.clone(), false, false)
            },
        ]
    })
}

/// That line when nothing goes on: what there is to say of the result, and the
/// buttons for the others.
fn about_bar<'a>(
    app: &App,
    id: TabId,
    q: &QueryState,
    rs: &'a ResultSet,
    table: Option<TableBar>,
) -> Element<'a, Message> {
    // The numbers count up from zero, which makes a fresh result stand out.
    let count = app.motion.progress(q.finished, 600);
    let about_more = app.about_more(id);
    if q.results.len() > 1 {
        let choice = ResultChoice {
            tab: id,
            count: q.results.len(),
            selected: q.selected.min(q.results.len() - 1),
        };
        let tips = app.pane_tips();
        let about = move |count| AboutResult::new(rs, about_more, count);
        return responsive(move |size| choice.view(size.width, about(count), &about(1.0), &tips))
            .into();
    }
    let in_table = table.and_then(|t| t.in_table).filter(|_| rs.has_rows());
    let in_table = in_table.map(|n| format!("· ≈ {} in table", format::thousands(n)));
    bar_of(table, move || {
        let AboutResult { rows, took } = AboutResult::new(rs, about_more, count);
        let has_rows = rows.is_some();
        let mut parts = Vec::new();
        parts.extend(rows.map(|s| Part::text(s, true, true)));
        parts.extend(in_table.clone().map(|s| Part::text(s, false, true)));
        parts.push(Part::text(took, false, false));
        parts.extend(has_rows.then(|| Part {
            width: bar_button_width(EXPORT),
            needed: true,
            view: export_button(id),
        }));
        parts
    })
}

#[cfg(test)]
mod tests {
    use super::digit_boxes;

    #[test]
    fn numbers_that_count_do_not_move_what_is_beside_them() {
        let boxes = digit_boxes("exporting… 1,111 rows · 12.5 s");
        let words: Vec<_> = boxes.iter().map(|(words, _)| *words).collect();
        let expected = [
            "exporting… ",
            "1",
            ",",
            "1",
            "1",
            "1",
            " rows · ",
            "1",
            "2",
            ".",
            "5 s",
        ];
        assert_eq!(words, expected);
        let widths = |s| -> Vec<f32> { digit_boxes(s).iter().map(|(_, w)| *w).collect() };
        assert_eq!(
            widths("exporting… 1,111 rows · 12.5 s"),
            widths("exporting… 8,406 rows · 48.1 s")
        );
    }
}
