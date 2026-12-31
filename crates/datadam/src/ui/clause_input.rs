//! The `WHERE` and `ORDER BY` fields of the data viewer: the keyword is in the
//! field, in front of the text, but not a part of it.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget};
use iced::advanced::{layout, mouse, renderer};
use iced::keyboard::{Key, key};
use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::text_editor::{self, Binding, Content, KeyPress};
use iced::widget::{Id, text, text_input};
use iced::{Color, Element, Event, Length, Pixels, Point, Rectangle, Size, Vector, window};

use crate::app::{App, Clause, ClauseEdit, DataTab, Message, OpenCompletion, TypedIn};
use crate::ui::highlight::{self, SqlHighlighter};
use crate::ui::style;
use crate::ui::tabs::{completion_key, undo_key, with_suggestions};
use crate::ui::text_width::text_width;
use crate::worker::TabId;
use datadam_core::domain::Dialect;
use datadam_core::domain::sql::TokenKind;

const SIZE: f32 = style::size::BODY;
/// As in iced's own text fields.
const PADDING: f32 = 5.0;
/// The room the caret takes at the end of the text.
const CARET: f32 = 2.0;
/// How much wider than its text the editor is. iced draws the caret and the
/// selection in the wrong place once the editor scrolls sideways by itself, so
/// it never gets a reason to, also not by a long paste.
const SPARE: f32 = 100_000.0;

/// The editor in a field, without the keyword.
pub fn clause_id(tab: TabId, clause: Clause) -> Id {
    Id::from(format!("clause-{clause:?}-{tab}"))
}

/// The field for `clause`. Enter sends `submit`.
pub fn clause_input<'a>(
    app: &'a App,
    tab: TabId,
    clause: Clause,
    data: &'a DataTab,
    submit: Message,
) -> Element<'a, Message> {
    let (portion, min_width) = match clause {
        Clause::Where => (3, 220.0),
        Clause::OrderBy => (2, 180.0),
    };
    let keyword = clause.keyword();
    let dialect = app.tab(tab).map_or(Dialect::MySql, |t| app.dialect(t.conn));
    let at = TypedIn {
        tab,
        clause: Some(clause),
    };
    let list = app.completion.as_ref().filter(|c| c.at == at);
    let content = data.clause(clause).content();
    let empty = content.is_empty();
    let edit = move |edit| Message::Clause { tab, clause, edit };
    let keyword_text = text(keyword)
        .font(style::MONO)
        .size(SIZE)
        .wrapping(Wrapping::None)
        .style(move |theme| {
            if empty {
                style::weak_text(theme)
            } else {
                text::Style {
                    color: highlight::format(&TokenKind::Keyword, theme).color,
                }
            }
        });
    let editor = iced::widget::text_editor(content)
        .id(clause_id(tab, clause))
        .on_action(move |action| edit(ClauseEdit::Do(action)))
        .key_binding(move |press| binding(at, list, press, &submit, edit))
        .font(style::MONO)
        .size(SIZE)
        .padding(0)
        .height(Length::Fill)
        .wrapping(Wrapping::None)
        .highlight_with::<SqlHighlighter>(
            highlight::Settings {
                dialect,
                colours: data.clause(clause).colours(),
            },
            highlight::format,
        )
        .style(|theme, status| text_editor::Style {
            background: Color::TRANSPARENT.into(),
            border: iced::Border::default(),
            ..text_editor::default(theme, status)
        });
    let field = Element::new(ClauseInput {
        children: [keyword_text.into(), editor.into()],
        content,
        keyword_width: text_width(keyword, SIZE, style::MONO) + text_width(" ", SIZE, style::MONO),
        portion,
        min_width,
    });
    with_suggestions(field, list, app.motion)
}

