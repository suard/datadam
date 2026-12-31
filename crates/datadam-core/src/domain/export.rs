//! Turns (part of) a result into text: CSV, TSV, Markdown, JSON, SQL INSERT
//! statements or an HTML table.

use std::convert::Infallible;
use std::fmt::Write;
use std::ops::Range;
use std::sync::mpsc::sync_channel;

use super::escape::{contains, push_escaped};
use crate::domain::{Cell, ColumnMeta, Dialect, OffUi, ResultSet, Rows};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Tsv,
    Markdown,
    Json,
    SqlInsert,
    Html,
}

impl Format {
    pub const ALL: [Format; 6] = [
        Format::Csv,
        Format::Tsv,
        Format::Markdown,
        Format::Json,
        Format::SqlInsert,
        Format::Html,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Tsv => "TSV",
            Format::Markdown => "Markdown",
            Format::Json => "JSON",
            Format::SqlInsert => "SQL INSERT",
            Format::Html => "HTML",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Tsv => "tsv",
            Format::Markdown => "md",
            Format::Json => "json",
            Format::SqlInsert => "sql",
            Format::Html => "html",
        }
    }

    /// Whether the column names can be left out (JSON and SQL always name them).
    pub fn header_optional(self) -> bool {
        !matches!(self, Format::Json | Format::SqlInsert)
    }
}

/// A rectangle of cells: rows and columns of the shown result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub rows: Range<usize>,
    pub cols: Range<usize>,
}

impl Block {
    pub fn all(rs: &ResultSet) -> Block {
        Block {
            rows: 0..rs.rows.len(),
            cols: 0..rs.columns.len(),
        }
    }

    /// The rectangle between two (row, column) corners, in any order.
    pub fn spanning(a: (usize, usize), b: (usize, usize)) -> Block {
        Block {
            rows: a.0.min(b.0)..a.0.max(b.0) + 1,
            cols: a.1.min(b.1)..a.1.max(b.1) + 1,
        }
    }

    pub fn contains(&self, row: usize, col: usize) -> bool {
        self.rows.contains(&row) && self.cols.contains(&col)
    }

