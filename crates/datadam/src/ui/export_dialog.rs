//! Dialog to export the selection or the whole result: pick a format,
//! preview it, then copy it or save it to a file.

use iced::widget::{
    button, checkbox, column, container, row, rule, space, text, text_editor, text_input,
};
use iced::{Alignment, Element, Fill, Length};

use crate::ui::fill::{self, filled, filling};
use crate::ui::format::thousands;
use crate::ui::style;
use crate::worker::TabId;
use datadam_core::domain::export::{self, Block, Format, Options, PREVIEW_ROWS};
use datadam_core::domain::{Dialect, ResultSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Selection,
    All,
}

pub struct ExportDialog {
    pub tab: TabId,
    /// The SQL of the connection the result came from.
    dialect: Dialect,
    pub scope: Scope,
    pub format: Format,
    pub header: bool,
    /// Table name for SQL INSERT (quoted).
    pub table: String,
    /// File name without extension, suggested in the save dialog.
    pub file_stem: String,
    pub selection: Option<Block>,
    pub all: Block,
    /// `all` is only what is loaded: the query is to run again for the rest.
    pub whole: bool,
    /// Why `all` is only what is loaded, and stays so.
    part: Option<String>,
    /// Says that the rows do not belong to what the fields of their tab say.
    pub from_before: Option<String>,
    /// `QueryState::generation` when the dialog opened: the blocks above are
    /// only valid while the tab still shows those rows.
    pub generation: u64,
    /// The first rows of the export, read-only: it can be selected and copied.
    pub preview: text_editor::Content,
    /// The part of the preview that is still going into it.
    fill: Option<fill::Fill>,
}

#[derive(Debug, Clone)]
pub enum ExportMessage {
    Scope(Scope),
    Format(Format),
    Header(bool),
    Table(String),
    /// Selecting or scrolling in the preview (edits are ignored).
    Preview(text_editor::Action),
    /// The rest of the preview can go in.
    GoOnFilling(iced::advanced::widget::Id),
    Copy,
    Save,
    Cancel,
}

pub enum ExportAction {
    None,
    /// Copy the export; the string says what it is (for the notification).
    Copy(String),
    /// Save the export; the string is the file name to suggest.
    Save(String),
    /// The query has to run again for all its rows. Without a file name they go
    /// to the clipboard.
    Whole {
        file_name: Option<String>,
        format: Format,
        options: Options,
    },
    Cancel,
}

impl ExportDialog {
    pub fn new(
        tab: TabId,
        dialect: Dialect,
        rs: &ResultSet,
        selection: Option<Block>,
        table: String,
        file_stem: String,
    ) -> Self {
        let mut dialog = Self {
            tab,
            dialect,
            scope: if selection.is_some() {
                Scope::Selection
            } else {
                Scope::All
            },
            format: Format::Csv,
            header: true,
            table,
            file_stem,
            selection,
            all: Block::all(rs),
            whole: false,
            part: None,
            from_before: None,
            generation: 0,
            preview: text_editor::Content::new(),
            fill: None,
        };
        dialog.refresh_preview(rs);
        dialog
    }

    pub fn set_whole(&mut self, whole: bool, part: Option<String>, rs: &ResultSet) {
        self.whole = whole;
        self.part = part;
        self.refresh_preview(rs);
    }

    /// The start only, so a big export stays fast.
    fn refresh_preview(&mut self, rs: &ResultSet) {
        let block = self.block();
        let mut preview = export::preview(rs, block, self.format, &self.options());
        if block.rows.len() > PREVIEW_ROWS {
            let more = block.rows.len() - PREVIEW_ROWS;
            preview.push_str(&if self.runs_again() {
                "… and all other rows".to_string()
            } else if self.part().is_some() {
                format!("… {more} more loaded rows")
            } else {
                format!("… {more} more rows")
            });
        }
        (self.preview, self.fill) = filled(&preview);
    }

    /// The preview is at most 16 kB, so all of it can go in now.
    fn fill_preview(&mut self) {
        if let Some(mut fill) = self.fill.take() {
            while !fill.go_on(&mut self.preview) {}
        }
    }

    fn runs_again(&self) -> bool {
        self.whole && self.scope == Scope::All
    }

    /// Why this export does not have all rows, when the user asked for them.
    pub fn part(&self) -> Option<&str> {
        self.part.as_deref().filter(|_| self.scope == Scope::All)
    }

    /// What to export, from the result the dialog was opened for.
    pub fn block(&self) -> &Block {
        match (self.scope, &self.selection) {
            (Scope::Selection, Some(b)) => b,
            _ => &self.all,
        }
    }

    pub fn options(&self) -> Options {
        Options {
            header: self.header || !self.format.header_optional(),
            null: "",
            table: self.table.clone(),
            dialect: self.dialect,
        }
    }

