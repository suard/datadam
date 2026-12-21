//! Dialog to create or edit a connection.

use iced::widget::{button, checkbox, column, container, row, rule, space, text, text_input};
use std::time::Instant;

use iced::{Alignment, Element, Fill, Length};

use crate::config::{ConnectionConfig, ConnectionMode, DriverKind};
use crate::ui::anim::{self, Motion};
use crate::ui::style;

pub enum TestState {
    Idle,
    Running,
    Ok(String),
    Failed(String),
}

pub struct ConnectionDialog {
    pub cfg: ConnectionConfig,
    pub is_new: bool,
    pub test: TestState,
    /// When the last test result arrived (it slides in; an error shakes).
    pub tested_at: Option<Instant>,
    port_text: String,
    database_text: String,
    /// What is typed in the password field. Saved passwords are never loaded
    /// into it: an untouched field keeps the saved one.
    password_text: String,
    password_touched: bool,
    /// Whether the password was kept in the keychain when the dialog opened.
    was_saving: bool,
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
    AcceptInvalidCerts(bool),
    Mode(ConnectionMode),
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
    /// Save the config. `typed` is the new password if the field was edited.
    Save {
        cfg: ConnectionConfig,
        typed: Option<String>,
        was_saving: bool,
    },
    Cancel,
}

const LABEL_WIDTH: f32 = 90.0;

impl ConnectionDialog {
    pub fn new(cfg: ConnectionConfig, is_new: bool) -> Self {
        Self {
            port_text: cfg.port.to_string(),
            database_text: cfg.database.clone().unwrap_or_default(),
            password_text: String::new(),
            password_touched: false,
            was_saving: cfg.save_password,
            cfg,
            is_new,
            test: TestState::Idle,
            tested_at: None,
        }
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
            DialogMessage::Driver(kind) => self.cfg.driver = kind,
            DialogMessage::Name(v) => self.cfg.name = v,
            DialogMessage::Host(v) => self.cfg.host = v,
            DialogMessage::Port(v) => self.port_text = v,
            DialogMessage::User(v) => self.cfg.user = v,
            DialogMessage::Password(v) => {
                self.password_text = v;
                self.password_touched = true;
            }
            DialogMessage::SavePassword(v) => self.cfg.save_password = v,
            DialogMessage::Database(v) => self.database_text = v,
            DialogMessage::UseTls(v) => self.cfg.use_tls = v,
            DialogMessage::AcceptInvalidCerts(v) => self.cfg.tls_accept_invalid_certs = v,
            DialogMessage::Mode(m) => self.cfg.mode = m,
            DialogMessage::Test => match self.build() {
                Ok(mut cfg) => {
                    self.test = TestState::Running;
                    if self.password_touched {
                        cfg.password = self.password_text.clone();
                    }
                    let from_keychain = !self.password_touched
                        && !self.is_new
                        && self.was_saving
                        && cfg.password.is_empty();
                    return DialogAction::Test { cfg, from_keychain };
                }
                Err(e) => self.test = TestState::Failed(e),
            },
            DialogMessage::Save => match self.build() {
                Ok(cfg) => {
                    return DialogAction::Save {
                        cfg,
                        typed: self.password_touched.then(|| self.password_text.clone()),
                        was_saving: self.was_saving,
                    };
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
            button(text(kind.label()))
                .style(style::toggle(self.cfg.driver == kind))
                .on_press(DialogMessage::Driver(kind))
                .into()
        }))
        .spacing(4);

        let hint = format!("{}@{}:{}", self.cfg.user, self.cfg.host, self.port_text);
        let host_port = row![
            text_input("", &self.cfg.host)
                .on_input(DialogMessage::Host)
                .width(Fill),
            text("Port"),
            text_input("", &self.port_text)
                .on_input(DialogMessage::Port)
                .width(70),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let tls = column![
            checkbox(self.cfg.use_tls)
                .label("Encrypted connection (TLS)")
                .on_toggle(DialogMessage::UseTls),
            checkbox(self.cfg.tls_accept_invalid_certs)
                .label("Accept invalid certificates")
                .on_toggle_maybe(
                    self.cfg
                        .use_tls
                        .then_some(DialogMessage::AcceptInvalidCerts)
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

        let password_hint = if !self.cfg.save_password {
            "Not saved: asked when connecting"
        } else if self.is_new || !self.was_saving {
            ""
        } else {
            "Saved in keychain — leave empty to keep"
        };
        let password = column![
            text_input(password_hint, &self.password_text)
                .secure(true)
                .on_input(DialogMessage::Password),
            checkbox(self.cfg.save_password)
                .label("Save password in the system keychain")
                .on_toggle(DialogMessage::SavePassword),
        ]
        .spacing(6);

        let modes = row(ConnectionMode::ALL.into_iter().map(|m| {
            button(text(m.label()))
                .style(style::toggle(self.cfg.mode == m))
                .on_press(DialogMessage::Mode(m))
                .into()
        }))
        .spacing(4);
        let mode_hint = match self.cfg.mode {
            ConnectionMode::ReadOnly => {
                "Only reads: writing SQL and row edits are refused. A guard against \
                 mistakes; for real protection give the user read-only grants."
            }
            ConnectionMode::Normal => "Reads and writes.",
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
            TestState::Ok(v) => offset(
                slide,
                text(format!("✔ Connected: {v}"))
                    .style(move |t| style::faded(style::success_text(t), shown)),
            ),
            TestState::Failed(e) => offset(
                slide + shake,
                text(format!("✖ {e}")).style(move |t| style::faded(style::error_text(t), shown)),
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
        let buttons = row![
            button(test_label)
                .style(button::secondary)
                .on_press_maybe((!testing).then_some(DialogMessage::Test)),
            space().width(Fill),
            button("Save").on_press(DialogMessage::Save),
            button("Cancel")
                .style(button::secondary)
                .on_press(DialogMessage::Cancel),
        ]
        .spacing(8);

        let form = column![
            text(title).size(style::size::TITLE).font(style::BOLD),
            anim::progress_line(testing, motion),
            field("Type", drivers),
            field(
                "Name",
                text_input(&hint, &self.cfg.name).on_input(DialogMessage::Name)
            ),
            field("Host", host_port),
            field(
                "User",
                text_input("", &self.cfg.user).on_input(DialogMessage::User)
            ),
            field("Password", password).align_y(Alignment::Start),
            field(
                "Database",
                text_input("(optional)", &self.database_text).on_input(DialogMessage::Database)
            ),
            field("TLS", tls).align_y(Alignment::Start),
            field("Mode", mode).align_y(Alignment::Start),
            status,
            rule::horizontal(1),
            buttons,
        ]
        .spacing(10);

        container(form)
            .padding(16)
            .width(Length::Fixed(460.0))
            .style(style::popup)
            .into()
    }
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
