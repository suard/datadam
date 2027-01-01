//! Dialog to create or edit a connection.

use iced::widget::{
    button, checkbox, column, container, row, rule, scrollable, space, text, text_input,
};
use std::time::Instant;

use iced::widget::text::Wrapping;
use iced::{Alignment, Element, Fill, Length};

use crate::ui::anim::{self, Motion};
use crate::ui::driver_icon::{driver_icon, driver_icon_on_primary};
use crate::ui::footer::with_footer;
use crate::ui::{focus, style};
use datadam_core::domain::database_url::{self, ConnectionParts, NotFound, Tls};
use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind, is_this_computer};

pub enum TestState {
    Idle,
    /// Not tested since the fields were filled in from the clipboard.
    /// With what the user has to know about them.
    Filled(Vec<String>),
    Running,
    Ok(String),
    Failed(String),
}

pub struct ConnectionDialog {
    pub cfg: ConnectionConfig,
    pub is_new: bool,
    pub test: TestState,
    /// When the last result arrived (it slides in; an error shakes).
    pub tested_at: Option<Instant>,
    port_text: String,
    database_text: String,
    /// What is typed in the password field. Saved passwords are never loaded
    /// into it: an empty field keeps the saved one.
    password_text: String,
    /// Whether the password was kept in the keychain when the dialog opened.
    was_saving: bool,
    /// Whether that password was not found, can't be opened anymore or could not
    /// be saved. It then counts as not saved, but a test still asks for it, so it never tests without one.
    pub password_lost: bool,
    /// Whether the mode follows the host: only for a new connection, and only
    /// until the user chooses a mode.
    suggests_mode: bool,
    /// The connection as it was when the dialog opened: its password is for that
    /// server and that user.
    opened: ConnectionConfig,
    /// A URL gave another server or user than the password of this connection is
    /// for, so that one is not used.
    other_server: bool,
    /// The URL says that the account has no password. Without one in the field
    /// that is something else: see [`Self::password_text`].
    no_password: bool,
    /// The host for which a URL made the mode Cautious. When it is Normal after
    /// that, the user chose so for this host.
    made_cautious_for: Option<String>,
    /// The number of the last test: the answer to an earlier one is about what the
    /// fields were then.
    pub test_number: u64,
    /// Whether there is something to paste, as far as we know.
    clipboard_has_text: bool,
}

/// What asked for the text on the clipboard.
#[derive(Clone)]
pub enum Paste {
    /// The button, or the key while no field has the focus.
    Form,
    /// A field, with the message for when the text is only meant for that.
    Field(Box<DialogMessage>),
}

/// Leaves out the text for a field, which can be a URL with a password.
impl std::fmt::Debug for Paste {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Form => "Form",
            Self::Field(_) => "Field",
        })
    }
}

impl Paste {
    /// The answer for the dialog. It only has what was found: the text itself
    /// can be anything. A normal text for a field goes there.
    pub fn answer(self, clipboard: Option<String>) -> DialogMessage {
        let text = clipboard.unwrap_or_default();
        DialogMessage::ClipboardRead(match self {
            Self::Form => database_url::find_any(&text),
            Self::Field(message) => match database_url::find_url(&text) {
                Err(NotFound::NoUrl) if database_url::shows_password(&text) => {
                    Err(NotFound::HasPassword)
                }
                Err(NotFound::NoUrl) => return *message,
                Err(NotFound::Unsupported(_)) if !database_url::shows_password(&text) => {
                    return *message;
                }
                found => found,
            },
        })
    }
}

#[derive(Debug, Clone)]
pub enum DialogMessage {
    Driver(DriverKind),
    Name(String),
    Host(String),
    Port(String),
    User(String),
    Password(String),
    SavePassword(bool),
    Database(String),
    UseTls(bool),
    Compress(bool),
    AcceptInvalidCerts(bool),
    Mode(ConnectionMode),
    Paste(Paste),
    ClipboardRead(Result<ConnectionParts, NotFound>),
    ClipboardHasText(bool),
    Test,
    Save,
    Cancel,
}

/// What the app has to do after the dialog handled a message.
pub enum DialogAction {
    None,
    /// Test with this config; `from_keychain`: use the saved password.
    Test {
        cfg: ConnectionConfig,
        from_keychain: bool,
    },
    Save(Box<SavedDialog>),
    /// Read the clipboard and send [`Paste::answer`].
    ReadClipboard(Paste),
    /// There is something new to tell in [`ConnectionDialog::test`].
    Tell,
    Cancel,
}

/// What to save.
pub struct SavedDialog {
    pub cfg: ConnectionConfig,
    /// The new password, if there is one in the field. An empty one says that the
    /// account has none.
    pub typed: Option<String>,
    /// Whether the password from before is for another server or user.
    pub other_server: bool,
    /// Whether there was a saved password when the dialog opened. One that is
    /// lost does not count.
    pub was_saving: bool,
}

const LABEL_WIDTH: f32 = 90.0;
/// A longer error scrolls, so that the form keeps most of the room.
const STATUS_MAX_HEIGHT: f32 = 90.0;

/// The field that has the focus when the dialog opens.
pub fn name_input_id() -> iced::widget::Id {
    iced::widget::Id::from("connection-name")
}

impl ConnectionDialog {
    pub fn new(cfg: ConnectionConfig, is_new: bool, password_lost: bool) -> Self {
        Self {
            port_text: cfg.port.to_string(),
            database_text: cfg.database.clone().unwrap_or_default(),
            password_text: String::new(),
            was_saving: cfg.save_password,
            password_lost,
            suggests_mode: is_new,
            clipboard_has_text: false,
            opened: cfg.clone(),
            other_server: false,
            no_password: false,
            made_cautious_for: None,
            test_number: 0,
            cfg,
            is_new,
            test: TestState::Idle,
            tested_at: None,
        }
    }

    fn typed_password(&self) -> Option<String> {
        let known = self.no_password || !self.password_text.is_empty();
        known.then(|| self.password_text.clone())
    }

    fn has_saved_password(&self) -> bool {
        self.was_saving && !self.password_lost
    }