    /// The part of the block that exists in `rs`.
    pub fn clamp(&self, rs: &ResultSet) -> Block {
        let cut = |r: &Range<usize>, n: usize| r.start.min(n)..r.end.min(n);
        Block {
            rows: cut(&self.rows, rs.rows.len()),
            cols: cut(&self.cols, rs.columns.len()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() || self.cols.is_empty()
    }

    pub fn size_label(&self) -> String {
        let plural = |n: usize, word: &str| {
            if n == 1 {
                format!("1 {word}")
            } else {
                format!("{n} {word}s")
            }
        };
        format!(
            "{} × {}",
            plural(self.rows.len(), "row"),
            plural(self.cols.len(), "column")
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Column names as the first line (CSV, TSV, Markdown, HTML).
    pub header: bool,
    /// What CSV and TSV have for NULL.
    pub null: &'static str,
    /// Table for SQL INSERT, used as given (already quoted).
    pub table: String,
    /// Whose SQL to write for SQL INSERT.
    pub dialect: Dialect,
}

/// The cells of `block` (clamped to `rs`) as text in `format`.
pub fn export(rs: &ResultSet, block: &Block, format: Format, opts: &Options, _: &OffUi) -> String {
    whole(rs, block, format, opts)
}

/// Without an [`OffUi`], so private: [`preview`] gives it only a few rows.
fn whole(rs: &ResultSet, block: &Block, format: Format, opts: &Options) -> String {
    let mut text = String::new();
    let Ok(()) = in_pieces(rs, block, format, opts, |piece| {
        text.push_str(piece);
        Ok::<_, Infallible>(())
    });
    text
}

/// Like [`export`], but hands the text over in pieces, in order, so that a big
/// export never has to be in memory as a whole. Stops at the first error of
/// `sink` and returns it.
pub fn export_to<E>(
    rs: &ResultSet,
    block: &Block,
    format: Format,
    opts: &Options,
    sink: impl FnMut(&str) -> Result<(), E>,
    _: &OffUi,
) -> Result<(), E> {
    in_pieces(rs, block, format, opts, sink)
}

fn in_pieces<E>(
    rs: &ResultSet,
    block: &Block,
    format: Format,
    opts: &Options,
    mut sink: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    let block = block.clamp(rs);
    let part = Part {
        names: rs.columns[block.cols.clone()]
            .iter()
            .map(|c| c.name.as_str())
            .collect(),
        all: &rs.rows,
        rows: block.rows,
        cols: block.cols,
    };
    let mut out = Output {
        text: String::new(),
        sink: &mut sink,
    };
    match format {
        Format::Csv => delimited(&mut out, &part, opts, ',', push_csv),
        Format::Tsv => delimited(&mut out, &part, opts, '\t', push_tsv),
        Format::Markdown => markdown(&mut out, &part, opts.header),
        Format::Json => json(&mut out, &part),
        Format::SqlInsert => sql_insert(&mut out, &part, opts),
        Format::Html => html(&mut out, &part, opts.header),
    }?;
    out.flush()
}

/// Rows that [`preview`] has at most.
pub const PREVIEW_ROWS: usize = 10;
const PREVIEW_COLUMNS: usize = 50;
const PREVIEW_CHARS: usize = 200;
const PREVIEW_BYTES: usize = 16_000;

/// The start of what [`export`] makes: at most 10 rows, 50 columns, 200
/// characters of a value and 16 kB. There is a "…" where a value, the columns
/// or the text was cut; the caller says how many rows were left out.
pub fn preview(rs: &ResultSet, block: &Block, format: Format, opts: &Options) -> String {
    let block = block.clamp(rs);
    let cut_columns = block.cols.len() > PREVIEW_COLUMNS;
    let cols = block.cols.start..block.cols.end.min(block.cols.start + PREVIEW_COLUMNS);
    let mut columns: Vec<ColumnMeta> = rs.columns[cols.clone()]
        .iter()
        .map(|column| ColumnMeta {
            name: preview_text(&column.name),
            type_name: String::new(),
            origin: None,
        })
        .collect();
    if cut_columns {
        columns.push(ColumnMeta {
            name: "…".into(),
            type_name: String::new(),
            origin: None,
        });
    }
    let rows = block.rows.take(PREVIEW_ROWS).filter_map(|row| {
        let row = rs.rows.row(row)?;
        let cells = &row[cols.start.min(row.len())..cols.end.min(row.len())];
        let mut cells: Vec<Cell> = cells.iter().map(preview_cell).collect();
        if cut_columns && cells.len() == PREVIEW_COLUMNS {
            cells.push(Cell::Text("…".into()));
        }
        Some(cells)
    });
    let part = ResultSet {
        rows: rows.collect::<Vec<_>>().into(),
        columns,
        ..ResultSet::default()
    };
    let mut text = whole(&part, &Block::all(&part), format, opts);
    if text.len() > PREVIEW_BYTES {
        const CUT: &str = "…\n";
        text.truncate(text.floor_char_boundary(PREVIEW_BYTES - CUT.len()));
        text.push_str(CUT);
    }
    text
}

fn preview_text(s: &str) -> String {
    match s.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => format!("{}…", &s[..end]),
        None => s.into(),
    }
}

fn preview_cell(cell: &Cell) -> Cell {
    match cell {
        Cell::Text(s) => Cell::Text(preview_text(s)),
        // Only its first bytes were kept. Without all of those, SQL would say
        // that it can't be exported.
        Cell::Null | Cell::Binary { .. } => cell.clone(),
    }
}

/// Rows that go to the sink in one piece.
const ROWS_PER_PIECE: usize = 1_000;

/// Rows that are worth a thread of their own.
const ROWS_PER_THREAD: usize = 25_000;

/// More than this many hardly helps: memory is what they wait for then.
const MAX_THREADS: usize = 4;

/// Pieces a thread may have ready before it waits for the sink. This is what
/// bounds the memory when the sink is slow.
const PIECES_AHEAD: usize = 2;

/// Where the text goes.
struct Output<'a, E> {
    /// What the sink did not get yet.
    text: String,
    sink: &'a mut dyn FnMut(&str) -> Result<(), E>,
}

impl<E> Output<'_, E> {
    fn flush(&mut self) -> Result<(), E> {
        (self.sink)(&self.text)?;
        self.text.clear();
        Ok(())
    }

    /// Writes all rows of `part`, each as `push_row` does it, which also gets
    /// the number of the row in the part. Many rows are divided over threads.
    fn rows(
        &mut self,
        part: &Part,
        push_row: impl Fn(&mut String, usize, &[Cell]) + Sync,
    ) -> Result<(), E> {
        let push_piece = |text: &mut String, piece: usize| {
            let start = piece * ROWS_PER_PIECE;
            let end = (start + ROWS_PER_PIECE).min(part.rows.len());
            for i in start..end {
                if let Some(row) = part.all.row(part.rows.start + i) {
                    push_row(text, i, row);
                }
            }
        };
        let threads = (part.rows.len() / ROWS_PER_THREAD).min(MAX_THREADS);
        let pieces = 0..part.rows.len().div_ceil(ROWS_PER_PIECE);
        if threads < 2 {
            for piece in pieces {
                push_piece(&mut self.text, piece);
                self.flush()?;
            }
            return Ok(());
        }

        self.flush()?;
        std::thread::scope(|scope| {
            // The threads take turns, so the pieces come back in order. When
            // the sink fails the receivers go, and that stops the threads.
            let receivers: Vec<_> = (0..threads)
                .map(|n| {
                    let (sender, receiver) = sync_channel(PIECES_AHEAD);
                    let (pieces, push_piece) = (pieces.clone(), &push_piece);
                    scope.spawn(move || {
                        for piece in pieces.skip(n).step_by(threads) {
                            let mut text = String::new();
                            push_piece(&mut text, piece);
                            if sender.send(text).is_err() {
                                return;
                            }
                        }
                    });
                    receiver
                })
                .collect();
            for piece in pieces {
                let text = receivers[piece % threads]
                    .recv()
                    .expect("writing rows does not panic");
                (self.sink)(&text)?;
            }
            Ok(())
        })
    }
}

/// What to export: a block of a result, clamped to it.
struct Part<'a> {
    names: Vec<&'a str>,
    all: &'a Rows,
    /// Which of them, in the order shown.
    rows: Range<usize>,
    /// Which cells of these rows.
    cols: Range<usize>,
}

