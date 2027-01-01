//! Exporting a result: the export dialog, saving to a file, and copying rows.
//! The text of a big result takes a while, so it is never made here: the
//! worker makes it, and writes the files.

use std::path::{Path, PathBuf};
use std::sync::Weak;

use datadam_core::error::DbError;
use datadam_core::usecase::export_all::Speed;
use datadam_core::usecase::stop::{STOPPED, Stop};

use super::shell::log_line;
use super::*;
use crate::ui::export_dialog::{COMPRESSED, ExportAction};
use crate::ui::format::{count, human_size, thousands};
use crate::worker::TextOf;

/// Asks where to save an export. `None`: cancelled.
fn ask_file(
    file_name: &str,
    format: export::Format,
) -> impl Future<Output = Option<PathBuf>> + Send + use<> {
    let dialog = rfd::AsyncFileDialog::new().set_file_name(file_name);
    // Only the last extension: not every system knows one of two parts.
    let dialog = if file_name.ends_with(COMPRESSED) {
        dialog.add_filter(format!("{}, compressed", format.label()), &["gz"])
    } else {
        dialog.add_filter(format.label(), &[format.extension()])
    };
    // Opened here: macOS wants that on the main thread.
    let file = dialog.save_file();
    async { Some(file.await?.path().to_path_buf()) }
}

/// Too short to say anything about the speed.
const SHORT: f64 = 0.1;

/// The time and the speed of an export, and whether it waited for the server or for
/// Datadam itself.
fn how_fast(rows: u64, speed: &Speed) -> String {
    let total = speed.total.as_secs_f64();
    let text = human_size(speed.text_bytes);
    let mut said = vec![format!("{total:.1} s")];
    if total < SHORT {
        said.push(text);
    } else {
        let a_second = |n: u64| (n as f64 / total) as u64;
        said.push(format!("{} rows/s", thousands(a_second(rows))));
        said.push(format!(
            "{text} at {}/s",
            human_size(a_second(speed.text_bytes))
        ));
    }
    if speed.file_bytes != speed.text_bytes {
        said.push(format!("compressed to {}", human_size(speed.file_bytes)));
    }
    if total >= SHORT {
        said.push(format!(
            "first rows after {:.1} s",
            speed.first_rows.as_secs_f64()
        ));
        let writing = (100.0 * speed.writing.as_secs_f64() / total).round();
        said.push(format!(
            "{}% waiting for rows, {writing}% writing",
            100.0 - writing
        ));
    }
    said.join(" · ")
}

/// The cells whose text is being made for a copy. It does not keep the rows: the
/// last one to let go of many has to do that on the worker.
pub(super) struct MakingBlock {
    result: Weak<ResultSet>,
    text: (Block, export::Format, export::Options, bool),
}

impl MakingBlock {
    /// `None` for one cell or row: that is quick.
    fn of(what: &TextOf) -> Option<Self> {
        let TextOf::Block {
            result,
            block,
            format,
            options,
            line_break,
        } = what
        else {
            return None;
        };
        Some(Self {
            result: Arc::downgrade(result),
            text: (block.clone(), *format, options.clone(), *line_break),
        })
    }

    fn is(&self, other: &Self) -> bool {
        self.result.ptr_eq(&other.result) && self.text == other.text
    }
}

/// An export that can still be stopped, and where its rows come from.
pub(super) struct Stoppable {
    of: Option<(TabId, ConnId)>,
    /// The user chose where it goes, so it is told when it stops.
    runs: bool,
    /// Gone when the export is done, or the user chose no file.
    stop: Weak<Stop>,
}

/// An export or a copy of all rows of a query, for which that runs again.
pub(super) struct WholeExport {
    stop: Arc<Stop>,
    copies: bool,
    /// Says that its rows do not belong to what the fields of the tab said
    /// when it began.
    from_before: Option<String>,
}

