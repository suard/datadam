//! Connections: connecting, passwords, the connection dialog and the password
//! prompt.

use std::fmt;

use super::data::is_edit;
use super::late::maybe_edited;
use super::navigator::Change;
use super::*;
use crate::ui::connection_dialog::{DialogAction, SavedDialog, TestState, name_input_id};
use crate::worker::{NoPassword, Saved};
use datadam_core::domain::{ConnectionMode, ForeignKey, TableRelations};
use datadam_core::usecase::fk_cache::FkCache;
use datadam_core::usecase::passwords::{self, KeychainChange};
use datadam_core::usecase::schema_cache::SchemaCache;

#[derive(Default)]
pub enum ConnStatus {
    #[default]
    Disconnected,
    Connecting,
    Connected(ServerInfo),
    Failed(String),
}

#[derive(Default)]
pub struct ConnState {
    pub status: ConnStatus,
    pub databases: Load<Vec<String>>,
    /// What an SQL editor can choose from: these, after no database at all.
    /// Made with the names, and not for every frame. Empty without names.
    pub(super) choices: Vec<DbChoice>,
    pub tables: HashMap<String, Load<Vec<TableInfo>>>,
    /// Which of the tables of each loaded database the filter of the navigator
    /// keeps, by their place in the list. Empty without a filter.
    pub(super) kept: HashMap<String, Vec<usize>>,
    /// When `status` last changed (drives the "ping" on the status dot).
    pub since: Option<Instant>,
    /// When loading the databases failed, and the tables of each: such an
    /// error shakes.
    pub databases_failed: Option<Instant>,
    pub tables_failed: HashMap<String, Instant>,
    /// Foreign keys per database, loaded when a result needs them.
    pub fks: FkCache,
    /// The names of tables and columns, for the suggestions in SQL editors.
    pub schemas: SchemaCache,
    /// Primary and foreign keys per table (database, name), for the drawings
    /// of related rows.
    pub relations: HashMap<(String, String), TableRelations>,
    /// Goes up when these three are cleared, and never starts again.
    /// An answer to what was asked in an earlier round is not kept.
    pub round: u64,
    /// Requests waiting for the connection to be established.
    pub(super) pending: Vec<Request>,
    /// The last connect: the answers to those before it do not count. None has the
    /// number 0.
    pub(super) attempt: u64,
}

impl ConnState {
    pub(super) fn set_databases(&mut self, databases: Load<Vec<String>>) {
        self.databases = databases;
        let names = self.database_names().iter().cloned().map(Some);
        self.choices = match names.len() {
            0 => Vec::new(),
            _ => std::iter::once(None).chain(names).map(DbChoice).collect(),
        };
    }

    /// The databases that an SQL editor can choose from, and none.
    pub fn database_choices(&self) -> &[DbChoice] {
        match &self.choices[..] {
            [] => &[DbChoice(None)],
            choices => choices,
        }
    }

    pub fn database_names(&self) -> &[String] {
        match &self.databases {
            Load::Ready(v) => v,
            _ => &[],
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.status, ConnStatus::Connected(_))
    }

    /// Connecting, or loading databases or tables.
    pub fn is_busy(&self) -> bool {
        matches!(self.status, ConnStatus::Connecting)
            || matches!(self.databases, Load::Loading)
            || self.tables.values().any(|t| matches!(t, Load::Loading))
    }

    /// Forgets the keys and names of tables, also those that are still on their way.
    pub(super) fn forget_keys(&mut self) {
        self.fks.clear();
        self.relations.clear();
        self.schemas.clear();
        self.round += 1;
    }

    pub(super) fn set_status(&mut self, status: ConnStatus, at: Instant) {
        self.status = status;
        self.since = Some(at);
    }
}

pub struct PasswordPrompt {
    pub conn: ConnId,
    pub name: String,
    /// Why the password is asked.
    pub reason: String,
    /// Whether there is certainly no saved password that can be used. Only then
    /// an empty answer may be saved: it replaces what is there.
    pub nothing_saved: bool,
    pub input: String,
    pub opened: Instant,
}

/// An entry in the "Database" pick list of a SQL editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbChoice(pub Option<String>);

