//! Exporting a result: the export dialog, saving to a file, and copying rows.
//! The text of a big result takes a while, so it is never made here: the
//! worker makes it, and writes the files.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::ui::format::thousands;

/// Asks where to save an export. `None`: cancelled.
fn ask_file(
    file_name: &str,
    format: export::Format,
) -> impl Future<Output = Option<PathBuf>> + Send + use<> {
    // Opened here: macOS wants that on the main thread.
    let file = rfd::AsyncFileDialog::new()
        .set_file_name(file_name)
        .add_filter(format.label(), &[format.extension()])
        .save_file();
    async { Some(file.await?.path().to_path_buf()) }
}

impl App {
    pub(super) fn open_export_dialog(&mut self, tab: TabId) -> Task<Message> {
        self.open_export(tab);
        Task::none()
    }

    pub(super) fn export_message(&mut self, msg: ExportMessage) -> Task<Message> {
        let Some(dialog) = &mut self.export_dialog else {
            return Task::none();
        };
        let Some(rs) = self
            .tabs
            .iter()
            .find(|t| t.id == dialog.tab)
            .and_then(|t| t.kind.query())
            .filter(|q| q.generation == dialog.generation)
            .and_then(QueryState::selected_result)
        else {
            // The tab is gone or shows other rows now.
            self.export_dialog = None;
            return Task::none();
        };
        match dialog.update(msg, rs) {
            ExportAction::None => Task::none(),
            ExportAction::Cancel => {
                self.export_dialog = None;
                Task::none()
            }
            ExportAction::Copy(label) => {
                let what = TextOf::Block {
                    result: rs.clone(),
                    block: dialog.block().clone(),
                    format: dialog.format,
                    options: dialog.options(),
                    line_break: true,
                };
                self.export_dialog = None;
                self.copy_text_of(what, label, None)
            }
            ExportAction::Whole {
                file_name,
                format,
                options,
            } => {
                let tab = dialog.tab;
                self.export_dialog = None;
                self.start_whole_export(tab, file_name, format, options)
            }
            ExportAction::Save(file_name) => {
                let export = LoadedExport {
                    result: rs.clone(),
                    block: dialog.block().clone(),
                    format: dialog.format,
                    options: dialog.options(),
                    path: PathBuf::new(),
                };
                self.export_dialog = None;
                if self.refuses_export() {
                    return Task::none();
                }
                let ask = ask_file(&file_name, export.format);
                Task::perform(ask, move |path| {
                    let export = path.map(|path| LoadedExport {
                        path,
                        ..export.clone()
                    });
                    Message::ExportLoadedTo(export.map(Box::new))
                })
            }
        }
    }

    /// Whether it is too late to start an export to a file. Says so.
    fn refuses_export(&mut self) -> bool {
        let closing = self.is_leaving();
        if closing {
            let why = "Datadam is about to close.";
            self.toast(ToastKind::Error, "Nothing was exported", why);
        }
        closing
    }

    /// Writes loaded rows to the file that was chosen.
    pub(super) fn export_loaded(&mut self, export: Option<Box<LoadedExport>>) -> Task<Message> {
        let Some(export) = export.filter(|_| !self.refuses_export()) else {
            return Task::none();
        };
        let LoadedExport {
            result,
            block,
            format,
            options,
            path,
        } = *export;
        self.log(format!("Exporting to {}", path.display()));
        let stop = self.exports.started();
        let answer = self.worker.run(Request::ExportLoaded {
            result,
            block,
            format,
            options,
            path,
            stop: stop.clone(),
        });
        Task::perform(answer, move |response| Message::ExportAnswered {
            stop: stop.clone(),
            sessions: None,
            response,
        })
    }