impl App {
    /// The way to stop an export of a tab that begins now.
    fn new_stop(&mut self, tab: TabId) -> Arc<Stop> {
        let stop = Arc::default();
        let conn = self.tab(tab).map(|t| t.conn);
        let of = conn.map(|conn| (tab, conn));
        self.stoppable.push(Stoppable {
            of,
            runs: false,
            stop: Arc::downgrade(&stop),
        });
        stop
    }

    /// An export that was asked for with this begins.
    fn runs(&mut self, stop: &Arc<Stop>) {
        let stop = Arc::downgrade(stop);
        let there = |s: &Stoppable| s.stop.strong_count() > 0;
        self.stoppable.retain(there);
        let known = self.stoppable.iter_mut().find(|s| s.stop.ptr_eq(&stop));
        match known {
            Some(known) => known.runs = true,
            None => self.stoppable.push(Stoppable {
                of: None,
                runs: true,
                stop,
            }),
        }
    }

    /// Stops the exports to a file of these tabs, and the copies for which a
    /// query runs again. One that is finishing already goes on, and is told
    /// as it is.
    pub(super) fn stop_exports(&mut self, which: impl Fn(TabId, ConnId) -> bool) {
        let mut stopped = Vec::new();
        for (tab, export) in &self.whole_exports {
            let conn = self.tab(*tab).map(|t| t.conn);
            if conn.is_some_and(|conn| which(*tab, conn)) && export.stop.stop() {
                stopped.push((*tab, export.copies));
            }
        }
        // The others need no server.
        for s in &self.stoppable {
            if let Some((tab, conn)) = s.of
                && which(tab, conn)
                && s.stop.upgrade().is_some_and(|stop| stop.stop())
                && s.runs
            {
                stopped.push((tab, false));
            }
        }
        for (tab, copies) in stopped {
            let title = if copies {
                "Copy stopped"
            } else {
                "Export stopped"
            };
            let label = self.tab(tab).map_or(String::new(), |t| self.tab_label(t));
            self.log(format!("[{label}] {title}: {STOPPED}"));
            self.toast(ToastKind::Info, title, format!("{label}: {STOPPED}"));
        }
    }

    /// Datadam ends, and does not wait for any of them.
    pub(super) fn stop_all_exports(&mut self) {
        for stop in self.stoppable.drain(..).filter_map(|s| s.stop.upgrade()) {
            stop.stop();
        }
    }

    pub(super) fn open_export_dialog(&mut self, tab: TabId) -> Task<Message> {
        self.open_export(tab);
        Task::none()
    }

    pub(super) fn export_message(&mut self, msg: ExportMessage) -> Task<Message> {
        let copies_all = self
            .export_dialog
            .as_ref()
            .filter(|d| matches!(msg, ExportMessage::Copy) && d.runs_again())
            .map(|d| d.tab);
        // Until there is an answer the dialog stays: saving is lighter.
        if copies_all.is_some_and(|tab| self.ask_before_large_copy(tab, true)) {
            return Task::none();
        }
        self.export_chosen(msg)
    }

