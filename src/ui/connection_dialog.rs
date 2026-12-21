//! Dialog to create or edit a connection.

use iced::widget::{button, checkbox, column, container, row, rule, space, text, text_input};
use iced::{Alignment, Element, Fill, Length};

use crate::config::{ConnectionConfig, DriverKind};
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
    port_text: String,
    database_text: String,
}

#[derive(Debug, Clone)]
pub enum DialogMessage {
    Driver(DriverKind),
    Name(String),
    Host(String),
    Port(String),
    User(String),
    Password(String),
    Database(String),
    UseTls(bool),
    AcceptInvalidCerts(bool),
    Test,
    Save,
    Cancel,
}

/// What the app has to do after the dialog handled a message.
pub enum DialogAction {
    None,
    Test(ConnectionConfig),
    Save(ConnectionConfig),
    Cancel,
}

const LABEL_WIDTH: f32 = 90.0;

impl ConnectionDialog {
    pub fn new(cfg: ConnectionConfig, is_new: bool) -> Self {
        Self {
            port_text: cfg.port.to_string(),
            database_text: cfg.database.clone().unwrap_or_default(),
            cfg,
            is_new,
            test: TestState::Idle,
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
            DialogMessage::Password(v) => self.cfg.password = v,
            DialogMessage::Database(v) => self.database_text = v,
            DialogMessage::UseTls(v) => self.cfg.use_tls = v,
            DialogMessage::AcceptInvalidCerts(v) => self.cfg.tls_accept_invalid_certs = v,
            DialogMessage::Test => match self.build() {
                Ok(cfg) => {
                    self.test = TestState::Running;
                    return DialogAction::Test(cfg);
                }
                Err(e) => self.test = TestState::Failed(e),
            },
            DialogMessage::Save => match self.build() {
                Ok(cfg) => return DialogAction::Save(cfg),
                Err(e) => self.test = TestState::Failed(e),
            },
            DialogMessage::Cancel => return DialogAction::Cancel,
        }
        DialogAction::None
    }

    pub fn view(&self) -> Element<'_, DialogMessage> {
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

        let status: Element<'_, DialogMessage> = match &self.test {
            TestState::Idle => space().height(0).into(),
            TestState::Running => text("Testing connection…").into(),
            TestState::Ok(v) => text(format!("✔ Connected: {v}"))
                .style(style::success_text)
                .into(),
            TestState::Failed(e) => text(format!("✖ {e}")).style(style::error_text).into(),
        };

        let testing = matches!(self.test, TestState::Running);
        let buttons = row![
            button("Test connection")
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
            text(title).size(18).font(style::BOLD),
            rule::horizontal(1),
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
            field(
                "Password",
                text_input("", &self.cfg.password)
                    .secure(true)
                    .on_input(DialogMessage::Password)
            ),
            field(
                "Database",
                text_input("(optional)", &self.database_text).on_input(DialogMessage::Database)
            ),
            field("TLS", tls).align_y(Alignment::Start),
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