fn binding(
    at: TypedIn,
    list: Option<&OpenCompletion>,
    press: KeyPress,
    submit: &Message,
    edit: impl Fn(ClauseEdit) -> Message,
) -> Option<Binding<Message>> {
    // iced asks for every key press, also while the editor has no focus.
    if !matches!(press.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    if let Some(message) = completion_key(list, &press) {
        return Some(Binding::Custom(Message::Completion(at, message)));
    }
    if let Some(redo) = undo_key(&press) {
        let step = if redo {
            ClauseEdit::Redo
        } else {
            ClauseEdit::Undo
        };
        return Some(Binding::Custom(edit(step)));
    }
    match press.key {
        Key::Named(key::Named::Enter) => Some(Binding::Custom(submit.clone())),
        // The app closes the list; the field would lose its focus.
        Key::Named(key::Named::Escape) if list.is_some() => None,
        // There is no other line; the app moves the selected cell.
        Key::Named(key::Named::ArrowUp | key::Named::ArrowDown) => None,
        _ => Binding::from_key_press(press),
    }
}

struct ClauseInput<'a> {
    /// The keyword and the editor.
    children: [Element<'a, Message>; 2],
    content: &'a Content,
    /// With the space behind it.
    keyword_width: f32,
    portion: u16,
    /// Rather than get narrower, it pushes what is next to it out of the window.
    min_width: f32,
}

#[derive(Default)]
struct State {
    /// How far the text is scrolled to the left.
    offset: f32,
    /// Whether the editor had the focus when `offset` was chosen.
    focused: bool,
    /// The button went down in the field and is not up yet.
    dragging: bool,
}

fn has_focus(editor: &Tree) -> bool {
    editor
        .state
        .downcast_ref::<text_editor::State<SqlHighlighter>>()
        .is_focused()
}

/// The offset that keeps the caret in view, as close as possible to `offset`.
fn follow(offset: f32, caret: f32, text: f32, room: f32) -> f32 {
    let last = (text + CARET - room).max(0.0);
    offset.min(caret).max(caret + CARET - room).clamp(0.0, last)
}

impl ClauseInput<'_> {
    /// Where the caret is in the text, and how wide the text is.
    fn widths(&self) -> (f32, f32) {
        let at = self.content.cursor().position;
        let Some(line) = self.content.line(at.line) else {
            return (0.0, 0.0);
        };
        let width = |s: &str| text_width(s, SIZE, style::MONO);
        let (before, after) = line.text.split_at(at.column.min(line.text.len()));
        let caret = width(before);
        (caret, caret + width(after))
    }

    /// The part of the field where the text is.
    fn text_area(&self, field: Rectangle) -> Rectangle {
        let inner = field.shrink(PADDING);
        Rectangle {
            x: inner.x + self.keyword_width,
            width: (inner.width - self.keyword_width).max(0.0),
            ..inner
        }
    }

    /// The cursor as the editor gets it. All of the field counts as the editor,
    /// and nothing next to it, where the wide editor goes on out of sight.
    fn cursor_for_editor(
        field: Rectangle,
        editor: Rectangle,
        cursor: mouse::Cursor,
        dragging: bool,
    ) -> mouse::Cursor {
        match cursor.position() {
            Some(at) if dragging || field.contains(at) => mouse::Cursor::Available(Point::new(
                at.x.clamp(editor.x, editor.x + editor.width - 1.0),
                editor.center_y(),
            )),
            _ => mouse::Cursor::Unavailable,
        }
    }
}

impl Widget<Message, iced::Theme, iced::Renderer> for ClauseInput<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::FillPortion(self.portion), Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let line = f32::from(LineHeight::default().to_absolute(Pixels(SIZE)));
        let size = Size::new(limits.max().width.max(self.min_width), line + 2.0 * PADDING);
        let area = self.text_area(Rectangle::with_size(size));
        let (caret, text) = self.widths();
        let focused = has_focus(&tree.children[1]);
        let state = tree.state.downcast_mut::<State>();
        state.focused = focused;
        // Without the focus it shows the start, like iced's own fields.
        state.offset = if focused {
            follow(state.offset, caret, text, area.width)
        } else {
            0.0
        };
        let offset = state.offset;
        let [keyword, editor] = &mut self.children;
        let keyword = keyword.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, Size::new(self.keyword_width, line)),
        );
        let editor = editor.as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &layout::Limits::new(Size::ZERO, Size::new(text + SPARE, line)),
        );
        layout::Node::with_children(
            size,
            vec![
                keyword.move_to(Point::new(PADDING, PADDING)),
                editor.move_to(area.position() - Vector::new(offset, 0.0)),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        for ((child, tree), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child
                .as_widget_mut()
                .operate(tree, layout, renderer, operation);
        }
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
        let field = layout.bounds();
        let editor = layout.child(1);
        let state = tree.state.downcast_mut::<State>();
        match event {
            // The editor would take it, but has nothing to scroll to.
            Event::Mouse(mouse::Event::WheelScrolled { .. }) => return,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.dragging = cursor.is_over(field);
            }
            _ => {}
        }
        let cursor = Self::cursor_for_editor(field, editor.bounds(), cursor, state.dragging);
        self.children[1].as_widget_mut().update(
            &mut tree.children[1],
            event,
            editor,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        match event {
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.dragging = false;
            }
            // The focus can come and go without a message, which would lay it
            // out again.
            Event::Window(window::Event::RedrawRequested(_))
                if state.focused != has_focus(&tree.children[1]) =>
            {
                shell.invalidate_layout();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::default()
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
        use iced::advanced::Renderer as _;

        let field = layout.bounds();
        let is_hovered = cursor.is_over(field);
        let status = if has_focus(&tree.children[1]) {
            text_input::Status::Focused { is_hovered }
        } else if is_hovered {
            text_input::Status::Hovered
        } else {
            text_input::Status::Active
        };
        let look = text_input::default(theme, status);
        renderer.fill_quad(
            renderer::Quad {
                bounds: field,
                border: look.border,
                ..renderer::Quad::default()
            },
            look.background,
        );
        self.children[0].as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.child(0),
            cursor,
            viewport,
        );
        let Some(visible) = self.text_area(field).intersection(viewport) else {
            return;
        };
        renderer.with_layer(visible, |renderer| {
            self.children[1].as_widget().draw(
                &tree.children[1],
                renderer,
                theme,
                style,
                layout.child(1),
                cursor,
                &visible,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::follow;

    #[test]
    fn the_text_moves_only_as_far_as_the_caret_needs() {
        // It fits.
        assert_eq!(follow(0.0, 50.0, 50.0, 100.0), 0.0);
        // Typing at the end of a long text, then going back in it.
        assert_eq!(follow(0.0, 300.0, 300.0, 100.0), 202.0);
        assert_eq!(follow(202.0, 250.0, 300.0, 100.0), 202.0);
        assert_eq!(follow(202.0, 150.0, 300.0, 100.0), 150.0);
        // What was erased leaves no gap at the end.
        assert_eq!(follow(202.0, 210.0, 210.0, 100.0), 112.0);
    }
}
