//! A window without a screen, for tests of the mouse, the keyboard and the look.

// Each test file uses its own part of this.
#![allow(dead_code)]

use std::ops::{Deref, DerefMut};
use std::sync::Mutex;
use std::time::Instant;

use datadam::app::{Action, App, Message, SavedQueryMessage};
use datadam::ui::icon::Icon;
use datadam::worker::{Response, Start, Worker};
use datadam_core::domain::Script;
use datadam_core::domain::{ConnId, ConnectionConfig, Dialect, DriverKind, ResultSet, ServerError};
use datadam_core::ports::{Database, Ports};
use datadam_core::testing::{FakeDatabase, cells_read, failure, script, table_script};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::operation::{Outcome, black_box};
use iced::advanced::widget::{Id, Operation};
use iced::keyboard::key::Named;
use iced::widget::text_editor::{self, Edit};
use iced::{Event, Point, Rectangle, Size, Task, mouse, window};
use iced_test::core::clipboard;
use iced_test::futures::futures::StreamExt;
use iced_test::futures::futures::executor::block_on;
use iced_test::runtime::user_interface::{Cache, State, UserInterface};
use iced_test::runtime::{Action as Effect, clipboard as clipboard_task, task};
use iced_test::selector::{Candidate, Selector};
use std::sync::Arc;

/// How many cells one `update` may read, for a result of any size.
const MOST_CELLS: usize = 5_000;

/// The app as `main.rs` makes it, with these adapters.
pub fn app_with(ports: Ports) -> App {
    let start = Start::load(&ports);
    App::new(Worker::new(ports), start)
}

/// Saves a connection with a password, called "Shop".
pub fn add_connection(app: &mut App, driver: DriverKind) -> ConnId {
    let mut connection = ConnectionConfig::new(driver);
    connection.name = "Shop".into();
    connection.password = "secret".into();
    let id = connection.id;
    app.config.upsert(connection);
    id
}

/// The same, and a server answered.
pub fn connected(app: &mut App, driver: DriverKind) -> ConnId {
    let id = add_connection(app, driver);
    let info = FakeDatabase::with_flavor(driver).server_info().clone();
    let _ = app.update(Message::Worker(Response::Connected(id, Ok(info))));
    id
}

/// The answer to a run of `sql` on MySQL. It does not say whether a transaction is open.
pub fn query_done(tab: u64, sql: &str, result: Result<Vec<ResultSet>, ServerError>) -> Message {
    done(tab, script(Dialect::MySql, sql), result)
}

/// The answer to `sql` for the rows of a table, with this limit.
pub fn table_done(
    tab: u64,
    (dialect, limit): (Dialect, usize),
    sql: &str,
    result: Result<Vec<ResultSet>, ServerError>,
) -> Message {
    done(tab, table_script(dialect, sql, limit), result)
}

fn done(tab: u64, sql: Arc<Script>, result: Result<Vec<ResultSet>, ServerError>) -> Message {
    let result = match result {
        Ok(sets) => Ok(sets.into()),
        Err(said) => Err(failure(&sql, said)),
    };
    Message::Worker(Response::QueryDone {
        tab,
        sql,
        result,
        lost_session: false,
        in_transaction: None,
        session_database: None,
    })
}

/// What a task did, besides what a [`Window`] does for it.
#[derive(Default)]
pub struct Done {
    /// The answers to what the app asked, which it did not get yet.
    pub messages: Vec<Message>,
    /// What went to the clipboard.
    pub copied: Vec<String>,
    /// How many operations on widgets there were, such as scrolling.
    pub operations: usize,
    pub quit: bool,
}

/// Runs a task to its end, without a window.
pub async fn run(task: Task<Message>) -> Done {
    let mut done = Done::default();
    if let Some(mut actions) = task::into_stream(task) {
        while let Some(action) = actions.next().await {
            match action {
                Effect::Output(message) => done.messages.push(message),
                Effect::Clipboard(clipboard_task::Action::Write { contents, .. }) => {
                    done.copied.push(contents);
                }
                Effect::Widget(_) => done.operations += 1,
                Effect::Exit => done.quit = true,
                _ => {}
            }
        }
    }
    done
}

/// Has the app handle a message and all that follows from it, without a window.
/// Says whether it quit.
pub async fn settle(app: &mut App, message: Message) -> bool {
    let task = app.update(message);
    settle_task(app, task).await
}

