//! Selecting text in the log with the mouse. The log draws only the lines in view,
//! so the selection is kept as places in its lines, and not by the widgets.

use std::ops::Range;
use std::time::Instant;

use iced::advanced::mouse::{self, click};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Renderer as _, Shell, Widget, layout, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, window};

use super::log::whole_signs;
use crate::app::Message;

/// Before the character that starts at this byte of the line with this number. Lines
/// keep their number when older ones go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub line: u64,
    pub byte: usize,
}

/// What a selection grows by: one click, two or three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Character,
    Word,
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LogSelect {
    /// The mouse is pressed in the log.
    Press(Place, Unit),
    /// It moved, still pressed. The log then scrolls to this far from its end.
    Drag(Place, Option<f32>),
    /// It is pressed somewhere else.
    Leave,
}

/// Also there when it is empty: the log is then what was clicked last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    /// What was clicked first. It stays selected.
    anchor: (Place, Place),
    from: Place,
    to: Place,
    unit: Unit,
}

/// The lines of the log, and the number of the first one.
#[derive(Clone, Copy)]
pub struct Lines<'a> {
    pub lines: &'a [String],
    pub first: u64,
}

impl<'a> Lines<'a> {
    fn line(self, number: u64) -> Option<&'a str> {
        let at = usize::try_from(number.checked_sub(self.first)?).ok()?;
        self.lines.get(at).map(String::as_str)
    }

    /// The word or line around a place.
    fn around(self, at: Place, unit: Unit) -> (Place, Place) {
        let line = self.line(at.line).unwrap_or_default();
        let bytes = match unit {
            Unit::Character => at.byte..at.byte,
            Unit::Word => whole_signs(line, word(line, at.byte)),
            Unit::Line => 0..line.len(),
        };
        let place = |byte| Place { byte, ..at };
        (place(bytes.start), place(bytes.end))
    }
}

/// A word has what is in a path, a version and the name of a table too. Anything
/// else is one of its own, and spaces belong together.
fn word(line: &str, at: usize) -> Range<usize> {
    let kind = |c: char| match c {
        c if c.is_alphanumeric() || "_-./".contains(c) => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    let (before, behind) = line.split_at_checked(at).unwrap_or((line, ""));
    // At the end of the line it is the last one.
    let Some(c) = behind.chars().next().or(before.chars().next_back()) else {
        return at..at;
    };
    let same = |other: char| kind(other) == kind(c) && kind(c) != 2;
    let start = before.trim_end_matches(same).len();
    let end = line.len() - behind.trim_start_matches(same).len();
    if start == end {
        // One sign.
        let size = c.len_utf8();
        return if behind.is_empty() {
            at - size..at
        } else {
            at..at + size
        };
    }
    start..end
}

impl Selection {
    pub fn new(lines: Lines<'_>, at: Place, unit: Unit) -> Self {
        let (from, to) = lines.around(at, unit);
        Self {
            anchor: (from, to),
            from,
            to,
            unit,
        }
    }

    pub fn all(lines: Lines<'_>) -> Self {
        let line = lines.first + (lines.lines.len() as u64).saturating_sub(1);
        let mut all = Self::new(
            lines,
            Place {
                line: lines.first,
                byte: 0,
            },
            Unit::Line,
        );
        all.extend(lines, Place { line, byte: 0 });
        all
    }

    /// Selects from what was clicked first to this place.
    pub fn extend(&mut self, lines: Lines<'_>, to: Place) {
        let (from, to) = lines.around(to, self.unit);
        self.from = self.anchor.0.min(from);
        self.to = self.anchor.1.max(to);
    }

    pub fn is_empty(&self) -> bool {
        self.from == self.to
    }

    /// The bytes that are selected of a line with this number and length.
    pub fn bytes_of(&self, line: u64, len: usize) -> Range<usize> {
        if line < self.from.line || line > self.to.line {
            return 0..0;
        }
        let start = if line == self.from.line {
            self.from.byte
        } else {
            0
        };
        let end = if line == self.to.line {
            self.to.byte
        } else {
            len
        };
        start.min(len)..end.min(len)
    }

    /// Whether the end of this line is selected, and some of the next one.
    pub fn goes_on_after(&self, line: u64) -> bool {
        (self.from.line..self.to.line).contains(&line)
    }

    /// The text, without the breaks of lines that are wrapped. Lines that are gone
    /// from the log are not in it.
    pub fn text(&self, lines: Lines<'_>) -> String {
        let numbers = self.from.line.max(lines.first)..=self.to.line;
        let parts = numbers.map_while(|number| {
            let line = lines.line(number)?;
            line.get(self.bytes_of(number, line.len()))
        });
        parts.collect::<Vec<_>>().join("\n")
    }
}

/// How wide the scrollbar is, where there is nothing to select.
const SCROLLBAR: f32 = 10.0;

/// How much of the distance to the log it scrolls in a second, when the mouse is
/// dragged above or below it.
const PULL: f32 = 12.0;

/// What is around the scrollable of the log. It handles the mouse and draws what is
/// behind the text that is selected.
pub struct Selectable<'a> {
    pub content: Element<'a, Message>,
    /// The place at a point in all lines, of which the first is at the top.
    pub place_at: Box<dyn Fn(Point) -> Option<Place> + 'a>,
    /// What is selected, from the top left of the panel.
    pub selected: Vec<Rectangle>,
    /// Whether the log was clicked last.
    pub active: bool,
    /// How far all lines are scrolled, and how far they can be.
    pub scrolled: f32,
    pub furthest: f32,
}