    pub fn update(&mut self, message: ExportMessage, rs: &ResultSet) -> ExportAction {
        match message {
            ExportMessage::Scope(s) => self.scope = s,
            ExportMessage::Format(f) => self.format = f,
            ExportMessage::Header(h) => self.header = h,
            ExportMessage::Table(t) => self.table = t,
            ExportMessage::Preview(action) => {
                let scrolls = matches!(action, text_editor::Action::Scroll { .. });
                if !action.is_edit() && (self.fill.is_none() || scrolls) {
                    self.preview.perform(action);
                }
                return ExportAction::None;
            }
            ExportMessage::GoOnFilling(id) => {
                if self.fill.as_ref().is_some_and(|fill| *fill.id() == id) {
                    self.fill_preview();
                }
                return ExportAction::None;
            }
            ExportMessage::Copy | ExportMessage::Save if self.runs_again() => {
                let file = format!("{}.{}", self.file_stem, self.format.extension());
                return ExportAction::Whole {
                    file_name: matches!(message, ExportMessage::Save).then_some(file),
                    format: self.format,
                    options: self.options(),
                };
            }
            ExportMessage::Copy => {
                let what = format!("{} as {}", self.block().size_label(), self.format.label());
                return ExportAction::Copy(what);
            }
            ExportMessage::Save => {
                let extension = self.format.extension();
                return ExportAction::Save(format!("{}.{extension}", self.file_stem));
            }
            ExportMessage::Cancel => return ExportAction::Cancel,
        }
        // Scope, format, header or table changed.
        self.refresh_preview(rs);
        ExportAction::None
    }