    /// What leaving the database empty means.
    fn database_hint(&self) -> &'static str {
        match self.cfg.driver {
            DriverKind::MySql | DriverKind::MariaDb => "(optional)",
            DriverKind::Postgres => "(same as user)",
        }
    }

    /// Switches the type. The port and user follow, unless they are no longer
    /// the old type's default.
    fn set_driver(&mut self, kind: DriverKind) {
        let old = std::mem::replace(&mut self.cfg.driver, kind);
        if self.port_text.trim() == old.default_port().to_string() {
            self.port_text = kind.default_port().to_string();
        }
        if self.cfg.user == old.default_user() {
            self.cfg.user = kind.default_user().into();
        }
    }

    /// Someone else's server gets a guard, unless the user chose the mode.
    fn set_host(&mut self, host: String) {
        self.cfg.host = host;
        if self.suggests_mode {
            self.cfg.mode = if is_this_computer(&self.cfg.host) {
                ConnectionMode::Normal
            } else {
                ConnectionMode::Cautious
            };
        }
    }

    /// Whether the fields are for the same server and user as `other`.
    fn is_for(&self, other: &ConnectionConfig, port: &str) -> bool {
        let same_host = self.cfg.host.trim().eq_ignore_ascii_case(other.host.trim());
        let same_port = self.port_text.trim() == port.trim();
        let same_kind = self.cfg.driver.dialect() == other.driver.dialect();
        same_host && same_port && same_kind && self.cfg.user == other.user
    }

    /// Takes over what a database URL says, and gives what the user has to know
    /// about that. What it leaves out stays, but for the port, which is then the
    /// default, and for what belongs to another server.
    fn fill(&mut self, parts: ConnectionParts) -> Vec<String> {
        let (before, port_before) = (self.cfg.clone(), self.port_text.clone());
        let mut emptied = Vec::new();
        self.set_driver(parts.driver_after(self.cfg.driver));
        let port = parts.port.unwrap_or(self.cfg.driver.default_port());
        self.port_text = port.to_string();
        let host = parts.host.unwrap_or_default();
        let other_host = !host.eq_ignore_ascii_case(before.host.trim());
        self.set_host(host);
        match parts.user {
            Some(user) => self.cfg.user = user,
            None if other_host => {
                self.cfg.user.clear();
                emptied.push("user");
            }
            None => {}
        }

        // What was typed before is for the fields from before.
        let same = self.is_for(&before, &port_before);
        let was_other = self.other_server;
        let opened_port = self.opened.port.to_string();
        self.other_server = !self.is_new && !self.is_for(&self.opened, &opened_port);
        match parts.password {
            Some(password) => {
                self.no_password = password.is_empty();
                self.password_text = password;
            }
            None => {
                let typed = !self.password_text.is_empty();
                if !same {
                    self.no_password = false;
                    self.password_text.clear();
                }
                let loses_saved = self.other_server && !was_other;
                if self.typed_password().is_none() && (typed || loses_saved) {
                    emptied.push("password");
                }
            }
        }

        match parts.database {
            Some(database) => self.database_text = database,
            None if other_host && !self.database_text.is_empty() => {
                self.database_text.clear();
                emptied.push("database");
            }
            None => {}
        }

        let mut notes = Vec::new();
        if !emptied.is_empty() {
            let emptied = emptied.join(", ");
            notes.push(format!("Not in the URL, so empty now: {emptied}."));
        }
        notes.extend(self.follow_tls(parts.tls).map(str::to_string));
        let elsewhere = !is_this_computer(&self.cfg.host);
        let made_for = self.made_cautious_for.as_deref();
        let is_choice =
            !other_host && made_for.is_some_and(|h| h.eq_ignore_ascii_case(&self.cfg.host));
        if elsewhere && !self.is_new && !is_choice && self.cfg.mode == ConnectionMode::Normal {
            self.cfg.mode = ConnectionMode::Cautious;
            self.made_cautious_for = Some(self.cfg.host.clone());
            notes.push("The mode is now Cautious: this server is not on your computer.".into());
        }
        notes
    }

    /// Never less safe than before without a word.
    fn follow_tls(&mut self, tls: Option<Tls>) -> Option<&'static str> {
        let was_on = self.cfg.use_tls;
        let accepted = self.cfg.tls_accept_invalid_certs;
        let tls = tls?;
        self.cfg.use_tls = tls != Tls::Off;
        self.cfg.tls_accept_invalid_certs = accepted && tls != Tls::Checked;
        match tls {
            Tls::Off if was_on => Some("TLS is off now, because the URL says so."),
            Tls::Checked if accepted => {
                Some("Accept invalid certificates is off: the URL asks for a right one.")
            }
            Tls::Open => Some("The URL does not say if TLS has to be on. It is on."),
            Tls::NotUnderstood => {
                Some("Datadam does not understand what the URL says about TLS. It is on.")
            }
            Tls::Off | Tls::On | Tls::Checked => None,
        }
    }

    fn clipboard_read(&mut self, found: Result<ConnectionParts, NotFound>) -> DialogAction {
        self.test = match found {
            Ok(parts) => TestState::Filled(self.fill(parts)),
            Err(reason) => TestState::Failed(reason.to_string()),
        };
        DialogAction::Tell
    }

    fn build(&self) -> Result<ConnectionConfig, String> {
        let mut cfg = self.cfg.clone();
        cfg.port = self
            .port_text
            .trim()
            .parse()
            .map_err(|_| "Invalid port".to_string())?;
        if cfg.host.trim().is_empty() {
            return Err("Host is required".into());
        }
        let db = self.database_text.trim();
        cfg.database = (!db.is_empty()).then(|| db.to_string());
        Ok(cfg)
    }

    pub fn update(&mut self, message: DialogMessage) -> DialogAction {
        match message {
            DialogMessage::Driver(kind) => self.set_driver(kind),
            DialogMessage::Name(v) => self.cfg.name = v,
            DialogMessage::Host(v) => self.set_host(v),
            DialogMessage::Port(v) => self.port_text = v,
            DialogMessage::User(v) => self.cfg.user = v,
            DialogMessage::Password(v) => {
                self.password_text = v;
                self.no_password = false;
            }
            DialogMessage::SavePassword(v) => self.cfg.save_password = v,
            DialogMessage::Database(v) => self.database_text = v,
            DialogMessage::UseTls(v) => self.cfg.use_tls = v,
            DialogMessage::Compress(v) => self.cfg.compress = v,
            DialogMessage::AcceptInvalidCerts(v) => self.cfg.tls_accept_invalid_certs = v,
            DialogMessage::Mode(m) => {
                self.cfg.mode = m;
                self.suggests_mode = false;
            }
            DialogMessage::Paste(paste) => return DialogAction::ReadClipboard(paste),
            DialogMessage::ClipboardRead(found) => return self.clipboard_read(found),
            DialogMessage::ClipboardHasText(v) => self.clipboard_has_text = v,
            DialogMessage::Test => match self.build() {
                Ok(mut cfg) => {
                    let typed = self.typed_password();
                    if self.other_server && typed.is_none() {
                        let ask = "Type the password for this server and user to test it";
                        self.test = TestState::Failed(ask.into());
                        return DialogAction::Tell;
                    }
                    self.test = TestState::Running;
                    let from_keychain = typed.is_none()
                        && !self.is_new
                        && (self.was_saving || cfg.save_password)
                        && cfg.password.is_empty();
                    if let Some(typed) = typed {
                        cfg.password = typed;
                    }
                    return DialogAction::Test { cfg, from_keychain };
                }
                Err(e) => self.test = TestState::Failed(e),
            },
            DialogMessage::Save => match self.build() {
                Ok(cfg) => {
                    return DialogAction::Save(Box::new(SavedDialog {
                        cfg,
                        typed: self.typed_password(),
                        other_server: self.other_server,
                        was_saving: self.has_saved_password(),
                    }));
                }
                Err(e) => self.test = TestState::Failed(e),
            },
            DialogMessage::Cancel => return DialogAction::Cancel,
        }
        DialogAction::None
    }

    pub fn view(&self, motion: Motion) -> Element<'_, DialogMessage> {
        let title = if self.is_new {
            "New connection"
        } else {
            "Edit connection"
        };

        let drivers = row(DriverKind::ALL.into_iter().map(|kind| {
            let chosen = self.cfg.driver == kind;
            let icon = if chosen {
                driver_icon_on_primary(kind)
            } else {
                driver_icon(kind)
            };
            let label = row![icon, text(kind.label())];
            button(label.spacing(6).align_y(Alignment::Center))
                .padding([5, 7])
                .style(style::toggle(chosen))
                .on_press(DialogMessage::Driver(kind))
                .into()
        }))
        .spacing(4);
        let drivers = focus::choice(
            drivers,
            &DriverKind::ALL,
            self.cfg.driver,
            DialogMessage::Driver,
        );

        let hint = format!("{}@{}:{}", self.cfg.user, self.cfg.host, self.port_text);
        let host_port = row![
            input("", &self.cfg.host, DialogMessage::Host).width(Fill),
            text("Port"),
            input("", &self.port_text, DialogMessage::Port).width(70),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let tls = column![
            check(
                "Encrypted connection (TLS)",
                self.cfg.use_tls,
                Some(DialogMessage::UseTls),
            ),
            check(
                "Accept invalid certificates",
                self.cfg.tls_accept_invalid_certs,
                self.cfg
                    .use_tls
                    .then_some(DialogMessage::AcceptInvalidCerts),
            ),
        ]
        .spacing(6);
        let tls = if self.cfg.use_tls && self.cfg.tls_accept_invalid_certs {
            tls.push(
                text(
                    "⚠ The server's identity is not checked: someone on the network \
                     could intercept the password and data.",
                )
                .size(style::size::SMALL)
                .style(style::error_text),
            )
        } else {
            tls
        };

        let compress = self.cfg.driver.can_compress().then(|| {
            let hint = "Faster over a VPN or a slow network, but more work for the server.";
            let compress = column![
                check(
                    "Compress what the server sends",
                    self.cfg.compress,
                    Some(DialogMessage::Compress),
                ),
                text(hint).size(style::size::SMALL).style(style::weak_text),
            ];
            field("Network", compress.spacing(6)).align_y(Alignment::Start)
        });

        let password_hint = if self.no_password {
            "Empty: this account has no password"
        } else if self.other_server {
            "Asked when connecting, unless you type it"
        } else if !self.cfg.save_password {
            "Not saved: asked when connecting"
        } else if self.is_new || !self.has_saved_password() {
            ""
        } else {
            "Saved in keychain — leave empty to keep"
        };
        let password = column![
            // Not an `input`: a password can look like a URL.
            text_input(password_hint, &self.password_text)
                .secure(true)
                .on_input(DialogMessage::Password),
            check(
                "Save password in the system keychain",
                self.cfg.save_password,
                Some(DialogMessage::SavePassword),
            ),
        ]
        .spacing(6);

        let modes = row(ConnectionMode::ALL.into_iter().map(|m| {
            button(text(m.label()))
                .style(style::toggle(self.cfg.mode == m))
                .on_press(DialogMessage::Mode(m))
                .into()
        }))
        .spacing(4);
        let modes = focus::choice(
            modes,
            &ConnectionMode::ALL,
            self.cfg.mode,
            DialogMessage::Mode,
        );
        let mode_hint = match self.cfg.mode {
            ConnectionMode::ReadOnly => {
                "Only reads: writing SQL and row edits are refused. A guard against \
                 mistakes; for real protection give the user read-only grants."
            }
            ConnectionMode::Normal => "Reads and writes.",
            ConnectionMode::Cautious if self.suggests_mode => {
                "Reads and writes, but asks before changing data. Suggested because \
                 this server is not on your own computer."
            }
            ConnectionMode::Cautious => "Reads and writes, but asks before changing data.",
        };
        let mode = column![
            modes,
            text(mode_hint)
                .size(style::size::SMALL)
                .style(style::weak_text),
        ]
        .spacing(6);

        // The result slides in from the left; a failure shakes.
        let shown = motion.progress(self.tested_at, 300);
        let slide = anim::lerp(-16.0, 0.0, shown);
        let shake = match self.test {
            TestState::Failed(_) => motion.shake(self.tested_at, 500),
            _ => 0.0,
        };
        let status: Element<'_, DialogMessage> = match &self.test {
            TestState::Idle => space().height(0).into(),
            TestState::Running => row![anim::spinner(16.0, motion), text("Testing connection…"),]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            TestState::Filled(notes) => {
                let filled = success("Filled in from the clipboard", shown);
                let notes = notes.iter().map(|note| {
                    let note = text(note).size(style::size::SMALL).width(Fill);
                    note.style(move |t| style::faded(style::caution_text(t), shown))
                        .into()
                });
                let said = column![filled].extend(notes).spacing(2);
                offset(
                    slide,
                    container(scrollable(said)).max_height(STATUS_MAX_HEIGHT),
                )
            }
            TestState::Ok(v) => offset(slide, success(&format!("Connected: {v}"), shown)),
            TestState::Failed(e) => offset(
                slide + shake,
                container(scrollable(
                    text(format!("✖ {e}"))
                        .width(Fill)
                        // Also breaks a long path or host name.
                        .wrapping(Wrapping::WordOrGlyph)
                        .style(move |t| style::faded(style::error_text(t), shown)),
                ))
                .max_height(STATUS_MAX_HEIGHT),
            ),
        };

        let testing = matches!(self.test, TestState::Running);
        let test_label: Element<'_, DialogMessage> = if testing {
            row![anim::spinner(14.0, motion), text("Testing…")]
                .spacing(6)
                .align_y(Alignment::Center)
                .into()
        } else {
            text("Test connection").into()
        };
        let test = (!testing).then_some(DialogMessage::Test);
        let buttons = row![
            focus::button(
                button(test_label)
                    .style(style::secondary)
                    .on_press_maybe(test.clone()),
                test,
            ),
            space().width(Fill),
            focus::button(
                button("Save")
                    .style(style::primary)
                    .on_press(DialogMessage::Save),
                Some(DialogMessage::Save),
            ),
            focus::button(
                button("Cancel")
                    .style(style::secondary)
                    .on_press(DialogMessage::Cancel),
                Some(DialogMessage::Cancel),
            ),
        ]
        .spacing(8);

        let fields = column![
            field("Type", drivers),
            field(
                "Name",
                input(&hint, &self.cfg.name, DialogMessage::Name).id(name_input_id())
            ),
            field("Host", host_port),
            field("User", input("", &self.cfg.user, DialogMessage::User)),
            field("Password", password).align_y(Alignment::Start),
            field(
                "Database",
                input(
                    self.database_hint(),
                    &self.database_text,
                    DialogMessage::Database
                )
            ),
            field("TLS", tls).align_y(Alignment::Start),
            field("Mode", mode).align_y(Alignment::Start),
        ]
        // Last, so nothing moves when it comes or goes with the type.
        .push(compress)
        .spacing(10)
        // Room for the ring around what has the focus.
        .padding([4, 0]);
        let footer = column![
            // One child: iced leaves out the empty status, which would shift the
            // buttons and reset their focus when a test starts.
            column![status, rule::horizontal(1)].spacing(10),
            buttons,
        ]
        .spacing(10);
        let header = row![
            text(title).size(style::size::TITLE).font(style::BOLD),
            space().width(Fill),
            self.paste_button(),
        ]
        .align_y(Alignment::Center);
        let form = column![
            header,
            anim::progress_line(testing, motion),
            with_footer(scrollable(fields).spacing(4), footer, 6.0),
        ]
        .spacing(6);

        let dialog = container(form)
            .padding(16)
            .width(Length::Fixed(480.0))
            .style(style::popup);
        focus::on_paste(
            focus::scope(dialog, Some(DialogMessage::Save)),
            DialogMessage::Paste(Paste::Form),
        )
    }

    /// Without text on the clipboard it is grey, and Tab skips it.
    fn paste_button(&self) -> Element<'_, DialogMessage> {
        let paste = (self.clipboard_has_text).then_some(DialogMessage::Paste(Paste::Form));
        let shown = button(text("Paste URL").size(style::size::SMALL))
            .padding([3, 8])
            .style(style::secondary)
            .on_press_maybe(paste.clone());
        if paste.is_some() {
            focus::button(shown, paste)
        } else {
            shown.into()
        }
    }
}

