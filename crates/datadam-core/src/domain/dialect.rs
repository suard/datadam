//! What differs between SQL dialects in the text Datadam writes: quoting,
//! literals and the statements for row edits. Plain string work, no driver;
//! the adapters, the export and the editors all use it.

use super::DriverKind;
use super::edit::{EditValue, RowEdit, RowKey};
use super::escape::{contains, push_escaped};
use super::sql;

/// The SQL a server speaks. There is deliberately no default: whoever writes
/// or reads SQL has to know whose it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// MySQL and MariaDB.
    MySql,
    Postgres,
}

impl DriverKind {
    pub fn dialect(self) -> Dialect {
        match self {
            DriverKind::MySql | DriverKind::MariaDb => Dialect::MySql,
            DriverKind::Postgres => Dialect::Postgres,
        }
    }
}

impl Dialect {
    /// Quotes an identifier (escaping quotes inside it).
    pub fn quote_ident(self, ident: &str) -> String {
        match self {
            Dialect::MySql => format!("`{}`", ident.replace('`', "``")),
            Dialect::Postgres => format!("\"{}\"", ident.replace('"', "\"\"")),
        }
    }

    pub fn table_ref(self, database: &str, table: &str) -> String {
        format!("{}.{}", self.quote_ident(database), self.quote_ident(table))
    }

    /// The query for the rows of a table. `filter` and `order_by` are what the
    /// user wrote behind `WHERE` and `ORDER BY`, and can be empty.
    pub fn select_table(
        self,
        database: &str,
        table: &str,
        filter: &str,
        order_by: &str,
        limit: usize,
    ) -> String {
        let mut sql = format!("SELECT * FROM {}", self.table_ref(database, table));
        // What ends a clause: a comment up to the end of the line would else
        // swallow the next one.
        let mut end = " ";
        for (keyword, text) in [("WHERE", filter.trim()), ("ORDER BY", order_by.trim())] {
            if !text.is_empty() {
                sql += &format!("{end}{keyword} {text}");
                end = if sql::ends_in_line_comment(self, text) {
                    "\n"
                } else {
                    " "
                };
            }
        }
        sql + &format!("{end}LIMIT {limit}")
    }

    /// A string literal, or `NULL`. It only shows SQL to the user, or goes into
    /// a file.
    pub fn literal(self, v: &EditValue) -> String {
        match v {
            EditValue::Null => "NULL".into(),
            EditValue::Text(s) => {
                let mut out = String::with_capacity(s.len() + 2);
                self.push_string(&mut out, s);
                out
            }
        }
    }

    /// Appends the string literal for `s`, as [`Self::literal`] writes it.
    pub fn push_string(self, out: &mut String, s: &str) {
        match self {
            Dialect::MySql => push_mysql_string(out, s),
            Dialect::Postgres => push_postgres_string(out, s, false),
        }
    }

    /// Appends a whole binary value from its `0x…` preview. For PostgreSQL an escape
    /// string, which means the same whatever `standard_conforming_strings` is.
    pub fn push_binary(self, out: &mut String, preview: &str) {
        match self {
            Dialect::MySql => out.push_str(preview),
            Dialect::Postgres => {
                out.push_str("E'\\\\x");
                out.push_str(preview.strip_prefix("0x").unwrap_or(preview));
                out.push_str("'::bytea");
            }
        }
    }

    /// `` `a` = ? AND `b` = ? `` (`"a" = $1 AND "b" = $2`) and the key values
    /// that go with it.
    pub fn key_parts(self, key: &RowKey) -> (String, Vec<EditValue>) {
        self.with_params(|value| self.key_condition(key, value))
    }

    /// A WHERE condition matching exactly this key, values included. It is one
    /// line, also with a value of more: it can go in a field that has only one.
    /// The PostgreSQL adapter executes it.
    pub fn key_filter(self, key: &RowKey) -> String {
        self.key_condition(key, &mut |v| match (self, v) {
            (Dialect::Postgres, EditValue::Text(s)) => {
                let mut out = String::with_capacity(s.len() + 2);
                push_postgres_string(&mut out, s, true);
                out
            }
            _ => self.literal(v),
        })
    }

    /// The SQL for a row edit, with placeholders, and the values that go
    /// with them in order.
    pub fn edit_sql(self, edit: &RowEdit) -> (String, Vec<EditValue>) {
        self.with_params(|value| self.write_edit(edit, value))
    }

    /// The SQL of a row edit with the values filled in, for display only.
    pub fn preview_sql(self, edit: &RowEdit) -> String {
        self.write_edit(edit, &mut |v| self.literal(v))
    }

