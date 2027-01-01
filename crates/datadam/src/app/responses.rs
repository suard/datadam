//! Worker responses: what the app does when a request comes back.

use super::navigator::Change;
use super::*;

impl App {
    pub(super) fn on_response(&mut self, resp: Response) -> Task<Message> {
        if let Response::UpdateRelaunched(result) = resp {
            return self.update_relaunched(result);
        }
        self.handle_response(resp);
        self.go_on_leaving()
    }

    pub(super) fn handle_response(&mut self, resp: Response) {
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
                self.hold_view(&Node::Conn(id), Change::Arrives);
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
            // For the app it was closed already: see `disconnect`.
            Response::Disconnected(_) => {}
            Response::TestResult(result) => {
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
            Response::Databases(id, _) | Response::Tables(id, ..)
                if self.config.get(id).is_none() => {}
            Response::Databases(id, result) => {
                if let Err(e) = &result {
                    self.log(format!("Loading databases failed: {e}"));
                    self.toast(ToastKind::Error, "Loading databases failed", e.clone());
                }
                match result {
                    Ok(names) => {
                        self.list_arrives(Node::Conn(id), |app| {
                            let state = app.conns.entry(id).or_default();
                            state.set_databases(Load::Ready(names));
                            app.keep_open(&Node::Conn(id));
                        });
                        self.load_open_databases(id);
                    }
                    Err(e) => {
                        self.hold_view(&Node::Conn(id), Change::Arrives);
                        let now = self.motion.now;
                        let state = self.conns.entry(id).or_default();
                        state.set_databases(Load::Failed(e));
                        state.databases_failed = Some(now);
                        self.animate(600);
                    }
                }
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
                match result {
                    Ok(tables) => self.list_arrives(Node::Db(id, db.clone()), |app| {
                        app.filter_list(id, &db, &tables);
                        let state = app.conns.entry(id).or_default();
                        state.tables.insert(db.clone(), Load::Ready(tables));
                        app.keep_open(&Node::Db(id, db));
                    }),
                    Err(e) => {
                        self.hold_view(&Node::Db(id, db.clone()), Change::Arrives);
                        let now = self.motion.now;
                        let state = self.conns.entry(id).or_default();
                        state.tables_failed.insert(db.clone(), now);
                        state.tables.insert(db, Load::Failed(e));
                        self.animate(600);
                    }
                }
            }
            Response::TableProps(tab, result) => {
                if let Some(s) = self.structure_mut(tab) {
                    s.props = result.map(|p| *p).into();
                }
            }
            Response::RowCount(tab, result) => {
                if let Some(s) = self.structure_mut(tab) {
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
                if let Some(t) = self.tab_mut(tab) {
                    match &mut t.kind {
                        TabKind::Data(d) => {
                            d.structure = result.into();
                            return;
                        }
                        TabKind::Structure(s) => {
                            t.unseen = !active;
                            s.loaded = Some(now);
                            match &result {
                                Ok(v) => {
                                    s.ddl.start_over(v.ddl.clone().into(), Then::Start);
                                    s.columns = ColumnList::new(&v.columns);
                                }
                                Err(e) => failed = Some(e.clone()),
                            }
                            s.structure = result.into();
                        }
                        _ => {}
                    }
                }
                self.keep_filling(FillTarget::Ddl(tab));
                if let (Some(label), Some(e)) = (label, failed) {
                    self.toast(ToastKind::Error, format!("Loading {label} failed"), e);
                }
                self.animate(600);
            }
            Response::RowFetched { number, result } => {
                let now = self.motion.now;
                // By now the dialog can be closed, or another one can be open.
                match &mut self.row_editor {
                    Some(editor)
                        if editor.number == number && matches!(editor.status, Status::Loading) =>
                    {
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
                self.edit_done(&label, tab, number, &edit, result, true);
            }
            Response::Analysed { tab, number, found } => self.analysed(tab, number, found),
            // Those of a file come through `export_answered`.
            Response::ExportedLoaded(result) => self.exported_loaded(result, false),
            Response::Exported { .. } => self.whole_export_answered(resp),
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
                let maybe_done = lost_session && self.may_be_done(tab, &sql);
                let result = result.map_err(|failure| match maybe_done && failure.no_answer {
                    true => Box::new(Failure::unknown(sql.clone(), &failure.said.to_string())),
                    false => failure,
                });
                self.follow_transaction(tab, &sql, result.is_ok(), lost_session, in_transaction);
                self.query_done(tab, &sql, result, session_database);
            }
        }
    }
}