/// A text field. A database URL that is pasted in it is for the whole form.
fn input<'a>(
    hint: &str,
    value: &str,
    on_input: fn(String) -> DialogMessage,
) -> text_input::TextInput<'a, DialogMessage> {
    text_input(hint, value)
        .on_input(on_input)
        .on_paste(move |v| DialogMessage::Paste(Paste::Field(Box::new(on_input(v)))))
}

/// Good news that fades in while `shown` goes from 0 to 1.
fn success<'a>(news: &str, shown: f32) -> iced::widget::Text<'a> {
    text(format!("✔ {news}")).style(move |t| style::faded(style::success_text(t), shown))
}

/// A checkbox that also works with the keyboard; `None` disables it.
fn check<'a>(
    label: &'a str,
    on: bool,
    on_toggle: Option<fn(bool) -> DialogMessage>,
) -> Element<'a, DialogMessage> {
    focus::toggle(
        checkbox(on).label(label).on_toggle_maybe(on_toggle),
        on_toggle.map(|message| message(!on)),
    )
}

fn field<'a>(
    label: &'a str,
    input: impl Into<Element<'a, DialogMessage>>,
) -> iced::widget::Row<'a, DialogMessage> {
    row![text(label).width(LABEL_WIDTH), input.into()]
        .spacing(12)
        .align_y(Alignment::Center)
}

/// Shifts content horizontally (negative = left) without changing its size.
fn offset<'a>(
    dx: f32,
    content: impl Into<Element<'a, DialogMessage>>,
) -> Element<'a, DialogMessage> {
    if dx.abs() < 0.01 {
        return content.into();
    }
    iced::widget::float(content)
        .translate(move |_, _| iced::Vector::new(dx, 0.0))
        .into()
}

#[cfg(test)]
mod tests {
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::Operation;
    use iced::advanced::widget::operation::{Outcome, black_box};
    use iced::keyboard::key::Named;
    use iced::keyboard::{self, Modifiers};
    use iced::{Event, Rectangle, Size, mouse};
    use iced_test::core::clipboard;
    use iced_test::runtime::user_interface::{Cache, UserInterface};
    use iced_test::selector::{Candidate, Selector};
    use iced_test::simulator::{press_key, typewrite};

    use super::*;

    /// Runs the dialog like the app does: the view is rebuilt after every
    /// event, and the widget state (such as focus) carries over.
    struct Harness {
        dialog: ConnectionDialog,
        cache: Cache,
        renderer: iced::Renderer,
        size: Size,
        /// "test", "save" and "cancel", as the app was asked to do.
        actions: Vec<&'static str>,
        clipboard: Text,
    }