/// The same for what follows from an earlier message.
pub async fn settle_task(app: &mut App, task: Task<Message>) -> bool {
    let mut quit = false;
    let mut tasks = vec![task];
    while let Some(task) = tasks.pop() {
        let done = run(task).await;
        quit |= done.quit;
        tasks.extend(done.messages.into_iter().map(|m| app.update(m)));
    }
    quit
}

/// How many lines of the log have this in them.
pub fn logged(app: &App, text: &str) -> usize {
    app.log.iter().filter(|line| line.contains(text)).count()
}

pub fn paste(text: impl Into<String>) -> text_editor::Action {
    text_editor::Action::Edit(Edit::Paste(Arc::new(text.into())))
}

/// Puts this in an editor in place of what is there.
pub fn retype(text: &str) -> [text_editor::Action; 2] {
    let edit = match text {
        "" => text_editor::Action::Edit(Edit::Delete),
        _ => paste(text),
    };
    [text_editor::Action::SelectAll, edit]
}

/// A new SQL tab with a saved query `SELECT 1`, in which this was typed. Its worker
/// has to keep queries.
pub async fn changed_query(app: &mut App, conn: ConnId, name: &str, text: &str) -> u64 {
    let open = Action::OpenSql {
        conn,
        database: None,
        sql: "SELECT 1".into(),
    };
    settle(app, Message::Do(open)).await;
    let tab = app.active_tab.unwrap();
    for step in [
        SavedQueryMessage::SaveAs,
        SavedQueryMessage::Name(name.into()),
        SavedQueryMessage::SaveName,
    ] {
        settle(app, Message::SavedQueries(step)).await;
    }
    for action in retype(text) {
        let _ = app.update(Message::Editor(tab, action));
    }
    tab
}

/// Has the app run the SQL of a tab, until the worker has read it. The task is
/// what follows: nothing goes to a server before that is run.
pub fn run_sql(app: &mut App, tab: u64, script: bool) -> Task<Message> {
    let task = app.update(Message::Run { tab, script });
    let answers = answers(task);
    Task::batch(answers.into_iter().map(|answer| app.update(answer)))
}

/// The answers to what the app asked the worker, which it did not get yet.
pub fn answers(task: Task<Message>) -> Vec<Message> {
    wait_for(run(task)).messages
}

#[allow(clippy::disallowed_methods, reason = "a test waits for the worker")]
pub fn wait_for<T>(future: impl Future<Output = T>) -> T {
    block_on(future)
}

/// A window that keeps the widget state (hover, focus) between events, as the
/// real one does, and handles every message.
pub struct Window {
    pub app: App,
    pub size: Size,
    cache: Cache,
    renderer: Borrowed,
    pub cursor: mouse::Cursor,
    /// Every message so far.
    pub sent: Vec<Message>,
    /// What the app wants to have done, for a test to run or drop.
    pub tasks: Vec<Task<Message>>,
    /// How much of the height of the widget with the focus was in view after
    /// the last operation, such as moving the focus. Everything else here lays
    /// out the window again; the real one waits with that for the next message.
    pub focus_in_view: Option<f32>,
    /// The time of the last frame.
    pub now: Instant,
    /// When the widgets want the next frame, after the last event.
    pub next_frame: window::RedrawRequest,
    /// Messages, such as an answer of the worker, that the app hears just before
    /// those of the next event. That event still sees the window without them.
    pub queued: Vec<Message>,
    /// What Ctrl+V pastes.
    pub clipboard: Option<String>,
}

struct Clipboard(Option<String>);

impl iced_test::core::Clipboard for Clipboard {
    fn read(&self, _: clipboard::Kind) -> Option<String> {
        self.0.clone()
    }

    fn write(&mut self, _: clipboard::Kind, contents: String) {
        self.0 = Some(contents);
    }
}

impl Window {
    /// Tooltips come at once in it. See `tip_app.rs` for when they really do.
    pub fn new(mut app: App, size: (f32, f32)) -> Self {
        app.tips.delay = std::time::Duration::ZERO;
        let mut window = Self {
            app,
            size: size.into(),
            cache: Cache::default(),
            renderer: Borrowed::new(),
            cursor: mouse::Cursor::Unavailable,
            sent: Vec::new(),
            tasks: Vec::new(),
            focus_in_view: None,
            clipboard: None,
            now: Instant::now(),
            next_frame: window::RedrawRequest::Wait,
            queued: Vec::new(),
        };
        // The app knows the size of its window from the first frame on.
        window.move_to(Point::ORIGIN);
        window
    }