impl Part<'_> {
    /// The cells of `row` as text, one for every column: `None` for NULL and
    /// for a cell that the row does not have.
    fn texts<'r>(&self, row: &'r [Cell]) -> impl Iterator<Item = Option<&'r str>> + use<'r> {
        self.cols.clone().map(|c| row.get(c).and_then(cell_text))
    }

    /// The cells of `row` that exist.
    fn cells<'r>(&self, row: &'r [Cell]) -> &'r [Cell] {
        &row[self.cols.start.min(row.len())..self.cols.end.min(row.len())]
    }
}

/// Writes a result that comes in parts. All parts together are what [`export`]
/// makes of the whole.
pub struct Exporter {
    format: Format,
    opts: Options,
    started: bool,
    any: bool,
}

impl Exporter {
    pub fn new(format: Format, opts: Options) -> Self {
        Self {
            format,
            opts,
            started: false,
            any: false,
        }
    }

    pub fn part(&mut self, rs: &ResultSet, off: &OffUi) -> String {
        let first = !std::mem::replace(&mut self.started, true);
        let had_rows = self.any;
        self.any |= !rs.rows.is_empty();
        if !first && matches!(self.format, Format::Csv | Format::Tsv) {
            self.opts.header = false;
        }
        let text = export(rs, &Block::all(rs), self.format, &self.opts, off);
        let (head, tail) = match self.format {
            Format::Csv | Format::Tsv | Format::SqlInsert => return text,
            Format::Markdown => {
                // The names and the line below them.
                let head = text.match_indices('\n').nth(1).map_or(0, |(i, _)| i + 1);
                return if first { text } else { text[head..].into() };
            }
            Format::Json if rs.rows.is_empty() => return String::new(),
            Format::Json => {
                let rows = &text["[\n".len()..text.len() - JSON_END.len()];
                return format!("{}{rows}", if had_rows { ",\n" } else { "[\n" });
            }
            Format::Html => {
                let empty = ResultSet {
                    columns: rs.columns.clone(),
                    ..ResultSet::default()
                };
                let frame = export(&empty, &Block::all(&empty), self.format, &self.opts, off);
                (frame.len() - HTML_END.len(), HTML_END.len())
            }
        };
        let end = text.len() - tail;
        text[if first { 0 } else { head }..end].into()
    }

    /// What comes after the last part.
    pub fn end(self) -> &'static str {
        match self.format {
            Format::Json if self.any => JSON_END,
            Format::Json => "[]\n",
            Format::Html => HTML_END,
            _ => "",
        }
    }
}

const JSON_END: &str = "\n]\n";
const HTML_END: &str = "  </tbody>\n</table>\n";

/// A row as one line of TSV, with the text of each cell as it is copied.
pub fn row_to_tsv(row: &[Cell], _: &OffUi) -> String {
    let mut line = String::new();
    for (i, cell) in row.iter().enumerate() {
        if i > 0 {
            line.push('\t');
        }
        push_tsv(&mut line, cell_text(cell).unwrap_or("NULL"));
    }
    line
}

/// `None` for NULL.
fn cell_text(cell: &Cell) -> Option<&str> {
    match cell {
        Cell::Null => None,
        Cell::Text(s) => Some(s),
        Cell::Binary { preview, .. } => Some(preview),
    }
}

fn delimited<E>(
    out: &mut Output<E>,
    part: &Part,
    opts: &Options,
    sep: char,
    push_field: impl Fn(&mut String, &str) + Sync,
) -> Result<(), E> {
    if opts.header {
        for (i, name) in part.names.iter().enumerate() {
            if i > 0 {
                out.text.push(sep);
            }
            push_field(&mut out.text, name);
        }
        out.text.push('\n');
    }
    out.rows(part, |text, _, row| {
        for (i, value) in part.texts(row).enumerate() {
            if i > 0 {
                text.push(sep);
            }
            match value {
                Some(value) => push_field(text, value),
                None => text.push_str(opts.null),
            }
        }
        text.push('\n');
    })
}