    /// A clipboard with this text.
    struct Text(&'static str);

    impl iced::advanced::Clipboard for Text {
        fn read(&self, _kind: clipboard::Kind) -> Option<String> {
            Some(self.0.into())
        }

        fn write(&mut self, _kind: clipboard::Kind, _contents: String) {}
    }

    const SIZE: Size = Size::new(600.0, 700.0);
    /// The smallest window there is.
    const SMALLEST: Size = Size::new(800.0, 500.0);

    impl Harness {
        #[allow(clippy::disallowed_methods, reason = "a test waits for its renderer")]
        fn new() -> Self {
            let cfg = ConnectionConfig::new(DriverKind::MySql);
            let renderer =
                iced_test::futures::futures::executor::block_on(<iced::Renderer as Headless>::new(
                    style::SANS,
                    iced::Pixels(14.0),
                    Some("tiny-skia"),
                ))
                .expect("a headless renderer");
            Self {
                dialog: ConnectionDialog::new(cfg, true, false),
                cache: Cache::default(),
                renderer,
                size: SIZE,
                actions: Vec::new(),
                clipboard: Text(""),
            }
        }

        fn send(&mut self, event: Event) {
            self.send_at(event, mouse::Cursor::Unavailable);
        }

        fn send_at(&mut self, event: Event, cursor: mouse::Cursor) {
            let mut messages = Vec::new();
            let mut ui = UserInterface::build(
                self.dialog.view(Motion::new(false)),
                self.size,
                std::mem::take(&mut self.cache),
                &mut self.renderer,
            );
            let _ = ui.update(
                &[event],
                cursor,
                &mut self.renderer,
                &mut self.clipboard,
                &mut messages,
            );
            self.cache = ui.into_cache();
            for message in messages {
                self.handle(message);
            }
        }

        fn handle(&mut self, message: DialogMessage) {
            match self.dialog.update(message) {
                DialogAction::None | DialogAction::Tell => {}
                DialogAction::ReadClipboard(paste) => {
                    self.handle(paste.answer(Some(self.clipboard.0.into())));
                }
                DialogAction::Test { .. } => self.actions.push("test"),
                DialogAction::Save(_) => self.actions.push("save"),
                DialogAction::Cancel => self.actions.push("cancel"),
            }
        }

        /// Focuses the field that the app focuses when it opens the dialog.
        fn focus_initial(&mut self) {
            let mut ui = UserInterface::build(
                self.dialog.view(Motion::new(false)),
                self.size,
                std::mem::take(&mut self.cache),
                &mut self.renderer,
            );
            let mut focus = iced::advanced::widget::operation::focusable::focus(name_input_id());
            ui.operate(&self.renderer, &mut focus);
            self.cache = ui.into_cache();
        }

        /// Presses a mouse button or finger on the widget with this text.
        fn press_on(&mut self, label: &str, event: Event) {
            let bounds = iced_test::Simulator::with_size(
                style::settings(),
                self.size,
                self.dialog.view(Motion::new(false)),
            )
            .find(label)
            .expect("the label is in the dialog")
            .bounds();
            self.send_at(event, mouse::Cursor::Available(bounds.center()));
        }

        fn press(&mut self, key: Named) {
            self.send(press_key(key, None));
        }

        fn tab(&mut self, times: usize) {
            for _ in 0..times {
                self.press(Named::Tab);
            }
        }

        fn shift_tab(&mut self) {
            let mut event = press_key(Named::Tab, None);
            if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut event {
                *modifiers = Modifiers::SHIFT;
            }
            self.send(event);
        }

        fn type_text(&mut self, text: &str) {
            for event in typewrite(text) {
                self.send(event);
            }
        }
    }

    // Tab order: type, name, host, port, user, password, save password,
    // database, TLS, (accept invalid certificates,) mode, test, save, cancel.

    #[test]
    fn tab_visits_the_fields_in_order_and_typing_replaces_their_text() {
        let mut h = Harness::new();
        h.tab(1);
        for text in ["prod", "db.example", "3307", "app", "secret"] {
            h.tab(1);
            h.type_text(text);
        }
        h.tab(2);
        h.type_text("shop");

        assert_eq!(h.dialog.cfg.name, "prod");
        assert_eq!(h.dialog.cfg.host, "db.example");
        assert_eq!(h.dialog.port_text, "3307");
        assert_eq!(h.dialog.cfg.user, "app");
        assert_eq!(h.dialog.password_text, "secret");
        assert_eq!(h.dialog.database_text, "shop");
    }

    const URL: &str = "postgres://app:secret@db.example.com:5433/shop?sslmode=require";
    const FILLED: &str = "✔ Filled in from the clipboard";

    impl Harness {
        fn paste(&mut self, text: &'static str) {
            self.clipboard = Text(text);
            let mut event = press_key(keyboard::Key::Character("v".into()), None);
            if let Event::Keyboard(keyboard::Event::KeyPressed { modifiers, .. }) = &mut event {
                *modifiers = Modifiers::COMMAND;
            }
            // A field goes by this, and not by the key press.
            let held = |m| Event::Keyboard(keyboard::Event::ModifiersChanged(m));
            self.send(held(Modifiers::COMMAND));
            self.send(event);
            self.send(held(Modifiers::empty()));
        }

        /// Type, host, port, user, password and database.
        fn fields(&self) -> (DriverKind, [&str; 5]) {
            let d = &self.dialog;
            let texts = [
                &d.cfg.host,
                &d.port_text,
                &d.cfg.user,
                &d.password_text,
                &d.database_text,
            ];
            (d.cfg.driver, texts.map(String::as_str))
        }

        fn is_filled(&self) -> bool {
            let all = ["db.example.com", "5433", "app", "secret", "shop"];
            self.fields() == (DriverKind::Postgres, all) && self.dialog.cfg.use_tls
        }
    }

    const UNTOUCHED: (DriverKind, [&str; 5]) =
        (DriverKind::MySql, ["localhost", "3306", "root", "", ""]);

    #[test]
    fn the_button_fills_in_the_form() {
        let mut h = Harness::new();
        h.clipboard = Text(URL);
        h.dialog.update(DialogMessage::ClipboardHasText(true));
        h.press_on(
            "Paste URL",
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        );
        h.press_on(
            "Paste URL",
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        );
        assert!(h.is_filled(), "{:?}", h.fields());
        assert!(h.shows(FILLED));
        assert_eq!(h.dialog.cfg.name, "");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Cautious);
        assert!(h.actions.is_empty());
    }

    #[test]
    fn the_button_is_a_stop_only_with_text_on_the_clipboard() {
        let mut h = Harness::new();
        h.clipboard = Text(URL);
        h.tab(1);
        h.press(Named::Space);
        assert_eq!(h.fields(), UNTOUCHED);

        let mut h = Harness::new();
        h.clipboard = Text(URL);
        h.dialog.update(DialogMessage::ClipboardHasText(true));
        h.tab(1);
        h.press(Named::Space);
        assert!(h.is_filled(), "{:?}", h.fields());
    }

    #[test]
    fn the_paste_key_fills_in_the_form() {
        // Without focus, on the type, in each field but the password, and on
        // the first checkbox.
        for stop in [0, 1, 2, 3, 4, 5, 7, 8] {
            let mut h = Harness::new();
            h.tab(stop);
            h.paste(URL);
            assert!(h.is_filled(), "stop {stop}: {:?}", h.fields());
            assert_eq!(h.dialog.cfg.name, "", "stop {stop}");
            assert!(h.shows(FILLED), "stop {stop}");
        }
    }

    #[test]
    fn the_password_takes_any_text_itself() {
        let mut h = Harness::new();
        h.tab(6);
        h.paste(URL);
        assert_eq!(h.dialog.password_text, URL);
        assert_eq!(h.dialog.cfg.host, "localhost");
    }

    #[test]
    fn other_text_is_a_normal_paste_in_a_field() {
        for text in ["shop", "db:5432/shop", "mongodb://db"] {
            let mut h = Harness::new();
            h.focus_initial();
            h.type_text("my ");
            h.paste(text);
            h.type_text("!");
            assert_eq!(h.dialog.cfg.name, format!("my {text}!"));
            assert_eq!(h.fields(), UNTOUCHED);
            assert!(matches!(h.dialog.test, TestState::Idle));
        }
    }

    #[test]
    fn the_form_says_why_nothing_was_filled_in() {
        for (text, reason) in [
            ("", "✖ No database URL on the clipboard"),
            ("hunter2", "✖ No database URL on the clipboard"),
            ("mongodb://db", "✖ Datadam can't connect to MongoDB"),
        ] {
            let mut h = Harness::new();
            h.paste(text);
            assert!(h.shows(reason), "{text}");
            assert_eq!(h.fields(), UNTOUCHED);
        }
    }

    #[test]
    fn a_password_never_ends_up_in_another_field() {
        let secret = "✖ This looks like a URL with a password. It is not put in this field, \
                      which is saved in a file";
        for (text, reason) in [
            ("app:hunter2@db:5432/shop", secret),
            ("https://me:hunter2@example.com", secret),
            ("host=db;port=5432;password=hunter2", secret),
            (
                "mongodb://app:hunter2@db",
                "✖ Datadam can't connect to MongoDB",
            ),
            (
                "postgres://app:hunter2@/shop",
                "✖ This URL has no host. Datadam does not use sockets",
            ),
        ] {
            // Name, host, port, user and database.
            for stop in [2, 3, 4, 5, 8] {
                let mut h = Harness::new();
                h.tab(stop);
                h.paste(text);
                assert_eq!(h.fields(), UNTOUCHED, "{text}, stop {stop}");
                assert_eq!(h.dialog.cfg.name, "", "{text}, stop {stop}");
                assert!(h.shows(reason), "{text}, stop {stop}");
            }
        }
        let typed = DialogMessage::Name("app:hunter2@db".into());
        let paste = DialogMessage::Paste(Paste::Field(Box::new(typed)));
        assert!(!format!("{paste:?}").contains("hunter2"));
        let read = Paste::Form.answer(Some("app:hunter2@db/shop".into()));
        assert!(!format!("{read:?}").contains("hunter2"));
    }