    /// The answer to an export to a file. `stop` is what it got when it
    /// started: set, the user did not want to wait for it.
    pub(super) fn export_answered(
        &mut self,
        stop: &AtomicBool,
        sessions: Option<(ConnId, u64)>,
        response: Response,
    ) -> Task<Message> {
        let stopped = stop.load(Ordering::Relaxed);
        match response {
            Response::ExportedLoaded(result) => self.exported_loaded(result, stopped),
            Response::Exported {
                tab,
                sql,
                copy,
                result,
                lost_session,
                in_transaction,
            } => {
                let current = sessions.is_some_and(|s| self.sessions_of(s.0) == s);
                let session = current.then_some((lost_session, in_transaction));
                self.follow_transaction(tab, &sql, result.is_ok(), session);
                self.exported(tab, copy, result, stopped);
            }
            other => self.handle_response(other),
        }
        self.go_on_leaving()
    }

    /// One that was stopped by the user and failed is only in the log. One that
    /// was done already is heard of.
    pub(super) fn exported_loaded(&mut self, result: Result<PathBuf, String>, stopped: bool) {
        self.exports.ended();
        match result {
            Ok(path) => {
                self.log(format!("Exported to {}", path.display()));
                self.toast(ToastKind::Success, "Exported", path.display().to_string());
            }
            // Quitting can be what it failed of.
            Err(e) if stopped => self.log_export_failure(&e),
            Err(e) => {
                self.export_failed(e);
                self.give_up_leaving();
            }
        }
    }

    fn log_export_failure(&mut self, e: &str) {
        self.log(format!("Export failed: {e}"));
    }

    fn export_failed(&mut self, e: String) {
        self.log_export_failure(&e);
        self.toast(ToastKind::Error, "Export failed", e);
    }

    /// Copies a text once the worker has made it; `target` is the button that
    /// then says so.
    pub(super) fn copy_text_of(
        &mut self,
        what: TextOf,
        label: String,
        target: Option<CopyTarget>,
    ) -> Task<Message> {
        let number = self.next_copy(target);
        self.send(Request::MakeText {
            number,
            what,
            label,
        });
        Task::none()
    }

    pub(super) fn text_made(
        &mut self,
        number: u64,
        label: &str,
        text: Result<(String, usize), String>,
    ) {
        // The user copied something else in the meantime.
        if number != self.copies {
            return;
        }
        match text {
            Ok((text, chars)) => {
                if let Some(target) = self.copy_target.take() {
                    self.copied = Some((target, self.motion.now));
                    self.animate(1500);
                }
                self.copied_to_clipboard(label, chars);
                self.tasks.push(iced::clipboard::write(text));
            }
            Err(e) => {
                self.log(format!("Copy failed: {e}"));
                self.toast(ToastKind::Error, "Copy failed", e);
            }
        }
    }

    /// Exports what the query of a tab gives, also what is not loaded. Without
    /// a file name it goes to the clipboard.
    pub(super) fn start_whole_export(
        &mut self,
        tab: TabId,
        file_name: Option<String>,
        format: export::Format,
        options: export::Options,
    ) -> Task<Message> {
        let query = self.tab(tab).and_then(|t| t.kind.query());
        let Some(ran) = query.and_then(QueryState::unread) else {
            return Task::none();
        };
        let job = ExportJob {
            sql: ran.sql.clone(),
            database: ran.database.clone(),
            format,
            options,
            path: None,
            written: Arc::default(),
        };
        let Some(file_name) = file_name else {
            return self.export_all(tab, Some(Box::new(job)));
        };
        if self.refuses_export() {
            return Task::none();
        }
        let ask = ask_file(&file_name, format);
        Task::perform(ask, move |path| Message::ExportTo {
            tab,
            job: path.map(|path| {
                Box::new(ExportJob {
                    path: Some(path),
                    ..job.clone()
                })
            }),
        })
    }

