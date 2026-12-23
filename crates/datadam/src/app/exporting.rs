//! Exporting a result: the export dialog and saving the file.

use super::*;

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
        if !rs.has_rows() {
            return;
        }
        let (table, stem) = match &t.kind {
            TabKind::Data(d) => (
                format!(
                    "{}.{}",
                    datadam_core::domain::dialect::quote_ident(&d.database),
                    datadam_core::domain::dialect::quote_ident(&d.table)
                ),
                d.table.clone(),
            ),
            _ => ("`result`".to_string(), "result".to_string()),
        };
        let generation = t.kind.query().map_or(0, |q| q.generation);
        let mut dialog = ExportDialog::new(tab, rs, self.selection_block(tab), table, stem);
        dialog.generation = generation;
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