    pub fn send(&mut self, events: Vec<Event>) {
        for event in events {
            self.send_together(&[event]);
        }
    }

    /// Events that come in so fast that the app hears nothing of the first before
    /// the widgets have seen the last, as iced does it.
    pub fn send_together(&mut self, events: &[Event]) {
        let mut ui = UserInterface::build(
            self.app.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut messages = std::mem::take(&mut self.queued);
        let mut clipboard = Clipboard(self.clipboard.take());
        let (state, _) = ui.update(
            events,
            self.cursor,
            &mut self.renderer,
            &mut clipboard,
            &mut messages,
        );
        self.clipboard = clipboard.0;
        self.next_frame = match state {
            State::Updated { redraw_request, .. } => redraw_request,
            State::Outdated => window::RedrawRequest::NextFrame,
        };
        self.cache = ui.into_cache();
        for message in messages {
            self.sent.push(message.clone());
            let task = self.handle(message);
            self.tasks.push(task);
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        let (copy, before) = (message.clone(), cells_read());
        let task = self.app.update(message);
        let read = cells_read() - before;
        let what = || format!("{copy:?}").chars().take(100).collect::<String>();
        assert!(read <= MOST_CELLS, "{read} cells read for {}", what());
        task
    }

    /// Handles a message, and does everything the app wants to have done after
    /// it, such as moving the focus.
    pub async fn update(&mut self, message: Message) {
        self.tasks.clear();
        let task = self.handle(message);
        self.finish(task).await;
    }

    /// Does what the app wants to have done after an earlier message.
    pub async fn finish(&mut self, task: Task<Message>) {
        let mut tasks = vec![task];
        while let Some(task) = tasks.pop() {
            let Some(mut actions) = task::into_stream(task) else {
                continue;
            };
            while let Some(action) = actions.next().await {
                match action {
                    Effect::Output(message) => tasks.push(self.handle(message)),
                    Effect::Widget(operation) => self.operate(operation),
                    _ => {}
                }
            }
        }
    }

    /// Has one `update` put more text in an editor, as after the next frame. Says
    /// whether there was one.
    pub fn go_on_filling(&mut self) -> bool {
        let fills = |m: &Message| matches!(m, Message::GoOnFilling(..));
        let before = self.sent.len();
        self.redraw();
        let mut went_on = self.sent[before..].iter().any(fills);
        if !went_on {
            for message in answers(Task::batch(std::mem::take(&mut self.tasks))) {
                went_on |= fills(&message);
                self.tell(message);
            }
        }
        went_on
    }

    /// Until no text goes into an editor any more.
    pub fn fill_up(&mut self) {
        while self.go_on_filling() {}
    }

    /// Handles a message, and leaves for later what follows from it.
    pub fn tell(&mut self, message: Message) {
        let task = self.handle(message);
        self.tasks.push(task);
    }

    pub fn operate(&mut self, operation: Box<dyn Operation>) {
        let mut ui = UserInterface::build(
            self.app.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut next = Some(operation);
        while let Some(mut operation) = next.take() {
            ui.operate(&self.renderer, operation.as_mut());
            if let Outcome::Chain(chained) = operation.finish() {
                next = Some(chained);
            }
        }
        let window = Rectangle::with_size(self.size);
        let mut find = move |c: Candidate<'_>| match c {
            Candidate::Focusable { bounds, state, .. } if state.is_focused() => {
                let seen = c.visible_bounds().and_then(|v| v.intersection(&window));
                Some(seen.map_or(0.0, |v| v.height) / bounds.height)
            }
            _ => None,
        };
        let mut find = Selector::find(&mut find);
        ui.operate(&self.renderer, &mut black_box(&mut find));
        self.focus_in_view = match find.finish() {
            Outcome::Some(found) => found,
            _ => None,
        };
        self.cache = ui.into_cache();
    }

    pub fn bounds(&self, label: &str) -> Option<Rectangle> {
        let mut find = Selector::find(label);
        self.look(&mut black_box(&mut find));
        match find.finish() {
            Outcome::Some(found) => found.map(|found| found.bounds()),
            _ => None,
        }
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

    /// Every place in view that shows this text, scrolled as it is now, from
    /// the top down.
    pub fn visible_all(&mut self, label: &str) -> Vec<Rectangle> {
        let label = label.to_string();
        let mut found = self.select(move |candidate: Candidate<'_>| match candidate {
            Candidate::Text {
                content,
                visible_bounds,
                ..
            } if content == label => visible_bounds,
            _ => None,
        });
        found.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap());
        found
    }

    pub fn visible(&mut self, label: &str) -> Option<Rectangle> {
        self.visible_all(label).into_iter().next()
    }

    /// The highest place in view of a text that starts like this, such as a
    /// value that is cut where its cell ends.
    pub fn visible_start(&mut self, start: &str) -> Option<Rectangle> {
        let start = start.to_string();
        let found = self.select(move |candidate: Candidate<'_>| match candidate {
            Candidate::Text {
                content,
                visible_bounds,
                ..
            } if content.starts_with(&start) => visible_bounds,
            _ => None,
        });
        found.into_iter().min_by(|a, b| a.y.total_cmp(&b.y))
    }