    impl Harness {
        /// The settings of `app@db.example.com:5433/shop` on PostgreSQL, with a
        /// saved password.
        fn existing(change: impl Fn(&mut ConnectionConfig)) -> Self {
            let mut cfg = ConnectionConfig::new(DriverKind::Postgres);
            cfg.host = "db.example.com".into();
            cfg.port = 5433;
            cfg.user = "app".into();
            cfg.database = Some("shop".into());
            change(&mut cfg);
            let mut h = Self::new();
            h.dialog = ConnectionDialog::new(cfg, false, false);
            h
        }

        fn notes(&self) -> Vec<&str> {
            match &self.dialog.test {
                TestState::Filled(notes) => notes.iter().map(String::as_str).collect(),
                TestState::Failed(reason) => panic!("{reason}"),
                _ => panic!("nothing was filled in"),
            }
        }

        /// The password a test uses, and whether it is the saved one. `None` when
        /// it is asked for first.
        fn tested_with(&mut self) -> Option<(String, bool)> {
            match self.dialog.update(DialogMessage::Test) {
                DialogAction::Test { cfg, from_keychain } => Some((cfg.password, from_keychain)),
                _ => None,
            }
        }
    }

    const CAUTIOUS: &str = "The mode is now Cautious: this server is not on your computer.";
    const EMPTIED: &str = "Not in the URL, so empty now: ";

