//! Worker responses: what the app does when a request comes back.

use super::shell::log_line;
use super::*;
use crate::ui::format::thousands;
use datadam_core::domain::RowEdit;

impl App {
    /// Whether the app would read SQL in another dialect than the server that
    /// answered: its type was changed while it was connecting.
    fn speaks_another_dialect(&self, id: ConnId, info: &ServerInfo) -> bool {
        self.config
            .get(id)
            .is_some_and(|cfg| cfg.driver.dialect() != info.flavor.dialect())
    }

    /// The table and the connection of a change of a row. Its tab can be closed
    /// by the time of the answer, or another one in front.
    pub(super) fn edit_label(&self, conn: ConnId, edit: &RowEdit) -> String {
        let (database, table) = edit.table();
        self.label(&format!("{database}.{table}"), conn)
    }

    /// Tells about a change of a row with the name that its connection had when
    /// it was sent: that can be another server by now.
    pub(super) fn edit_answered(&mut self, label: String, response: Response) -> Task<Message> {
        match response {
            Response::EditDone {
                tab,
                number,
                edit,
                result,
                ..
            } => {
                self.edit_done(&label, tab, number, &edit, result);
                Task::none()
            }
            other => self.on_response(other),
        }
    }

    /// By now what asked for the change can be closed, or another one can be open.
    fn edit_done(
        &mut self,
        label: &str,
        tab: TabId,
        number: u64,
        edit: &RowEdit,
        result: Result<u64, EditError>,
    ) {
        let now = self.motion.now;
        let was_delete = matches!(edit, RowEdit::Delete { .. });
        if was_delete && self.deleting && self.delete_number == number {
            self.confirm_delete = None;
            self.deleting = false;
        }
        let editor = self.row_editor.as_mut();
        let editor = editor.filter(|e| e.save_number == number);
        match result {
            Ok(_) => {
                let summary = edit.describe();
                if editor.is_some() {
                    self.close_row_editor();
                }
                self.log(format!("[{label}] {summary}"));
                self.toast(ToastKind::Success, "Saved", format!("{label}: {summary}"));
                self.refresh_changed(tab);
            }
            Err(error) => {
                let unknown = matches!(error, EditError::Unknown(_));
                let (what, e) = match (error, was_delete) {
                    (EditError::Failed(e), true) => ("Delete failed", e),
                    (EditError::Failed(e), false) => ("Saving failed", e),
                    (EditError::Unknown(e), true) => (
                        "Maybe not deleted",
                        format!(
                            "It is not known whether the row was deleted. Look at the table \
                             before you delete it again. ({e})"
                        ),
                    ),
                    (EditError::Unknown(e), false) => (
                        "Maybe not saved",
                        format!(
                            "It is not known whether the row was saved. Look at the table \
                             before you save it again. ({e})"
                        ),
                    ),
                };
                let line = format!("[{label}] {what}: {e}");
                match editor {
                    Some(editor) => editor.save_failed(e, now),
                    None => self.toast(ToastKind::Error, what, format!("{label}: {e}")),
                }
                self.log(line);
                if unknown {
                    self.refresh_changed(tab);
                }
            }
        }
        self.animate(900);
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
        let waits = |c: &ConnState| c.attempt == attempt && !c.closing;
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

    fn refuse_dialect(&mut self, id: ConnId, info: &ServerInfo) {
        let name = self.conn_name(id);
        let set_to = self.config.get(id).map_or("", |c| c.driver.label());
        let reason = format!(
            "{name} is set to {set_to}, but a {} server answered. Nothing was run; connect again.",
            info.flavor.label()
        );
        self.refuse_connection(id, reason);
    }

    /// Drops a connection the app must not use. It stays "connecting" until it
    /// is closed, so nothing is sent to it and no new connection crosses the
    /// closing of this one.
    fn refuse_connection(&mut self, id: ConnId, reason: String) {
        let now = self.motion.now;
        let state = self.conns.entry(id).or_default();
        // It can be something else already.
        state.set_status(ConnStatus::Connecting, now);
        self.not_connected(id, reason);
        self.disconnect(id);
    }

    pub(super) fn on_response(&mut self, resp: Response) -> Task<Message> {
        if let Response::UpdateRelaunched(result) = resp {
            return self.update_relaunched(result);
        }
        self.handle_response(resp);
        self.go_on_leaving()
    }

    pub(super) fn handle_response(&mut self, resp: Response) {
        self.handle_answer(resp, true);
    }

    /// Whether the sessions there were when something was sent are still those.
    pub(super) fn is_current(&self, run: SentRun) -> bool {
        self.sessions_of(run.sessions.0) == run.sessions && !self.is_overtaken(run)
    }

    /// What an answer says of its session, as far as that still holds: whether it was
    /// lost, and whether a transaction is open on it. That the session which the tab
    /// has now was lost always counts, whatever the tab began since.
    pub(super) fn session_news(
        &self,
        run: SentRun,
        lost: bool,
        in_transaction: Option<bool>,
    ) -> Option<(bool, Option<bool>)> {
        let same_session = self.sessions_of(run.sessions.0) == run.sessions;
        let counts = same_session && (lost || !self.is_overtaken(run));
        counts.then_some((lost, in_transaction))
    }

    /// The answer to a run, to an export of all rows to the clipboard, or to a Commit
    /// or Rollback.
    pub(super) fn run_answered(&mut self, run: SentRun, resp: Response) -> Task<Message> {
        if let Response::TransactionEnded {
            tab,
            commit,
            result,
            in_transaction,
            lost_session,
        } = resp
        {
            // Nothing else runs on the session until this answer, so it is current for
            // as long as the session is.
            if self.sessions_of(run.sessions.0) == run.sessions {
                self.transaction_ended(tab, commit, result, in_transaction, lost_session);
            } else {
                self.earlier_transaction_ended(tab, commit, result);
            }
        } else if self.is_overtaken(run) {
            self.overtaken(run, resp);
        } else {
            self.handle_answer(resp, self.is_current(run));
        }
        self.go_on_leaving()
    }

    /// An answer to a run that the app gave up, in a tab that began something else
    /// since. Its rows and errors are not those of the tab any more. But it did run,
    /// so the log says how it ended.
    fn overtaken(&mut self, run: SentRun, resp: Response) {
        let tab = run.tab;
        match resp {
            Response::QueryDone {
                sql,
                result,
                lost_session,
                in_transaction,
                ..
            } => {
                let session = self.session_news(run, lost_session, in_transaction);
                self.follow_transaction(tab, &sql, result.is_ok(), session);
                if let Some(label) = self.tab(tab).map(|t| self.tab_label(t)) {
                    self.log(match &result {
                        Ok(results) => {
                            let n = results.sets.len();
                            format!(
                                "[{label}] An earlier run ended after all: \
                                 {n} statement(s) executed"
                            )
                        }
                        Err(failure) => {
                            format!("[{label}] An earlier run failed: {}", failure.summary())
                        }
                    });
                }
                self.worker.free(result);
            }
            Response::Exported {
                sql,
                copy,
                result,
                lost_session,
                in_transaction,
                ..
            } => {
                let session = self.session_news(run, lost_session, in_transaction);
                self.follow_transaction(tab, &sql, result.is_ok(), session);
                self.exported(copy, result, false);
            }
            other => self.handle_response(other),
        }
    }

    /// `current`: what the answer says of a session still holds.
    fn handle_answer(&mut self, resp: Response, current: bool) {
        match resp {
            Response::UpdateChecked(result) => self.update_checked(result),
            Response::UpdatePrepared(result) => self.update_prepared(result),
            Response::UpdateInstalled(result) => self.update_installed(result),
            Response::UpdateCleanedUp => self.update_cleaned_up(),
            Response::Saved { what, result } => self.saved(what, result),
            // Can quit the app: see `on_response`.
            Response::UpdateRelaunched(_) => {}
            Response::ForeignKeys {
                conn,
                round,
                database,
                result,
            } => {
                if let Err(e) = &result {
                    self.log(format!("Loading foreign keys of {database} failed: {e}"));
                }
                if let Some(state) = self.conns.get_mut(&conn)
                    && state.round == round
                {
                    state.fks.loaded(database, result);
                }
            }
            Response::SchemaLoaded {
                conn,
                round,
                database,
                result,
            } => self.names_loaded(conn, round, &database, result),
            Response::RowLookup {
                conn,
                tab,
                round,
                lookup,
                answer,
            } => self.row_lookup_answered(conn, tab, round, lookup, answer),
            Response::Referenced(id, result) => {
                if let Some(peek) = &mut self.fk_peek {
                    peek.loaded(id, result);
                    self.animate(300);
                }
            }
            Response::Connected(id, Ok(info)) if self.speaks_another_dialect(id, &info) => {
                self.refuse_dialect(id, &info);
            }
            Response::Connected(id, Ok(info)) => {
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
            Response::NeedPassword(id, error) => {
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
            // These need more than the answer: see `password_answered`.
            Response::PasswordSaved(..) | Response::PasswordRemoved(..) => {}
            Response::Connected(id, Err(e)) => {
                let name = self.conn_name(id);
                self.log(format!("Connecting to {name} failed: {e}"));
                self.toast(
                    ToastKind::Error,
                    format!("Could not connect to {name}"),
                    e.clone(),
                );
                self.animate(900);
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.set_status(ConnStatus::Failed(e.clone()), now);
                self.fail_waiting(id, &e);
            }
            Response::TransactionEnded {
                tab,
                commit,
                result,
                in_transaction,
                lost_session,
            } => {
                self.transaction_ended(tab, commit, result, in_transaction, lost_session);
            }
            Response::SessionClosed(_) => {}
            // Deleted, and with it all that was known of it.
            Response::Disconnected(id) if self.config.get(id).is_none() => {
                self.conns.remove(&id);
            }
            Response::Disconnected(id) => {
                // What was asked while it closed is still queued: of a refused
                // connection, or until the user gives a password.
                let why = "The connection was closed; connect again";
                let waits = |c: &ConnState| {
                    matches!(c.status, ConnStatus::Connecting) || !c.pending.is_empty()
                };
                self.end_question(id);
                if self.conns.get(&id).is_some_and(waits) {
                    self.fail_waiting(id, why);
                }
                self.fail_runs(id, why);
                self.forget_loads(Some(id), why);
                self.fail_row_lookups(id, "Disconnected");
                self.end_transactions_of(id);
                let name = self.conn_name(id);
                self.log(format!("Disconnected from {name}"));
                self.toast(ToastKind::Info, "Disconnected", name);
                let state = self.conns.entry(id).or_default();
                *state = ConnState {
                    round: state.round + 1,
                    ..ConnState::default()
                };
                self.expanded.retain(|n| match n {
                    Node::Conn(c) | Node::Db(c, _) | Node::Table(c, ..) => *c != id,
                });
            }
            Response::TestResult(result) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.tested_at = Some(self.motion.now);
                    self.animate_until = self
                        .animate_until
                        .max(self.motion.now + Duration::from_millis(600));
                    dialog.test = match result {
                        Ok(info) => TestState::Ok(info.label()),
                        Err(e) => TestState::Failed(e),
                    };
                }
            }
            Response::Databases(id, _) | Response::Tables(id, ..)
                if self.config.get(id).is_none() => {}
            Response::Databases(id, result) => {
                if let Err(e) = &result {
                    self.log(format!("Loading databases failed: {e}"));
                    self.toast(ToastKind::Error, "Loading databases failed", e.clone());
                }
                self.animate(800);
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.databases_loaded = Some(now);
                state.set_databases(match result {
                    Ok(v) => Load::Ready(v),
                    Err(e) => Load::Failed(e),
                });
                self.refresh_completion(id);
            }
            Response::Tables(id, db, result) => {
                if let Err(e) = &result {
                    self.log(format!("Loading tables of {db} failed: {e}"));
                    self.toast(
                        ToastKind::Error,
                        format!("Loading tables of {db} failed"),
                        e.clone(),
                    );
                }
                self.animate(800);
                let now = self.motion.now;
                let state = self.conns.entry(id).or_default();
                state.tables_loaded.insert(db.clone(), now);
                state.tables.insert(
                    db,
                    match result {
                        Ok(v) => Load::Ready(v),
                        Err(e) => Load::Failed(e),
                    },
                );
            }
            Response::TableProps(tab, result) => {
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Structure(s) = &mut t.kind
                {
                    s.props = match result {
                        Ok(p) => Load::Ready(*p),
                        Err(e) => Load::Failed(e),
                    };
                }
            }
            Response::RowCount(tab, result) => {
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Structure(s) = &mut t.kind
                {
                    s.count = match result {
                        Ok(rows) => CountState::Done {
                            rows,
                            at: jiff::ZonedDateTime::now().strftime("%H:%M").to_string(),
                        },
                        Err(e) => CountState::Failed(e),
                    };
                }
                self.animate(600);
            }
            Response::Structure(tab, result) => {
                let now = self.motion.now;
                let active = self.active_tab == Some(tab);
                let label = self.tab(tab).map(|t| self.tab_label(t));
                let mut failed = None;
                let mut old = None;
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Data(d) = &mut t.kind
                {
                    d.structure = match result {
                        Ok(v) => Load::Ready(v),
                        Err(e) => Load::Failed(e),
                    };
                    return;
                }
                if let Some(t) = self.tab_mut(tab)
                    && let TabKind::Structure(s) = &mut t.kind
                {
                    t.unseen = !active;
                    s.loaded = Some(now);
                    s.structure = match result {
                        Ok(v) => {
                            let (ddl, fill) = filled(&v.ddl);
                            old = Some(std::mem::replace(&mut s.ddl, ddl));
                            s.ddl_fill = fill;
                            s.ddl_colours = Colours::of_new(&v.ddl);
                            s.columns = ColumnList::new(&v.columns);
                            Load::Ready(v)
                        }
                        Err(e) => {
                            failed = Some(e.clone());
                            Load::Failed(e)
                        }
                    };
                }
                if let Some(old) = old {
                    self.worker.free(old);
                }
                if let (Some(label), Some(e)) = (label, failed) {
                    self.toast(ToastKind::Error, format!("Loading {label} failed"), e);
                }
                self.animate(600);
            }
            Response::RowFetched { number, result } => {
                let now = self.motion.now;
                // By now the dialog can be closed, or another one can be open.
                match &mut self.row_editor {
                    Some(editor) if editor.number == number => {
                        editor.loaded(result, now);
                        self.animate(900);
                    }
                    _ => self.worker.free(result),
                }
            }
            Response::EditDone {
                conn,
                tab,
                number,
                edit,
                result,
            } => {
                let label = self.edit_label(conn, &edit);
                self.edit_done(&label, tab, number, &edit, result);
            }
            Response::Analysed { tab, number, found } => self.analysed(tab, number, found),
            // Those of a file come through `export_answered`.
            Response::ExportedLoaded(result) => self.exported_loaded(result, false),
            Response::Exported {
                tab,
                sql,
                copy,
                result,
                lost_session,
                in_transaction,
            } => {
                let session = current.then_some((lost_session, in_transaction));
                self.follow_transaction(tab, &sql, result.is_ok(), session);
                self.export_ended(tab, &result);
                self.exported(copy, result, false);
            }
            Response::Sorted {
                tab,
                generation,
                sort,
                rows,
            } => self.sorted(tab, generation, sort, rows),
            Response::OnOneLine {
                tab,
                clause,
                number,
                line,
            } => self.on_one_line(tab, clause, number, line),
            Response::TextMade {
                number,
                label,
                text,
            } => self.text_made(number, &label, text),
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session,
                in_transaction,
                session_database,
            } => {
                let session = current.then_some((lost_session, in_transaction));
                self.follow_transaction(tab, &sql, result.is_ok(), session);
                let session_database = session_database.filter(|_| current);
                let now = self.motion.now;
                let active = self.active_tab == Some(tab);
                let Some(label) = self.tab(tab).map(|t| self.tab_label(t)) else {
                    return;
                };
                let server = self.tab(tab).map(|t| self.server(t.conn));
                let Some(t) = self.tab_mut(tab) else {
                    return;
                };
                t.unseen = !active;
                if let TabKind::Data(d) = &mut t.kind {
                    d.loads.shown = d.loads.asked.clone();
                    d.loads.changed_since = false;
                }
                let ran = t.kind.query_mut().and_then(|q| q.ran.as_mut());
                if let (Some(ran), Some(server)) = (ran, server) {
                    ran.confirm(server);
                }
                if let (TabKind::Sql(s), Some(now)) = (&mut t.kind, session_database) {
                    s.session_database = now;
                    self.load_names(tab);
                }
                let Some(t) = self.tab_mut(tab) else {
                    return;
                };
                if matches!(t.kind.query(), Some(q) if matches!(q.doing, Doing::More)) {
                    t.unseen = false;
                    self.more_rows(tab, result);
                    return;
                }
                // A data tab in view shows its new rows itself (e.g. after a
                // sort click), so a success toast would only be noise.
                let quiet = active && matches!(t.kind, TabKind::Data(_));
                let is_table = matches!(t.kind, TabKind::Data(_));
                let Some(query) = t.kind.query_mut() else {
                    return;
                };
                query.running = false;
                query.first = None;
                // The user may be looking at the first rows already: they stay
                // where they are, with the others below them.
                let doing = std::mem::take(&mut query.doing);
                let seen = matches!(doing, Doing::Rest) && result.is_ok();
                // The table was in view already: that is not worth an animation,
                // and the user goes on at the same columns. With the same rows
                // also at the same height.
                let reloaded = match doing {
                    Doing::Reload { same } if result.is_ok() => Some(same),
                    _ => None,
                };
                let selection = query.selection.filter(|_| seen);
                if let Some(same) = reloaded {
                    if !same {
                        query.scroll.y = 0.0;
                    }
                } else if !seen {
                    // The rows of a table just appear: opening one is no news.
                    let opened = matches!(doing, Doing::Load) && result.is_ok();
                    query.finished = (!opened).then_some(now);
                    query.scroll = GridScroll::default();
                }
                let elapsed = query.started.map(|s| s.elapsed()).unwrap_or_default();
                let ms = elapsed.as_millis();
                let (line, toast) = match result {
                    Ok(results) => {
                        query.selected = results.shown;
                        let summary = if results.has_rows {
                            let first = if results.truncated { "first " } else { "" };
                            format!("{first}{} row(s)", thousands(results.rows as u64))
                        } else {
                            format!("{} row(s) affected", results.affected)
                        };
                        let n = results.sets.len();
                        query.set_results(results);
                        query.selection = selection;
                        query.error = None;
                        let line = if is_table {
                            // Nobody typed this query, so say what it was.
                            let after = format!(" · {summary} in {ms} ms");
                            log_line(&format!("[{label}] "), sql.text(), &after)
                        } else {
                            format!("[{label}] {n} statement(s) executed in {ms} ms")
                        };
                        (
                            line,
                            (
                                ToastKind::Success,
                                format!("Done: {label}"),
                                format!("{n} statement(s) · {summary} · {ms} ms"),
                            ),
                        )
                    }
                    Err(failure) => {
                        let line = format!("[{label}] {}", failure.full_text());
                        let summary = failure.summary();
                        query.error = Some(*failure);
                        query.set_results(Results::default());
                        (
                            log_line("", &line, ""),
                            (ToastKind::Error, format!("Failed: {label}"), summary),
                        )
                    }
                };
                match reloaded {
                    Some(true) => {}
                    Some(false) => self.tasks.push(scroll_grid_to_top(tab)),
                    None if seen => {}
                    None => self.tasks.push(reset_grid_scroll(tab)),
                }
                // A menu of a cell is about the row that was there.
                let of_cell =
                    |m: &OpenMenu| matches!(m.menu, Menu::Cell { tab: t, .. } if t == tab);
                if !seen && self.menu.as_ref().is_some_and(of_cell) {
                    self.menu = None;
                }
                self.log_cut(line);
                if quiet && toast.0 == ToastKind::Success {
                    // The rows are the news, not the line about them.
                    self.log_at = None;
                } else {
                    self.toast(toast.0, toast.1, toast.2);
                }
                self.animate(1200);
                self.load_fks_for_tab(tab);
                self.load_again(tab);
            }
        }
    }
}