    /// Where the widget with this id is, before scrolling.
    pub fn with_id(&mut self, wanted: Id) -> Option<Rectangle> {
        let found = self.select(move |candidate: Candidate<'_>| match candidate {
            Candidate::Container { id, bounds, .. } if id == Some(&wanted) => Some(bounds),
            _ => None,
        });
        found.first().copied()
    }

    /// The texts that start in a part of the window, before scrolling.
    pub fn texts_in(&mut self, part: Rectangle) -> Vec<Rectangle> {
        self.select(move |candidate: Candidate<'_>| match candidate {
            Candidate::Text { bounds, .. } if part.contains(bounds.position()) => Some(bounds),
            _ => None,
        })
    }

    /// Unlike a [`iced_test::Simulator`], this keeps what was scrolled.
    pub fn select(
        &mut self,
        pick: impl FnMut(Candidate<'_>) -> Option<Rectangle> + Send,
    ) -> Vec<Rectangle> {
        let mut ui = UserInterface::build(
            self.app.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut find = pick.find_all();
        ui.operate(&self.renderer, &mut black_box(&mut find));
        self.cache = ui.into_cache();
        match find.finish() {
            Outcome::Some(found) => found,
            _ => Vec::new(),
        }
    }

    /// All texts on the screen, with an icon as its name: `[Postgres]`.
    pub fn texts(&self) -> Vec<String> {
        #[derive(Default)]
        struct Texts(Vec<String>);
        impl Operation for Texts {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }

            fn container(&mut self, id: Option<&Id>, _bounds: Rectangle) {
                let icon = Icon::ALL.into_iter().find(|i| id == Some(&i.id()));
                self.0.extend(icon.map(|i| format!("[{i:?}]")));
            }

            fn text(&mut self, _id: Option<&Id>, _bounds: Rectangle, text: &str) {
                self.0.push(text.into());
            }
        }
        let mut texts = Texts::default();
        self.look(&mut texts);
        texts.0
    }

    /// Runs an operation that only reads, on the window as if it just opened.
    fn look(&self, operation: &mut dyn Operation) {
        let mut renderer = Borrowed::new();
        let view = self.app.view();
        let mut ui = UserInterface::build(view, self.size, Cache::default(), &mut renderer);
        ui.operate(&renderer, operation);
    }

    pub fn click_at(&mut self, position: Point) {
        self.move_to(position);
        self.send(iced_test::simulator::click().collect());
    }

    pub fn click(&mut self, label: &str) {
        self.hover(label);
        self.send(iced_test::simulator::click().collect());
    }

    pub fn key(&mut self, key: Named) {
        self.send(iced_test::simulator::tap_key(key, None).collect());
    }

    /// The next frame. Widgets also see the mouse then, without it moving.
    pub fn redraw(&mut self) {
        self.redraw_at(Instant::now());
    }

    /// The frame at `now`.
    pub fn redraw_at(&mut self, now: Instant) {
        self.now = now;
        self.send(vec![Event::Window(window::Event::RedrawRequested(now))]);
    }

    /// Writes what is in the window to the folder `DATADAM_PICTURES`, if any.
    #[allow(
        clippy::disallowed_methods,
        reason = "writes pictures for a person to look at"
    )]
    pub fn picture(&mut self, name: &str) {
        let Ok(dir) = std::env::var("DATADAM_PICTURES") else {
            return;
        };
        // One frame for where the caret is.
        self.pixels(&iced::Theme::Dark, 1.0);
        for (theme, mode) in [(iced::Theme::Dark, "dark"), (iced::Theme::Light, "light")] {
            let pixels = self.pixels(&theme, 2.0);
            std::fs::write(format!("{dir}/{name}-{mode}.rgba"), pixels.raw()).unwrap();
        }
    }

    /// The window as it looks now, with `scale` pixels to a point. What only
    /// looks at the mouse while it is drawn does not see it.
    pub fn pixels(&mut self, theme: &iced::Theme, scale: f32) -> Pixels {
        self.pixels_at(theme, scale, Instant::now())
    }

    /// The window as it looks in the frame at `now`.
    pub fn pixels_at(&mut self, theme: &iced::Theme, scale: f32, now: Instant) -> Pixels {
        self.draw(theme, scale, now, mouse::Cursor::Unavailable)
    }

    /// The same as `pixels`, with the mouse where it is.
    pub fn pixels_with_mouse(&mut self, theme: &iced::Theme) -> Pixels {
        self.draw(theme, 1.0, Instant::now(), self.cursor)
    }

    /// The most contrast in a text with what is behind it, as it is drawn. The first
    /// `skip` points do not count: a sign such as ⚠ can be a picture.
    pub fn contrast(&mut self, theme: &iced::Theme, label: &str, skip: f32) -> f32 {
        let mut bounds = self.bounds(label).unwrap_or_else(|| panic!("no {label}"));
        bounds.x += skip;
        bounds.width -= skip;
        let mut pixels = self.pixels(theme, 3.0).part(bounds);
        pixels.sort_unstable();
        let behind = pixels
            .chunk_by(|a, b| a == b)
            .max_by_key(|same| same.len())
            .unwrap()[0];
        let color = |[r, g, b]: [u8; 3]| iced::Color::from_rgb8(r, g, b);
        pixels
            .iter()
            .map(|pixel| color(*pixel).relative_contrast(color(behind)))
            .fold(0.0, f32::max)
    }

    fn draw(
        &mut self,
        theme: &iced::Theme,
        scale: f32,
        now: Instant,
        cursor: mouse::Cursor,
    ) -> Pixels {
        self.now = now;
        let mut ui = UserInterface::build(
            self.app.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        // Lays out what floats on top, such as a tooltip.
        let redraw = window::Event::RedrawRequested(now);
        let _ = ui.update(
            &[Event::Window(redraw)],
            self.cursor,
            &mut self.renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        let text_color = theme.palette().text;
        let style = iced::advanced::renderer::Style { text_color };
        ui.draw(&mut self.renderer, theme, &style, cursor);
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
    /// Four bytes for each, row by row.
    pub fn raw(&self) -> &[u8] {
        &self.rgba
    }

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

/// A renderer that another test used before, if there is one. The first icon in a
/// renderer makes it read all fonts of the computer, which took most of the time
/// of the tests.
struct Borrowed(Option<iced::Renderer>);

static FREE: Mutex<Vec<iced::Renderer>> = Mutex::new(Vec::new());

impl Borrowed {
    fn new() -> Self {
        let free = FREE.lock().unwrap().pop();
        Self(Some(free.unwrap_or_else(headless)))
    }
}

impl Deref for Borrowed {
    type Target = iced::Renderer;

    fn deref(&self) -> &iced::Renderer {
        self.0.as_ref().unwrap()
    }
}

impl DerefMut for Borrowed {
    fn deref_mut(&mut self) -> &mut iced::Renderer {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Borrowed {
    fn drop(&mut self) {
        // After a failure nobody knows what state it is in.
        if let Some(renderer) = self.0.take().filter(|_| !std::thread::panicking()) {
            FREE.lock().unwrap().push(renderer);
        }
    }
}

#[allow(clippy::disallowed_methods, reason = "a test waits for its renderer")]
fn headless() -> iced::Renderer {
    // Loads the fonts of the app. In software: see `.cargo/config.toml`.
    let settings = datadam::ui::style::settings();
    let (font, size) = (settings.default_font, settings.default_text_size);
    drop(iced_test::Simulator::<()>::with_size(
        settings,
        Size::new(1.0, 1.0),
        "",
    ));
    block_on(<iced::Renderer as Headless>::new(
        font,
        size,
        Some("tiny-skia"),
    ))
    .expect("a headless renderer")
}