#[derive(Default)]
struct State {
    last_click: Option<click::Click>,
    /// While the mouse is pressed.
    drag: Option<Drag>,
}

struct Drag {
    mouse: Point,
    place: Place,
    last_frame: Option<Instant>,
}

impl Selectable<'_> {
    fn place(&self, bounds: Rectangle, mouse: Point, scrolled: f32) -> Option<Place> {
        // Outside, the nearest row in view.
        let y = (mouse.y - bounds.y).clamp(0.0, (bounds.height - 1.0).max(0.0));
        (self.place_at)(Point::new(mouse.x - bounds.x, y + scrolled))
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for Selectable<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let used_before = shell.is_event_captured();
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<State>();
        match event {
            // A right click takes the selection with it, as it does in the rows.
            Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left | mouse::Button::Right,
            )) if !cursor.is_over(bounds) => {
                if self.active {
                    shell.publish(Message::LogSelect(LogSelect::Leave));
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(mouse) = cursor.position_over(bounds) else {
                    return;
                };
                // The scrollbar uses it.
                if shell.is_event_captured() && !used_before {
                    return;
                }
                let Some(place) = self.place(bounds, mouse, self.scrolled) else {
                    return;
                };
                let click = click::Click::new(mouse, mouse::Button::Left, state.last_click);
                let unit = match click.kind() {
                    click::Kind::Single => Unit::Character,
                    click::Kind::Double => Unit::Word,
                    click::Kind::Triple => Unit::Line,
                };
                state.last_click = Some(click);
                state.drag = Some(Drag {
                    mouse,
                    place,
                    last_frame: None,
                });
                shell.publish(Message::LogSelect(LogSelect::Press(place, unit)));
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Window(window::Event::Unfocused) => state.drag = None,
            // Also outside the panel, and then `cursor` can have no position.
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let Some(drag) = &mut state.drag else { return };
                drag.mouse = *position;
                if let Some(place) = self.place(bounds, *position, self.scrolled)
                    && place != drag.place
                {
                    drag.place = place;
                    shell.publish(Message::LogSelect(LogSelect::Drag(place, None)));
                }
                if outside(bounds, *position) != 0.0 {
                    shell.request_redraw();
                }
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                let Some(drag) = &mut state.drag else { return };
                let pull = outside(bounds, drag.mouse);
                let before = drag.last_frame.replace(*now);
                if pull == 0.0 {
                    drag.last_frame = None;
                    return;
                }
                let past = before.map_or(0.0, |b| now.saturating_duration_since(b).as_secs_f32());
                // A frame that took long is no reason to jump.
                let by = pull * PULL * past.min(0.1);
                let scrolled = (self.scrolled + by).clamp(0.0, self.furthest);
                let at_end = if pull < 0.0 { 0.0 } else { self.furthest };
                if scrolled != self.scrolled
                    && let Some(place) = self.place(bounds, drag.mouse, scrolled)
                {
                    drag.place = place;
                    let from_end = Some(self.furthest - scrolled);
                    shell.publish(Message::LogSelect(LogSelect::Drag(place, from_end)));
                }
                if scrolled != at_end {
                    shell.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let inner = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        let text = Rectangle {
            width: layout.bounds().width - SCROLLBAR,
            ..layout.bounds()
        };
        if inner == mouse::Interaction::None && cursor.is_over(text) {
            mouse::Interaction::Text
        } else {
            inner
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        // Not in a layer of its own: that would come over the text. So what sticks out
        // of the panel is cut off here.
        let color = theme.extended_palette().primary.weak.color;
        for part in &self.selected {
            let part = *part + Vector::new(bounds.x, bounds.y);
            if let Some(bounds) = part.intersection(&bounds) {
                let quad = renderer::Quad {
                    bounds,
                    ..renderer::Quad::default()
                };
                renderer.fill_quad(quad, color);
            }
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

/// How far the mouse is above (less than 0) or below the panel.
fn outside(bounds: Rectangle, mouse: Point) -> f32 {
    let below = (mouse.y - bounds.y - bounds.height).max(0.0);
    below + (mouse.y - bounds.y).min(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u64, byte: usize) -> Place {
        Place { line, byte }
    }

    #[test]
    fn two_clicks_take_a_path_or_a_name_as_a_word() {
        let line = "to /home/tim/é.csv · `db`.`t`, 9.9  x";
        let of = |part: &str| {
            let start = line.find(part).unwrap();
            &line[word(line, start)]
        };
        assert_eq!(of("tim"), "/home/tim/é.csv");
        assert_eq!(of("·"), "·");
        assert_eq!(of("db"), "db");
        assert_eq!(of("9.9"), "9.9");
        assert_eq!(of("  "), "  ");
        assert_eq!(&line[word(line, line.len())], "x");
        assert_eq!(&"a)"[word("a)", 2)], ")");
        assert_eq!(word("", 0), 0..0);
    }

    #[test]
    fn a_selection_grows_both_ways_and_by_words_or_lines() {
        let log = ["first line", "second", "third one"].map(String::from);
        let lines = Lines {
            lines: &log,
            first: 7,
        };
        let select = |from, to, unit| {
            let mut selection = Selection::new(lines, from, unit);
            selection.extend(lines, to);
            selection.text(lines)
        };
        let all = "first line\nsecond\nthird one";
        assert_eq!(select(at(7, 6), at(8, 3), Unit::Character), "line\nsec");
        assert_eq!(select(at(8, 3), at(7, 6), Unit::Character), "line\nsec");
        assert_eq!(
            select(at(7, 8), at(9, 1), Unit::Word),
            "line\nsecond\nthird"
        );
        // The word that was clicked first stays.
        assert_eq!(select(at(9, 7), at(9, 1), Unit::Word), "third one");
        assert_eq!(select(at(8, 3), at(7, 3), Unit::Line), "first line\nsecond");
        assert_eq!(Selection::all(lines).text(lines), all);
        assert!(Selection::new(lines, at(8, 3), Unit::Character).is_empty());
    }

    #[test]
    fn lines_that_are_gone_are_not_copied() {
        let log = ["one", "two"].map(String::from);
        let before = Lines {
            lines: &log,
            first: 0,
        };
        let selection = Selection::all(before);
        let left = Lines {
            lines: &log[1..],
            first: 1,
        };
        assert_eq!(selection.text(left), "two");
        let none = Lines {
            lines: &[],
            first: 2,
        };
        assert_eq!(selection.text(none), "");
        assert_eq!(Selection::all(none).text(none), "");
    }
}