    pub(super) fn export_all(&mut self, tab: TabId, job: Option<Box<ExportJob>>) -> Task<Message> {
        let Some(job) = job else {
            return Task::none();
        };
        let to_file = job.path.is_some();
        if to_file && self.refuses_export() {
            return Task::none();
        }
        // While the user chose a file the tab can have gone on.
        let query = self.tab(tab).and_then(|t| t.kind.query());
        let same = query
            .and_then(QueryState::unread)
            .is_some_and(|ran| ran.sql.text() == job.sql.text() && ran.database == job.database);
        let Some((conn, not_on_new)) = self.can_ask_again(tab).filter(|_| same) else {
            let why = "The tab is busy, not connected or shows another result now.";
            self.toast(ToastKind::Error, "Nothing was exported", why);
            return Task::none();
        };
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.start_beside(Doing::Export(job.written.clone()));
        }
        // A file is no copy: what is being copied goes on.
        let copy = (!to_file).then(|| self.next_copy(None));
        let request = Request::ExportAll {
            conn,
            tab,
            job: *job,
            copy,
            not_on_new,
        };
        if !to_file {
            self.send(request);
            return Task::none();
        }
        let stop = self.exports.started();
        let sessions = Some(self.sessions_of(conn));
        let answer = self.worker.run(request);
        Task::perform(answer, move |response| Message::ExportAnswered {
            stop: stop.clone(),
            sessions,
            response,
        })
    }

    /// The answer to [`Self::export_all`]; `copy` is `None` for a file.
    pub(super) fn exported(
        &mut self,
        tab: TabId,
        copy: Option<u64>,
        result: Result<Exported, String>,
        stopped: bool,
    ) {
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.running = false;
            q.doing = Doing::Run;
        }
        let to_file = copy.is_none();
        if to_file {
            self.exports.ended();
        }
        match result {
            Ok(Exported {
                rows,
                path: None,
                text,
                chars,
            }) => {
                // The user copied something else in the meantime.
                if copy != Some(self.copies) {
                    return;
                }
                self.copied_to_clipboard(&format!("{} row(s)", thousands(rows)), chars);
                self.tasks.push(iced::clipboard::write(text));
            }
            Ok(Exported {
                rows,
                path: Some(path),
                ..
            }) => {
                let rows = thousands(rows);
                self.log(format!("Exported {rows} row(s) to {}", path.display()));
                let body = format!("{rows} row(s) · {}", path.display());
                self.toast(ToastKind::Success, "Exported", body);
            }
            Err(e) if stopped => self.log_export_failure(&e),
            Err(e) => {
                self.export_failed(e);
                if to_file {
                    self.give_up_leaving();
                }
            }
        }
    }

    pub(super) fn open_export(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else { return };
        let Some(rs) = t.kind.query().and_then(QueryState::selected_result) else {
            return;
        };
        // The first rows of a run are not its result yet.
        if !rs.has_rows() || t.kind.query().is_some_and(|q| q.running) {
            return;
        }
        let dialect = self.dialect(t.conn);
        let (table, stem) = match &t.kind {
            TabKind::Data(d) => (dialect.table_ref(&d.database, &d.table), d.table.clone()),
            _ => (dialect.quote_ident("result"), "result".to_string()),
        };
        let generation = t.kind.query().map_or(0, |q| q.generation);
        let mut dialog =
            ExportDialog::new(tab, dialect, rs, self.selection_block(tab), table, stem);
        dialog.generation = generation;
        dialog.set_whole(t.kind.query().is_some_and(|q| q.unread().is_some()), rs);
        self.export_dialog = Some(dialog);
        self.export_opened = Some(self.motion.now);
        self.animate(300);
    }

    /// The result the export dialog works on, while it is still shown.
    pub fn export_source(&self) -> Option<(&ExportDialog, &Arc<ResultSet>)> {
        let dialog = self.export_dialog.as_ref()?;
        let q = self.tab(dialog.tab)?.kind.query()?;
        if q.generation != dialog.generation {
            return None;
        }
        Some((dialog, q.selected_result()?))
    }
}