impl fmt::Display for DbChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_deref().unwrap_or("(none)"))
    }
}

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
            self.hold_view(&Node::Conn(id), Change::Replaced);
            let now = self.motion.now;
            let state = self.conns.entry(id).or_default();
            state.set_status(ConnStatus::Connecting, now);
            self.keep_open(&Node::Conn(id));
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
    pub(super) fn focus_below_prompt(&mut self) {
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
        self.saves_out += 1;
        let request = request(self.next_number());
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
        let sent = self.number(&req).map(Box::new);
        let answer = self.worker.run(req);
        self.tasks
            .push(Task::perform(answer, move |response| match sent {
                Some(sent) => Message::Answered { sent, response },
                None => Message::Worker(response),
            }));
    }

    /// Closes a connection, and all that still runs on it or waits for it. For the
    /// app it is closed at once: when the worker is ready there can be a newer one.
    /// What still has to be read before it runs does not run any more, and a load
    /// that waits does not start: that would connect again.
    pub(super) fn disconnect(&mut self, id: ConnId) {
        let why = "The connection was closed.";
        self.stop_exports(|_, conn| conn == id);
        self.forget_runs(Some(id), why);
        self.forget_loads(Some(id), why);
        self.end_question(id);
        // Else the worker heard it already, and there is nothing newer to close.
        let state = self.conns.entry(id).or_default();
        if !matches!(state.status, ConnStatus::Disconnected) {
            self.send(self.end_request(id));
        }
        self.disconnected(id);
    }

    /// Asks the worker to end a connection, with every connect to it so far: one that
    /// is still being made can't come after all.
    pub(super) fn end_request(&self, conn: ConnId) -> Request {
        let up_to = self.last_number;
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
        self.hold_view(&Node::Conn(id), Change::Replaced);
        let state = self.conns.entry(id).or_default();
        state.set_status(ConnStatus::Connecting, self.motion.now);
        self.keep_open(&Node::Conn(id));
        self.log(format!("Connecting to {}…", cfg.display_name()));
        let from_keychain = cfg.password.is_empty();
        self.send_connect(cfg, from_keychain, false);
    }

    fn send_connect(&mut self, cfg: ConnectionConfig, from_keychain: bool, no_password: bool) {
        let attempt = self.next_number();
        self.conns.entry(cfg.id).or_default().attempt = attempt;
        let sent = Box::new(cfg.clone());
        let answer = self.worker.run(Request::Connect {
            cfg,
            from_keychain,
            attempt,
        });
        self.tasks.push(Task::perform(answer, move |response| {
            Message::ConnectAnswered {
                sent,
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
                name,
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
    /// the queued requests and tells what was waiting for them why. Of a change of
    /// a row that was sent already nobody knows whether it was made.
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
        self.give_up(conn);
    }

    fn fail_row_edits(&mut self, conn: ConnId, pending: &[Request], err: &str) {
        let now = self.motion.now;
        let unsent = |change: u64| pending.iter().any(|r| is_edit(r, change));
        let on_conn = |tab: TabId| self.tabs.iter().any(|t| t.id == tab && t.conn == conn);
        let (mut maybe_deleted, mut maybe_saved) = (None, None);
        if let Some(number) = self.deleting
            && let Some((tab, ..)) = self.confirm_delete
            && on_conn(tab)
        {
            maybe_deleted = (!unsent(number)).then_some(tab);
            self.confirm_delete = None;
            self.deleting = None;
        }
        if let Some(editor) = self.row_editor.as_mut().filter(|e| on_conn(e.tab)) {
            match editor.status {
                Status::Loading => editor.loaded(Err(err.to_string()), now),
                Status::Saving if unsent(editor.save_number) => {
                    editor.save_failed(err.to_string(), now);
                }
                Status::Saving => {
                    editor.save_failed(maybe_edited(false, err).1, now);
                    maybe_saved = Some(editor.tab);
                }
                _ => {}
            }
        }
        for tab in maybe_deleted.into_iter().chain(maybe_saved) {
            self.rows_may_be_old(tab);
        }
        if let Some(tab) = maybe_deleted {
            let (title, text) = maybe_edited(true, err);
            self.log_in(tab, &format!("{title}: {text}"));
            let label = self.tab(tab).map_or(String::new(), |t| self.tab_label(t));
            self.toast(ToastKind::Error, title, format!("{label}: {text}"));
        }
    }

    fn fail_running_tabs(&mut self, conn: ConnId, err: &str) {
        // What is still being read waits for the connection as well.
        self.fail_runs(conn, err);
        self.forget_loads(Some(conn), err);
        let sql = Script::empty(self.dialect(conn));
        let maybe_done = |t: &&Tab| {
            let ran = t.kind.query().filter(|q| q.running);
            let ran = ran.and_then(|q| q.ran.as_ref());
            // What was not sent yet is known.
            self.waiting.contains_key(&(Wait::Rows, t.id))
                && ran.is_some_and(|ran| self.may_be_done(t.id, &ran.sql))
        };
        let on_conn = self.tabs.iter().filter(|t| t.conn == conn);
        let maybe_done: HashSet<TabId> = on_conn.filter(maybe_done).map(|t| t.id).collect();
        for tab in self.tabs.iter_mut().filter(|t| t.conn == conn) {
            if let TabKind::Data(d) = &mut tab.kind {
                d.structure.fail_loading(err);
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
                    query.error = Some(match maybe_done.contains(&tab.id) {
                        true => Failure::unknown(sql.clone(), err),
                        false => Failure::plain(sql.clone(), err.into()),
                    });
                }
                TabKind::Structure(s) => {
                    s.structure.fail_loading(err);
                    s.props.fail_loading(err);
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
        self.check_clipboard();
        self.animate(300);
    }

    /// The dialog has a new result, which moves in.
    pub(super) fn show_dialog_result(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            dialog.tested_at = Some(self.motion.now);
            self.animate(600);
        }
    }

    pub(super) fn handle_dialog(&mut self, msg: DialogMessage) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        match dialog.update(msg) {
            DialogAction::None => {}
            DialogAction::Cancel => self.dialog = None,
            DialogAction::ReadClipboard(paste) => self.read_clipboard(paste),
            DialogAction::Tell => self.show_dialog_result(),
            DialogAction::Test { cfg, from_keychain } => self.test_connection(cfg, from_keychain),
            DialogAction::Save(saved) => self.save_connection(*saved, false),
        }
    }

    fn test_connection(&mut self, cfg: ConnectionConfig, from_keychain: bool) {
        let number = self.next_number();
        if let Some(dialog) = &mut self.dialog {
            dialog.test_number = number;
        }
        let test = Request::TestConnection { cfg, from_keychain };
        let answer = self.worker.run(test);
        self.tasks.push(Task::perform(answer, move |response| {
            Message::TestAnswered { number, response }
        }));
    }

    /// The answer to a test counts for the dialog that asked for it, until a newer
    /// one is asked for.
    pub(super) fn test_answered(&mut self, number: u64, response: Response) -> Task<Message> {
        match &self.dialog {
            Some(dialog) if dialog.test_number == number => self.on_response(response),
            _ => Task::none(),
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
            other_server,
            was_saving,
        } = saved;
        let id = cfg.id;
        let old = self.config.get(id);
        let session = old.map(|c| c.password.clone()).filter(|_| !other_server);
        if other_server && typed.is_none() {
            // Then it is asked when connecting, also when the old one can't be
            // removed from the keychain, or is still there for a moment.
            cfg.save_password = false;
        }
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

    /// Whether the app would read SQL in another dialect than the server that
    /// answered: its type was changed while it was connecting.
    fn speaks_another_dialect(&self, id: ConnId, info: &ServerInfo) -> bool {
        self.config
            .get(id)
            .is_some_and(|cfg| cfg.driver.dialect() != info.flavor.dialect())
    }

    /// Uses a new connection only when it was made with the settings that are
    /// saved now: they can change while it is connecting. The answer to a connect
    /// that was given up says nothing: there can be a newer one by now, and the
    /// worker closes what it opened.
    pub(super) fn connect_answered(
        &mut self,
        sent: &ConnectionConfig,
        attempt: u64,
        no_password: bool,
        response: Response,
    ) -> Task<Message> {
        let id = sent.id;
        let waits = |c: &ConnState| c.attempt == attempt;
        if !self.conns.get(&id).is_some_and(waits) {
            return Task::none();
        }
        let connected = match &response {
            Response::Connected(_, Ok(info)) => Some(info),
            _ => None,
        };
        let Some(saved) = self.config.get(id) else {
            return Task::none();
        };
        // A password that was typed and saved in the meantime is one of them.
        let outdated = saved.needs_new_session(sent);
        let changed = || {
            format!(
                "The settings of {} changed while it was connecting. \
                 Nothing was run; connect again.",
                self.conn_name(id)
            )
        };
        let usable = connected.is_some_and(|info| !self.speaks_another_dialect(id, info));
        if outdated && usable {
            self.refuse_connection(id, changed());
            return Task::none();
        }
        if outdated && matches!(&response, Response::NeedPassword(..)) {
            self.ignore_need(id, changed());
            return Task::none();
        }
        if usable && no_password && saved.save_password {
            self.change_password(id, Some(String::new()));
        }
        self.on_response(response)
    }

    /// The password for older settings could not be read, which says nothing
    /// about the ones saved now. Asking for it here would send what is typed,
    /// and the SQL that waits, to another server.
    fn ignore_need(&mut self, id: ConnId, reason: String) {
        let now = self.motion.now;
        let state = self.conns.entry(id).or_default();
        state.set_status(ConnStatus::Disconnected, now);
        self.not_connected(id, reason);
    }

    /// Says why there is no connection, also to what waits for it.
    fn not_connected(&mut self, id: ConnId, reason: String) {
        self.log(reason.clone());
        self.toast(ToastKind::Error, "Not connected", reason.clone());
        self.animate(900);
        self.fail_waiting(id, &reason);
    }

    /// A password was saved or removed, or not. When the same connection's
    /// password was changed again since, or removed because it was deleted,
    /// only that answer counts.
    pub(super) fn password_answered(
        &mut self,
        number: u64,
        asked_as: String,
        response: Response,
    ) -> Task<Message> {
        let (Response::PasswordSaved(id, _) | Response::PasswordRemoved(id, _)) = response else {
            return Task::none();
        };
        if self.password_changes.get(&id) != Some(&number) {
            return Task::none();
        }
        let name = self.config.get(id).map_or(asked_as, |c| c.display_name());
        match response {
            Response::PasswordSaved(_, Err(e)) => {
                self.set_password_lost(id, true);
                self.log(format!("Password for {name} not saved: {e}"));
                self.toast(
                    ToastKind::Error,
                    "Password not saved",
                    format!("{e}. It is kept for this session only."),
                );
            }
            // What is stored is still there and can be used.
            Response::PasswordRemoved(_, Err(e)) => {
                self.log(format!(
                    "The saved password of {name} could not be removed: {e}"
                ));
                self.toast(
                    ToastKind::Error,
                    "The saved password could not be removed",
                    format!("{name}: {e}"),
                );
            }
            _ => self.set_password_lost(id, false),
        }
        Task::none()
    }

    /// A connection is closed, with all that ran on it or was asked of it.
    pub(super) fn disconnected(&mut self, id: ConnId) {
        for tab in self.tabs.iter_mut().filter(|t| t.conn == id) {
            if let TabKind::Data(d) = &mut tab.kind {
                d.loads.again = None;
                if d.query.running && matches!(d.query.doing, Doing::Reload { .. }) {
                    // What was asked for does not come: the fields say more
                    // than the rows.
                    d.loads.asked = d.loads.shown.clone();
                }
            }
            // The rows in view stay.
            if let Some(q) = tab.kind.query_mut()
                && q.running
                && matches!(
                    q.doing,
                    Doing::Reload { .. } | Doing::More | Doing::Export(_)
                )
            {
                q.running = false;
                q.doing = Doing::Run;
            }
        }
        self.fail_waiting(id, "The connection was closed; connect again");
        self.end_transactions_of(id);
        let name = self.conn_name(id);
        self.log(format!("Disconnected from {name}"));
        self.toast(ToastKind::Info, "Disconnected", name);
        self.hold_view(&Node::Conn(id), Change::Replaced);
        let state = self.conns.entry(id).or_default();
        *state = ConnState {
            round: state.round + 1,
            ..ConnState::default()
        };
        let other = |n: &Node| match n {
            Node::Conn(c) | Node::Db(c, _) | Node::Table(c, ..) => *c != id,
        };
        self.expanded.retain(other);
        self.filter_folded.retain(other);
        self.filter_opened.retain(other);
        self.folds.retain(|n, _| other(n));
    }

    fn refuse_dialect(&mut self, id: ConnId, info: &ServerInfo) {
        let name = self.conn_name(id);
        let set_to = self.config.get(id).map_or("", |c| c.driver.label());
        let reason = format!(
            "{name} is set to {set_to}, but a {} server answered. Nothing was run; connect again.",
            info.flavor.label()
        );
        self.refuse_connection(id, reason);
    }

    /// Drops a connection the app must not use.
    fn refuse_connection(&mut self, id: ConnId, reason: String) {
        self.not_connected(id, reason);
        self.disconnect(id);
    }

    pub(super) fn foreign_keys_loaded(
        &mut self,
        conn: ConnId,
        round: u64,
        database: String,
        result: Result<Vec<ForeignKey>, String>,
    ) {
        if let Err(e) = &result {
            self.log(format!("Loading foreign keys of {database} failed: {e}"));
        }
        if let Some(state) = self.conns.get_mut(&conn)
            && state.round == round
        {
            state.fks.loaded(database, result);
        }
    }

    /// What a connect gave, when [`Self::connect_answered`] lets it be used.
    pub(super) fn connect_ended(&mut self, id: ConnId, result: Result<ServerInfo, String>) {
        match result {
            Ok(info) if self.speaks_another_dialect(id, &info) => self.refuse_dialect(id, &info),
            Ok(info) => self.connected(id, info),
            Err(e) => self.connect_failed(id, e),
        }
    }

    fn connected(&mut self, id: ConnId, info: ServerInfo) {
        let name = self.conn_name(id);
        self.log(format!("Connected to {name} ({})", info.label()));
        if let Some(cfg) = self.config.get(id)
            && cfg.driver != info.flavor
        {
            let msg = format!(
                "Note: {name} is configured as {} but the server is {}",
                cfg.driver.label(),
                info.flavor.label()
            );
            self.log(msg);
        }
        self.toast(
            ToastKind::Success,
            "Connected",
            format!("{name} · {}", info.label()),
        );
        let now = self.motion.now;
        let state = self.conns.entry(id).or_default();
        state.set_status(ConnStatus::Connected(info), now);
        state.set_databases(Load::Loading);
        self.send(Request::ListDatabases(id));
        if self.is_leaving() {
            // What waits would still change something on the server, and
            // nobody would see how it ends.
            self.fail_waiting(id, ABOUT_TO_CLOSE);
        }
        let state = self.conns.entry(id).or_default();
        for req in std::mem::take(&mut state.pending) {
            self.send(req);
        }
        self.load_names_for_tabs(id);
    }

    fn connect_failed(&mut self, id: ConnId, e: String) {
        let name = self.conn_name(id);
        self.log(format!("Connecting to {name} failed: {e}"));
        self.toast(
            ToastKind::Error,
            format!("Could not connect to {name}"),
            e.clone(),
        );
        self.animate(900);
        self.hold_view(&Node::Conn(id), Change::Arrives);
        let now = self.motion.now;
        let state = self.conns.entry(id).or_default();
        state.set_status(ConnStatus::Failed(e.clone()), now);
        self.fail_waiting(id, &e);
    }

    pub(super) fn password_needed(&mut self, id: ConnId, error: NoPassword) {
        self.hold_view(&Node::Conn(id), Change::Replaced);
        let reason = error.to_string();
        let now = self.motion.now;
        let state = self.conns.entry(id).or_default();
        state.set_status(ConnStatus::Disconnected, now);
        if error.is_certain() {
            self.set_password_lost(id, true);
        }
        let asked = self.ask_password(
            id,
            format!("{reason}. The password is kept for this session only."),
            error.is_certain(),
        );
        self.log(if asked {
            format!("{reason}; asking for the password")
        } else {
            format!("{}: {reason}", self.conn_name(id))
        });
    }

    pub(super) fn test_ended(&mut self, result: Result<ServerInfo, String>) {
        // Without a test that runs, it is about what the fields were
        // before a URL filled them in.
        let testing = |d: &&mut ConnectionDialog| matches!(d.test, TestState::Running);
        if let Some(dialog) = self.dialog.as_mut().filter(testing) {
            dialog.test = match result {
                Ok(info) => TestState::Ok(info.label()),
                Err(e) => TestState::Failed(e),
            };
            self.show_dialog_result();
        }
    }
}
