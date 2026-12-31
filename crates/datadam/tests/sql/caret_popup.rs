//! The popup at the caret, with a real editor in a window without a screen.

use std::sync::Arc;

use datadam::ui::caret_popup::{Popup, caret_popup};
use datadam::ui::highlight::{self, SqlHighlighter};
use datadam::ui::style;
use datadam::ui::text_width::text_width;
use datadam_core::domain::Dialect;
use iced::advanced::renderer::Headless;
use iced::widget::{column, container, mouse_area, space, text, text_editor};
use iced::{Element, Event, Fill, Point, Rectangle, Size, Theme, mouse, window};
use iced_test::core::clipboard;
use iced_test::futures::futures::executor::block_on;
use iced_test::runtime::user_interface::{Cache, UserInterface};
use iced_test::selector::{Candidate, Selector};

/// What the popup in these tests shows.
const LINES: [&str; 2] = ["first line", "second line"];
const HEIGHT: f32 = 245.0;

const SIZE: Size = Size::new(900.0, 520.0);

#[derive(Clone, Debug)]
enum Msg {
    Edit(text_editor::Action),
    Chosen,
}

struct Host {
    editor: text_editor::Content,
    word: &'static str,
    open: bool,
    /// Above the editor.
    top: f32,
    chosen: bool,
    cache: Cache,
    renderer: iced::Renderer,
    cursor: mouse::Cursor,
}

fn view<'a>(
    editor: &'a text_editor::Content,
    open: bool,
    word: &str,
    top: f32,
) -> Element<'a, Msg> {
    let input = text_editor(editor)
        .id("editor")
        .on_action(Msg::Edit)
        .font(style::MONO)
        .size(style::size::BODY)
        .height(Fill)
        .highlight_with::<SqlHighlighter>(
            highlight::Settings {
                dialect: Dialect::MySql,
                colours: highlight::Colours::On,
            },
            highlight::format,
        );
    let popup = open.then(|| Popup {
        content: mouse_area(
            container(column(LINES.map(|l| text(l).into())))
                .height(HEIGHT)
                .width(300),
        )
        .on_press(Msg::Chosen)
        .into(),
        back: text_width(word, style::size::BODY, style::MONO),
        max_height: HEIGHT,
        shown: 1.0,
    });
    container(column![
        space().height(top),
        caret_popup(input, popup),
        text("below the editor")
    ])
    .padding(10)
    .into()
}

impl Host {
    /// An editor with this text and the caret at the end of it.
    #[allow(clippy::disallowed_methods, reason = "a test waits for its renderer")]
    fn new(sql: &str, word: &'static str, top: f32) -> Self {
        let settings = style::settings();
        let (font, size) = (settings.default_font, settings.default_text_size);
        drop(iced_test::Simulator::<()>::with_size(
            settings,
            Size::new(1.0, 1.0),
            "",
        ));
        let renderer = block_on(<iced::Renderer as Headless>::new(
            font,
            size,
            Some("tiny-skia"),
        ))
        .expect("a renderer");
        let mut editor = text_editor::Content::new();
        let paste = text_editor::Edit::Paste(Arc::new(sql.into()));
        editor.perform(text_editor::Action::Edit(paste));
        let mut host = Self {
            editor,
            word,
            open: false,
            top,
            chosen: false,
            cache: Cache::default(),
            renderer,
            cursor: mouse::Cursor::Unavailable,
        };
        let mut focus = iced::advanced::widget::operation::focusable::focus::<()>("editor".into());
        host.with(|ui, renderer| ui.operate(renderer, &mut focus));
        host
    }

    fn with<T>(
        &mut self,
        f: impl FnOnce(&mut UserInterface<'_, Msg, Theme, iced::Renderer>, &mut iced::Renderer) -> T,
    ) -> T {
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(
            view(&self.editor, self.open, self.word, self.top),
            SIZE,
            cache,
            &mut self.renderer,
        );
        let out = f(&mut ui, &mut self.renderer);
        self.cache = ui.into_cache();
        out
    }

    fn send(&mut self, event: Event) {
        let cursor = self.cursor;
        let mut messages = Vec::new();
        self.with(|ui, renderer| {
            let _ = ui.update(
                &[event],
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut messages,
            );
        });
        for message in messages {
            match message {
                Msg::Edit(action) => self.editor.perform(action),
                Msg::Chosen => self.chosen = true,
            }
        }
    }

    /// One frame, as the window asks for after every change.
    fn frame(&mut self) {
        self.send(Event::Window(window::Event::RedrawRequested(
            std::time::Instant::now(),
        )));
    }

    fn find(&mut self, label: &'static str) -> Option<Rectangle> {
        let mut find = (move |c: Candidate<'_>| match c {
            Candidate::Text {
                content, bounds, ..
            } if content == label => Some(bounds),
            _ => None,
        })
        .find();
        self.with(|ui, renderer| {
            ui.operate(
                renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
        });
        match iced::advanced::widget::Operation::finish(&find) {
            iced::advanced::widget::operation::Outcome::Some(found) => found,
            _ => None,
        }
    }
}

const SQL: &str =
    "SELECT o.id, o.total\nFROM orders o\nJOIN customer c ON c.id = o.customer_id\nWHERE c";

#[test]
fn it_is_below_the_word_in_the_frame_in_which_it_opens() {
    let mut host = Host::new(SQL, "c", 0.0);
    host.open = true;
    host.frame();
    let first = host.find("first line").expect("the popup is there");
    // Four lines of about 18 points, and the padding.
    assert!((90.0..130.0).contains(&first.y), "{first:?}");
}

#[test]
fn typing_keeps_it_in_place_and_goes_to_the_editor() {
    let mut host = Host::new(SQL, "c", 0.0);
    host.open = true;
    host.frame();
    let before = host.find("first line").unwrap();
    for event in iced_test::simulator::typewrite("u") {
        host.send(event);
    }
    assert!(
        host.editor.text().ends_with("WHERE cu"),
        "{}",
        host.editor.text()
    );
    host.word = "cu";
    host.frame();
    let after = host.find("first line").unwrap();
    assert!((before.x - after.x).abs() < 0.5, "{before:?} {after:?}");
    assert_eq!(before.y, after.y);
}

#[test]
fn a_click_on_it_leaves_the_editor_its_focus() {
    let mut host = Host::new(SQL, "c", 0.0);
    host.open = true;
    host.frame();
    let target = host.find("second line").unwrap().center();
    host.cursor = mouse::Cursor::Available(target);
    for event in iced_test::simulator::click() {
        host.send(event);
    }
    assert!(host.chosen);
    host.cursor = mouse::Cursor::Unavailable;
    for event in iced_test::simulator::typewrite("x") {
        host.send(event);
    }
    assert!(
        host.editor.text().ends_with("WHERE cx"),
        "{}",
        host.editor.text()
    );
}

#[test]
fn low_in_the_window_it_is_above_the_line() {
    let mut host = Host::new("SELECT c", "c", 420.0);
    host.open = true;
    host.frame();
    let first = host.find("first line").unwrap();
    assert!(first.y > 0.0 && first.y < 420.0, "{first:?}");
}

#[test]
fn without_focus_there_is_no_popup() {
    let mut host = Host::new(SQL, "c", 0.0);
    host.open = true;
    host.frame();
    assert!(host.find("first line").is_some());
    host.cursor = mouse::Cursor::Available(Point::new(20.0, SIZE.height - 5.0));
    for event in iced_test::simulator::click() {
        host.send(event);
    }
    host.frame();
    assert!(host.find("first line").is_none());
}
