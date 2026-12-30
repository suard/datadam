//! Dialog to create or edit a connection.

use iced::widget::{button, checkbox, column, container, row, rule, space, text, text_input};
use std::time::Instant;

use iced::{Alignment, Element, Fill, Length};

use crate::ui::anim::{self, Motion};
use crate::ui::driver_icon::driver_icon;
use crate::ui::{focus, style};
use datadam_core::domain::{ConnectionConfig, ConnectionMode, DriverKind};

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
    /// into it: an empty field keeps the saved one.
    password_text: String,
    /// Whether the password was kept in the keychain when the dialog opened.
    was_saving: bool,
    /// Whether that password was not found, can't be opened anymore or could not
    /// be saved. It then counts as not saved, but a test still asks for it, so it never tests without one.
    pub password_lost: bool,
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
    Save(Box<SavedDialog>),
    Cancel,
}

/// What to save.
pub struct SavedDialog {
    pub cfg: ConnectionConfig,
    /// The new password, if there is one in the field.
    pub typed: Option<String>,
    /// Whether there was a saved password when the dialog opened. One that is
    /// lost does not count.
    pub was_saving: bool,
}

const LABEL_WIDTH: f32 = 90.0;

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
            cfg,
            is_new,
            test: TestState::Idle,
            tested_at: None,
        }
    }

    fn typed_password(&self) -> Option<String> {
        (!self.password_text.is_empty()).then(|| self.password_text.clone())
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
            DialogMessage::Host(v) => self.cfg.host = v,
            DialogMessage::Port(v) => self.port_text = v,
            DialogMessage::User(v) => self.cfg.user = v,
            DialogMessage::Password(v) => self.password_text = v,
            DialogMessage::SavePassword(v) => self.cfg.save_password = v,
            DialogMessage::Database(v) => self.database_text = v,
            DialogMessage::UseTls(v) => self.cfg.use_tls = v,
            DialogMessage::AcceptInvalidCerts(v) => self.cfg.tls_accept_invalid_certs = v,
            DialogMessage::Mode(m) => self.cfg.mode = m,
            DialogMessage::Test => match self.build() {
                Ok(mut cfg) => {
                    self.test = TestState::Running;
                    let typed = self.typed_password();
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
            let label = row![driver_icon(kind), text(kind.label())];
            button(label.spacing(6).align_y(Alignment::Center))
                .padding([5, 7])
                .style(style::toggle(self.cfg.driver == kind))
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

        let password_hint = if !self.cfg.save_password {
            "Not saved: asked when connecting"
        } else if self.is_new || !self.has_saved_password() {
            ""
        } else {
            "Saved in keychain — leave empty to keep"
        };
        let password = column![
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
                button("Save").on_press(DialogMessage::Save),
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

        let form = column![
            text(title).size(style::size::TITLE).font(style::BOLD),
            anim::progress_line(testing, motion),
            field("Type", drivers),
            field(
                "Name",
                text_input(&hint, &self.cfg.name)
                    .id(name_input_id())
                    .on_input(DialogMessage::Name)
            ),
            field("Host", host_port),
            field(
                "User",
                text_input("", &self.cfg.user).on_input(DialogMessage::User)
            ),
            field("Password", password).align_y(Alignment::Start),
            field(
                "Database",
                text_input(self.database_hint(), &self.database_text)
                    .on_input(DialogMessage::Database)
            ),
            field("TLS", tls).align_y(Alignment::Start),
            field("Mode", mode).align_y(Alignment::Start),
            // One child: iced leaves out the empty status, which would shift the
            // buttons and reset their focus when a test starts.
            column![status, rule::horizontal(1)].spacing(10),
            buttons,
        ]
        .spacing(10);

        let dialog = container(form)
            .padding(16)
            .width(Length::Fixed(460.0))
            .style(style::popup);
        focus::scope(dialog, Some(DialogMessage::Save))
    }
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
    use iced::keyboard::key::Named;
    use iced::keyboard::{self, Modifiers};
    use iced::{Event, Size, mouse};
    use iced_test::core::clipboard;
    use iced_test::runtime::user_interface::{Cache, UserInterface};
    use iced_test::simulator::{press_key, typewrite};

    use super::*;

    /// Runs the dialog like the app does: the view is rebuilt after every
    /// event, and the widget state (such as focus) carries over.
    struct Harness {
        dialog: ConnectionDialog,
        cache: Cache,
        renderer: iced::Renderer,
        /// "test", "save" and "cancel", as the app was asked to do.
        actions: Vec<&'static str>,
    }

    const SIZE: Size = Size::new(600.0, 700.0);

    impl Harness {
        fn new() -> Self {
            let cfg = ConnectionConfig::new(DriverKind::MySql);
            let renderer = iced_test::futures::futures::executor::block_on(
                <iced::Renderer as Headless>::new(style::SANS, iced::Pixels(14.0), None),
            )
            .expect("a headless renderer");
            Self {
                dialog: ConnectionDialog::new(cfg, true, false),
                cache: Cache::default(),
                renderer,
                actions: Vec::new(),
            }
        }

        fn send(&mut self, event: Event) {
            self.send_at(event, mouse::Cursor::Unavailable);
        }

        fn send_at(&mut self, event: Event, cursor: mouse::Cursor) {
            let mut messages = Vec::new();
            let mut ui = UserInterface::build(
                self.dialog.view(Motion::new(false)),
                SIZE,
                std::mem::take(&mut self.cache),
                &mut self.renderer,
            );
            let _ = ui.update(
                &[event],
                cursor,
                &mut self.renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            self.cache = ui.into_cache();
            for message in messages {
                match self.dialog.update(message) {
                    DialogAction::None => {}
                    DialogAction::Test { .. } => self.actions.push("test"),
                    DialogAction::Save(_) => self.actions.push("save"),
                    DialogAction::Cancel => self.actions.push("cancel"),
                }
            }
        }

        /// Focuses the field that the app focuses when it opens the dialog.
        fn focus_initial(&mut self) {
            let mut ui = UserInterface::build(
                self.dialog.view(Motion::new(false)),
                SIZE,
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
                SIZE,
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
        h.tab(11);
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
}