    /// Lets `write` build SQL with a placeholder for every value, and
    /// collects those values in the order they were written.
    fn with_params(self, write: impl FnOnce(WriteValue<'_>) -> String) -> (String, Vec<EditValue>) {
        let mut params = Vec::new();
        let sql = write(&mut |v| {
            params.push(v.clone());
            match self {
                Dialect::MySql => "?".into(),
                Dialect::Postgres => format!("${}", params.len()),
            }
        });
        (sql, params)
    }

    fn key_condition(self, key: &RowKey, value: WriteValue<'_>) -> String {
        key.0
            .iter()
            .map(|(c, v)| {
                let v = value(&EditValue::Text(v.clone()));
                format!("{} = {v}", self.quote_ident(c))
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    }

    fn write_edit(self, edit: &RowEdit, value: WriteValue<'_>) -> String {
        // PostgreSQL has no LIMIT here; its adapter checks the row count.
        let one_row = match self {
            Dialect::MySql => " LIMIT 1",
            Dialect::Postgres => "",
        };
        match edit {
            RowEdit::Update {
                database,
                table,
                key,
                set,
            } => {
                // Before the key: placeholders are numbered as they appear.
                let assignments = set
                    .iter()
                    .map(|(c, v)| format!("{} = {}", self.quote_ident(c), value(v)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let cond = self.key_condition(key, value);
                format!(
                    "UPDATE {} SET {assignments} WHERE {cond}{one_row}",
                    self.table_ref(database, table)
                )
            }
            RowEdit::Insert {
                database,
                table,
                values,
            } => {
                let table = self.table_ref(database, table);
                if values.is_empty() && self == Dialect::Postgres {
                    return format!("INSERT INTO {table} DEFAULT VALUES");
                }
                let columns = values
                    .iter()
                    .map(|(c, _)| self.quote_ident(c))
                    .collect::<Vec<_>>()
                    .join(", ");
                let values = values
                    .iter()
                    .map(|(_, v)| value(v))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("INSERT INTO {table} ({columns}) VALUES ({values})")
            }
            RowEdit::Delete {
                database,
                table,
                key,
            } => {
                let cond = self.key_condition(key, value);
                format!(
                    "DELETE FROM {} WHERE {cond}{one_row}",
                    self.table_ref(database, table)
                )
            }
        }
    }
}

/// How a statement writes a value: as a placeholder or as a literal.
type WriteValue<'a> = &'a mut dyn FnMut(&EditValue) -> String;

fn push_mysql_string(out: &mut String, s: &str) {
    out.push('\'');
    push_escaped(
        out,
        s,
        |b| (b == b'\\') | (b == b'\'') | (b == b'\n') | (b == b'\r') | (b == b'\t') | (b == b'\0'),
        |out, byte, _| {
            out.push_str(match byte {
                b'\\' => "\\\\",
                b'\'' => "\\'",
                b'\n' => "\\n",
                b'\r' => "\\r",
                b'\t' => "\\t",
                _ => "\\0",
            })
        },
    );
    out.push('\'');
}

/// A plain string reads backslashes as they are only while the server's
/// `standard_conforming_strings` is on; an `E` string always escapes them.
/// So a value with a backslash gets an `E` string, and either is safe with
/// any setting. With `one_line` a line break is escaped too.
fn push_postgres_string(out: &mut String, s: &str, one_line: bool) {
    let is_break = move |b: u8| one_line & ((b == b'\n') | (b == b'\r'));
    if contains(s, |b| (b == b'\\') | is_break(b)) {
        out.push('E');
    }
    out.push('\'');
    push_escaped(
        out,
        s,
        |b| (b == b'\\') | (b == b'\'') | is_break(b),
        |out, byte, _| {
            out.push_str(match byte {
                b'\\' => "\\\\",
                b'\n' => "\\n",
                b'\r' => "\\r",
                _ => "''",
            })
        },
    );
    out.push('\'');
}

#[cfg(test)]
mod tests {
    use super::Dialect::{MySql, Postgres};
    use super::*;

    // The MySQL tests from before there were dialects call these.
    fn quote_ident(ident: &str) -> String {
        MySql.quote_ident(ident)
    }

    fn edit_sql(edit: &RowEdit) -> (String, Vec<EditValue>) {
        MySql.edit_sql(edit)
    }

    fn preview_sql(edit: &RowEdit) -> String {
        MySql.preview_sql(edit)
    }

    fn text(s: &str) -> EditValue {
        EditValue::Text(s.into())
    }

    fn key(pairs: &[(&str, &str)]) -> RowKey {
        RowKey(
            pairs
                .iter()
                .map(|(c, v)| (c.to_string(), v.to_string()))
                .collect(),
        )
    }

    #[test]
    fn edit_sql_update_uses_all_key_columns() {
        let edit = RowEdit::Update {
            database: "d".into(),
            table: "t".into(),
            key: key(&[("k1", "1"), ("k2", "x")]),
            set: vec![("a".into(), EditValue::Null)],
        };
        let (sql, params) = edit_sql(&edit);
        assert_eq!(
            sql,
            "UPDATE `d`.`t` SET `a` = ? WHERE `k1` = ? AND `k2` = ? LIMIT 1"
        );
        assert_eq!(
            params,
            [
                EditValue::Null,
                EditValue::Text("1".into()),
                EditValue::Text("x".into())
            ]
        );
    }

    #[test]
    fn edit_sql_insert_empty_uses_empty_values() {
        let edit = RowEdit::Insert {
            database: "d".into(),
            table: "t".into(),
            values: vec![],
        };
        assert_eq!(edit_sql(&edit).0, "INSERT INTO `d`.`t` () VALUES ()");
    }

    #[test]
    fn edit_sql_delete_is_limited_to_one_row() {
        let edit = RowEdit::Delete {
            database: "d".into(),
            table: "t".into(),
            key: key(&[("id", "42")]),
        };
        assert_eq!(
            edit_sql(&edit).0,
            "DELETE FROM `d`.`t` WHERE `id` = ? LIMIT 1"
        );
    }

    #[test]
    fn preview_escapes_quotes() {
        let edit = RowEdit::Update {
            database: "d".into(),
            table: "we?rd".into(),
            key: key(&[("id", "7")]),
            set: vec![("name".into(), EditValue::Text("O'Brien\\".into()))],
        };
        assert_eq!(
            preview_sql(&edit),
            "UPDATE `d`.`we?rd` SET `name` = 'O\\'Brien\\\\' WHERE `id` = '7' LIMIT 1"
        );
    }

    #[test]
    fn quotes_identifiers() {
        assert_eq!(quote_ident("users"), "`users`");
        assert_eq!(quote_ident("we`ird"), "`we``ird`");
    }

    #[test]
    fn a_driver_has_its_dialect() {
        assert_eq!(DriverKind::MySql.dialect(), MySql);
        assert_eq!(DriverKind::MariaDb.dialect(), MySql);
        assert_eq!(DriverKind::Postgres.dialect(), Postgres);
    }

    #[test]
    fn table_refs_quote_both_names() {
        assert_eq!(MySql.table_ref("d`b", "t"), "`d``b`.`t`");
        assert_eq!(Postgres.table_ref("s\"x", "t`y"), "\"s\"\"x\".\"t`y\"");
    }

    #[test]
    fn mysql_literals_escape_with_backslashes() {
        assert_eq!(MySql.literal(&EditValue::Null), "NULL");
        assert_eq!(
            MySql.literal(&text("a'b\\c\nd\re\tf\0")),
            r"'a\'b\\c\nd\re\tf\0'"
        );
    }

    /// The PostgreSQL adapter executes these, so they are what keeps a value
    /// from becoming SQL.
    #[test]
    fn postgres_literals_cannot_be_broken_out_of() {
        for (value, sql) in [
            ("", "''"),
            ("plain", "'plain'"),
            ("O'Brien", "'O''Brien'"),
            ("' OR 1=1 --", "''' OR 1=1 --'"),
            // With a backslash the string must read the same whether or not
            // standard_conforming_strings is on.
            (r"C:\tmp", r"E'C:\\tmp'"),
            (r"\", r"E'\\'"),
            (r"\'", r"E'\\'''"),
            (r"'\", r"E'''\\'"),
            (r"\' OR 1=1 --", r"E'\\'' OR 1=1 --'"),
            (r"\\''", r"E'\\\\'''''"),
            ("line\n\ttab", "'line\n\ttab'"),
            ("$$ é 漢", "'$$ é 漢'"),
        ] {
            assert_eq!(Postgres.literal(&text(value)), sql, "{value:?}");
        }
        assert_eq!(Postgres.literal(&EditValue::Null), "NULL");
    }

    #[test]
    fn key_filters_quote_names_and_values() {
        let k = key(&[("a\"b`c", r"x'\"), ("n", "1")]);
        assert_eq!(
            Postgres.key_filter(&k),
            r#""a""b`c" = E'x''\\' AND "n" = '1'"#
        );
        assert_eq!(MySql.key_filter(&k), r#"`a"b``c` = 'x\'\\' AND `n` = '1'"#);
    }

    #[test]
    fn a_key_filter_is_one_line() {
        let k = key(&[("a", "one\r\ntwo's"), ("b", "x")]);
        assert_eq!(
            Postgres.key_filter(&k),
            r#""a" = E'one\r\ntwo''s' AND "b" = 'x'"#
        );
        assert_eq!(MySql.key_filter(&k), r"`a` = 'one\r\ntwo\'s' AND `b` = 'x'");
    }

    #[test]
    fn a_comment_ends_with_its_clause() {
        let sql = |dialect: Dialect, filter, order| {
            let sql = dialect.select_table("s", "t", filter, order, 5);
            let start = format!("SELECT * FROM {}", dialect.table_ref("s", "t"));
            sql.strip_prefix(&start).unwrap().to_string()
        };
        for dialect in [MySql, Postgres] {
            for (filter, order, expect) in [
                ("", " ", " LIMIT 5"),
                (" a = 1 ", "b", " WHERE a = 1 ORDER BY b LIMIT 5"),
                ("a -- x", "b", " WHERE a -- x\nORDER BY b LIMIT 5"),
                ("a -- x", "", " WHERE a -- x\nLIMIT 5"),
                ("a --", "b --", " WHERE a --\nORDER BY b --\nLIMIT 5"),
                ("", "b -- /* x */", " ORDER BY b -- /* x */\nLIMIT 5"),
                // These are no comments, or end by themselves.
                ("a = '-- x'", "", " WHERE a = '-- x' LIMIT 5"),
                (
                    "a /* -- x */",
                    "b",
                    " WHERE a /* -- x */ ORDER BY b LIMIT 5",
                ),
            ] {
                assert_eq!(sql(dialect, filter, order), expect);
            }
        }
        assert_eq!(sql(MySql, "a # x", ""), " WHERE a # x\nLIMIT 5");
        assert_eq!(sql(Postgres, "a # 1", ""), " WHERE a # 1 LIMIT 5");
    }

    #[test]
    fn key_parts_hold_a_parameter_per_column() {
        let k = key(&[("a", "1"), ("b", "x")]);
        let values = vec![text("1"), text("x")];
        assert_eq!(
            MySql.key_parts(&k),
            ("`a` = ? AND `b` = ?".into(), values.clone())
        );
        assert_eq!(
            Postgres.key_parts(&k),
            (r#""a" = $1 AND "b" = $2"#.into(), values)
        );
    }

    #[test]
    fn binary_literals_come_from_the_preview() {
        for (dialect, sql) in [(MySql, "0xDEAD"), (Postgres, r"E'\\xDEAD'::bytea")] {
            let mut out = String::new();
            dialect.push_binary(&mut out, "0xDEAD");
            assert_eq!(out, sql);
        }
    }

    #[test]
    fn postgres_counts_parameters_over_the_whole_update() {
        let edit = RowEdit::Update {
            database: "s".into(),
            table: "t".into(),
            key: key(&[("k1", "1"), ("k2", "x")]),
            set: vec![("a".into(), EditValue::Null), ("b".into(), text("y"))],
        };
        let (sql, params) = Postgres.edit_sql(&edit);
        assert_eq!(
            sql,
            r#"UPDATE "s"."t" SET "a" = $1, "b" = $2 WHERE "k1" = $3 AND "k2" = $4"#
        );
        assert_eq!(params, [EditValue::Null, text("y"), text("1"), text("x")]);
    }

    #[test]
    fn postgres_inserts_and_deletes() {
        let insert = |values| RowEdit::Insert {
            database: "s".into(),
            table: "t".into(),
            values,
        };
        let edit = insert(vec![("a".into(), text("1")), ("b".into(), EditValue::Null)]);
        assert_eq!(
            Postgres.edit_sql(&edit),
            (
                r#"INSERT INTO "s"."t" ("a", "b") VALUES ($1, $2)"#.into(),
                vec![text("1"), EditValue::Null]
            )
        );
        let empty = (r#"INSERT INTO "s"."t" DEFAULT VALUES"#.to_string(), vec![]);
        assert_eq!(Postgres.edit_sql(&insert(vec![])), empty);
        let delete = RowEdit::Delete {
            database: "s".into(),
            table: "t".into(),
            key: key(&[("id", "42")]),
        };
        assert_eq!(
            Postgres.edit_sql(&delete),
            (
                r#"DELETE FROM "s"."t" WHERE "id" = $1"#.into(),
                vec![text("42")]
            )
        );
    }

    #[test]
    fn a_preview_leaves_parameter_look_alikes_alone() {
        let edit = RowEdit::Update {
            database: "s".into(),
            table: "we$1rd".into(),
            key: key(&[("id", "$1")]),
            set: vec![("a?".into(), text(r"$2 ? \'"))],
        };
        assert_eq!(
            Postgres.preview_sql(&edit),
            r#"UPDATE "s"."we$1rd" SET "a?" = E'$2 ? \\''' WHERE "id" = '$1'"#
        );
        assert_eq!(
            MySql.preview_sql(&edit),
            r"UPDATE `s`.`we$1rd` SET `a?` = '$2 ? \\\'' WHERE `id` = '$1' LIMIT 1"
        );
    }
}
