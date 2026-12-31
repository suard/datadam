//! Exporting a result: the export dialog, saving the file, and copying rows.
//! The text of a big result takes a while, so it is always written on a
//! thread of its own while the app goes on.

use std::path::{Path, PathBuf};
use std::sync::Weak;

use datadam_core::error::{DbError, ExportError};
use datadam_core::usecase::stop::{STOPPED, Stop};

use super::*;
use crate::ui::export_dialog::COMPRESSED;
use crate::ui::format::thousands;

/// What to export. Shares the rows, so they stay as they were when the user
/// asked for it, whatever the tab shows by the time it is written.
pub(super) struct Export {
    pub rs: Arc<ResultSet>,
    pub block: Block,
    pub format: export::Format,
    pub options: export::Options,
}

impl Export {
    /// What the dialog says, of the result it was opened for.
    fn chosen(dialog: &ExportDialog, rs: &Arc<ResultSet>) -> Export {
        Export {
            rs: rs.clone(),
            block: dialog.block().clone(),
            format: dialog.format,
            options: dialog.options(),
        }
    }

    /// The whole text in memory, because the clipboard takes nothing else.
    fn text(&self) -> String {
        export::export(&self.rs, &self.block, self.format, &self.options)
    }

    /// Writes piece by piece: the whole text never has to be in memory. When it
    /// fails or is stopped, a file that was there before is still what it was.
    fn write(&self, files: &dyn ExportFiles, path: &Path, stop: &Stop) -> Result<(), ExportError> {
        let stopped = || ExportError(STOPPED.into());
        let mut file = files.create(path)?;
        export::export_to(&self.rs, &self.block, self.format, &self.options, |piece| {
            if stop.is_stopped() {
                return Err(stopped());
            }
            file.write(piece)
        })?;
        if !stop.finish() {
            return Err(stopped());
        }
        file.finish()
    }
}

/// An export that can still be stopped, and where its rows come from.
pub(super) struct Stoppable {
    tab: TabId,
    conn: ConnId,
    /// Gone when the export is done, or the user chose no file.
    stop: Weak<Stop>,
}

/// A copy of all rows of a query, for which that runs again.
pub(super) struct WholeCopy {
    /// Which copy it is, to know whether a later one was made.
    number: u64,
    /// Whether the line break at its end stays.
    line_break: bool,
    /// Says that its rows do not belong to what the fields of the tab said
    /// when it began.
    from_before: Option<String>,
}

/// The text for the clipboard, with the number of its characters.
fn ready_to_copy(mut text: String, line_break: bool) -> (String, usize) {
    if !line_break && text.ends_with('\n') {
        text.pop();
    }
    let chars = text.chars().count();
    (text, chars)
}

/// The save dialog of the system, which suggests `file_name`.
fn ask_where(
    file_name: &str,
    format: export::Format,
) -> impl Future<Output = Option<rfd::FileHandle>> + use<> {
    let dialog = rfd::AsyncFileDialog::new().set_file_name(file_name);
    // Only the last extension: not every system knows one of two parts.
    let dialog = if file_name.ends_with(COMPRESSED) {
        dialog.add_filter(format!("{}, compressed", format.label()), &["gz"])
    } else {
        dialog.add_filter(format.label(), &[format.extension()])
    };
    dialog.save_file()
}

/// Asks where to save an export and writes it there. `Ok(None)`: cancelled.
async fn save_export(
    export: Export,
    files: Arc<dyn ExportFiles>,
    file_name: String,
    stop: Arc<Stop>,
) -> Result<Option<PathBuf>, String> {
    let format = export.format;
    let Some(file) = ask_where(&file_name, format).await else {
        return Ok(None);
    };
    let path = file.path().to_path_buf();
    let target = path.clone();
    tokio::task::spawn_blocking(move || export.write(&*files, &target, &stop))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(Some(path))
}

impl App {
    /// The way to stop an export of a tab that begins now.
    fn new_stop(&mut self, tab: TabId) -> Arc<Stop> {
        let stop = Arc::default();
        self.stoppable.retain(|s| s.stop.strong_count() > 0);
        if let Some(conn) = self.tab(tab).map(|t| t.conn) {
            let stop = Arc::downgrade(&stop);
            self.stoppable.push(Stoppable { tab, conn, stop });
        }
        stop
    }

