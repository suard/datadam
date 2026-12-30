//! Exporting a result: the export dialog and saving the file.

use super::*;
use crate::ui::format::thousands;

/// Asks where to save an export and writes it there. `Ok(None)`: cancelled.
pub(super) async fn save_export(
    text: String,
    file_name: String,
    format: export::Format,
) -> Result<Option<std::path::PathBuf>, String> {
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name(&file_name)
        .add_filter(format.label(), &[format.extension()])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    let path = file.path().to_path_buf();
    let target = path.clone();
    tokio::task::spawn_blocking(move || std::fs::write(&target, text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Some(path))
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
            ExportAction::Copy(text, what) => {
                self.export_dialog = None;
                self.copy(text, &what)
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
            ExportAction::Save {
                text,
                file_name,
                format,
            } => {
                self.export_dialog = None;
                Task::perform(save_export(text, file_name, format), Message::ExportSaved)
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
        let ask = rfd::AsyncFileDialog::new()
            .set_file_name(&file_name)
            .add_filter(format.label(), &[format.extension()])
            .save_file();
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
        let Some(job) = job else {
            return Task::none();
        };
        // While the user chose a file the tab can have gone on.
        let query = self.tab(tab).and_then(|t| t.kind.query());
        let same = query
            .and_then(QueryState::unread)
            .is_some_and(|ran| ran.sql == job.sql && ran.database == job.database);
        let Some((conn, not_on_new)) = self.can_ask_again(tab).filter(|_| same) else {
            let why = "The tab is busy, not connected or shows another result now.";
            self.toast(ToastKind::Error, "Nothing was exported", why);
            return Task::none();
        };
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.start_beside(Doing::Export(job.written.clone()));
        }
        self.send(Request::ExportAll {
            conn,
            tab,
            job: *job,
            not_on_new,
        });
        Task::none()
    }

    pub(super) fn exported(
        &mut self,
        tab: TabId,
        result: Result<Exported, String>,
    ) -> Task<Message> {
        if let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut()) {
            q.running = false;
            q.doing = Doing::Run;
        }
        match result {
            Ok(Exported {
                rows,
                path: None,
                text,
            }) => self.copy(text, &format!("{} row(s)", thousands(rows))),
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
            Err(e) => self.export_saved(Err(e)),
        }
    }

    pub(super) fn export_saved(
        &mut self,
        result: Result<Option<std::path::PathBuf>, String>,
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
    pub fn export_source(&self) -> Option<(&ExportDialog, &ResultSet)> {
        let dialog = self.export_dialog.as_ref()?;
        let q = self.tab(dialog.tab)?.kind.query()?;
        if q.generation != dialog.generation {
            return None;
        }
        Some((dialog, q.selected_result()?))
    }
}
