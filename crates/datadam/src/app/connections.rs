//! Connections: connecting, passwords, the connection dialog and the password
//! prompt.

use super::*;

pub fn password_prompt_id() -> Id {
    Id::from("password-prompt")
}

impl App {
    pub(super) fn prompt_input(&mut self, v: String) -> Task<Message> {
        if let Some(p) = &mut self.password_prompt {
            p.input = v;
        }
        Task::none()
    }

    pub(super) fn prompt_submit(&mut self) -> Task<Message> {
        if let Some(p) = self.password_prompt.take() {
            let id = p.conn;
            let Some(mut cfg) = self.config.get(id).cloned() else {
                return Task::none();
            };
            // Kept for this session only; never written to disk.
            cfg.password = p.input;
            self.config.upsert(cfg.clone());
            let now = self.motion.now;
            let state = self.conns.entry(id).or_default();
            state.set_status(ConnStatus::Connecting, now);
            self.log(format!("Connecting to {}…", cfg.display_name()));
            self.send(Request::Connect {
                cfg,
                from_keychain: false,
            });
        }
        Task::none()
    }

    pub(super) fn prompt_cancel(&mut self) -> Task<Message> {
        if let Some(p) = self.password_prompt.take() {
            self.drop_pending(p.conn, "No password given");
            let state = self.conns.entry(p.conn).or_default();
            let now = self.motion.now;
            state.set_status(ConnStatus::Disconnected, now);
            self.fail_running_tabs(p.conn, "No password given");
        }
        Task::none()
    }

    pub(super) fn dialog_message(&mut self, msg: DialogMessage) -> Task<Message> {
        self.handle_dialog(msg);
        Task::none()
    }

    /// Plain-text passwords from an older config: use them this session and
    /// move them to the keychain. They leave the config file only once stored.
    pub(super) fn migrate_passwords(&mut self) {
        let legacy = passwords::take_legacy(&mut self.config.connections);
        if !legacy.is_empty() {
            self.send(Request::MigratePasswords(legacy));
        }
    }

    pub fn conn_name(&self, id: ConnId) -> String {
        self.config
            .get(id)
            .map(|c| c.display_name())
            .unwrap_or_else(|| format!("#{id}"))
    }

    pub fn mode(&self, id: ConnId) -> ConnectionMode {
        self.config.get(id).map(|c| c.mode).unwrap_or_default()
    }

    pub(super) fn save_config(&mut self) {
        if let Err(e) = self.config_store.save(&self.config) {
            self.log(format!("Saving failed: {e:#}"));
        }
    }

    /// Queues a request for the worker; it runs when `update` returns.
    pub(super) fn send(&mut self, req: Request) {
        self.tasks
            .push(Task::perform(self.worker.run(req), Message::Worker));
    }

    /// Sends a request for a connection; connects first if needed.
    pub(super) fn dispatch(&mut self, conn: ConnId, req: Request) {
        let state = self.conns.entry(conn).or_default();
        match state.status {
            ConnStatus::Connected(_) => self.send(req),
            ConnStatus::Connecting => state.pending.push(req),
            ConnStatus::Disconnected | ConnStatus::Failed(_) => {
                state.pending.push(req);
                self.start_connect(conn);
            }
        }
    }

    pub(super) fn start_connect(&mut self, id: ConnId) {
        let Some(cfg) = self.config.get(id).cloned() else {
            return;
        };
        let state = self.conns.entry(id).or_default();
        if matches!(
            state.status,
            ConnStatus::Connecting | ConnStatus::Connected(_)
        ) {
            return;
        }
        if cfg.password.is_empty() && !cfg.save_password {
            self.ask_password(id, "The password for this connection is not saved.".into());
            return;
        }
        state.set_status(ConnStatus::Connecting, self.motion.now);
        self.log(format!("Connecting to {}…", cfg.display_name()));
        let from_keychain = cfg.password.is_empty();
        self.send(Request::Connect { cfg, from_keychain });
    }

    pub(super) fn ask_password(&mut self, conn: ConnId, reason: String) {
        self.password_prompt = Some(PasswordPrompt {
            conn,
            name: self.conn_name(conn),
            reason,
            input: String::new(),
            opened: self.motion.now,
        });
        self.menu = None;
        self.tasks.push(operation::focus(password_prompt_id()));
        self.animate(300);
    }

    pub(super) fn fail_running_tabs(&mut self, conn: ConnId, err: &str) {
        for tab in self.tabs.iter_mut().filter(|t| t.conn == conn) {
            match &mut tab.kind {
                TabKind::Sql(SqlTab { query, .. }) | TabKind::Data(DataTab { query, .. })
                    if query.running =>
                {
                    query.running = false;
                    query.error = Some(err.to_string());
                }
                TabKind::Structure(s) => {
                    if matches!(s.structure, Load::Loading) {
                        s.structure = Load::Failed(err.to_string());
                    }
                    if matches!(s.props, Load::Loading) {
                        s.props = Load::Failed(err.to_string());
                    }
                    if s.count == CountState::Counting {
                        s.count = CountState::Failed(err.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    /// Connection for "New SQL editor" from the menu: that of the active tab,
    /// else the first connected one, else the first one in the list.
    pub fn default_conn(&self) -> Option<ConnId> {
        let active = self.active_tab.and_then(|id| self.tab(id)).map(|t| t.conn);
        active
            .or_else(|| {
                self.config
                    .connections
                    .iter()
                    .map(|c| c.id)
                    .find(|id| self.conns.get(id).is_some_and(ConnState::is_connected))
            })
            .or_else(|| self.config.connections.first().map(|c| c.id))
    }

    /// Requests queued for a connection that failed will never be answered:
    /// forget them, and what was waiting for them.
    pub(super) fn drop_pending(&mut self, conn: ConnId, reason: &str) {
        let state = self.conns.entry(conn).or_default();
        state.pending.clear();
        state.fks.forget_loading();
        if let Some(peek) = self.fk_peek.as_mut().filter(|p| p.conn == conn) {
            peek.fail_loading(reason);
        }
    }

    pub(super) fn open_dialog(&mut self, cfg: ConnectionConfig, is_new: bool) {
        self.dialog = Some(ConnectionDialog::new(cfg, is_new));
        self.dialog_opened = Some(self.motion.now);
        // Also takes the focus from inputs behind the dialog.
        self.tasks.push(operation::focus(name_input_id()));
        self.animate(300);
    }

    pub(super) fn handle_dialog(&mut self, msg: DialogMessage) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        match dialog.update(msg) {
            DialogAction::None => {}
            DialogAction::Cancel => self.dialog = None,
            DialogAction::Test { cfg, from_keychain } => {
                self.send(Request::TestConnection { cfg, from_keychain })
            }
            DialogAction::Save {
                mut cfg,
                typed,
                was_saving,
            } => {
                let id = cfg.id;
                let name = cfg.display_name();
                let was_connected = self.conns.get(&id).is_some_and(ConnState::is_connected);
                let session = self.config.get(id).map(|c| c.password.clone());
                match passwords::on_dialog_saved(&mut cfg, typed, was_saving, session) {
                    KeychainChange::Keep => {}
                    KeychainChange::Store(p) => self.send(Request::SavePassword(id, Some(p))),
                    KeychainChange::Remove => self.send(Request::SavePassword(id, None)),
                }
                self.config.upsert(cfg);
                self.save_config();
                self.dialog = None;
                self.log(format!("Connection {name} saved"));
                self.toast(ToastKind::Success, "Connection saved", name);
                if was_connected {
                    // New settings only apply after reconnecting.
                    self.send(Request::Disconnect(id));
                }
            }
        }
    }
}