    #[test]
    fn a_new_connection_keeps_nothing_of_another_server() {
        let mut h = Harness::new();
        h.paste(URL);
        h.dialog.update(DialogMessage::Name("Shop".into()));
        h.dialog
            .update(DialogMessage::Mode(ConnectionMode::ReadOnly));
        h.paste("mariadb://localhost");
        let localhost = ["localhost", "3306", "", "", ""];
        assert_eq!(h.fields(), (DriverKind::MariaDb, localhost));
        assert_eq!(h.notes(), [format!("{EMPTIED}user, password, database.")]);
        assert_eq!(h.dialog.cfg.name, "Shop");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::ReadOnly);
        assert!(h.dialog.cfg.use_tls);
        assert!(!h.dialog.cfg.tls_accept_invalid_certs);
    }

    #[test]
    fn the_password_stays_only_for_the_same_server_and_user() {
        let saved = Some((String::new(), true));
        for (url, stays) in [
            ("postgres://app@db.example.com:5433/stock", true),
            ("postgres://DB.example.com:5433/shop", true),
            ("postgres://app@prod.example.com:5433/shop", false),
            ("postgres://app@db.example.com/shop", false),
            ("postgres://bob@db.example.com:5433/shop", false),
            ("mysql://app@db.example.com:5433/shop", false),
        ] {
            // The one that is saved.
            let mut h = Harness::existing(|_| {});
            h.paste(url);
            let says = h.notes().contains(&&*format!("{EMPTIED}password."));
            assert_eq!(says, !stays, "{url}");
            assert_eq!(h.tested_with() == saved, stays, "{url}");
            assert_eq!(h.dialog.other_server, !stays);
            assert_eq!(h.shows("Asked when connecting, unless you type it"), !stays);

            // The one of this session.
            let mut h = Harness::existing(|cfg| cfg.password = "session".into());
            h.paste(url);
            let session = Some(("session".into(), false));
            assert_eq!(h.tested_with(), session.filter(|_| stays), "{url}");

            // The one that was typed.
            let mut h = Harness::existing(|_| {});
            h.dialog.update(DialogMessage::Password("typed".into()));
            h.paste(url);
            let typed = Some(("typed".into(), false));
            assert_eq!(h.tested_with(), typed.filter(|_| stays), "{url}");
        }
    }

    #[test]
    fn a_password_that_is_typed_after_the_url_counts() {
        let mut h = Harness::existing(|_| {});
        h.paste("postgres://app@prod.example.com/shop");
        assert_eq!(h.tested_with(), None);
        assert!(h.shows("✖ Type the password for this server and user to test it"));
        h.dialog.update(DialogMessage::Password("new".into()));
        assert_eq!(h.tested_with(), Some(("new".into(), false)));
        // Not that of before, when it is taken out again.
        h.dialog.update(DialogMessage::Password(String::new()));
        assert_eq!(h.tested_with(), None);
        // Back to the server that the saved one is for.
        h.paste("postgres://app@db.example.com:5433/shop");
        assert_eq!(h.tested_with(), Some((String::new(), true)));
    }

    #[test]
    fn an_empty_password_in_the_url_says_that_there_is_none() {
        for host in ["db.example.com:5433", "prod.example.com"] {
            let mut h = Harness::existing(|_| {});
            h.dialog.paste_url(&format!("postgres://app:@{host}/shop"));
            assert!(h.shows("Empty: this account has no password"), "{host}");
            assert_eq!(h.tested_with(), Some((String::new(), false)), "{host}");
            let DialogAction::Save(saved) = h.dialog.update(DialogMessage::Save) else {
                panic!("not saved");
            };
            assert_eq!(saved.typed.as_deref(), Some(""), "{host}");
        }
    }

    impl ConnectionDialog {
        fn paste_url(&mut self, url: &str) {
            self.update(Paste::Form.answer(Some(url.into())));
        }
    }

    #[test]
    fn what_another_server_has_not_is_emptied() {
        let fields = |url: &str| {
            let mut h = Harness::existing(|_| {});
            h.dialog.paste_url(url);
            let (_, [_, _, user, _, database]) = h.fields();
            let emptied = h.notes().into_iter().find(|n| n.starts_with(EMPTIED));
            (
                user.to_string(),
                database.to_string(),
                emptied.map(str::to_string),
            )
        };
        let all = |user: &str, database: &str, emptied: Option<&str>| {
            let emptied = emptied.map(|parts| format!("{EMPTIED}{parts}."));
            (user.to_string(), database.to_string(), emptied)
        };
        assert_eq!(
            fields("postgres://prod.example.com"),
            all("", "", Some("user, password, database"))
        );
        assert_eq!(
            fields("postgres://bob:x@prod.example.com"),
            all("bob", "", Some("database"))
        );
        assert_eq!(
            fields("postgres://bob:x@prod.example.com/stock"),
            all("bob", "stock", None)
        );
        // The same server.
        assert_eq!(
            fields("postgres://db.example.com:5433"),
            all("app", "shop", None)
        );
    }

    #[test]
    fn tls_is_never_less_safe_without_a_word() {
        const ANY: &str = "Accept invalid certificates is off: the URL asks for a right one.";
        const OPEN: &str = "The URL does not say if TLS has to be on. It is on.";
        const ODD: &str = "Datadam does not understand what the URL says about TLS. It is on.";
        const OFF: &str = "TLS is off now, because the URL says so.";
        // TLS and "Accept invalid certificates", before and after.
        for (query, before, after, note) in [
            ("", (true, true), (true, true), None),
            ("", (false, false), (false, false), None),
            ("sslmode=require", (false, false), (true, false), None),
            ("sslmode=verify-ca", (true, true), (true, false), Some(ANY)),
            (
                "sslmode=verify-full",
                (false, true),
                (true, false),
                Some(ANY),
            ),
            (
                "sslMode=VERIFY_IDENTITY",
                (true, false),
                (true, false),
                None,
            ),
            ("sslmode=prefer", (false, false), (true, false), Some(OPEN)),
            ("sslmode=allow", (true, false), (true, false), Some(OPEN)),
            ("tls=custom", (false, false), (true, false), Some(ODD)),
            ("sslmode=disable", (true, false), (false, false), Some(OFF)),
            ("sslmode=disable", (false, false), (false, false), None),
        ] {
            let mut h = Harness::existing(|cfg| {
                cfg.mode = ConnectionMode::Cautious;
                (cfg.use_tls, cfg.tls_accept_invalid_certs) = before;
            });
            let url = format!("postgres://app@db.example.com:5433/shop?{query}");
            h.dialog.paste_url(&url);
            let cfg = &h.dialog.cfg;
            let now = (cfg.use_tls, cfg.tls_accept_invalid_certs);
            assert_eq!(now, after, "{query}, {before:?}");
            assert_eq!(h.notes(), Vec::from_iter(note), "{query}, {before:?}");
        }
    }

    #[test]
    fn an_existing_connection_to_elsewhere_becomes_cautious() {
        use ConnectionMode::{Cautious, Normal, ReadOnly};
        for (host, before, after) in [
            ("prod.example.com", Normal, Cautious),
            ("prod.example.com", Cautious, Cautious),
            ("prod.example.com", ReadOnly, ReadOnly),
            ("localhost", Normal, Normal),
            ("[::1]", Normal, Normal),
            ("localhost", Cautious, Cautious),
        ] {
            let mut h = Harness::existing(|cfg| cfg.mode = before);
            h.dialog.paste_url(&format!("postgres://app:x@{host}/shop"));
            assert_eq!(h.dialog.cfg.mode, after, "{host}, {before:?}");
            assert_eq!(h.notes().contains(&CAUTIOUS), before != after, "{host}");
            assert_eq!(h.shows(CAUTIOUS), before != after, "{host}");
        }
    }

    #[test]
    fn a_chosen_mode_stays_only_for_the_host_that_it_was_chosen_for() {
        use ConnectionMode::{Cautious, Normal, ReadOnly};
        /// What the user does: paste a URL of this host, type it, or choose.
        enum Do {
            Paste(&'static str),
            Type(&'static str),
            Choose(ConnectionMode),
        }
        use Do::{Choose, Paste as Url, Type};
        const PROD: &str = "prod.example.com";
        const TEST: &str = "test.example.com";
        for (steps, mode, says) in [
            (vec![Url(PROD), Choose(Normal), Url(PROD)], Normal, false),
            (
                vec![Url(PROD), Choose(Normal), Url("PROD.example.com")],
                Normal,
                false,
            ),
            (vec![Url(PROD), Choose(Normal), Url(TEST)], Cautious, true),
            (
                vec![Url(PROD), Choose(ReadOnly), Url(TEST)],
                ReadOnly,
                false,
            ),
            // No URL made it Cautious before the choice.
            (
                vec![Url("localhost"), Choose(Normal), Url(PROD)],
                Cautious,
                true,
            ),
            (
                vec![Url("[::1]"), Choose(Normal), Url(PROD)],
                Cautious,
                true,
            ),
            (
                vec![
                    Url("localhost"),
                    Choose(ReadOnly),
                    Choose(Normal),
                    Url(PROD),
                ],
                Cautious,
                true,
            ),
            (vec![Choose(Normal), Url(PROD)], Cautious, true),
            // Another host in between.
            (
                vec![Url(PROD), Choose(Normal), Url("localhost"), Url(PROD)],
                Cautious,
                true,
            ),
            (
                vec![Url(PROD), Choose(Normal), Type(TEST), Url(TEST)],
                Cautious,
                true,
            ),
            (
                vec![Url(PROD), Choose(Normal), Type(TEST), Url(PROD)],
                Cautious,
                true,
            ),
        ] {
            let mut h = Harness::existing(|cfg| cfg.mode = Normal);
            let mut done = String::new();
            for step in steps {
                match step {
                    Url(host) => {
                        done += &format!("paste {host}, ");
                        let url = format!("postgres://app:x@{host}/shop");
                        h.dialog.paste_url(&url);
                    }
                    Type(host) => {
                        done += &format!("type {host}, ");
                        h.host(host);
                    }
                    Choose(mode) => {
                        done += &format!("choose {mode:?}, ");
                        h.dialog.update(DialogMessage::Mode(mode));
                    }
                }
            }
            assert_eq!(h.dialog.cfg.mode, mode, "{done}");
            assert_eq!(h.notes().contains(&CAUTIOUS), says, "{done}");
        }
    }

    #[test]
    fn the_notes_fit_in_the_smallest_window() {
        let mut h = Harness::existing(|cfg| cfg.tls_accept_invalid_certs = true);
        h.size = SMALLEST;
        h.dialog
            .paste_url("postgres://prod.example.com?sslmode=verify-full");
        assert_eq!(h.notes().len(), 3);
        for text in [
            "Test connection",
            "Save",
            "Cancel",
            "Edit connection",
            FILLED,
        ] {
            assert!(whole(h.part_in_view(text)), "{text}");
        }
        let first = format!("{EMPTIED}user, password, database.");
        assert!(whole(h.part_in_view(&first)));
    }

    #[test]
    fn shift_tab_goes_back() {
        let mut h = Harness::new();
        h.tab(3);
        h.shift_tab();
        h.type_text("x");
        assert_eq!(h.dialog.cfg.name, "x");
    }

    #[test]
    fn tab_wraps_around_in_both_directions() {
        let mut h = Harness::new();
        h.tab(1);
        h.shift_tab();
        h.press(Named::Space);
        assert_eq!(h.actions, ["cancel"]);

        h.tab(2);
        h.type_text("x");
        assert_eq!(h.dialog.cfg.name, "x");
    }

    #[test]
    fn up_and_down_move_between_fields() {
        let mut h = Harness::new();
        h.tab(2);
        h.press(Named::ArrowDown);
        h.type_text("h");
        h.press(Named::ArrowUp);
        h.type_text("n");
        assert_eq!(h.dialog.cfg.host, "h");
        assert_eq!(h.dialog.cfg.name, "n");
    }

    #[test]
    fn left_and_right_choose_the_type() {
        let mut h = Harness::new();
        h.tab(1);
        h.press(Named::ArrowRight);
        assert_eq!(h.dialog.cfg.driver, DriverKind::MariaDb);
        h.press(Named::ArrowLeft);
        assert_eq!(h.dialog.cfg.driver, DriverKind::MySql);
    }

    fn switched(
        from: DriverKind,
        to: DriverKind,
        edit: fn(&mut ConnectionDialog),
    ) -> (String, String) {
        let mut d = ConnectionDialog::new(ConnectionConfig::new(from), true, false);
        edit(&mut d);
        d.update(DialogMessage::Driver(to));
        (d.port_text.clone(), d.cfg.user.clone())
    }

    fn defaults(port: &str, user: &str) -> (String, String) {
        (port.into(), user.into())
    }

    #[test]
    fn another_type_brings_its_own_port_and_user() {
        use DriverKind::{MariaDb, MySql, Postgres};
        assert_eq!(
            switched(MySql, Postgres, |_| {}),
            defaults("5432", "postgres")
        );
        assert_eq!(
            switched(Postgres, MariaDb, |_| {}),
            defaults("3306", "root")
        );
        assert_eq!(switched(MySql, MariaDb, |_| {}), defaults("3306", "root"));
    }

    #[test]
    fn another_type_keeps_a_port_or_user_of_your_own() {
        use DriverKind::{MySql, Postgres};
        let own_port = |d: &mut ConnectionDialog| {
            d.update(DialogMessage::Port("3307".into()));
        };
        assert_eq!(
            switched(MySql, Postgres, own_port),
            defaults("3307", "postgres")
        );
        let own_user = |d: &mut ConnectionDialog| {
            d.update(DialogMessage::User("app".into()));
        };
        assert_eq!(switched(MySql, Postgres, own_user), defaults("5432", "app"));
        // Choosing the same type again is no switch.
        let other_default = |d: &mut ConnectionDialog| {
            d.update(DialogMessage::Port("3306".into()));
        };
        assert_eq!(
            switched(Postgres, Postgres, other_default),
            defaults("3306", "postgres")
        );
    }

    #[test]
    fn the_database_field_says_what_leaving_it_empty_means() {
        let hint =
            |kind| ConnectionDialog::new(ConnectionConfig::new(kind), true, false).database_hint();
        assert_eq!(hint(DriverKind::MySql), "(optional)");
        assert_eq!(hint(DriverKind::MariaDb), "(optional)");
        assert_eq!(hint(DriverKind::Postgres), "(same as user)");
    }

    #[test]
    fn the_dialog_shows_the_database_hint() {
        let shows = |kind, hint: &str| {
            let dialog = ConnectionDialog::new(ConnectionConfig::new(kind), true, false);
            let view = dialog.view(Motion::new(false));
            iced_test::Simulator::with_size(style::settings(), SIZE, view)
                .find(hint)
                .is_ok()
        };
        assert!(shows(DriverKind::Postgres, "(same as user)"));
        assert!(!shows(DriverKind::Postgres, "(optional)"));
        assert!(shows(DriverKind::MySql, "(optional)"));
    }

    #[test]
    fn a_test_uses_the_saved_password_unless_another_is_typed() {
        let cfg = ConnectionConfig::new(DriverKind::MySql);
        let mut d = ConnectionDialog::new(cfg, false, false);
        let mut test = |typed: &[&str]| {
            for text in typed {
                d.update(DialogMessage::Password((*text).into()));
            }
            match d.update(DialogMessage::Test) {
                DialogAction::Test { cfg, from_keychain } => (cfg.password, from_keychain),
                _ => panic!("a test"),
            }
        };
        assert_eq!(test(&[]), (String::new(), true));
        assert_eq!(test(&["x"]), ("x".into(), false));
        assert_eq!(test(&[""]), (String::new(), true));
    }

    #[test]
    fn an_empty_database_is_left_out() {
        let mut d = ConnectionDialog::new(ConnectionConfig::new(DriverKind::Postgres), true, false);
        d.update(DialogMessage::Database(" ".into()));
        assert_eq!(d.build().unwrap().database, None);
    }

    #[test]
    fn left_and_right_choose_the_mode_and_wrap() {
        let mut h = Harness::new();
        h.tab(10);
        h.press(Named::ArrowRight);
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Cautious);
        h.press(Named::ArrowRight);
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::ReadOnly);
    }

    #[test]
    fn space_toggles_a_checkbox() {
        let mut h = Harness::new();
        h.tab(7);
        h.press(Named::Space);
        assert!(!h.dialog.cfg.save_password);
        h.press(Named::Space);
        assert!(h.dialog.cfg.save_password);
    }

    #[test]
    fn only_a_server_that_can_compress_is_asked_to() {
        let mut h = Harness::new();
        let label = "Compress what the server sends";
        for (driver, offered) in [
            (DriverKind::MySql, true),
            (DriverKind::MariaDb, true),
            (DriverKind::Postgres, false),
        ] {
            h.dialog.update(DialogMessage::Driver(driver));
            assert_eq!(h.shows(label), offered, "{driver:?}");
        }
        assert!(!h.dialog.cfg.compress);
        h.dialog.update(DialogMessage::Compress(true));
        assert!(h.dialog.cfg.compress);
    }

    #[test]
    fn invalid_certificates_is_a_stop_only_with_tls_on() {
        let mut h = Harness::new();
        h.tab(10);
        h.press(Named::Space);
        assert!(!h.dialog.cfg.tls_accept_invalid_certs);
        h.shift_tab();
        h.press(Named::Space);
        assert!(h.dialog.cfg.use_tls);
        h.tab(1);
        h.press(Named::Space);
        assert!(h.dialog.cfg.tls_accept_invalid_certs);
    }

    #[test]
    fn enter_presses_the_focused_button() {
        let mut h = Harness::new();
        h.tab(12);
        h.press(Named::Enter);
        assert_eq!(h.actions, ["test"]);
        // Still focused while the test runs, but it cannot start twice.
        h.press(Named::Enter);
        assert_eq!(h.actions, ["test"]);
        h.tab(2);
        h.press(Named::Enter);
        assert_eq!(h.actions, ["test", "cancel"]);
    }

    #[test]
    fn the_initial_focus_is_the_name() {
        let mut h = Harness::new();
        h.focus_initial();
        h.type_text("x");
        assert_eq!(h.dialog.cfg.name, "x");
    }

    #[test]
    fn a_right_click_does_not_give_a_second_widget_the_focus() {
        let mut h = Harness::new();
        h.focus_initial();
        h.press_on(
            "Cancel",
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
        );
        h.press(Named::Enter);
        assert_eq!(h.actions, ["save"]);
    }

    #[test]
    fn a_touch_moves_the_focus_away_from_a_button() {
        let mut h = Harness::new();
        h.tab(1);
        h.shift_tab(); // Cancel
        h.press_on(
            "Name",
            Event::Touch(iced::touch::Event::FingerPressed {
                id: iced::touch::Finger(0),
                position: iced::Point::ORIGIN,
            }),
        );
        h.press(Named::Enter);
        assert_eq!(h.actions, ["save"]);
    }

    #[test]
    fn holding_enter_does_not_press_a_button_again() {
        let mut h = Harness::new();
        h.tab(1);
        h.shift_tab(); // Cancel
        let mut event = press_key(Named::Enter, None);
        if let Event::Keyboard(keyboard::Event::KeyPressed { repeat, .. }) = &mut event {
            *repeat = true;
        }
        h.send(event);
        assert!(h.actions.is_empty());
    }

    #[test]
    fn enter_in_a_field_saves() {
        let mut h = Harness::new();
        h.tab(2);
        h.press(Named::Enter);
        assert_eq!(h.actions, ["save"]);
    }

    /// What the dialog says when it chose the mode itself.
    const SUGGESTED: &str = "Reads and writes, but asks before changing data. Suggested because \
                             this server is not on your own computer.";

    impl Harness {
        fn host(&mut self, host: &str) {
            self.dialog.update(DialogMessage::Host(host.into()));
        }

        fn shows(&self, text: &str) -> bool {
            let view = self.dialog.view(Motion::new(false));
            iced_test::Simulator::with_size(style::settings(), SIZE, view)
                .find(text)
                .is_ok()
        }
    }

    #[test]
    fn a_remote_host_suggests_cautious() {
        let mut h = Harness::new();
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Normal);
        assert!(!h.shows(SUGGESTED));
        h.host("db.example.com");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Cautious);
        assert!(h.shows(SUGGESTED));
        assert_eq!(h.dialog.build().unwrap().mode, ConnectionMode::Cautious);
    }

    #[test]
    fn a_local_host_goes_back_to_normal() {
        let mut h = Harness::new();
        h.tab(3);
        // Letter by letter, as someone types it over "localhost".
        h.type_text("localhos");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Cautious);
        h.type_text("t");
        assert_eq!(h.dialog.cfg.host, "localhost");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Normal);
        assert!(h.shows("Reads and writes."));
        h.type_text(".example.com");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Cautious);
    }

    #[test]
    fn a_choice_is_never_undone() {
        fn click(h: &mut Harness, mode: &str) {
            h.press_on(mode, click_event(true));
            h.press_on(mode, click_event(false));
        }
        fn click_event(down: bool) -> Event {
            let button = mouse::Button::Left;
            Event::Mouse(if down {
                mouse::Event::ButtonPressed(button)
            } else {
                mouse::Event::ButtonReleased(button)
            })
        }
        type Choose = fn(&mut Harness);
        let choices: [(&str, Choose, ConnectionMode); 6] = [
            (
                "a click on another mode",
                |h| click(h, "Read only"),
                ConnectionMode::ReadOnly,
            ),
            (
                "a click on the mode that is on",
                |h| click(h, "Normal"),
                ConnectionMode::Normal,
            ),
            (
                "an arrow key",
                |h| {
                    h.tab(10);
                    h.press(Named::ArrowLeft);
                },
                ConnectionMode::ReadOnly,
            ),
            (
                "Space on the mode that is on",
                |h| {
                    h.tab(10);
                    h.press(Named::Space);
                },
                ConnectionMode::Normal,
            ),
            (
                "a click on what was suggested",
                |h| {
                    h.host("db.example.com");
                    click(h, "Cautious");
                },
                ConnectionMode::Cautious,
            ),
            (
                "Space on what was suggested",
                |h| {
                    h.host("db.example.com");
                    h.tab(10);
                    h.press(Named::Space);
                },
                ConnectionMode::Cautious,
            ),
        ];
        for (how, choose, mode) in choices {
            let mut h = Harness::new();
            choose(&mut h);
            assert_eq!(h.dialog.cfg.mode, mode, "{how}");
            for host in ["db.example.com", "localhost", "10.0.0.1"] {
                h.host(host);
                assert_eq!(h.dialog.cfg.mode, mode, "{how}, then {host}");
                assert!(!h.shows(SUGGESTED), "{how}, then {host}");
            }
        }
    }

    #[test]
    fn another_type_is_no_choice() {
        let mut h = Harness::new();
        h.tab(1);
        h.press(Named::ArrowRight);
        h.press(Named::Space);
        h.host("db.example.com");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Cautious);
        h.press(Named::ArrowRight);
        assert_eq!(h.dialog.cfg.driver, DriverKind::Postgres);
        assert!(h.shows(SUGGESTED));
        h.host("localhost");
        assert_eq!(h.dialog.cfg.mode, ConnectionMode::Normal);
    }

    #[test]
    fn an_existing_connection_gets_no_suggestion() {
        for mode in ConnectionMode::ALL {
            let mut cfg = ConnectionConfig::new(DriverKind::MySql);
            cfg.mode = mode;
            let mut h = Harness::new();
            h.dialog = ConnectionDialog::new(cfg, false, false);
            for host in ["db.example.com", "localhost"] {
                h.host(host);
                assert_eq!(h.dialog.cfg.mode, mode);
                assert!(!h.shows(SUGGESTED));
            }
        }
    }

    impl Harness {
        /// The widgets that `pick` takes, scrolled as they are now.
        fn select<T: Clone + Send + 'static>(
            &mut self,
            pick: impl FnMut(Candidate<'_>) -> Option<T> + Send,
        ) -> Vec<T> {
            let mut ui = UserInterface::build(
                self.dialog.view(Motion::new(false)),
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

        /// How much of this text is in view, from 0 to 1.
        fn part_in_view(&mut self, label: &str) -> f32 {
            let label = label.to_string();
            let window = Rectangle::with_size(self.size);
            let found = self.select(move |c: Candidate<'_>| match c {
                Candidate::Text {
                    content, bounds, ..
                } if content == label => {
                    let visible = c.visible_bounds().and_then(|v| v.intersection(&window));
                    Some(visible.map_or(0.0, |v| v.height) / bounds.height)
                }
                _ => None,
            });
            *found.first().expect("the text is in the dialog")
        }

        /// How much of the focused widget is in view, from 0 to 1.
        fn focus_in_view(&mut self) -> f32 {
            let window = Rectangle::with_size(self.size);
            let found = self.select(move |c: Candidate<'_>| match c {
                Candidate::Focusable { bounds, state, .. } if state.is_focused() => {
                    let visible = c.visible_bounds().and_then(|v| v.intersection(&window));
                    Some(visible.map_or(0.0, |v| v.height) / bounds.height)
                }
                _ => None,
            });
            assert_eq!(found.len(), 1, "one widget has the focus");
            found[0]
        }
    }

    fn whole(part: f32) -> bool {
        part > 0.99
    }

    #[test]
    fn the_buttons_stay_in_view() {
        let long = "Access denied for user 'app'@'10.0.0.1' (using password: YES) ".repeat(20);
        for mode in ConnectionMode::ALL {
            for error in [None, Some("No route to host"), Some(&*long)] {
                let mut h = Harness::new();
                h.size = SMALLEST;
                h.host("db.example.com");
                h.dialog.update(DialogMessage::UseTls(true));
                h.dialog.update(DialogMessage::AcceptInvalidCerts(true));
                h.dialog.update(DialogMessage::Mode(mode));
                if let Some(error) = error {
                    h.dialog.test = TestState::Failed(error.into());
                }
                for button in ["Test connection", "Save", "Cancel"] {
                    let part = h.part_in_view(button);
                    assert!(whole(part), "{button} in {mode:?}: {part}, {error:?}");
                }
                if let Some(error) = error {
                    assert!(h.part_in_view(&format!("✖ {error}")) > 0.0, "{mode:?}");
                }
                // The title does not scroll away either, and the form has room.
                assert!(whole(h.part_in_view("New connection")));
                assert!(whole(h.part_in_view("Name")), "{mode:?}, {error:?}");
            }
        }
    }

    #[test]
    fn a_form_that_fits_does_not_scroll() {
        let mut h = Harness::new();
        for text in ["Type", "Database", "Mode", "Reads and writes.", "Cancel"] {
            assert!(whole(h.part_in_view(text)), "{text}");
        }
    }

    #[test]
    fn the_focus_is_scrolled_into_view() {
        for back in [false, true] {
            let mut h = Harness::new();
            h.size = SMALLEST;
            h.host("db.example.com");
            h.dialog.update(DialogMessage::UseTls(true));
            h.dialog.update(DialogMessage::AcceptInvalidCerts(true));
            h.dialog.test = TestState::Failed("No route to host".into());
            for stop in 1..=15 {
                if back {
                    h.shift_tab()
                } else {
                    h.tab(1)
                }
                let part = h.focus_in_view();
                assert!(whole(part), "stop {stop}, back: {back}: {part}");
            }
        }
    }

    #[test]
    fn the_hint_of_a_mode_chosen_with_the_keyboard_is_in_view() {
        let mut h = Harness::new();
        h.size = SMALLEST;
        h.host("db.example.com");
        h.dialog.update(DialogMessage::UseTls(true));
        h.dialog.update(DialogMessage::AcceptInvalidCerts(true));
        h.tab(11);
        assert!(whole(h.part_in_view(SUGGESTED)));
        h.press(Named::ArrowRight);
        let hint = "Only reads: writing SQL and row edits are refused. A guard against \
                    mistakes; for real protection give the user read-only grants.";
        assert!(whole(h.part_in_view(hint)));
    }

    #[test]
    fn an_error_does_not_push_the_focus_out_of_view() {
        let mut h = Harness::new();
        h.size = SMALLEST;
        h.dialog.update(DialogMessage::UseTls(true));
        h.tab(11);
        assert!(whole(h.focus_in_view()));
        h.dialog.test = TestState::Failed("No route to host. ".repeat(20));
        assert!(whole(h.focus_in_view()));
    }

    #[test]
    fn scrolling_away_from_the_focus_is_possible() {
        let mut h = Harness::new();
        h.size = SMALLEST;
        h.dialog.update(DialogMessage::UseTls(true));
        h.dialog.update(DialogMessage::AcceptInvalidCerts(true));
        h.dialog.test = TestState::Failed("No route to host".into());
        h.tab(1);
        assert!(whole(h.part_in_view("Type")));
        let wheel = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -500.0 },
        });
        h.send_at(
            wheel,
            mouse::Cursor::Available(iced::Point::new(200.0, 200.0)),
        );
        assert!(whole(h.part_in_view("Reads and writes.")));
        assert!(h.part_in_view("Type") < 0.5);
    }

    /// Tab to Host at the smallest size, and scroll it out of view.
    fn scrolled_away_from_the_host() -> Harness {
        let cfg = ConnectionConfig::new(DriverKind::Postgres);
        let mut h = Harness::new();
        h.dialog = ConnectionDialog::new(cfg, true, false);
        h.size = SMALLEST;
        h.dialog.update(DialogMessage::UseTls(true));
        h.dialog.update(DialogMessage::AcceptInvalidCerts(true));
        h.dialog.test = TestState::Failed("No route to host. ".repeat(20));
        h.focus_initial();
        h.tab(1);
        assert!(whole(h.focus_in_view()));
        let wheel = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -500.0 },
        });
        h.send_at(
            wheel,
            mouse::Cursor::Available(iced::Point::new(200.0, 200.0)),
        );
        assert!(h.focus_in_view() < 0.5);
        h
    }

    #[test]
    fn typing_brings_the_field_back_in_view() {
        let mut h = scrolled_away_from_the_host();
        h.type_text("abc");
        assert_eq!(h.dialog.cfg.host, "abc");
        assert!(whole(h.focus_in_view()));

        // So does a key that changes it without typing a character.
        let mut h = scrolled_away_from_the_host();
        h.press(Named::Backspace);
        assert!(whole(h.focus_in_view()));
    }

    #[test]
    fn a_key_that_does_nothing_here_does_not_scroll() {
        let mut h = scrolled_away_from_the_host();
        h.press(Named::F5);
        h.press(Named::Shift);
        assert!(h.focus_in_view() < 0.5);
    }

    #[test]
    fn a_click_does_not_scroll_what_is_clicked_away() {
        let mut h = Harness::new();
        h.size = SMALLEST;
        h.dialog.update(DialogMessage::UseTls(true));
        h.dialog.update(DialogMessage::AcceptInvalidCerts(true));
        h.dialog.test = TestState::Failed("No route to host".into());
        // Only the top of it is in view.
        let field = h.select(|c: Candidate<'_>| match c {
            Candidate::Focusable { bounds, .. } => c
                .visible_bounds()
                .filter(|v| v.height < bounds.height - 1.0),
            _ => None,
        });
        let field = field.first().expect("a stop at the edge").center();
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        h.send_at(press, mouse::Cursor::Available(field));
        assert!(h.focus_in_view() < 1.0);
        assert!(whole(h.part_in_view("Type")));
    }

    #[test]
    fn the_types_fit_beside_a_scrollbar() {
        let label = |h: &mut Harness| {
            let found = h.select(|c: Candidate<'_>| match c {
                Candidate::Text {
                    content: "PostgreSQL",
                    bounds,
                    ..
                } => Some(bounds.size()),
                _ => None,
            });
            found[0]
        };
        // Loads the fonts of the app, which other tests do too: not between the
        // two that are compared.
        let _ = iced_test::Simulator::with_size(
            style::settings(),
            SIZE,
            iced::Element::<DialogMessage>::from(iced::widget::space()),
        );
        let mut h = Harness::new();
        h.size = SMALLEST;
        h.dialog.test = TestState::Failed("No route to host. ".repeat(20));
        assert!(h.part_in_view("Reads and writes.") < 1.0, "it scrolls");
        assert_eq!(label(&mut h), label(&mut Harness::new()));
    }
}