fn push_csv(out: &mut String, s: &str) {
    if contains(s, |b| {
        (b == b',') | (b == b'"') | (b == b'\n') | (b == b'\r')
    }) {
        out.push('"');
        push_escaped(out, s, |b| b == b'"', |out, _, _| out.push_str("\"\""));
        out.push('"');
    } else {
        out.push_str(s);
    }
}

fn push_tsv(out: &mut String, s: &str) {
    push_escaped(
        out,
        s,
        |b| (b == b'\t') | (b == b'\n') | (b == b'\r'),
        |out, _, _| out.push(' '),
    );
}

fn markdown<E>(out: &mut Output<E>, part: &Part, header: bool) -> Result<(), E> {
    // A Markdown table needs a header row; without names it gets empty ones.
    markdown_line(
        &mut out.text,
        part.names.iter().map(|n| header.then_some(*n)),
    );
    markdown_line(&mut out.text, part.names.iter().map(|_| Some("---")));
    out.rows(part, |text, _, row| {
        markdown_line(text, part.texts(row));
    })
}

fn markdown_line<'a>(out: &mut String, cells: impl Iterator<Item = Option<&'a str>>) {
    out.push_str("| ");
    for (i, cell) in cells.enumerate() {
        if i > 0 {
            out.push_str(" | ");
        }
        if let Some(s) = cell {
            push_markdown(out, s);
        }
    }
    out.push_str(" |\n");
}

fn push_markdown(out: &mut String, s: &str) {
    push_escaped(
        out,
        s,
        |b| (b == b'|') | (b == b'\n') | (b == b'\r'),
        |out, byte, after| match byte {
            b'|' => out.push_str("\\|"),
            // One line break: the `\n` writes it.
            b'\r' if after.starts_with('\n') => {}
            _ => out.push_str("<br>"),
        },
    );
}

/// A JSON string literal.
fn push_json(out: &mut String, s: &str) {
    out.push('"');
    push_escaped(
        out,
        s,
        |b| (b == b'"') | (b == b'\\') | (b < 0x20),
        |out, byte, _| match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            // Writing to a string cannot fail.
            _ => _ = write!(out, "\\u{byte:04x}"),
        },
    );
    out.push('"');
}

fn json<E>(out: &mut Output<E>, part: &Part) -> Result<(), E> {
    if part.rows.is_empty() {
        out.text.push_str("[]\n");
        return Ok(());
    }
    // Everything before a value is the same in each row.
    let keys: Vec<String> = part
        .names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let mut key = String::from(if i > 0 { ",\n    " } else { "    " });
            push_json(&mut key, name);
            key.push_str(": ");
            key
        })
        .collect();
    out.text.push_str("[\n");
    out.rows(part, |text, i, row| {
        text.push_str(if i > 0 { ",\n  {\n" } else { "  {\n" });
        for (key, value) in keys.iter().zip(part.texts(row)) {
            text.push_str(key);
            match value {
                Some(s) => push_json(text, s),
                None => text.push_str("null"),
            }
        }
        text.push_str("\n  }");
    })?;
    out.text.push_str("\n]\n");
    Ok(())
}

fn sql_insert<E>(out: &mut Output<E>, part: &Part, opts: &Options) -> Result<(), E> {
    let Options { table, dialect, .. } = opts;
    let columns: Vec<String> = part.names.iter().map(|n| dialect.quote_ident(n)).collect();
    let start = format!("INSERT INTO {table} ({}) VALUES (", columns.join(", "));
    out.rows(part, |text, _, row| {
        // What the row leaves out, as a comment behind it.
        let mut note = String::new();
        text.push_str(&start);
        for (i, (cell, column)) in part.cells(row).iter().zip(&columns).enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            match cell {
                Cell::Null => text.push_str("NULL"),
                Cell::Text(s) => dialect.push_string(text, s),
                // A BLOB is only written when the whole value was loaded; a
                // cut-off preview would silently store the wrong bytes.
                Cell::Binary { len, preview } if preview.ends_with('…') => {
                    note.push_str(if note.is_empty() { " -- " } else { "; " });
                    // Writing to a string cannot fail.
                    _ = write!(note, "{column}: BLOB of {len} bytes not exported");
                    text.push_str("NULL");
                }
                Cell::Binary { len: 0, .. } => text.push_str("''"),
                Cell::Binary { preview, .. } => dialect.push_binary(text, preview),
            }
        }
        text.push_str(");");
        text.push_str(&note);
        text.push('\n');
    })
}

fn push_html(out: &mut String, s: &str) {
    push_escaped(
        out,
        s,
        |b| (b == b'&') | (b == b'<') | (b == b'>') | (b == b'"'),
        |out, byte, _| {
            out.push_str(match byte {
                b'&' => "&amp;",
                b'<' => "&lt;",
                b'>' => "&gt;",
                _ => "&quot;",
            })
        },
    );
}

