//! Turns (part of) a result into text: CSV, TSV, Markdown, JSON, SQL INSERT
//! statements or an HTML table.

use std::ops::Range;

use crate::domain::{Cell, Dialect, EditValue, ResultSet};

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

#[derive(Clone, Debug)]
pub struct Options {
    /// Column names as the first line (CSV, TSV, Markdown, HTML).
    pub header: bool,
    /// Table for SQL INSERT, used as given (already quoted).
    pub table: String,
    /// Whose SQL to write for SQL INSERT.
    pub dialect: Dialect,
}

/// The cells of `block` (clamped to `rs`) as text in `format`.
pub fn export(rs: &ResultSet, block: &Block, format: Format, opts: &Options) -> String {
    let block = block.clamp(rs);
    let names: Vec<&str> = rs.columns[block.cols.clone()]
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    let rows: Vec<Vec<Option<&str>>> = rs.rows[block.rows.clone()]
        .iter()
        .map(|row| {
            block
                .cols
                .clone()
                .map(|c| row.get(c).and_then(cell_text))
                .collect()
        })
        .collect();
    match format {
        Format::Csv => delimited(&names, &rows, opts.header, ",", csv_field),
        Format::Tsv => delimited(&names, &rows, opts.header, "\t", |s| {
            s.replace(['\t', '\n', '\r'], " ")
        }),
        Format::Markdown => markdown(&names, &rows, opts.header),
        Format::Json => json(&names, &rows),
        Format::SqlInsert => {
            let cells: Vec<&[Cell]> = rs.rows[block.rows.clone()]
                .iter()
                .map(|row| &row[block.cols.start.min(row.len())..block.cols.end.min(row.len())])
                .collect();
            sql_insert(&names, &cells, opts)
        }
        Format::Html => html(&names, &rows, opts.header),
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

    pub fn part(&mut self, rs: &ResultSet) -> String {
        let first = !std::mem::replace(&mut self.started, true);
        let had_rows = self.any;
        self.any |= !rs.rows.is_empty();
        if !first && matches!(self.format, Format::Csv | Format::Tsv) {
            self.opts.header = false;
        }
        let text = export(rs, &Block::all(rs), self.format, &self.opts);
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
                let frame = export(&empty, &Block::all(&empty), self.format, &self.opts);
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

/// `None` for NULL.
fn cell_text(cell: &Cell) -> Option<&str> {
    match cell {
        Cell::Null => None,
        Cell::Text(s) => Some(s),
        Cell::Binary { preview, .. } => Some(preview),
    }
}

fn delimited(
    names: &[&str],
    rows: &[Vec<Option<&str>>],
    header: bool,
    sep: &str,
    field: impl Fn(&str) -> String,
) -> String {
    let mut out = String::new();
    let mut line = |cells: Vec<String>| {
        out.push_str(&cells.join(sep));
        out.push('\n');
    };
    if header {
        line(names.iter().map(|n| field(n)).collect());
    }
    for row in rows {
        line(
            row.iter()
                .map(|v| v.map(&field).unwrap_or_default())
                .collect(),
        );
    }
    out
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn markdown(names: &[&str], rows: &[Vec<Option<&str>>], header: bool) -> String {
    let field = |s: &str| {
        s.replace('|', "\\|")
            .replace("\r\n", "<br>")
            .replace(['\n', '\r'], "<br>")
    };
    let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
    // A Markdown table needs a header row; without names it gets empty ones.
    let head: Vec<String> = if header {
        names.iter().map(|n| field(n)).collect()
    } else {
        vec![String::new(); names.len()]
    };
    let mut out = line(head);
    out.push_str(&line(vec!["---".into(); names.len()]));
    for row in rows {
        out.push_str(&line(
            row.iter()
                .map(|v| v.map(field).unwrap_or_default())
                .collect(),
        ));
    }
    out
}

/// A JSON string literal.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json(names: &[&str], rows: &[Vec<Option<&str>>]) -> String {
    let quote = json_string;
    let objects: Vec<String> = rows
        .iter()
        .map(|row| {
            let fields: Vec<String> = names
                .iter()
                .zip(row)
                .map(|(n, v)| {
                    let value = v.map(quote).unwrap_or_else(|| "null".into());
                    format!("    {}: {value}", quote(n))
                })
                .collect();
            format!("  {{\n{}\n  }}", fields.join(",\n"))
        })
        .collect();
    if objects.is_empty() {
        "[]\n".into()
    } else {
        format!("[\n{}\n]\n", objects.join(",\n"))
    }
}

fn sql_insert(names: &[&str], rows: &[&[Cell]], opts: &Options) -> String {
    let Options { table, dialect, .. } = opts;
    let columns = names
        .iter()
        .map(|n| dialect.quote_ident(n))
        .collect::<Vec<_>>()
        .join(", ");
    rows.iter()
        .map(|row| {
            // A BLOB is only written when the whole value was loaded; a cut-off
            // preview would silently store the wrong bytes.
            let mut skipped = Vec::new();
            let values = row
                .iter()
                .zip(names)
                .map(|(cell, name)| match cell {
                    Cell::Null => "NULL".to_string(),
                    Cell::Text(s) => dialect.literal(&EditValue::Text(s.clone())),
                    Cell::Binary { len, preview } if preview.ends_with('…') => {
                        skipped.push(format!(
                            "{}: BLOB of {len} bytes not exported",
                            dialect.quote_ident(name)
                        ));
                        "NULL".to_string()
                    }
                    Cell::Binary { len: 0, .. } => "''".to_string(),
                    Cell::Binary { preview, .. } => dialect.binary_literal(preview),
                })
                .collect::<Vec<_>>()
                .join(", ");
            let note = if skipped.is_empty() {
                String::new()
            } else {
                format!(" -- {}", skipped.join("; "))
            };
            format!("INSERT INTO {table} ({columns}) VALUES ({values});{note}\n")
        })
        .collect()
}

fn html(names: &[&str], rows: &[Vec<Option<&str>>], header: bool) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let mut out = String::from("<table>\n");
    if header {
        out.push_str("  <thead>\n    <tr>");
        for n in names {
            out.push_str(&format!("<th>{}</th>", esc(n)));
        }
        out.push_str("</tr>\n  </thead>\n");
    }
    out.push_str("  <tbody>\n");
    for row in rows {
        out.push_str("    <tr>");
        for v in row {
            out.push_str(&format!("<td>{}</td>", v.map(esc).unwrap_or_default()));
        }
        out.push_str("</tr>\n");
    }
    out.push_str("  </tbody>\n</table>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ColumnMeta;

    #[test]
    fn parts_give_the_same_as_the_whole() {
        let whole = rs();
        for format in Format::ALL {
            for header in [true, false] {
                for size in [0, 1, 2, 100] {
                    let opts = || Options {
                        header,
                        table: "`t`".into(),
                        dialect: Dialect::MySql,
                    };
                    let part = |rows: &[Vec<Cell>]| ResultSet {
                        columns: whole.columns.clone(),
                        rows: rows.to_vec(),
                        ..ResultSet::default()
                    };
                    let mut exporter = Exporter::new(format, opts());
                    let mut text = String::new();
                    let rows = if size == 0 { &[] } else { &whole.rows[..] };
                    for rows in rows.chunks(size.max(1)) {
                        text += &exporter.part(&part(rows));
                    }
                    // The last part can be empty.
                    text += &exporter.part(&part(&[]));
                    text += exporter.end();
                    let all = part(rows);
                    let expect = export(&all, &Block::all(&all), format, &opts());
                    assert_eq!(text, expect, "{format:?} {header} {size}");
                }
            }
        }
    }

    fn rs() -> ResultSet {
        let col = |n: &str| ColumnMeta {
            name: n.into(),
            type_name: "VARCHAR".into(),
            origin: None,
        };
        let t = |s: &str| Cell::Text(s.into());
        ResultSet {
            columns: vec![col("id"), col("name"), col("note")],
            rows: vec![
                vec![t("1"), t("Ada, \"the\" first"), t("a|b\nc")],
                vec![t("2"), Cell::Null, t("<x> & y")],
            ],
            truncated: false,
            affected_rows: 0,
            last_insert_id: None,
            elapsed: Default::default(),
        }
    }

    fn opts(header: bool) -> Options {
        Options {
            header,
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
        let mut rs = rs();
        rs.rows[0][1] = Cell::Binary {
            len: 4,
            preview: "0xDEADBEEF".into(),
        };
        rs.rows[1][1] = Cell::Binary {
            len: 100,
            preview: "0x0102…".into(),
        };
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
        let mut rs = rs();
        rs.rows[0][1] = Cell::Binary {
            len: 2,
            preview: "0xDEAD".into(),
        };
        rs.rows[0][2] = Cell::Text("it's\nC:\\".into());
        rs.rows[1][1] = Cell::Binary {
            len: 0,
            preview: "0x".into(),
        };
        let opts = Options {
            header: true,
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

    #[test]
    fn json_strings_match_serde_json() {
        for s in [
            "plain",
            "quote \" and \\ back",
            "lines\n\r\ttab",
            "\u{1}\u{1f}",
            "é 漢 🦀",
        ] {
            assert_eq!(json_string(s), serde_json::to_string(s).unwrap(), "{s:?}");
        }
    }
}
