//! Small custom widgets that iced does not ship.

use std::cell::Cell;
use std::rc::Rc;

use crate::app::SavedQueryMessage;
use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, clipboard};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, window};

/// Where the mouse cursor is in window coordinates, and how big the window
/// content is. Shared between the view and `update`, so context menus can
/// open at the cursor without a message for every mouse move.
#[derive(Clone, Debug, Default)]
pub struct Pointer {
    position: Rc<Cell<Point>>,
    bounds: Rc<Cell<Size>>,
    held: Rc<Cell<bool>>,
    taken: Rc<Cell<Option<Taken>>>,
}

/// A key whose press was not for the main window. While it is held down it does
/// nothing there either.
#[derive(Clone, Copy, Debug)]
struct Taken {
    key: keyboard::key::Physical,
    by: TakenBy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TakenBy {
    /// Such as Cmd+S: when Cmd is let go first, the S would be typed.
    Shortcut,
    /// The key goes on in that window, and not in what has the focus after it.
    Window,
}

impl Pointer {
    /// Whether this is a key that is still held after what took it. `in_window`:
    /// a window of the saved queries is open.
    fn is_left_over(&self, event: &Event, in_window: bool) -> bool {
        let Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            repeat,
            ..
        }) = event
        else {
            return false;
        };
        let taken = self.taken.get().filter(|taken| taken.key == *physical_key);
        if *repeat {
            return taken.is_some_and(|taken| taken.by == TakenBy::Shortcut || !in_window);
        }
        let by = if saved_query_key(key, *physical_key, *modifiers).is_some() {
            Some(TakenBy::Shortcut)
        } else {
            in_window.then_some(TakenBy::Window)
        };
        // Another key, such as Shift, does not end that the first one is held.
        if by.is_some() || taken.is_some() {
            let key = *physical_key;
            self.taken.set(by.map(|by| Taken { key, by }));
        }
        false
    }

    pub fn position(&self) -> Point {
        self.position.get()
    }

    pub fn bounds(&self) -> Size {
        self.bounds.get()
    }

    /// Whether a button is down, such as while something is dragged.
    pub fn is_held(&self) -> bool {
        self.held.get()
    }
}

/// Cmd+S, Cmd+Shift+S and Cmd+O (or with Ctrl) work wherever the focus is.
pub fn saved_query_key(
    key: &Key,
    physical_key: keyboard::key::Physical,
    modifiers: Modifiers,
) -> Option<SavedQueryMessage> {
    // With Alt it can be a character, such as with AltGr on Windows.
    if !modifiers.command() || modifiers.alt() {
        return None;
    }
    let letter = key.to_latin(physical_key)?.to_ascii_lowercase();
    match (letter, modifiers.shift()) {
        ('s', false) => Some(SavedQueryMessage::Save),
        ('s', true) => Some(SavedQueryMessage::SaveAs),
        ('o', false) => Some(SavedQueryMessage::Find),
        _ => None,
    }
}

/// Whether no widget may see this: a key that is held, or one that is for the
/// whole window. On macOS that has a text too, which a field would add.
fn is_for_the_app(event: &Event) -> bool {
    let has_key = match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            ..
        }) => saved_query_key(key, *physical_key, *modifiers).is_some(),
        _ => false,
    };
    has_key || is_held_action(event)
}

/// Whether an event is a key that is held down, and that does something which
/// must happen once for each press: copy, run, or close. Moving and editing go
/// on, such as with Backspace, Ctrl+V and Ctrl+Z.
///
/// Enter without Ctrl is not here: it also starts a new line. Where it sends
/// something, see [`enter_once`].
pub fn is_held_action(event: &Event) -> bool {
    let Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        physical_key,
        modifiers,
        repeat: true,
        ..
    }) = event
    else {
        return false;
    };
    match key {
        Key::Named(Named::Escape) => true,
        Key::Named(Named::Enter) => modifiers.command(),
        // With Alt it can be a character, such as with AltGr on Windows.
        _ => {
            modifiers.command()
                && !modifiers.contains(Modifiers::ALT)
                && matches!(
                    key.to_latin(*physical_key),
                    Some('a' | 'c' | 'o' | 's' | 'x')
                )
        }
    }
}

fn is_held_enter(event: &Event) -> bool {
    matches!(
        event,
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Enter),
            repeat: true,
            ..
        })
    )
}

/// For a field where Enter sends something: that happens once for each press,
/// not again and again while the key is held down.
pub fn enter_once<'a, Message: 'a>(field: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Tracker {
        pointer: None,
        in_window: false,
        copied: None,
        ignores: is_held_enter,
        content: field.into(),
    })
}

/// Wraps the root of the UI and records the cursor position into a [`Pointer`].
/// It is the root, so the position is never shifted by a scrollable. No widget
/// sees the keys of [`is_for_the_app`]. Sends `copied` when one put something on the
/// clipboard: a field also takes the key for that when nothing is selected in it.
/// With `in_window` a window of the saved queries is open: a key that was pressed
/// in it does not go on in what comes after it.
pub fn root<'a, Message: 'a>(
    pointer: &Pointer,
    in_window: bool,
    copied: Message,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Tracker {
        pointer: Some(pointer.clone()),
        in_window,
        copied: Some(copied),
        ignores: is_for_the_app,
        content: content.into(),
    })
}

/// The clipboard, and whether something was put on it.
struct Noticed<'a> {
    clipboard: &'a mut dyn Clipboard,
    written: bool,
}

impl Clipboard for Noticed<'_> {
    fn read(&self, kind: clipboard::Kind) -> Option<String> {
        self.clipboard.read(kind)
    }

    fn write(&mut self, kind: clipboard::Kind, contents: String) {
        self.written |= kind == clipboard::Kind::Standard;
        self.clipboard.write(kind, contents);
    }
}

struct Tracker<'a, Message> {
    pointer: Option<Pointer>,
    in_window: bool,
    copied: Option<Message>,
    /// The events that do not get to the content.
    ignores: fn(&Event) -> bool,
    content: Element<'a, Message>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Tracker<'_, Message> {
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
        let node = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        if let Some(pointer) = &self.pointer {
            pointer.bounds.set(node.size());
        }
        node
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
        // Record before the children see the event, so a right-click handler
        // further down already sees the up-to-date position.
        if let (Some(pointer), Some(p)) = (&self.pointer, cursor.position()) {
            pointer.position.set(p);
        }
        if let Some(pointer) = &self.pointer {
            match event {
                Event::Mouse(mouse::Event::ButtonPressed(_)) => pointer.held.set(true),
                Event::Mouse(mouse::Event::ButtonReleased(_))
                | Event::Window(window::Event::Unfocused) => pointer.held.set(false),
                _ => {}
            }
            if pointer.is_left_over(event, self.in_window) {
                return;
            }
        }
        if (self.ignores)(event) {
            return;
        }
        let mut clipboard = Noticed {
            clipboard,
            written: false,
        };
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            &mut clipboard,
            shell,
            viewport,
        );
        if let Some(copied) = self.copied.take_if(|_| clipboard.written) {
            shell.publish(copied);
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
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