fn html<E>(out: &mut Output<E>, part: &Part, header: bool) -> Result<(), E> {
    out.text.push_str("<table>\n");
    if header {
        out.text.push_str("  <thead>\n    <tr>");
        for name in &part.names {
            out.text.push_str("<th>");
            push_html(&mut out.text, name);
            out.text.push_str("</th>");
        }
        out.text.push_str("</tr>\n  </thead>\n");
    }
    out.text.push_str("  <tbody>\n");
    out.rows(part, |text, _, row| {
        text.push_str("    <tr>");
        for value in part.texts(row) {
            text.push_str("<td>");
            if let Some(s) = value {
                push_html(text, s);
            }
            text.push_str("</td>");
        }
        text.push_str("</tr>\n");
    })?;
    out.text.push_str("  </tbody>\n</table>\n");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Sort;
    use crate::testing::with_off_ui;

    fn export(rs: &ResultSet, block: &Block, format: Format, opts: &Options) -> String {
        with_off_ui(|off| super::export(rs, block, format, opts, off))
    }

    fn export_to<E>(
        rs: &ResultSet,
        block: &Block,
        format: Format,
        opts: &Options,
        sink: impl FnMut(&str) -> Result<(), E>,
    ) -> Result<(), E> {
        with_off_ui(|off| super::export_to(rs, block, format, opts, sink, off))
    }

    fn descending(rows: &Rows) -> Rows {
        let sort = Sort {
            column: 0,
            descending: true,
        };
        with_off_ui(|off| rows.sorted(sort, off))
    }

    #[test]
    fn parts_give_the_same_as_the_whole() {
        let whole = rs();
        for format in Format::ALL {
            for header in [true, false] {
                for size in [0, 1, 2, 100] {
                    let opts = || Options {
                        header,
                        null: "",
                        table: "`t`".into(),
                        dialect: Dialect::MySql,
                    };
                    let part = |rows: &[Vec<Cell>]| ResultSet {
                        columns: whole.columns.clone(),
                        rows: rows.to_vec().into(),
                        ..ResultSet::default()
                    };
                    let mut exporter = Exporter::new(format, opts());
                    let mut text = String::new();
                    let rows = if size == 0 { &[] } else { &cells()[..] };
                    for rows in rows.chunks(size.max(1)) {
                        text += &with_off_ui(|off| exporter.part(&part(rows), off));
                    }
                    // The last part can be empty.
                    text += &with_off_ui(|off| exporter.part(&part(&[]), off));
                    text += exporter.end();
                    let all = part(rows);
                    let expect = export(&all, &Block::all(&all), format, &opts());
                    assert_eq!(text, expect, "{format:?} {header} {size}");
                }
            }
        }
    }

    fn cells() -> Vec<Vec<Cell>> {
        let t = |s: &str| Cell::Text(s.into());
        vec![
            vec![t("1"), t("Ada, \"the\" first"), t("a|b\nc")],
            vec![t("2"), Cell::Null, t("<x> & y")],
        ]
    }

    fn rs() -> ResultSet {
        with_rows(cells())
    }

    fn with_rows(rows: Vec<Vec<Cell>>) -> ResultSet {
        let col = |n: &str| ColumnMeta {
            name: n.into(),
            type_name: "VARCHAR".into(),
            origin: None,
        };
        ResultSet {
            columns: vec![col("id"), col("name"), col("note")],
            rows: rows.into(),
            truncated: false,
            affected_rows: 0,
            last_insert_id: None,
            elapsed: Default::default(),
        }
    }

    fn opts(header: bool) -> Options {
        Options {
            header,
            null: "",
            table: "`d`.`t`".into(),
            dialect: Dialect::MySql,
        }
    }

    fn all(format: Format) -> String {
        let rs = rs();
        export(&rs, &Block::all(&rs), format, &opts(true))
    }

    #[test]
    fn csv_quotes_when_needed() {
        assert_eq!(
            all(Format::Csv),
            "id,name,note\n1,\"Ada, \"\"the\"\" first\",\"a|b\nc\"\n2,,<x> & y\n"
        );
    }

    #[test]
    fn tsv_without_header_for_copy() {
        let block = Block {
            rows: 0..2,
            cols: 0..1,
        };
        assert_eq!(export(&rs(), &block, Format::Tsv, &opts(false)), "1\n2\n");
    }

    #[test]
    fn tsv_flattens_tabs_and_newlines() {
        let tsv = all(Format::Tsv);
        assert!(tsv.contains("\ta|b c\n"), "{tsv}");
        assert!(tsv.contains("2\t\t<x>"), "NULL is empty: {tsv}");
    }

    #[test]
    fn markdown_escapes_pipes_and_newlines() {
        let md = all(Format::Markdown);
        assert!(md.contains("| id | name | note |"), "{md}");
        assert!(md.contains("| --- | --- | --- |"), "{md}");
        assert!(md.contains("a\\|b<br>c"), "{md}");
    }

    #[test]
    fn json_is_array_of_objects() {
        let v: serde_json::Value = serde_json::from_str(&all(Format::Json)).unwrap();
        assert_eq!(
            v,
            serde_json::json!([
                {"id": "1", "name": "Ada, \"the\" first", "note": "a|b\nc"},
                {"id": "2", "name": null, "note": "<x> & y"}
            ])
        );
        // Column order is kept.
        assert!(all(Format::Json).find("\"id\"") < all(Format::Json).find("\"note\""));
    }

    #[test]
    fn sql_insert_per_row() {
        let sql = all(Format::SqlInsert);
        let lines: Vec<&str> = sql.lines().collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[1],
            "INSERT INTO `d`.`t` (`id`, `name`, `note`) VALUES ('2', NULL, '<x> & y');"
        );
        assert!(lines[0].contains("'a|b\\nc'"), "{}", lines[0]);
    }

    #[test]
    fn sql_insert_writes_blobs_as_hex_or_leaves_them_out() {
        let mut cells = cells();
        cells[0][1] = Cell::Binary {
            len: 4,
            preview: "0xDEADBEEF".into(),
        };
        cells[1][1] = Cell::Binary {
            len: 100,
            preview: "0x0102…".into(),
        };
        let rs = with_rows(cells);
        let sql = export(&rs, &Block::all(&rs), Format::SqlInsert, &opts(true));
        let lines: Vec<&str> = sql.lines().collect();
        assert!(
            lines[0].contains("VALUES ('1', 0xDEADBEEF, "),
            "{}",
            lines[0]
        );
        assert!(lines[1].contains("VALUES ('2', NULL, "), "{}", lines[1]);
        assert!(
            lines[1].ends_with("; -- `name`: BLOB of 100 bytes not exported"),
            "{}",
            lines[1]
        );
    }

    #[test]
    fn sql_insert_follows_the_dialect() {
        let mut cells = cells();
        cells[0][1] = Cell::Binary {
            len: 2,
            preview: "0xDEAD".into(),
        };
        cells[0][2] = Cell::Text("it's\nC:\\".into());
        cells[1][1] = Cell::Binary {
            len: 0,
            preview: "0x".into(),
        };
        let rs = with_rows(cells);
        let opts = Options {
            header: true,
            null: "",
            table: "\"s\".\"t\"".into(),
            dialect: Dialect::Postgres,
        };
        assert_eq!(
            export(&rs, &Block::all(&rs), Format::SqlInsert, &opts),
            concat!(
                r#"INSERT INTO "s"."t" ("id", "name", "note") VALUES ('1', E'\\xDEAD'::bytea, E'it''s"#,
                "\n",
                r"C:\\');",
                "\n",
                r#"INSERT INTO "s"."t" ("id", "name", "note") VALUES ('2', '', '<x> & y');"#,
                "\n",
            )
        );
    }

    #[test]
    fn html_escapes() {
        let html = all(Format::Html);
        assert!(html.contains("<th>id</th>"), "{html}");
        assert!(html.contains("<td>&lt;x&gt; &amp; y</td>"), "{html}");
        assert!(html.contains("<td></td>"), "{html}");
    }

    #[test]
    fn header_can_be_left_out() {
        let rs = rs();
        let csv = export(&rs, &Block::all(&rs), Format::Csv, &opts(false));
        assert!(csv.starts_with("1,"), "{csv}");
    }

    #[test]
    fn block_spanning_any_direction() {
        assert_eq!(
            Block::spanning((3, 2), (1, 0)),
            Block {
                rows: 1..4,
                cols: 0..3
            }
        );
        assert!(Block::spanning((3, 2), (1, 0)).contains(2, 1));
        assert!(!Block::spanning((3, 2), (1, 0)).contains(4, 1));
    }

    #[test]
    fn block_clamps_to_result() {
        let block = Block {
            rows: 0..10,
            cols: 1..9,
        };
        assert_eq!(
            block.clamp(&rs()),
            Block {
                rows: 0..2,
                cols: 1..3
            }
        );
        assert_eq!(block.clamp(&rs()).size_label(), "2 rows × 2 columns");
    }

    /// Every kind of line break is one `<br>`, wherever it is in the text.
    #[test]
    fn markdown_writes_each_line_break_once() {
        let mut cells = cells();
        cells[0][2] = Cell::Text("\r\na\rb\n\nc\r\r\n|é\r".into());
        let rs = with_rows(cells);
        let md = export(
            &rs,
            &Block {
                rows: 0..1,
                cols: 2..3,
            },
            Format::Markdown,
            &opts(false),
        );
        assert_eq!(
            md,
            "|  |\n| --- |\n| <br>a<br>b<br><br>c<br><br>\\|é<br> |\n"
        );
    }

    /// Special characters around the places where long text is cut into
    /// pieces to look at, next to characters of more than one byte.
    #[test]
    fn long_text_is_escaped_everywhere() {
        for at in 0..70 {
            let value = format!("{}\"é{}", "x".repeat(at), "漢".repeat(20));
            let mut cells = cells();
            cells[0][0] = Cell::Text(value.clone());
            let rs = with_rows(cells);
            let block = Block {
                rows: 0..1,
                cols: 0..1,
            };
            let text = |format| export(&rs, &block, format, &opts(false));
            assert_eq!(
                text(Format::Csv),
                format!("\"{}\"\n", value.replace('"', "\"\""))
            );
            assert_eq!(
                text(Format::Html),
                format!(
                    "<table>\n  <tbody>\n    <tr><td>{}</td></tr>\n  </tbody>\n</table>\n",
                    value.replace('"', "&quot;")
                )
            );
            let json: serde_json::Value = serde_json::from_str(&text(Format::Json)).unwrap();
            assert_eq!(json[0]["id"], value);
        }
    }

    #[test]
    fn rows_with_missing_cells_keep_their_columns() {
        let mut cells = cells();
        cells[1].truncate(1);
        let rs = with_rows(cells);
        let text = |format| export(&rs, &Block::all(&rs), format, &opts(false));
        assert!(text(Format::Csv).ends_with("\n2,,\n"));
        assert!(text(Format::Markdown).ends_with("\n| 2 |  |  |\n"));
        assert!(text(Format::Json).ends_with(
            "  {\n    \"id\": \"2\",\n    \"name\": null,\n    \"note\": null\n  }\n]\n"
        ));
    }

    /// Many rows are divided over threads: none may get lost, doubled or
    /// moved, whatever is left over after dividing them.
    #[test]
    fn many_rows_stay_complete_and_in_order() {
        for n in [
            ROWS_PER_THREAD * 2 - 1,
            ROWS_PER_THREAD * 2,
            ROWS_PER_THREAD * 3 + 1,
            ROWS_PER_THREAD * (MAX_THREADS + 1) + 3,
        ] {
            let rs = with_rows(
                (0..n)
                    .map(|i| vec![Cell::Text(i.to_string()), Cell::Null])
                    .collect(),
            );
            let text = |format| export(&rs, &Block::all(&rs), format, &opts(false));
            let csv: String = (0..n).map(|i| format!("{i},,\n")).collect();
            assert!(text(Format::Csv) == csv, "{n} rows");
            let json: Vec<serde_json::Value> = serde_json::from_str(&text(Format::Json)).unwrap();
            assert_eq!(json.len(), n);
            assert!((0..n).all(|i| json[i]["id"].as_str() == Some(&*i.to_string())));
            for format in Format::ALL {
                // The same line as when the row is exported alone, once.
                let row = |r: usize| {
                    let block = Block {
                        rows: r..r + 1,
                        cols: 0..3,
                    };
                    export(&rs, &block, format, &opts(false))
                };
                let all = text(format);
                for r in [0, n / 2, n - 1] {
                    let row = row(r);
                    let line = row.lines().find(|l| l.contains(&r.to_string())).unwrap();
                    assert_eq!(
                        all.lines().filter(|l| *l == line).count(),
                        1,
                        "{format:?} {r}"
                    );
                }
            }
        }
    }

    /// By one thread and by more, and also a part of the rows.
    #[test]
    fn sorted_rows_are_written_in_the_order_shown() {
        for n in [10, ROWS_PER_THREAD * 3 + 1] {
            let mut rs = with_rows((0..n).map(|i| vec![Cell::Text(i.to_string())]).collect());
            rs.rows = descending(&rs.rows);
            for rows in [0..n, 1..n - 2] {
                let expect: String = rows.clone().map(|i| format!("{}\n", n - 1 - i)).collect();
                let block = Block { rows, cols: 0..1 };
                let csv = export(&rs, &block, Format::Csv, &opts(false));
                assert!(csv == expect, "{n} rows");
            }
        }
    }

    #[test]
    fn null_can_have_a_text_of_its_own() {
        let opts = Options {
            null: "NULL",
            ..opts(false)
        };
        let rs = rs();
        let tsv = export(&rs, &Block::all(&rs), Format::Tsv, &opts);
        assert!(tsv.ends_with("\n2\tNULL\t<x> & y\n"), "{tsv}");
    }

    /// The rows are alike, so every piece has to be about the same share.
    #[test]
    fn a_big_export_comes_in_small_pieces() {
        for n in [ROWS_PER_THREAD, ROWS_PER_THREAD * MAX_THREADS] {
            let rs = with_rows(vec![cells()[0].clone(); n]);
            for format in Format::ALL {
                let (mut text, mut longest) = (String::new(), 0);
                let done = export_to(&rs, &Block::all(&rs), format, &opts(true), |piece| {
                    text.push_str(piece);
                    longest = longest.max(piece.len());
                    Ok::<_, ()>(())
                });
                assert_eq!(done, Ok(()));
                assert!(text == export(&rs, &Block::all(&rs), format, &opts(true)));
                assert!(longest < text.len() / 20, "{format:?}: {longest}");
            }
        }
    }

    #[test]
    fn an_export_stops_when_its_text_cannot_be_written() {
        for n in [ROWS_PER_THREAD, ROWS_PER_THREAD * MAX_THREADS] {
            let rs = with_rows(vec![cells()[0].clone(); n]);
            for format in Format::ALL {
                let mut pieces = 0;
                let done = export_to(&rs, &Block::all(&rs), format, &opts(true), |_| {
                    pieces += 1;
                    if pieces == 3 { Err("full") } else { Ok(()) }
                });
                assert_eq!((done, pieces), (Err("full"), 3), "{format:?}");
            }
        }
    }

    /// What the preview may have at most.
    const PREVIEW: usize = 16_000;

    #[test]
    fn preview_is_bounded() {
        let long = "é".repeat(10_000);
        let rs = |rows, columns, value: &str| ResultSet {
            columns: vec![rs().columns.remove(0); columns],
            rows: vec![vec![Cell::Text(value.into()); columns]; rows].into(),
            ..ResultSet::default()
        };
        // Too much of everything, and of one thing at a time.
        for (rows, columns, value) in [
            (11, 60, long.as_str()),
            (10_000, 1, "a"),
            (1, 1_000, "a"),
            (1, 1, &long),
        ] {
            let rs = rs(rows, columns, value);
            for format in Format::ALL {
                let text = preview(&rs, &Block::all(&rs), format, &opts(true));
                let what = format!("{format:?} {rows} × {columns}");
                assert!(text.len() <= PREVIEW, "{what}: {}", text.len());
                let cut = columns > 1 || value.len() > 1;
                assert_eq!(text.contains('…'), cut, "{what}");
                assert!(text.ends_with('\n'), "{what}");
            }
        }
        let one = rs(1, 1, &long);
        let csv = preview(&one, &Block::all(&one), Format::Csv, &opts(false));
        assert_eq!(csv, format!("{}…\n", "é".repeat(200)));
        let wide = rs(1, 51, "a");
        let csv = preview(&wide, &Block::all(&wide), Format::Csv, &opts(false));
        assert_eq!(csv, "a,".repeat(50) + "…\n");
        let tall = rs(11, 1, "a");
        let csv = preview(&tall, &Block::all(&tall), Format::Csv, &opts(false));
        assert_eq!(csv, "a\n".repeat(10));
    }

    #[test]
    fn preview_of_a_small_block_is_the_export() {
        let mut cells = cells();
        // One that is just not cut, and a row that lacks a cell.
        cells[1][1] = Cell::Text("é".repeat(200));
        cells.push(vec![Cell::Binary {
            len: 100,
            preview: "0x0102…".into(),
        }]);
        let mut rs = with_rows(cells);
        rs.rows = descending(&rs.rows);
        for format in Format::ALL {
            for header in [true, false] {
                for block in [
                    Block::all(&rs),
                    Block::spanning((1, 1), (2, 2)),
                    Block::spanning((2, 0), (9, 9)),
                    Block::spanning((3, 0), (3, 1)),
                ] {
                    let expect = export(&rs, &block, format, &opts(header));
                    let shown = preview(&rs, &block, format, &opts(header));
                    assert_eq!(shown, expect, "{format:?} {header} {block:?}");
                }
            }
        }
    }

    #[test]
    fn a_row_is_copied_on_one_line() {
        let row = [
            Cell::Text("a\tb\r\nc".into()),
            Cell::Null,
            Cell::Binary {
                len: 1,
                preview: "0xFF".into(),
            },
        ];
        let line = |row: &[Cell]| with_off_ui(|off| row_to_tsv(row, off));
        assert_eq!(line(&row), "a b  c\tNULL\t0xFF");
        assert_eq!(line(&[]), "");
    }

    #[test]
    fn an_export_without_rows_is_still_valid() {
        let rs = with_rows(Vec::new());
        let text = |format| export(&rs, &Block::all(&rs), format, &opts(true));
        assert_eq!(text(Format::Csv), "id,name,note\n");
        assert_eq!(text(Format::Json), "[]\n");
        assert_eq!(text(Format::SqlInsert), "");
        assert!(text(Format::Html).ends_with("  <tbody>\n  </tbody>\n</table>\n"));
    }

    #[test]
    fn json_strings_match_serde_json() {
        for s in [
            "plain",
            "quote \" and \\ back",
            "lines\n\r\ttab",
            "\u{1}\u{1f}",
            "é 漢 🦀",
        ] {
            let mut out = String::new();
            push_json(&mut out, s);
            assert_eq!(out, serde_json::to_string(s).unwrap(), "{s:?}");
        }
    }
}
