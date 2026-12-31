//! Small floating window with the row a foreign key value refers to. Keys in
//! that row can be followed; the back button returns to the previous row.

use iced::widget::{
    button, column, container, float, mouse_area, opaque, pin, row, rule, scrollable, space, stack,
    text,
};
use iced::{Alignment, Element, Fill, Length, Point, Vector};

use crate::app::{App, Message};
use crate::ui::{anim, focus, in_view, style};
use datadam_core::domain::ConnId;
use datadam_core::domain::fk::ColumnLink;
use datadam_core::domain::{Cell, ColumnMeta, PeekRow, RowKey};

pub enum PeekState {
    Loading,
    /// No row has this key (any more).
    Missing,
    Failed(String),
    Ready {
        columns: Vec<ColumnMeta>,
        cells: Vec<Cell>,
    },
}

pub struct PeekEntry {
    /// Matches the worker's answer to this entry's request.
    pub id: u64,
    pub database: String,
    pub table: String,
    pub key: RowKey,
    pub state: PeekState,
    pub links: PeekLinks,
}

/// The foreign key of each column of the shown row. The app works them out when they
/// changed, not for every frame: see `App::keep_peek_links`.
#[derive(Default)]
pub struct PeekLinks {
    /// The connection and the changes of its keys that they were worked out from.
    pub(crate) of: Option<(u64, u64)>,
    pub(crate) links: Vec<Option<ColumnLink>>,
}

pub struct FkPeek {
    pub conn: ConnId,
    /// Where it was opened (the mouse), in window coordinates.
    pub at: Point,
    /// The rows followed so far; the last one is shown.
    pub stack: Vec<PeekEntry>,
    /// The rows gone back from; the last one is the next one forward.
    ahead: Vec<PeekEntry>,
    /// How far the list of columns is scrolled.
    pub(crate) scrolled: f32,
}

/// Request ids are unique for the whole run, so a late answer meant for an
/// earlier (closed) window can never land in a new one.
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl FkPeek {
    /// A window for the row `key` refers to; returns it and the request id.
    pub fn open(
        conn: ConnId,
        at: Point,
        database: String,
        table: String,
        key: RowKey,
    ) -> (Self, u64) {
        let mut peek = Self {
            conn,
            at,
            stack: Vec::new(),
            ahead: Vec::new(),
            scrolled: 0.0,
        };
        let id = peek.follow(database, table, key);
        (peek, id)
    }

    /// Follows a key from the shown row; returns the request id.
    pub fn follow(&mut self, database: String, table: String, key: RowKey) -> u64 {
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.ahead.clear();
        self.stack.push(PeekEntry {
            id,
            database,
            table,
            key,
            state: PeekState::Loading,
            links: PeekLinks::default(),
        });
        id
    }

    /// Back to the previous row. The first one stays: then this is `false`.
    pub fn back(&mut self) -> bool {
        if self.stack.len() < 2 {
            return false;
        }
        self.ahead.extend(self.stack.pop());
        true
    }

    /// To the row that [`Self::back`] left, if any.
    pub fn forward(&mut self) {
        self.stack.extend(self.ahead.pop());
    }

    /// The worker's answer; ignored when its row can no longer be shown.
    pub fn loaded(&mut self, id: u64, result: Result<Option<PeekRow>, String>) {
        let mut entries = self.stack.iter_mut().chain(&mut self.ahead);
        // One that was given up can still be answered, by an older server.
        let waits = |e: &&mut PeekEntry| e.id == id && matches!(e.state, PeekState::Loading);
        let Some(entry) = entries.find(waits) else {
            return;
        };
        entry.state = match result {
            Ok(Some((columns, cells))) => PeekState::Ready { columns, cells },
            Ok(None) => PeekState::Missing,
            Err(e) => PeekState::Failed(e),
        };
        entry.links = PeekLinks::default();
    }

    /// Rows still loading will never get an answer (the connection failed).
    pub fn fail_loading(&mut self, reason: &str) {
        for entry in self.stack.iter_mut().chain(&mut self.ahead) {
            if matches!(entry.state, PeekState::Loading) {
                entry.state = PeekState::Failed(reason.to_string());
            }
        }
    }

    pub fn current(&self) -> &PeekEntry {
        self.stack.last().expect("a peek always shows a row")
    }

    pub(crate) fn current_mut(&mut self) -> &mut PeekEntry {
        self.stack.last_mut().expect("a peek always shows a row")
    }
}

const WIDTH: f32 = 420.0;
const MAX_HEIGHT: f32 = 480.0;
/// The height of one column → value line, what is between two, and the room for them.
const ROW_HEIGHT: f32 = style::size::BODY * 1.3;
const SPACING: f32 = 6.0;
const ROWS_FIT: f32 = 330.0;
/// Longest value shown on one line; the rest is cut off with "…".
const MAX_VALUE_CHARS: usize = 120;

