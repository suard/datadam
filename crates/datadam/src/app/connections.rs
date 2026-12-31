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
            self.focus_below_prompt();
            let id = p.conn;
            let Some(mut cfg) = self.config.get(id).cloned() else {
                return Task::none();
            };
            // Kept for this session only; never written to disk.
            let no_password = p.nothing_saved && p.input.is_empty();
            cfg.password = p.input;
            self.config.upsert(cfg.clone());
            let now = self.motion.now;
            let state = self.conns.entry(id).or_default();
            if state.closing {
                // What waits is told so when it is closed.
                return Task::none();
            }
            state.set_status(ConnStatus::Connecting, now);
            self.log(format!("Connecting to {}…", cfg.display_name()));
            self.send_connect(cfg, false, no_password);
        }
        Task::none()
    }

    pub(super) fn prompt_cancel(&mut self) -> Task<Message> {
        if let Some(p) = self.password_prompt.take() {
            self.focus_below_prompt();
            let state = self.conns.entry(p.conn).or_default();
            let now = self.motion.now;
            state.set_status(ConnStatus::Disconnected, now);
            self.fail_waiting(p.conn, "No password given");
        }
        Task::none()
    }

    /// Takes away the question for the password of a connection: it is not what that
    /// connection waits for any more. Whatever waited is for the caller to tell.
    pub(super) fn end_question(&mut self, id: ConnId) -> bool {
        let asked = self.password_prompt.take_if(|p| p.conn == id).is_some();
        if asked {
            self.focus_below_prompt();
        }
        asked
    }

    /// The question for a password took the focus from what was below it. Gives
    /// it to the field where typing starts there, if there is one.
    fn focus_below_prompt(&mut self) {
        if self.row_editor.is_some() || self.export_dialog.is_some() {
            // No field has the focus when these open either: a click gives it.
            // What is below them gets no keys.
            return;
        }
        let field = match self.active_tab {
            _ if self.dialog.is_some() => name_input_id(),
            Some(tab) if self.active_pane() == ActivePane::Editor => ui::tabs::editor_id(tab),
            _ => return,
        };
        self.tasks.push(operation::focus(field));
    }

    pub(super) fn dialog_message(&mut self, msg: DialogMessage) -> Task<Message> {
        self.handle_dialog(msg);
        Task::none()
    }

    pub fn conn_name(&self, id: ConnId) -> String {
        self.config
            .get(id)
            .map(|c| c.display_name())
            .unwrap_or_else(|| format!("#{id}"))
    }

    /// Goes up when the connection gets settings that need a new session. What
    /// was asked for with another number can be from another server.
    pub(super) fn settings_number(&self, id: ConnId) -> u64 {
        self.settings_changes.get(&id).copied().unwrap_or_default()
    }

    /// The sessions a connection has now, to keep with what is asked of one.
    pub(super) fn sessions_of(&self, id: ConnId) -> (ConnId, u64) {
        let ended = self.sessions_ended.get(&id);
        (id, ended.copied().unwrap_or_default())
    }

    /// What to keep with something that is asked now on the session of a tab.
    pub(super) fn sent_run(&self, conn: ConnId, tab: TabId) -> SentRun {
        SentRun {
            sessions: self.sessions_of(conn),
            tab,
            number: self.query_number(tab),
        }
    }

    fn query_number(&self, tab: TabId) -> u64 {
        let query = self.tab(tab).and_then(|t| t.kind.query());
        query.map_or(0, |q| q.number)
    }

    /// Whether a tab began something else since this was sent.
    pub(super) fn is_overtaken(&self, run: SentRun) -> bool {
        self.query_number(run.tab) != run.number
    }

    pub fn mode(&self, id: ConnId) -> ConnectionMode {
        self.config.get(id).map(|c| c.mode).unwrap_or_default()
    }

    /// The SQL a connection speaks, from its saved config. When that is gone
    /// nothing can run on it, so the answer no longer matters.
    pub fn dialect(&self, id: ConnId) -> Dialect {
        self.config
            .get(id)
            .map_or(Dialect::MySql, |c| c.driver.dialect())
    }

    /// Which server a connection is to: what it says itself, or until then what
    /// the saved config says.
    pub(super) fn server(&self, id: ConnId) -> DriverKind {
        if let Some(ConnStatus::Connected(info)) = self.conns.get(&id).map(|c| &c.status) {
            return info.flavor;
        }
        let saved = self.config.get(id);
        saved.map_or(DriverKind::MySql, |c| c.driver)
    }

    pub(super) fn save_config(&mut self) {
        let config = self.config.clone();
        self.save(|number| Request::SaveConfig { number, config });
    }

    /// Asks the worker to save a file; quitting waits for the answer.
    pub(super) fn save(&mut self, request: impl FnOnce(u64) -> Request) {
        self.save_number += 1;
        self.saves_out += 1;
        let request = request(self.save_number);
        self.send(request);
    }

    pub(super) fn saved(&mut self, what: Saved, result: Result<Option<String>, String>) {
        self.saves_out = self.saves_out.saturating_sub(1);
        let e = match result {
            Ok(None) => return,
            Ok(Some(kept)) => {
                self.log(format!(
                    "The settings that could not be read are kept as {kept}"
                ));
                return;
            }
            Err(e) => e,
        };
        let (line, title) = match what {
            Saved::Config => ("Saving failed", "Connections not saved"),
            Saved::Settings => ("Saving the settings failed", "Settings not saved"),
        };
        self.log(format!("{line}: {e}"));
        self.toast(ToastKind::Error, title, e);
        self.animate(900);
    }

    /// Queues a request for the worker; it runs when `update` returns.
    pub(super) fn send(&mut self, req: Request) {
        // What is only known now goes with the answer.
        let task = match &req {
            Request::LoadStructure { conn, .. } => {
                let conn = *conn;
                let asked_with = self.settings_number(conn);
                Task::perform(self.worker.run(req), move |response| {
                    Message::StructureAnswered {
                        conn,
                        asked_with,
                        response,
                    }
                })
            }
            // A load or a run that is not the last one of its tab does not wait for
            // a connection any more, so this is the number of the last one.
            Request::SelectTable { tab, .. } => {
                let tab = *tab;
                let number = self.query_number(tab);
                Task::perform(self.worker.run(req), move |response| {
                    Message::RowsAnswered {
                        tab,
                        number,
                        response,
                    }
                })
            }
            Request::ApplyEdit { conn, edit, .. } => {
                let label = self.edit_label(*conn, edit);
                Task::perform(self.worker.run(req), move |response| {
                    Message::EditAnswered {
                        label: label.clone(),
                        response,
                    }
                })
            }
            Request::Execute { conn, tab, .. } | Request::ExportAll { conn, tab, .. } => {
                let run = self.sent_run(*conn, *tab);
                Task::perform(self.worker.run(req), move |response| Message::RunAnswered {
                    run,
                    response,
                })
            }
            Request::EndTransaction { tab, .. } if let Some(t) = self.tab(*tab) => {
                let run = self.sent_run(t.conn, *tab);
                Task::perform(self.worker.run(req), move |response| Message::RunAnswered {
                    run,
                    response,
                })
            }
            _ => Task::perform(self.worker.run(req), Message::Worker),
        };
        self.tasks.push(task);
    }

    /// Disconnects. What still has to be read before it runs does not run any
    /// more, and a load that waits does not start: that would connect again.
    pub(super) fn disconnect(&mut self, id: ConnId) {
        let why = "The connection was closed.";
        self.forget_runs(Some(id), why);
        self.forget_loads(Some(id), why);
        self.end_question(id);
        let state = self.conns.entry(id).or_default();
        if !std::mem::replace(&mut state.closing, true) {
            self.send(self.end_request(id));
        }
    }

    /// Asks the worker to end a connection, with every connect to it so far: one that
    /// is still being made can't come after all.
    pub(super) fn end_request(&self, conn: ConnId) -> Request {
        let up_to = self.connect_attempts;
        Request::Disconnect { conn, up_to }
    }

    /// The connection has settings that need a new session. What the user asked
    /// to run or to load before was meant for what they saw then, so it does not
    /// happen.
    fn settings_changed(&mut self, id: ConnId) {
        *self.settings_changes.entry(id).or_default() += 1;
        let why = format!(
            "The settings of {} changed before the SQL ran. Nothing was run.",
            self.conn_name(id)
        );
        if self.fail_runs(id, &why) {
            self.toast(ToastKind::Error, "Nothing was run", why);
        }
        let why = format!(
            "The settings of {} changed before the rows were asked for.",
            self.conn_name(id)
        );
        if self.forget_loads(Some(id), &why) {
            self.toast(ToastKind::Error, "Nothing was loaded", why);
        }
        if self.end_question(id) {
            let why = format!(
                "The settings of {} changed while it was asking for a password. \
                 Nothing was run; connect again.",
                self.conn_name(id)
            );
            self.log(why.clone());
            self.fail_waiting(id, &why);
        }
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

    /// Connects because the user asks for just that: a question for the password that
    /// is there already belongs to an earlier connect.
    pub(super) fn connect(&mut self, id: ConnId) {
        self.password_prompt.take_if(|p| p.conn == id);
        self.start_connect(id);
    }

    /// Connects for something that needs it. While the password is being asked for that
    /// waits for the answer, and what is typed there stays.
    pub(super) fn start_connect(&mut self, id: ConnId) {
        if matches!(&self.password_prompt, Some(p) if p.conn == id) {
            return;
        }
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
            let reason = "The password for this connection is not saved.";
            self.ask_password(id, reason.into(), false);
            return;
        }
        let state = self.conns.entry(id).or_default();
        if state.closing {
            // The answer to that forgets a newer connect, and tells what waits.
            return;
        }
        state.set_status(ConnStatus::Connecting, self.motion.now);
        self.log(format!("Connecting to {}…", cfg.display_name()));
        let from_keychain = cfg.password.is_empty();
        self.send_connect(cfg, from_keychain, false);
    }

    fn send_connect(&mut self, cfg: ConnectionConfig, from_keychain: bool, no_password: bool) {
        self.connect_attempts += 1;
        let attempt = self.connect_attempts;
        self.conns.entry(cfg.id).or_default().attempt = attempt;
        let sent = Box::new(cfg.clone());
        let answer = self.worker.run(Request::Connect {
            cfg,
            from_keychain,
            attempt,
        });
        self.tasks.push(Task::perform(answer, move |response| {
            Message::ConnectAnswered {
                sent: sent.clone(),
                attempt,
                no_password,
                response,
            }
        }));
    }

    /// Asks for a password, unless that of another connection is being asked
    /// for: what is typed there stays. Returns whether it asks.
    pub(super) fn ask_password(
        &mut self,
        conn: ConnId,
        reason: String,
        nothing_saved: bool,
    ) -> bool {
        if self
            .password_prompt
            .as_ref()
            .is_some_and(|p| p.conn != conn)
        {
            if !self.refused_prompts.contains(&conn) {
                self.refused_prompts.push(conn);
            }
            return false;
        }
        self.password_prompt = Some(PasswordPrompt {
            conn,
            name: self.conn_name(conn),
            reason,
            nothing_saved,
            input: String::new(),
            opened: self.motion.now,
        });
        self.menu = None;
        self.tasks.push(operation::focus(password_prompt_id()));
        self.animate(300);
        true
    }

    /// Disconnects the connections that could not ask for their password. Not
    /// in [`App::ask_password`]: whoever asked for the connection may only
    /// after that note that it waits, and would then wait forever.
    pub(super) fn refuse_prompts(&mut self) {
        for conn in std::mem::take(&mut self.refused_prompts) {
            let now = self.motion.now;
            let state = self.conns.entry(conn).or_default();
            state.set_status(ConnStatus::Disconnected, now);
            let reason = format!(
                "{} is not connected: another password is being asked for. \
                 Nothing was run; connect again.",
                self.conn_name(conn)
            );
            self.log(reason.clone());
            self.fail_waiting(conn, &reason);
        }
    }

    /// Saves a connection's password, or removes it (`None`). An empty one says
    /// that the account has no password.
    pub(super) fn change_password(&mut self, conn: ConnId, password: Option<String>) {
        let number = self.password_changes.entry(conn).or_default();
        *number += 1;
        let number = *number;
        let name = self.conn_name(conn);
        let answer = self.worker.run(Request::SavePassword(conn, password));
        self.tasks.push(Task::perform(answer, move |response| {
            Message::PasswordAnswered {
                number,
                name: name.clone(),
                response,
            }
        }));
    }

    /// Notes whether a connection has no saved password that can be used, also for its settings when they are open.
    pub(super) fn set_password_lost(&mut self, conn: ConnId, lost: bool) {
        if lost {
            self.lost_passwords.insert(conn);
        } else {
            self.lost_passwords.remove(&conn);
        }
        if let Some(dialog) = self.dialog.as_mut().filter(|d| d.cfg.id == conn) {
            dialog.password_lost = lost;
        }
    }

    /// No connection came: nothing that waits for it will be answered. Forgets
    /// the queued requests and tells what was waiting for them why. A change of a
    /// row that was sent already does get an answer: whether it was made does not
    /// depend on this connection.
    pub(super) fn fail_waiting(&mut self, conn: ConnId, reason: &str) {
        let state = self.conns.entry(conn).or_default();
        let pending = std::mem::take(&mut state.pending);
        state.fks.forget_loading();
        state.schemas.forget_loading();
        if let Some(peek) = self.fk_peek.as_mut().filter(|p| p.conn == conn) {
            peek.fail_loading(reason);
        }
        self.fail_row_edits(conn, &pending, reason);
        self.fail_running_tabs(conn, reason);
        self.fail_row_lookups(conn, reason);
    }

    fn fail_row_edits(&mut self, conn: ConnId, pending: &[Request], err: &str) {
        let now = self.motion.now;
        let waited = |change: u64| {
            let is_it =
                |r: &Request| matches!(r, Request::ApplyEdit { number, .. } if *number == change);
            pending.iter().any(is_it)
        };
        if self.deleting && waited(self.delete_number) {
            self.confirm_delete = None;
            self.deleting = false;
        }
        let on_conn = |tab: TabId| self.tabs.iter().any(|t| t.id == tab && t.conn == conn);
        if let Some(editor) = self.row_editor.as_mut() {
            match editor.status {
                Status::Loading if on_conn(editor.tab) => editor.loaded(Err(err.to_string()), now),
                Status::Saving if waited(editor.save_number) => {
                    editor.save_failed(err.to_string(), now);
                }
                _ => {}
            }
        }
    }

    fn fail_running_tabs(&mut self, conn: ConnId, err: &str) {
        // What is still being read waits for the connection as well.
        self.fail_runs(conn, err);
        self.forget_loads(Some(conn), err);
        let sql = Script::empty(self.dialect(conn));
        for tab in self.tabs.iter_mut().filter(|t| t.conn == conn) {
            if let TabKind::Data(d) = &mut tab.kind
                && matches!(d.structure, Load::Loading)
            {
                d.structure = Load::Failed(err.to_string());
            }
            match &mut tab.kind {
                TabKind::Sql(SqlTab { query, .. }) | TabKind::Data(DataTab { query, .. })
                    if query.running =>
                {
                    query.running = false;
                    // Those of an earlier run stay, a part of this one does not.
                    let doing = std::mem::take(&mut query.doing);
                    if !matches!(doing, Doing::Run | Doing::Load | Doing::Reload { .. }) {
                        query.set_results(Results::default());
                    }
                    query.error = Some(Failure::plain(sql.clone(), err.into()));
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

    pub(super) fn open_dialog(&mut self, cfg: ConnectionConfig, is_new: bool) {
        let lost = self.lost_passwords.contains(&cfg.id);
        self.dialog = Some(ConnectionDialog::new(cfg, is_new, lost));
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
            DialogAction::Save(saved) => self.save_connection(*saved, false),
        }
    }

    /// Saves the connection dialog after the question about transactions.
    pub(super) fn save_agreed(&mut self) {
        let dialog = self.dialog.as_mut();
        if let Some(DialogAction::Save(saved)) = dialog.map(|d| d.update(DialogMessage::Save)) {
            self.save_connection(*saved, true);
        }
    }

    /// Asks first when that would roll back an open transaction, unless the
    /// user `agreed`. Until then nothing changes, and the dialog stays.
    fn save_connection(&mut self, saved: SavedDialog, agreed: bool) {
        let SavedDialog {
            mut cfg,
            typed,
            was_saving,
        } = saved;
        let id = cfg.id;
        let old = self.config.get(id);
        let session = old.map(|c| c.password.clone());
        let keychain = passwords::on_dialog_saved(&mut cfg, typed, was_saving, session);
        // New settings only apply after reconnecting.
        let new_session = old.is_none_or(|old| cfg.needs_new_session(old));
        let connected = self.conns.get(&id).is_some_and(ConnState::is_connected);
        let disconnects = connected && new_session;
        if disconnects && !agreed && self.ask_before_discard(PendingDiscard::Save(id)) {
            return;
        }
        match keychain {
            KeychainChange::Keep => {}
            KeychainChange::Store(p) => self.change_password(id, Some(p)),
            KeychainChange::Remove => self.change_password(id, None),
        }
        let name = cfg.display_name();
        self.config.upsert(cfg);
        self.save_config();
        self.dialog = None;
        self.log(format!("Connection {name} saved"));
        self.toast(ToastKind::Success, "Connection saved", name);
        if new_session {
            self.settings_changed(id);
        }
        if disconnects {
            self.disconnect(id);
        }
    }
}