    pub fn view<'a>(&'a self) -> Element<'a, ExportMessage> {
        let scope_button = |scope: Scope, label: String, enabled: bool| {
            button(text(label))
                .style(style::toggle(self.scope == scope))
                .on_press_maybe(enabled.then_some(ExportMessage::Scope(scope)))
        };
        let selection_label = match &self.selection {
            Some(b) => format!("Selection ({})", b.size_label()),
            None => "Selection (none)".into(),
        };
        let scopes = row![
            scope_button(Scope::Selection, selection_label, self.selection.is_some()),
            scope_button(
                Scope::All,
                if self.whole {
                    "All rows of the query".into()
                } else if self.part.is_some() {
                    format!("Loaded rows ({})", thousands(self.all.rows.len() as u64))
                } else {
                    format!("All ({} rows)", self.all.rows.len())
                },
                true
            ),
        ]
        .push(self.part.as_ref().or(self.from_before.as_ref()).map(|why| {
            text(why)
                .size(style::size::SMALL)
                .style(style::caution_text)
        }))
        .spacing(4)
        .align_y(Alignment::Center);

        let formats = row(Format::ALL.into_iter().map(|f| {
            button(text(f.label()))
                .style(style::toggle(self.format == f))
                .on_press(ExportMessage::Format(f))
                .into()
        }))
        .spacing(4);

        let mut options = column![
            checkbox(self.header || !self.format.header_optional())
                .label("Column names as first line")
                .on_toggle_maybe(
                    self.format
                        .header_optional()
                        .then_some(ExportMessage::Header)
                ),
        ]
        .spacing(6);
        if self.format == Format::SqlInsert {
            options = options.push(
                row![
                    text("Table"),
                    text_input(&self.dialect.quote_ident("table"), &self.table)
                        .font(style::MONO)
                        .on_input(ExportMessage::Table),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }

        let block = self.block();
        let preview = container(filling(
            text_editor(&self.preview)
                .on_action(ExportMessage::Preview)
                .font(style::MONO)
                .size(style::size::SMALL)
                .height(Fill),
            self.fill.as_ref(),
            ExportMessage::GoOnFilling,
        ))
        .height(Length::Fixed(220.0))
        .clip(true)
        .style(style::pane);

        let empty = block.is_empty();
        let buttons = row![
            space().width(Fill),
            button("Copy").on_press_maybe((!empty).then_some(ExportMessage::Copy)),
            button("Save…")
                .style(style::secondary)
                .on_press_maybe((!empty).then_some(ExportMessage::Save)),
            button("Cancel")
                .style(style::secondary)
                .on_press(ExportMessage::Cancel),
        ]
        .spacing(8);

        let field = |label: &'a str, content: Element<'a, ExportMessage>| {
            row![text(label).width(90), content]
                .spacing(8)
                .align_y(Alignment::Center)
        };
        let content = column![
            text("Export").size(style::size::TITLE).font(style::BOLD),
            field("Rows", scopes.into()),
            field("Format", formats.into()),
            field("Options", options.into()).align_y(Alignment::Start),
            text("Preview")
                .size(style::size::SMALL)
                .style(style::weak_text),
            preview,
            rule::horizontal(1),
            buttons,
        ]
        .spacing(10);
        container(content)
            .padding(16)
            .width(Length::Fixed(720.0))
            .style(style::popup)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datadam_core::domain::{Cell, ColumnMeta};
    use datadam_core::testing::with_off_ui;

    fn rs() -> ResultSet {
        ResultSet {
            columns: vec![
                ColumnMeta {
                    name: "id".into(),
                    type_name: "INT".into(),
                    origin: None,
                },
                ColumnMeta {
                    name: "name".into(),
                    type_name: "VARCHAR".into(),
                    origin: None,
                },
            ],
            rows: vec![
                vec![Cell::Text("1".into()), Cell::Text("Ada".into())],
                vec![Cell::Text("2".into()), Cell::Null],
            ]
            .into(),
            truncated: false,
            affected_rows: 0,
            last_insert_id: None,
            elapsed: Default::default(),
        }
    }

    fn dialog(selection: Option<Block>) -> ExportDialog {
        ExportDialog::new(
            1,
            Dialect::MySql,
            &rs(),
            selection,
            "`d`.`t`".into(),
            "t".into(),
        )
    }

    fn copied(d: &mut ExportDialog) -> String {
        match d.update(ExportMessage::Copy, &rs()) {
            ExportAction::Copy(_) => {
                with_off_ui(|off| export::export(&rs(), d.block(), d.format, &d.options(), off))
            }
            _ => panic!("expected a copy"),
        }
    }

    #[test]
    fn defaults_to_selection_when_present() {
        let sel = Block {
            rows: 1..2,
            cols: 0..1,
        };
        assert_eq!(dialog(Some(sel)).scope, Scope::Selection);
        assert_eq!(dialog(None).scope, Scope::All);
        assert_eq!(
            copied(&mut dialog(Some(Block {
                rows: 1..2,
                cols: 0..1
            }))),
            "id\n2\n"
        );
    }

    #[test]
    fn header_option_ignored_for_json() {
        let mut d = dialog(None);
        d.update(ExportMessage::Header(false), &rs());
        d.update(ExportMessage::Format(Format::Json), &rs());
        let text = copied(&mut d);
        assert!(text.starts_with('['), "{text}");
        assert!(text.contains("\"id\""), "{text}");
    }

    #[test]
    fn copy_returns_full_text() {
        let mut d = dialog(None);
        let rs = rs();
        let options = Options {
            header: true,
            null: "",
            table: "`d`.`t`".into(),
            dialect: Dialect::MySql,
        };
        let expected =
            with_off_ui(|off| export::export(&rs, &Block::all(&rs), Format::Csv, &options, off));
        assert_eq!(copied(&mut d), expected);
    }

    #[test]
    fn save_suggests_a_file_name_with_extension() {
        let mut d = dialog(None);
        d.update(ExportMessage::Format(Format::Markdown), &rs());
        match d.update(ExportMessage::Save, &rs()) {
            ExportAction::Save(file_name) => assert_eq!(file_name, "t.md"),
            _ => panic!("expected a save"),
        }
    }

    #[test]
    fn the_preview_shows_the_export_and_follows_the_options() {
        let mut d = dialog(None);
        assert_eq!(d.preview.text(), "id,name\n1,Ada\n2,\n");
        d.update(ExportMessage::Header(false), &rs());
        assert_eq!(d.preview.text(), "1,Ada\n2,\n");
    }

    #[test]
    fn the_preview_can_be_selected_but_not_edited() {
        use iced::widget::text_editor::{Action, Edit};
        let mut d = dialog(None);
        let before = d.preview.text();
        d.update(
            ExportMessage::Preview(Action::Edit(Edit::Insert('x'))),
            &rs(),
        );
        assert_eq!(d.preview.text(), before);
        d.update(ExportMessage::Preview(Action::SelectAll), &rs());
        assert_eq!(d.preview.selection().as_deref(), Some(before.as_str()));
    }
    /// The first frame lays out only a small part of it.
    #[test]
    fn a_long_preview_goes_in_after_its_first_frame() {
        let mut rs = rs();
        let long = Cell::Text("é".repeat(200));
        rs.rows = vec![vec![long.clone(), long]; 20].into();
        let mut d = dialog(None);
        d.all = Block::all(&rs);
        d.refresh_preview(&rs);
        assert!(d.preview.text().len() <= fill::AT_ONCE);
        d.update(ExportMessage::Preview(text_editor::Action::SelectAll), &rs);
        assert_eq!(d.preview.selection(), None, "the rest goes to the cursor");
        let id = d.fill.as_ref().unwrap().id().clone();
        d.update(ExportMessage::GoOnFilling(id.clone()), &rs);
        assert!(d.preview.text().len() > 8_000);
        assert_eq!(d.preview.cursor().position.line, 0);
        let whole = d.preview.text();
        d.update(ExportMessage::GoOnFilling(id.clone()), &rs);
        assert_eq!(d.preview.text(), whole, "nothing was left");
        d.refresh_preview(&rs);
        d.update(ExportMessage::GoOnFilling(id), &rs);
        assert!(
            d.preview.text().len() <= fill::AT_ONCE,
            "it was for another"
        );
    }
}