    /// Stops the exports to a file of these tabs, and the copies for which a
    /// query runs again. One that is finishing already goes on, and is told
    /// as it is.
    pub(super) fn stop_exports(&mut self, which: impl Fn(TabId, ConnId) -> bool) {
        let mut stopped = Vec::new();
        for (tab, stop) in &self.whole_exports {
            let conn = self.tab(*tab).map(|t| t.conn);
            if conn.is_some_and(|conn| which(*tab, conn)) && stop.stop() {
                stopped.push(*tab);
            }
        }
        // For the others there is only something to say if the user still
        // chooses a file.
        for s in self.stoppable.iter().filter(|s| which(s.tab, s.conn)) {
            if let Some(stop) = s.stop.upgrade() {
                stop.stop();
            }
        }
        for tab in stopped {
            let title = match self.whole_copies.contains_key(&tab) {
                true => "Copy stopped",
                false => "Export stopped",
            };
            let label = self.tab(tab).map_or(String::new(), |t| self.tab_label(t));
            self.log(format!("[{label}] {title}: {STOPPED}"));
            self.toast(ToastKind::Info, title, format!("{label}: {STOPPED}"));
        }
    }

    /// Closes a connection, and what still reads from it.
    pub(super) fn disconnect(&mut self, conn: ConnId) {
        self.stop_exports(|_, c| c == conn);
        self.send(Request::Disconnect(conn));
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
            ExportAction::Copy(mut what) => {
                let export = Export::chosen(dialog, rs);
                if let Some(why) = dialog.part().or(dialog.from_before.as_deref()) {
                    what = format!("{what}. {why}");
                }
                self.export_dialog = None;
                self.copy_export(export, true, what, None)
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
                let export = Export::chosen(dialog, rs);
                let tab = dialog.tab;
                self.export_dialog = None;
                let stop = self.new_stop(tab);
                let files = self.exports.clone();
                let saved = save_export(export, files, file_name, stop);
                Task::perform(saved, Message::ExportSaved)
            }
        }
    }

    /// Copies an export once its text is written, with or without the line
    /// break at its end; `target` is the button that then says so.
    pub(super) fn copy_export(
        &mut self,
        export: Export,
        line_break: bool,
        what: String,
        target: Option<CopyTarget>,
    ) -> Task<Message> {
        self.copies += 1;
        let number = self.copies;
        let text = async move {
            tokio::task::spawn_blocking(move || ready_to_copy(export.text(), line_break))
                .await
                .map_err(|e| e.to_string())
        };
        Task::perform(text, move |text| Message::CopyReady {
            number,
            what: what.clone(),
            target,
            text,
        })
    }

    pub(super) fn copy_ready(
        &mut self,
        number: u64,
        what: &str,
        target: Option<CopyTarget>,
        text: Result<(String, usize), String>,
    ) -> Task<Message> {
        // The user copied something else in the meantime.
        if number < self.on_clipboard {
            let what = format!("{what}. Something else was copied later.");
            self.log(format!("Not on the clipboard: {what}"));
            self.toast(ToastKind::Info, "Not on the clipboard", what);
            return Task::none();
        }
        match text {
            Ok((text, chars)) => {
                self.on_clipboard = number;
                if let Some(target) = target {
                    self.copied = Some((target, self.motion.now));
                    self.animate(1500);
                }
                self.copied_to_clipboard(what, chars);
                iced::clipboard::write(text)
            }
            Err(e) => {
                self.log(format!("Copy failed: {e}"));
                self.toast(ToastKind::Error, "Copy failed", e);
                Task::none()
            }
        }
    }

    /// What a widget copied is the newest copy too.
    pub(super) fn copied_in_field(&mut self) -> Task<Message> {
        self.copied_elsewhere();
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
            written: Arc::default(),
            stop: self.new_stop(tab),
        };
        let Some(file_name) = file_name else {
            let from_before = self.rows_from_before(tab);
            if self.run_export(tab, job) {
                self.copies += 1;
                let copy = WholeCopy {
                    number: self.copies,
                    line_break,
                    from_before,
                };
                self.whole_copies.insert(tab, copy);
            }
            return Task::none();
        };
        let ask = ask_where(&file_name, format);
        Task::perform(ask, move |file| Message::ExportTo {
            tab,
            job: file.map(|file| {
                Box::new(ExportJob {
                    path: Some(file.path().to_path_buf()),
                    ..job.clone()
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

    /// Whether it runs.
    fn run_export(&mut self, tab: TabId, job: ExportJob) -> bool {
        // While the user chose a file the tab can have gone on.
        let query = self.tab(tab).and_then(|t| t.kind.query());
        let same = query
            .filter(|q| q.error.is_none())
            .and_then(|q| q.ran.as_ref())
            .is_some_and(|ran| ran.sql == job.sql && ran.database == job.database);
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
                return false;
            }
        };
        self.whole_exports.insert(tab, job.stop.clone());
        // An SQL tab goes on in its session, a table needs one for this only.
        let keep_session = matches!(self.tab(tab).map(|t| &t.kind), Some(TabKind::Sql(_)));
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.start_beside(Doing::Export(Exporting::new(job.written.clone())));
        }
        self.send(Request::ExportAll {
            conn,
            tab,
            job,
            not_on_new,
            keep_session,
        });
        true
    }

    pub(super) fn exported(
        &mut self,
        tab: TabId,
        result: Result<Exported, DbError>,
    ) -> Task<Message> {
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.running = false;
            q.doing = Doing::Run;
        }
        let copy = self.whole_copies.remove(&tab);
        let stop = self.whole_exports.remove(&tab);
        if stop.is_some_and(|stop| stop.is_stopped()) {
            // That was said already. A load that waited would connect again.
            if let Some(TabKind::Data(d)) = self.tab_mut(tab).map(|t| &mut t.kind) {
                d.loads.again = None;
            }
            return Task::none();
        }
        self.load_again(tab);
        match result {
            Ok(Exported {
                rows,
                path: None,
                text,
            }) => {
                let mut what = format!("{} row(s)", thousands(rows));
                let Some(copy) = copy else {
                    return self.copy(text, &what);
                };
                if let Some(why) = copy.from_before {
                    what = format!("{what}. {why}");
                }
                let text = ready_to_copy(text, copy.line_break);
                self.copy_ready(copy.number, &what, None, Ok(text))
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
                Task::none()
            }
            Err(e) => {
                self.remember_refusal(tab, &e);
                if copy.is_none() {
                    return self.export_saved(Err(e.to_string()));
                }
                self.log(format!("Copy failed: {e}"));
                self.toast(ToastKind::Error, "Copy failed", e.to_string());
                Task::none()
            }
        }
    }

    pub(super) fn export_saved(
        &mut self,
        result: Result<Option<PathBuf>, String>,
    ) -> Task<Message> {
        match result {
            Ok(None) => {}
            Ok(Some(path)) => {
                self.log(format!("Exported to {}", path.display()));
                self.toast(ToastKind::Success, "Exported", path.display().to_string());
            }
            Err(e) => {
                self.log(format!("Export failed: {e}"));
                self.toast(ToastKind::Error, "Export failed", e);
            }
        }
        Task::none()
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
    use datadam_core::ports::ExportFile;
    use datadam_infra::DiskExports;

    fn export(rows: usize) -> Export {
        let rs = ResultSet {
            columns: vec![ColumnMeta {
                name: "a".into(),
                type_name: "TEXT".into(),
                origin: None,
            }],
            rows: (0..rows)
                .map(|i| vec![Cell::Text(format!("é \"{i}\""))])
                .collect(),
            ..ResultSet::default()
        };
        Export {
            block: Block::all(&rs),
            rs: Arc::new(rs),
            format: export::Format::Csv,
            options: export::Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
        }
    }

    #[test]
    fn a_saved_file_has_the_same_text_as_a_copy() {
        let dir = std::env::temp_dir().join(format!("datadam-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.csv");
        std::fs::write(&path, "x".repeat(10_000)).unwrap();
        // The first replaces a longer file, the last is written by threads.
        for rows in [0, 3, 120_000] {
            let export = export(rows);
            export.write(&DiskExports, &path, &Stop::default()).unwrap();
            assert!(std::fs::read_to_string(&path).unwrap() == export.text());
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            export(3)
                .write(&DiskExports, &path, &Stop::default())
                .is_err(),
            "the folder is gone"
        );
    }

    /// The disk is full after the first piece.
    struct FullDisk;

    struct FullFile(Box<dyn ExportFile>, bool);

    impl ExportFiles for FullDisk {
        fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
            Ok(Box::new(FullFile(DiskExports.create(path)?, false)))
        }
    }

    impl ExportFile for FullFile {
        fn write(&mut self, text: &str) -> Result<(), ExportError> {
            if std::mem::replace(&mut self.1, true) {
                return Err(ExportError("the disk is full".into()));
            }
            self.0.write(text)
        }

        fn finish(self: Box<Self>) -> Result<(), ExportError> {
            self.0.finish()
        }
    }

    #[test]
    fn a_failing_export_of_loaded_rows_leaves_the_old_file() {
        let dir = std::env::temp_dir().join(format!("datadam-full-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.csv");
        std::fs::write(&path, "old").unwrap();
        let failed = export(120_000).write(&FullDisk, &path, &Stop::default());
        assert_eq!(failed, Err(ExportError("the disk is full".into())));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The tab is closed while the piece with this number is written.
    struct ClosedAt(usize, Arc<Stop>);

    struct ClosedFile(Box<dyn ExportFile>, usize, Arc<Stop>);

    impl ExportFiles for ClosedAt {
        fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
            let file = DiskExports.create(path)?;
            Ok(Box::new(ClosedFile(file, self.0, self.1.clone())))
        }
    }

    impl ExportFile for ClosedFile {
        fn write(&mut self, text: &str) -> Result<(), ExportError> {
            self.1 = self.1.wrapping_sub(1);
            if self.1 == 0 {
                self.2.stop();
            }
            self.0.write(text)
        }

        fn finish(self: Box<Self>) -> Result<(), ExportError> {
            self.0.finish()
        }
    }

    #[test]
    fn loaded_rows_do_not_replace_a_file_after_closing() {
        let dir = std::env::temp_dir().join(format!("datadam-closed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.csv");
        std::fs::write(&path, "old").unwrap();
        let export = export(3_000);
        // The last piece too: after that there is nothing left to stop.
        for piece in 1.. {
            let stop = Arc::<Stop>::default();
            let saved = export.write(&ClosedAt(piece, stop.clone()), &path, &stop);
            if !stop.is_stopped() {
                assert!(piece > 3 && saved.is_ok(), "{piece}");
                break;
            }
            assert_eq!(saved, Err(ExportError(STOPPED.into())), "{piece}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The file is chosen, and the tab or its connection closed meanwhile.
    #[test]
    fn a_file_chosen_too_late_is_not_written() {
        let dir = std::env::temp_dir().join(format!("datadam-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.csv");
        std::fs::write(&path, "old").unwrap();
        for disconnect in [true, false] {
            let mut app = App::new(datadam_core::testing::ports());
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
            assert!(app.toasts.is_empty(), "nothing ran yet");

            // Loaded rows, which need no server.
            let saved = export(3).write(&DiskExports, &path, &loaded);
            assert_eq!(saved, Err(ExportError(STOPPED.into())));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

            let job = ExportJob {
                sql: String::new(),
                database: None,
                format: export::Format::Csv,
                options: export(0).options,
                path: Some(path.clone()),
                written: Arc::default(),
                stop: whole,
            };
            let _ = app.update(Message::ExportTo {
                tab,
                job: Some(Box::new(job)),
            });
            let told = app.toasts.last().unwrap();
            assert_eq!(told.title, "Nothing was exported");
            assert_eq!(told.body, STOPPED);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_there_while_the_rest_comes_in_is_not_all() {
        let mut app = App::new(datadam_core::testing::ports());
        let cfg = ConnectionConfig::new(DriverKind::MySql);
        let conn = cfg.id;
        app.config.upsert(cfg);
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: "SELECT 1".into(),
        }));
        let tab = app.active_tab.unwrap();
        app.start_run(tab, conn, None, "SELECT 1".into());
        let first = app.tabs[0].kind.query().unwrap().first.clone().unwrap();
        let rs = export(FirstRows::COUNT).rs;
        first.offer(Instant::now(), &rs.columns, &rs.rows);
        let _ = app.update(Message::Frame(Instant::now()));
        assert!(app.tabs[0].kind.query().unwrap().shows_rows());
        let why = app.only_loaded(tab);
        assert_eq!(why.as_deref(), Some("The other rows are still coming in."));
    }
}