    /// [`Self::export_message`], without a question.
    pub(super) fn export_chosen(&mut self, msg: ExportMessage) -> Task<Message> {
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
            ExportAction::Copy(mut label) => {
                if let Some(why) = dialog.part().or(dialog.from_before.as_deref()) {
                    label = format!("{label}. {why}");
                }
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
                self.start_whole_export(tab, file_name, format, options, true)
            }
            ExportAction::Save(file_name) => {
                let mut export = LoadedExport {
                    result: rs.clone(),
                    block: dialog.block().clone(),
                    format: dialog.format,
                    options: dialog.options(),
                    path: PathBuf::new(),
                    stop: Arc::default(),
                };
                let tab = dialog.tab;
                self.export_dialog = None;
                if self.refuses_export() {
                    return Task::none();
                }
                export.stop = self.new_stop(tab);
                let ask = ask_file(&file_name, export.format);
                Task::perform(ask, move |path| {
                    let export = path.map(|path| LoadedExport { path, ..export });
                    Message::ExportLoadedTo(export.map(Box::new))
                })
            }
        }
    }

    /// Whether it is too late to start an export to a file. Says so.
    fn refuses_export(&mut self) -> bool {
        let closing = self.is_leaving();
        if closing {
            self.toast(ToastKind::Error, "Nothing was exported", ABOUT_TO_CLOSE);
        }
        closing
    }

    /// Writes loaded rows to the file that was chosen.
    pub(super) fn export_loaded(&mut self, export: Option<Box<LoadedExport>>) -> Task<Message> {
        let Some(export) = export.filter(|_| !self.refuses_export()) else {
            return Task::none();
        };
        if export.stop.is_stopped() {
            self.toast(ToastKind::Error, "Nothing was exported", STOPPED);
            return Task::none();
        }
        self.log(format!("Exporting to {}", export.path.display()));
        self.exports.started();
        let stop = export.stop.clone();
        self.runs(&stop);
        let answer = self.worker.run(Request::ExportLoaded(*export));
        Task::perform(answer, move |response| Message::ExportAnswered {
            stop,
            response,
        })
    }

    /// The answer to an export of loaded rows. `stop` is what stops it.
    pub(super) fn export_answered(&mut self, stop: &Stop, response: Response) -> Task<Message> {
        match response {
            Response::ExportedLoaded(result) => self.exported_loaded(result, stop.is_stopped()),
            other => self.handle_response(other),
        }
        self.go_on_leaving()
    }

    /// One that was stopped was already on its way to the disk, or left nothing.
    pub(super) fn exported_loaded(&mut self, result: Result<PathBuf, String>, stopped: bool) {
        self.exports.ended();
        match result {
            Ok(path) => {
                self.log(format!("Exported to {}", path.display()));
                self.toast(ToastKind::Success, "Exported", path.display().to_string());
            }
            // The user knows that, or does not wait for it.
            Err(e) if stopped => self.log_export_failure(&e),
            Err(e) => {
                self.export_failed(e);
                self.give_up_leaving();
            }
        }
    }

    /// Logs an export of all rows, and how fast it was. Only a long path is cut.
    pub(super) fn log_export(&mut self, rows: u64, path: &Path, speed: &Speed) {
        let before = format!("Exported {} to ", count(rows, "row"));
        let after = format!(" · {}", how_fast(rows, speed));
        self.log_cut(log_line(&before, &path.display().to_string(), &after));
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
        let block = MakingBlock::of(&what);
        // The newest copy is of the same, and its text is not there yet.
        let same = |(number, making): &(u64, MakingBlock)| {
            *number == self.copies && block.as_ref().is_some_and(|b| b.is(making))
        };
        if self.making.as_ref().is_some_and(same) {
            return Task::none();
        }
        let number = self.next_copy(target);
        self.making = block.map(|block| (number, block));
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
        let target = self.copy_targets.remove(&number);
        self.making.take_if(|(making, _)| *making == number);
        // The user copied something else in the meantime.
        if number < self.on_clipboard {
            let what = format!("{label}. Something else was copied later.");
            self.log(format!("Not on the clipboard: {what}"));
            self.toast(ToastKind::Info, "Not on the clipboard", what);
            return;
        }
        match text {
            Ok((text, chars)) => {
                self.on_clipboard = number;
                if let Some(target) = target {
                    self.copied = Some((target, self.motion.now));
                    self.animate(1500);
                }
                self.copied_to_clipboard(label, chars);
                self.tasks.push(iced::clipboard::write(text));
            }
            Err(e) => self.copy_failed(e),
        }
    }

    fn copy_failed(&mut self, e: String) {
        self.log(format!("Copy failed: {e}"));
        self.toast(ToastKind::Error, "Copy failed", e);
    }

    /// The number of a new copy; `target` is the button that says so once the text
    /// is there.
    fn next_copy(&mut self, target: Option<CopyTarget>) -> u64 {
        self.copies += 1;
        if let Some(target) = target {
            self.copy_targets.insert(self.copies, target);
        }
        self.copies
    }

    /// What a widget copied is the newest copy too.
    pub(super) fn copied_in_field(&mut self) -> Task<Message> {
        self.copied_elsewhere();
        self.check_clipboard();
        Task::none()
    }

    /// A copy that is on the clipboard at once.
    pub(super) fn copied_elsewhere(&mut self) {
        self.copies += 1;
        self.on_clipboard = self.copies;
    }

    /// Whether a tab that could get all rows has to finish something first.
    pub(super) fn busy_with_rows(&self, tab: TabId) -> bool {
        let query = self.tab(tab).and_then(|t| t.kind.query());
        query.is_some_and(|q| q.unread().is_some() && !matches!(q.doing, Doing::Rest))
            && self.can_ask_again(tab) == Err(NotAgain::Busy)
    }

    pub(super) fn say_busy(&mut self, tab: TabId) {
        let Some(q) = self.tab(tab).and_then(|t| t.kind.query()) else {
            return;
        };
        let doing = match q.doing {
            Doing::Export(_) => "An export of its rows is not done yet.",
            Doing::More => "It is still loading more rows.",
            Doing::Rest => "The other rows are still coming in.",
            Doing::Run | Doing::Load | Doing::Reload { .. } => "What it runs is not done yet.",
        };
        let body = format!("{doing} Try again after that.");
        self.toast(ToastKind::Info, "The tab is busy", body);
    }

    /// Why an export or a copy of all rows of a tab has only those that are
    /// loaded; `None` when it has them all.
    pub(super) fn only_loaded(&self, tab: TabId) -> Option<String> {
        let q = self.tab(tab)?.kind.query()?;
        if q.running && matches!(q.doing, Doing::Rest) {
            return Some("The other rows are still coming in.".into());
        }
        let rs = q.selected_result()?;
        if !rs.truncated && !q.ran.as_ref().is_some_and(|ran| ran.lacks_rows(rs)) {
            return None;
        }
        let why = match self.can_ask_again(tab) {
            _ if q.results.len() > 1 => "run this statement alone to get them",
            Ok(_) if q.unread().is_some() => return None,
            Ok(_) => NotAgain::OnlyOnce.to_get_them(),
            Err(why) => why.to_get_them(),
        };
        // At the limit of a table it is not known.
        let more = if rs.truncated { "are" } else { "can be" };
        Some(format!("There {more} more, but {why}."))
    }

    /// Exports what the query of a tab gives, also what is not loaded. Without
    /// a file name it goes to the clipboard, with or without the line break at
    /// its end.
    pub(super) fn start_whole_export(
        &mut self,
        tab: TabId,
        file_name: Option<String>,
        format: export::Format,
        options: export::Options,
        line_break: bool,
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
            line_break,
            written: Arc::default(),
            stop: self.new_stop(tab),
        };
        let Some(file_name) = file_name else {
            self.run_export(tab, job);
            return Task::none();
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
                    ..job
                })
            }),
        })
    }

    pub(super) fn export_all(&mut self, tab: TabId, job: Option<Box<ExportJob>>) -> Task<Message> {
        if let Some(job) = job {
            self.run_export(tab, *job);
        }
        Task::none()
    }

    fn run_export(&mut self, tab: TabId, job: ExportJob) {
        let to_file = job.path.is_some();
        if to_file && self.refuses_export() {
            return;
        }
        // While the user chose a file the tab can have gone on.
        let query = self.tab(tab).and_then(|t| t.kind.query());
        let same = query
            .filter(|q| q.error.is_none())
            .and_then(|q| q.ran.as_ref())
            .is_some_and(|ran| ran.sql.text() == job.sql.text() && ran.database == job.database);
        let again = match self.can_ask_again(tab) {
            _ if job.stop.is_stopped() => Err(STOPPED.into()),
            Err(NotAgain::Busy) => Err("The tab is busy.".to_string()),
            _ if !same => Err("The tab shows another result now.".into()),
            Ok(again) => Ok(again),
            Err(why) => Err(format!("There are more rows, but {}.", why.to_get_them())),
        };
        let Again { conn, not_on_new } = match again {
            Ok(again) => again,
            Err(why) => {
                self.toast(ToastKind::Error, "Nothing was exported", why);
                return;
            }
        };
        let export = WholeExport {
            stop: job.stop.clone(),
            copies: !to_file,
            from_before: self.rows_from_before(tab),
        };
        self.runs(&export.stop);
        self.whole_exports.insert(tab, export);
        // An SQL tab goes on in its session, a table needs one for this only.
        let keep_session = matches!(self.tab(tab).map(|t| &t.kind), Some(TabKind::Sql(_)));
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.start_beside(Doing::Export(Exporting::new(job.written.clone())));
        }
        // A file is no copy: what is being copied goes on.
        let copy = (!to_file).then(|| self.next_copy(None));
        if to_file {
            self.exports.started();
        }
        self.send(Request::ExportAll {
            conn,
            tab,
            job,
            copy,
            not_on_new,
            keep_session,
        });
    }

    /// The answer to an export or a copy of all rows of a query, for which its tab
    /// still waits.
    pub(super) fn whole_export_answered(&mut self, response: Response) {
        let Response::Exported {
            tab,
            sql,
            copy,
            result,
            lost_session,
            in_transaction,
        } = response
        else {
            return;
        };
        if copy.is_none() {
            self.exports.ended();
        }
        self.follow_transaction(tab, &sql, result.is_ok(), lost_session, in_transaction);
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.running = false;
            q.doing = Doing::Run;
        }
        let export = self.whole_exports.remove(&tab);
        let stopped = export.as_ref().is_some_and(|e| e.stop.is_stopped());
        if let Err(DbError::OnlyOnce(why)) = &result {
            self.remember_refusal(tab, Some(why.clone()));
        }
        self.load_again(tab);
        match result {
            Ok(Exported {
                rows,
                path: None,
                text,
                chars,
                ..
            }) => {
                let mut what = count(rows, "row");
                if let Some(why) = export.and_then(|e| e.from_before) {
                    what = format!("{what}. {why}");
                }
                self.text_made(copy.unwrap_or_default(), &what, Ok((text, chars)));
            }
            Ok(Exported {
                rows,
                path: Some(path),
                speed,
                ..
            }) => {
                self.log_export(rows, &path, &speed);
                let rows = count(rows, "row");
                let body = format!("{rows} · {}", path.display());
                self.toast(ToastKind::Success, "Exported", body);
            }
            Err(e) => {
                let said = e.to_string();
                if copy.is_some() {
                    self.copy_failed(said);
                } else if stopped {
                    self.log_export_failure(&said);
                } else {
                    self.export_failed(said);
                    self.give_up_leaving();
                }
            }
        }
    }

    pub(super) fn open_export(&mut self, tab: TabId) {
        let Some(t) = self.tab(tab) else { return };
        // With an error in view, the rows that are kept are older.
        let query = t.kind.query().filter(|q| q.error.is_none());
        let Some(rs) = query.and_then(QueryState::selected_result) else {
            return;
        };
        // The first rows of a run are not its result yet.
        let running = t.kind.query().is_some_and(|q| q.running);
        if rs.has_rows() && (running || self.busy_with_rows(tab)) {
            self.say_busy(tab);
            return;
        }
        if !rs.has_rows() {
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
        dialog.from_before = self.rows_from_before(tab);
        let part = self.only_loaded(tab);
        let unread = t.kind.query().is_some_and(|q| q.unread().is_some());
        if let TabKind::Data(d) = &t.kind {
            dialog.all_label = match d.loads.shown.filter.trim() {
                "" => "All rows of the table",
                _ => "All rows that match WHERE",
            };
        }
        dialog.set_whole(unread && part.is_none(), part, rs);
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

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::{Cell, ColumnMeta};
    use datadam_core::testing;

    #[test]
    fn an_export_says_how_fast_it_was_and_what_it_waited_for() {
        let speed = Speed {
            total: Duration::from_secs(8),
            first_rows: Duration::from_millis(200),
            writing: Duration::from_secs(2),
            text_bytes: 400 * 1024 * 1024,
            file_bytes: 400 * 1024 * 1024,
        };
        assert_eq!(
            how_fast(1_000_000, &speed),
            "8.0 s · 125,000 rows/s · 400.0 MiB at 50.0 MiB/s · first rows after 0.2 s · \
             75% waiting for rows, 25% writing"
        );
        let packed = Speed {
            file_bytes: 72 * 1024 * 1024,
            ..speed
        };
        let said = how_fast(1_000_000, &packed);
        assert!(
            said.contains("50.0 MiB/s · compressed to 72.0 MiB · first"),
            "{said}"
        );
        // No speed of next to nothing.
        let empty = Speed::default();
        assert_eq!(how_fast(0, &empty), "0.0 s · 0 B");
    }

    /// The file is chosen, and the tab or its connection closed meanwhile.
    #[test]
    fn a_file_chosen_too_late_is_not_written() {
        for disconnect in [true, false] {
            let ports = testing::ports();
            let mut app = App::new(Worker::new(ports.clone()), Start::load(&ports));
            let cfg = ConnectionConfig::new(DriverKind::MySql);
            let conn = cfg.id;
            app.config.upsert(cfg);
            let _ = app.update(Message::Do(Action::OpenSql {
                conn,
                database: None,
                sql: String::new(),
            }));
            let tab = app.active_tab.unwrap();
            let (loaded, whole) = (app.new_stop(tab), app.new_stop(tab));
            app.toasts.clear();
            let close = match disconnect {
                true => Action::Disconnect(conn),
                false => Action::CloseTab(tab),
            };
            let _ = app.update(Message::Do(close));
            let stopped = app.toasts.iter().any(|t| t.title.contains("stopped"));
            assert!(!stopped, "nothing ran yet");

            let result = Arc::new(ResultSet::default());
            let loaded = LoadedExport {
                block: Block::all(&result),
                result,
                format: export::Format::Csv,
                options: testing::csv(),
                path: "t.csv".into(),
                stop: loaded,
            };
            let whole = ExportJob {
                sql: Script::empty(Dialect::MySql),
                database: None,
                format: export::Format::Csv,
                options: testing::csv(),
                path: Some("t.csv".into()),
                line_break: true,
                written: Arc::default(),
                stop: whole,
            };
            for chosen in [
                // Loaded rows, which need no server.
                Message::ExportLoadedTo(Some(Box::new(loaded))),
                Message::ExportTo {
                    tab,
                    job: Some(Box::new(whole)),
                },
            ] {
                app.toasts.clear();
                let _ = app.update(chosen);
                let told = app.toasts.last().unwrap();
                assert_eq!(told.title, "Nothing was exported");
                assert_eq!(told.body, STOPPED);
                assert_eq!(app.toasts.len(), 1);
            }
        }
    }

    #[test]
    fn what_is_there_while_the_rest_comes_in_is_not_all() {
        let ports = testing::ports();
        let mut app = App::new(Worker::new(ports.clone()), Start::load(&ports));
        let cfg = ConnectionConfig::new(DriverKind::MySql);
        let conn = cfg.id;
        app.config.upsert(cfg);
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: "SELECT 1".into(),
        }));
        let tab = app.active_tab.unwrap();
        app.start_run(tab, conn, None, testing::script(Dialect::MySql, "SELECT 1"));
        let first = app.tabs[0].kind.query().unwrap().first.clone().unwrap();
        let column = ColumnMeta {
            name: "a".into(),
            type_name: "TEXT".into(),
            origin: None,
        };
        let rows = vec![vec![Cell::Null]; FirstRows::COUNT];
        first.offer(Instant::now(), &[column], &rows);
        let _ = app.update(Message::Frame(Instant::now()));
        assert!(app.tabs[0].kind.query().unwrap().shows_rows());
        let why = app.only_loaded(tab);
        assert_eq!(why.as_deref(), Some("The other rows are still coming in."));
    }
}
