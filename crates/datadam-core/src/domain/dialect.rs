//! MySQL/MariaDB SQL text: quoting, literals and the statements for row
//! edits. Plain string work, no driver; the MySQL adapter and the export
//! both use it.

use super::edit::{EditValue, RowEdit, RowKey};

/// Wraps an identifier in backticks (escaping backticks inside it).
pub fn quote_ident(ident: &str) -> String {
    format!("`{}`", ident.replace('`', "``"))
}

pub fn table_ref(database: &str, table: &str) -> String {
    format!("{}.{}", quote_ident(database), quote_ident(table))
}

/// `` `a` = ? AND `b` = ? `` and the key values that go with it.
pub fn key_parts(key: &RowKey) -> (String, Vec<EditValue>) {
    let cond = key
        .0
        .iter()
        .map(|(c, _)| format!("{} = ?", quote_ident(c)))
        .collect::<Vec<_>>()
        .join(" AND ");
    let values = key
        .0
        .iter()
        .map(|(_, v)| EditValue::Text(v.clone()))
        .collect();
    (cond, values)
}

/// A WHERE condition matching exactly this key, for the data viewer.
pub fn key_filter(key: &RowKey) -> String {
    key.0
        .iter()
        .map(|(c, v)| {
            format!(
                "{} = {}",
                quote_ident(c),
                literal(&EditValue::Text(v.clone()))
            )
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// The SQL for a row edit, with `?` placeholders, and the values that go
/// with them in order.
pub fn edit_sql(edit: &RowEdit) -> (String, Vec<EditValue>) {
    match edit {
        RowEdit::Update {
            database,
            table,
            key,
            set,
        } => {
            let assignments = set
                .iter()
                .map(|(c, _)| format!("{} = ?", quote_ident(c)))
                .collect::<Vec<_>>()
                .join(", ");
            let (cond, key_values) = key_parts(key);
            let sql = format!(
                "UPDATE {} SET {assignments} WHERE {cond} LIMIT 1",
                table_ref(database, table)
            );
            let params = set
                .iter()
                .map(|(_, v)| v.clone())
                .chain(key_values)
                .collect();
            (sql, params)
        }
        RowEdit::Insert {
            database,
            table,
            values,
        } => {
            let columns = values
                .iter()
                .map(|(c, _)| quote_ident(c))
                .collect::<Vec<_>>()
                .join(", ");
            let marks = vec!["?"; values.len()].join(", ");
            let sql = format!(
                "INSERT INTO {} ({columns}) VALUES ({marks})",
                table_ref(database, table)
            );
            (sql, values.iter().map(|(_, v)| v.clone()).collect())
        }
        RowEdit::Delete {
            database,
            table,
            key,
        } => {
            let (cond, key_values) = key_parts(key);
            let sql = format!(
                "DELETE FROM {} WHERE {cond} LIMIT 1",
                table_ref(database, table)
            );
            (sql, key_values)
        }
    }
}

/// A MySQL string literal, for showing SQL to the user (never executed).
pub fn literal(v: &EditValue) -> String {
    match v {
        EditValue::Null => "NULL".into(),
        EditValue::Text(s) => {
            let mut out = String::with_capacity(s.len() + 2);
            out.push('\'');
            for ch in s.chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '\'' => out.push_str("\\'"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    '\0' => out.push_str("\\0"),
                    c => out.push(c),
                }
            }
            out.push('\'');
            out
        }
    }
}

/// The SQL of a row edit with the values filled in, for display only.
pub fn preview_sql(edit: &RowEdit) -> String {
    let (sql, params) = edit_sql(edit);
    let mut params = params.iter();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut in_ident = false;
    for ch in sql.chars() {
        match ch {
            '`' => {
                in_ident = !in_ident;
                out.push(ch);
            }
            '?' if !in_ident => match params.next() {
                Some(v) => out.push_str(&literal(v)),
                None => out.push('?'),
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