/// The window, floating next to where it was opened.
pub fn view<'a>(app: &'a App, peek: &'a FkPeek) -> Element<'a, Message> {
    let entry = peek.current();
    let back = button(text("←").size(style::size::BODY))
        .style(style::flat)
        .padding([2, 8])
        .on_press_maybe((peek.stack.len() > 1).then_some(Message::PeekBack));
    let title = column![
        text(format!("{}.{}", entry.database, entry.table)).font(style::BOLD),
        text(entry.key.label())
            .size(style::size::SMALL)
            .font(style::MONO)
            .style(style::weak_text),
    ]
    .spacing(2)
    .width(Fill);
    let close = button(text("✖").size(style::size::SMALL))
        .style(style::flat)
        .padding([4, 6])
        .on_press(Message::PeekClose);
    let header = row![back, title, close]
        .spacing(6)
        .align_y(Alignment::Center);

    let body: Element<'a, Message> = match &entry.state {
        PeekState::Loading => row![anim::spinner(14.0, app.motion), text("Loading…")]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
        PeekState::Missing => text(format!(
            "No row in {} with {}",
            entry.table,
            entry.key.label()
        ))
        .style(style::weak_text)
        .into(),
        PeekState::Failed(e) => text(format!("✖ {e}")).style(style::error_text).into(),
        PeekState::Ready { columns, cells } => {
            let heights = std::iter::repeat_n(ROW_HEIGHT, columns.len());
            let part = in_view::part(heights, SPACING, peek.scrolled, MAX_HEIGHT);
            let (start, count) = (part.start, part.len());
            let lines = columns.iter().zip(cells).enumerate();
            let rows = lines.skip(start).take(count).map(|(i, (c, cell))| {
                let links = &entry.links.links;
                let followable = links
                    .get(i)
                    .and_then(Option::as_ref)
                    .is_some_and(|l| l.key(cells).is_some());
                row![
                    text(&c.name)
                        .size(style::size::SMALL)
                        .style(style::weak_text)
                        .width(140)
                        .wrapping(text::Wrapping::None),
                    container(value(cell, followable.then_some(i)))
                        .width(Fill)
                        .clip(true),
                ]
                .spacing(10)
                .height(ROW_HEIGHT)
                .align_y(Alignment::Center)
                .into()
            });
            let step = ROW_HEIGHT + SPACING;
            let on_scroll = in_view::OnScroll {
                made_for: peek.scrolled,
                tell: Box::new(Message::PeekScrolled),
            };
            let list = in_view::part_at(
                columns.len() as f32 * step - SPACING,
                start as f32 * step,
                column(rows).spacing(SPACING).into(),
                on_scroll,
            );
            // A wide row scrolls within the window instead of pushing the
            // buttons out of it.
            // Each counts for a little more than it is.
            let fits = columns.len() as f32 * (22.0 + SPACING) <= ROWS_FIT;
            scrollable(container(list).padding(iced::Padding::ZERO.right(12)))
                .height(if fits { Length::Shrink } else { Length::Fill })
                .into()
        }
    };
    let open_table = button(text("Open table").size(style::size::BODY))
        .style(style::secondary)
        .padding([3, 10])
        .on_press(Message::PeekOpenTable);
    let window = container(
        column![
            header,
            rule::horizontal(1),
            body,
            row![space().width(Fill), open_table],
        ]
        .spacing(10),
    )
    .padding(12)
    .width(WIDTH)
    .max_height(MAX_HEIGHT)
    .style(style::popup);

    // Next to the mouse, but inside the window.
    let bounds = app.pointer.bounds();
    let x = (peek.at.x + 8.0).min(bounds.width - WIDTH - 8.0).max(0.0);
    let y = (peek.at.y + 8.0)
        .min(bounds.height - MAX_HEIGHT - 8.0)
        .max(0.0);
    let shown = app.motion.progress(app.peek_opened, 160);
    let window = float(window)
        .scale(anim::lerp(0.96, 1.0, shown))
        .translate(move |_, _| Vector::new(0.0, anim::lerp(-8.0, 0.0, shown)));

    layer(pin(opaque(window)).x(x).y(y))
}

/// Puts the window over the rest of the UI: a click next to it closes it, and
/// keys do not reach the inputs below.
pub(crate) fn layer<'a>(window: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    focus::trap(stack![
        mouse_area(space().width(Fill).height(Fill))
            .on_press(Message::PeekClose)
            .on_right_press(Message::PeekClose),
        window.into(),
    ])
}

