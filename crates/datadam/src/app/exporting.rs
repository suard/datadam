//! Exporting a result: the export dialog, saving the file, and copying rows.
//! The text of a big result takes a while, so it is always written on a
//! thread of its own while the app goes on.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::*;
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

    /// Writes piece by piece: the whole text never has to be in memory.
    #[allow(
        clippy::disallowed_methods,
        clippy::disallowed_types,
        reason = "the app still writes exported files itself, not the worker"
    )]
    fn write(&self, path: &Path) -> std::io::Result<()> {
        let mut file = std::fs::File::create(path)?;
        export::export_to(&self.rs, &self.block, self.format, &self.options, |piece| {
            file.write_all(piece.as_bytes())
        })
    }
}

/// Asks where to save an export and writes it there. `Ok(None)`: cancelled.
#[allow(
    clippy::disallowed_methods,
    reason = "the app still saves an export on a thread of its own, not the worker"
)]
async fn save_export(export: Export, file_name: String) -> Result<Option<PathBuf>, String> {
    let format = export.format;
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
    tokio::task::spawn_blocking(move || export.write(&target))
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
            ExportAction::Copy(what) => {
                let export = Export::chosen(dialog, rs);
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
                self.start_whole_export(tab, file_name, format, options)
            }
            ExportAction::Save(file_name) => {
                let export = Export::chosen(dialog, rs);
                self.export_dialog = None;
                Task::perform(save_export(export, file_name), Message::ExportSaved)
            }
        }
    }

    /// Copies an export once its text is written, with or without the line
    /// break at its end; `target` is the button that then says so.
    #[allow(
        clippy::disallowed_methods,
        reason = "the app still writes the text of a copy on a thread of its own, not the worker"
    )]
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
            tokio::task::spawn_blocking(move || {
                let mut text = export.text();
                if !line_break && text.ends_with('\n') {
                    text.pop();
                }
                let chars = text.chars().count();
                (text, chars)
            })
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
        if number != self.copies {
            return Task::none();
        }
        match text {
            Ok((text, chars)) => {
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

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::Cell;

    fn export(rows: usize) -> Export {
        let rs = ResultSet {
            columns: vec![ColumnMeta {
                name: "a".into(),
                type_name: "TEXT".into(),
                origin: None,
            }],
            rows: (0..rows)
                .map(|i| vec![Cell::Text(format!("é \"{i}\""))])
                .collect::<Vec<_>>()
                .into(),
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

    #[allow(
        clippy::disallowed_methods,
        reason = "checks the file that was written"
    )]
    #[test]
    fn a_saved_file_has_the_same_text_as_a_copy() {
        let dir = std::env::temp_dir().join(format!("datadam-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.csv");
        std::fs::write(&path, "x".repeat(10_000)).unwrap();
        // The first replaces a longer file, the last is written by threads.
        for rows in [0, 3, 120_000] {
            let export = export(rows);
            export.write(&path).unwrap();
            assert!(std::fs::read_to_string(&path).unwrap() == export.text());
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(export(3).write(&path).is_err(), "the folder is gone");
    }
}
