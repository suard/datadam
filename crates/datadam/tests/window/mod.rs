//! A window without a screen, for tests of the mouse, the keyboard and the look.

// Each test file uses its own part of this.
#![allow(dead_code)]

use datadam::app::App;
use iced::advanced::renderer::Headless;
use iced::keyboard::key::Named;
use iced::{Event, Point, Rectangle, Size, mouse, window};
use iced_test::core::clipboard;
use iced_test::futures::futures::executor::block_on;
use iced_test::runtime::user_interface::{Cache, UserInterface};

/// A window that keeps the widget state (hover, focus) between events, as the
/// real one does, and handles every message.
pub struct Window {
    pub app: App,
    pub size: Size,
    cache: Cache,
    renderer: iced::Renderer,
    pub cursor: mouse::Cursor,
}

impl Window {
    pub fn new(app: App, size: (f32, f32)) -> Self {
        let renderer = block_on(<iced::Renderer as Headless>::new(
            iced::Font::DEFAULT,
            14.0.into(),
            None,
        ));
        let mut window = Self {
            app,
            size: size.into(),
            cache: Cache::default(),
            renderer: renderer.expect("a headless renderer"),
            cursor: mouse::Cursor::Unavailable,
        };
        // The app knows the size of its window from the first frame on.
        window.move_to(Point::ORIGIN);
        window
    }

    pub fn send(&mut self, events: Vec<Event>) {
        for event in events {
            let mut ui = UserInterface::build(
                self.app.view(),
                self.size,
                std::mem::take(&mut self.cache),
                &mut self.renderer,
            );
            let mut messages = Vec::new();
            let _ = ui.update(
                &[event],
                self.cursor,
                &mut self.renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            self.cache = ui.into_cache();
            for message in messages {
                let _ = self.app.update(message);
            }
        }
    }

    pub fn bounds(&self, label: &str) -> Option<Rectangle> {
        let settings = datadam::ui::style::settings();
        let mut ui = iced_test::Simulator::with_size(settings, self.size, self.app.view());
        ui.find(label).ok().map(|found| found.bounds())
    }

    pub fn shows(&self, label: &str) -> bool {
        self.bounds(label).is_some()
    }

    pub fn move_to(&mut self, position: Point) {
        self.cursor = mouse::Cursor::Available(position);
        self.send(vec![Event::Mouse(mouse::Event::CursorMoved { position })]);
    }

    pub fn hover(&mut self, label: &str) {
        let bounds = self.bounds(label).unwrap_or_else(|| panic!("no {label}"));
        self.move_to(bounds.center());
    }

    pub fn click(&mut self, label: &str) {
        self.hover(label);
        self.send(iced_test::simulator::click().collect());
    }

    pub fn key(&mut self, key: Named) {
        self.send(iced_test::simulator::tap_key(key, None).collect());
    }

    /// The window as it looks now, with `scale` pixels to a point.
    pub fn pixels(&mut self, theme: &iced::Theme, scale: f32) -> Pixels {
        let mut ui = UserInterface::build(
            self.app.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        // Lays out what floats on top, such as a tooltip.
        let redraw = window::Event::RedrawRequested(std::time::Instant::now());
        let _ = ui.update(
            &[Event::Window(redraw)],
            self.cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        let text_color = theme.palette().text;
        let style = iced::advanced::renderer::Style { text_color };
        ui.draw(
            &mut self.renderer,
            theme,
            &style,
            mouse::Cursor::Unavailable,
        );
        self.cache = ui.into_cache();
        let size = self.size * scale;
        let size = Size::new(size.width as u32, size.height as u32);
        let background = theme.palette().background;
        Pixels {
            rgba: self.renderer.screenshot(size, scale, background),
            width: size.width as usize,
            scale,
        }
    }
}

pub struct Pixels {
    rgba: Vec<u8>,
    width: usize,
    scale: f32,
}

impl Pixels {
    pub fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let at = (y * self.width + x) * 4;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2]]
    }

    /// The pixels of a part of the window, row by row.
    pub fn part(&self, bounds: Rectangle) -> Vec<[u8; 3]> {
        let scaled = |v: f32| (v * self.scale) as usize;
        (scaled(bounds.y)..scaled(bounds.y + bounds.height))
            .flat_map(|y| {
                let row = scaled(bounds.x)..scaled(bounds.x + bounds.width);
                row.map(move |x| self.at(x, y))
            })
            .collect()
    }
}