/// One value: NULL greyed, BLOBs by size, long text cut off. `follow` is the
/// column index when the value is a key that can be followed.
fn value<'a>(cell: &'a Cell, follow: Option<usize>) -> Element<'a, Message> {
    match cell {
        Cell::Null => text("NULL")
            .font(style::ITALIC)
            .style(style::weak_text)
            .into(),
        Cell::Binary { len, .. } => text(format!("[BLOB {len} bytes]"))
            .style(style::weak_text)
            .into(),
        Cell::Text(s) => {
            let first = s.lines().next().unwrap_or("");
            let mut shown: String = first.chars().take(MAX_VALUE_CHARS).collect();
            if shown.len() < s.len() {
                shown.push('…');
            }
            let value = text(shown).wrapping(text::Wrapping::None);
            match follow {
                Some(i) => row![
                    value,
                    mouse_area(text("↗").style(style::accent_text))
                        .on_press(Message::PeekFollow(i))
                        .interaction(iced::mouse::Interaction::Pointer),
                ]
                .spacing(6)
                .into(),
                None => value.into(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(v: &str) -> RowKey {
        RowKey(vec![("id".into(), v.into())])
    }

    fn row(v: &str) -> Result<Option<PeekRow>, String> {
        Ok(Some((
            vec![ColumnMeta {
                name: "id".into(),
                type_name: "INT".into(),
                origin: None,
            }],
            vec![Cell::Text(v.into())],
        )))
    }

    fn shown(p: &FkPeek) -> String {
        match &p.current().state {
            PeekState::Ready { cells, .. } => match &cells[0] {
                Cell::Text(s) => format!("{}:{s}", p.current().table),
                _ => unreachable!(),
            },
            PeekState::Loading => "loading".into(),
            PeekState::Missing => "missing".into(),
            PeekState::Failed(e) => e.clone(),
        }
    }

    #[test]
    fn a_row_that_was_given_up_does_not_come_after_all() {
        let (mut p, a) = FkPeek::open(1, Point::ORIGIN, "shop".into(), "customer".into(), key("7"));
        p.fail_loading("gone");
        p.loaded(a, row("7"));
        assert_eq!(shown(&p), "gone");
    }

    #[test]
    fn follow_and_back_keep_entries() {
        let (mut p, a) = FkPeek::open(1, Point::ORIGIN, "shop".into(), "customer".into(), key("7"));
        assert_eq!(shown(&p), "loading");
        p.loaded(a, row("7"));
        assert_eq!(shown(&p), "customer:7");
        let b = p.follow("shop".into(), "country".into(), key("NL"));
        p.loaded(b, row("NL"));
        let c = p.follow("shop".into(), "continent".into(), key("EU"));
        p.loaded(c, row("EU"));
        assert_eq!(shown(&p), "continent:EU");
        p.back();
        assert_eq!(shown(&p), "country:NL");
        p.back();
        assert_eq!(shown(&p), "customer:7");
        p.back();
        assert_eq!(p.stack.len(), 1, "the first row stays");
    }

    #[test]
    fn late_response_for_popped_entry_waits_for_forward() {
        let (mut p, a) = FkPeek::open(1, Point::ORIGIN, "shop".into(), "customer".into(), key("7"));
        p.loaded(a, row("7"));
        let b = p.follow("shop".into(), "country".into(), key("NL"));
        p.back();
        p.loaded(b, row("NL"));
        assert_eq!(shown(&p), "customer:7");
        assert_eq!(p.stack.len(), 1);
        p.forward();
        assert_eq!(shown(&p), "country:NL");
        p.forward();
        assert_eq!(shown(&p), "country:NL", "nothing further");
    }

    #[test]
    fn following_another_key_drops_the_way_forward() {
        let (mut p, _) = FkPeek::open(1, Point::ORIGIN, "shop".into(), "customer".into(), key("7"));
        p.follow("shop".into(), "country".into(), key("NL"));
        p.back();
        p.follow("shop".into(), "city".into(), key("3"));
        p.forward();
        assert_eq!(p.current().table, "city");
        assert_eq!(p.stack.len(), 2);
    }

    #[test]
    fn missing_row_state() {
        let (mut p, a) = FkPeek::open(1, Point::ORIGIN, "shop".into(), "customer".into(), key("9"));
        p.loaded(a, Ok(None));
        assert_eq!(shown(&p), "missing");
        let (mut p, a) = FkPeek::open(1, Point::ORIGIN, "shop".into(), "customer".into(), key("9"));
        p.loaded(a, Err("gone".into()));
        assert_eq!(shown(&p), "gone");
    }

    #[test]
    fn a_new_peek_ignores_answers_for_an_old_one() {
        let (old, old_id) = FkPeek::open(
            ConnId::default(),
            Point::ORIGIN,
            "shop".into(),
            "customer".into(),
            key("7"),
        );
        drop(old);
        let (mut new, new_id) = FkPeek::open(
            ConnId::default(),
            Point::ORIGIN,
            "shop".into(),
            "customer".into(),
            key("9"),
        );
        assert_ne!(old_id, new_id);
        new.loaded(old_id, row("customer 7"));
        assert!(matches!(new.current().state, PeekState::Loading));
    }
}
