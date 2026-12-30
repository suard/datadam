//! Editing, adding and deleting single rows of a table.

use crate::domain::{
    Cell, ColumnInfo, ConnectionMode, Dialect, EditValue, ResultSet, RowEdit, RowKey,
    TableStructure,
};

/// Rows can't be edited on a read-only connection.
pub fn check_mode(mode: ConnectionMode) -> Result<(), String> {
    if mode.allows_writes() {
        Ok(())
    } else {
        Err("Read-only: the connection is read only".into())
    }
}

/// Indexes (in `rs`) of the table's primary key columns, or why rows of it
/// can't be edited.
pub fn key_columns(structure: &TableStructure, rs: &ResultSet) -> Result<Vec<usize>, String> {
    let Some(primary) = structure.indexes.iter().find(|i| i.primary) else {
        return Err("Read-only: this table has no primary key".into());
    };
    primary
        .columns
        .iter()
        .map(|name| {
            let i = rs
                .columns
                .iter()
                .position(|c| &c.name == name)
                .ok_or_else(|| format!("Read-only: key column `{name}` is not in the result"))?;
            if rs.rows.has_binary(i) {
                return Err(format!("Read-only: key column `{name}` is binary"));
            }
            Ok(i)
        })
        .collect()
}

/// The primary key of row `row` of `rs`, given the key columns from
/// [`key_columns`]. `None` when a key value is NULL or binary.
pub fn row_key(rs: &ResultSet, keys: &[usize], row: usize) -> Option<RowKey> {
    let cells = rs.rows.row(row)?;
    keys.iter()
        .map(|&i| match cells.get(i)? {
            Cell::Text(v) => Some((rs.columns[i].name.clone(), v.clone())),
            Cell::Null | Cell::Binary { .. } => None,
        })
        .collect::<Option<Vec<_>>>()
        .map(RowKey)
}

/// What the row editor does with the row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Edit(RowKey),
    /// A new row; `from` is the key of the row it copies, if any.
    Insert {
        from: Option<RowKey>,
    },
}

impl Mode {
    /// The key of the row to fetch before editing, if any.
    pub fn fetch_key(&self) -> Option<&RowKey> {
        match self {
            Mode::Edit(key) | Mode::Insert { from: Some(key) } => Some(key),
            Mode::Insert { from: None } => None,
        }
    }
}

/// What the row editor knows about a column.
#[derive(Clone, Debug)]
pub struct FieldSpec {
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    pub is_key: bool,
    pub auto_increment: bool,
    pub default: Option<String>,
    /// BLOB-like columns (`bytea` in PostgreSQL) are shown but never written.
    pub binary: bool,
    /// Long text types get a multi-line editor.
    pub long_text: bool,
    /// What helps typing the value: a checkbox, or a date or time picker.
    pub input: InputKind,
    /// How the server writes values, for [`Self::bool_text`].
    pub dialect: Dialect,
}

/// The input a column gets in the row editor, besides typing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputKind {
    #[default]
    Text,
    /// A checkbox: `tinyint(1)`, MySQL's BOOLEAN, or PostgreSQL's `boolean`.
    Bool,
    Date,
    Time,
    /// `DATETIME` and `TIMESTAMP`, but not PostgreSQL's with a time zone.
    DateTime,
}

impl InputKind {
    fn of(dialect: Dialect, column_type: &str) -> Self {
        match dialect {
            Dialect::MySql => Self::of_mysql(column_type),
            Dialect::Postgres => Self::of_postgres(column_type),
        }
    }

    /// Reads a type as `format_type` writes it, by its whole name: the user's
    /// own types may be called anything. The picker cannot read an offset and
    /// would drop it, so a type with a time zone stays text.
    fn of_postgres(column_type: &str) -> Self {
        // `time(3) without time zone`: the precision sits in the middle.
        let name = match column_type.split_once('(') {
            Some((start, rest)) => match rest.split_once(')') {
                Some((_, end)) => format!("{start}{end}"),
                None => column_type.to_string(),
            },
            None => column_type.to_string(),
        };
        match name.as_str() {
            "boolean" => Self::Bool,
            "date" => Self::Date,
            "time without time zone" => Self::Time,
            "timestamp without time zone" => Self::DateTime,
            _ => Self::Text,
        }
    }

    fn of_mysql(column_type: &str) -> Self {
        let ty = column_type.trim().to_ascii_lowercase();
        let base = ty.split(['(', ' ']).next().unwrap_or("");
        match base {
            "tinyint" if ty.starts_with("tinyint(1)") => Self::Bool,
            "bool" | "boolean" => Self::Bool,
            "date" => Self::Date,
            "time" => Self::Time,
            "datetime" | "timestamp" => Self::DateTime,
            _ => Self::Text,
        }
    }
}

impl FieldSpec {
    pub fn for_column(dialect: Dialect, c: &ColumnInfo) -> Self {
        let (binary, long_text) = match dialect {
            Dialect::MySql => {
                let ty = c.column_type.to_ascii_lowercase();
                let binary = [
                    "blob",
                    "binary",
                    "geometry",
                    "point",
                    "linestring",
                    "polygon",
                ]
                .iter()
                .any(|t| ty.contains(t));
                (binary, !binary && (ty.contains("text") || ty == "json"))
            }
            // Whole names: an enum may be called `checkpoint`.
            Dialect::Postgres => (
                c.column_type == "bytea",
                matches!(c.column_type.as_str(), "text" | "json" | "jsonb" | "xml"),
            ),
        };
        Self {
            name: c.name.clone(),
            column_type: c.column_type.clone(),
            nullable: c.nullable,
            is_key: c.key == "PRI",
            auto_increment: c.extra.to_ascii_lowercase().contains("auto_increment"),
            default: c.default.clone(),
            binary,
            long_text,
            input: InputKind::of(dialect, &c.column_type),
            dialect,
        }
    }

    /// A boolean as the server writes it, for the checkbox.
    pub fn bool_text(&self, on: bool) -> &'static str {
        match (self.dialect, on) {
            (Dialect::MySql, true) => "1",
            (Dialect::MySql, false) => "0",
            (Dialect::Postgres, true) => "true",
            (Dialect::Postgres, false) => "false",
        }
    }

    /// Whether the editor may write this column.
    pub fn writable(&self) -> bool {
        !self.binary
    }

    /// A copied row leaves this column empty: it gets a fresh auto-increment
    /// value, and binary data is never copied.
    pub fn skipped_in_copy(&self) -> bool {
        self.auto_increment || self.binary
    }
}

/// A field as the user left it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldInput {
    /// The value now: NULL wins over typed text.
    pub value: EditValue,
    /// The loaded value (edit mode); NULL for a new row.
    pub original: EditValue,
}

impl FieldInput {
    pub fn changed(&self) -> bool {
        self.value != self.original
    }

    /// An empty, non-NULL field: on insert it means "use the column default".
    fn is_empty_text(&self) -> bool {
        matches!(&self.value, EditValue::Text(t) if t.is_empty())
    }
}

/// The edit to save, or `None` when there is nothing to save. An update
/// holds only changed fields; an insert leaves empty fields to the column
/// default. Binary columns are never written.
pub fn build_edit(
    database: &str,
    table: &str,
    mode: &Mode,
    fields: &[(&FieldSpec, FieldInput)],
) -> Option<RowEdit> {
    let writable = fields.iter().filter(|(s, _)| s.writable());
    match mode {
        Mode::Edit(key) => {
            let set: Vec<_> = writable
                .filter(|(_, f)| f.changed())
                .map(|(s, f)| (s.name.clone(), f.value.clone()))
                .collect();
            (!set.is_empty()).then(|| RowEdit::Update {
                database: database.into(),
                table: table.into(),
                key: key.clone(),
                set,
            })
        }
        Mode::Insert { .. } => Some(RowEdit::Insert {
            database: database.into(),
            table: table.into(),
            values: writable
                .filter(|(_, f)| !f.is_empty_text())
                .map(|(s, f)| (s.name.clone(), f.value.clone()))
                .collect(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ColumnMeta, IndexInfo, Sort};
    use crate::testing::with_off_ui;

    impl FieldSpec {
        // The MySQL tests from before there were dialects call this.
        fn from_column(c: &ColumnInfo) -> Self {
            Self::for_column(Dialect::MySql, c)
        }
    }

    fn structure(primary: &[&str]) -> TableStructure {
        TableStructure {
            columns: Vec::new(),
            indexes: vec![IndexInfo {
                name: "PRIMARY".into(),
                unique: true,
                primary: true,
                columns: primary.iter().map(|c| c.to_string()).collect(),
                index_type: "BTREE".into(),
            }],
            ddl: String::new(),
        }
    }

    fn result(columns: &[&str], rows: Vec<Vec<Cell>>) -> ResultSet {
        ResultSet {
            columns: columns
                .iter()
                .map(|n| ColumnMeta {
                    name: n.to_string(),
                    type_name: "INT".into(),
                    origin: None,
                })
                .collect(),
            rows: rows.into(),
            ..ResultSet::default()
        }
    }

    fn text(s: &str) -> Cell {
        Cell::Text(s.into())
    }

    #[test]
    fn read_only_connection_edits_no_rows() {
        assert!(check_mode(ConnectionMode::ReadOnly).is_err());
        assert!(check_mode(ConnectionMode::Normal).is_ok());
        assert!(check_mode(ConnectionMode::Cautious).is_ok());
    }

    #[test]
    fn key_columns_are_found_in_the_result() {
        let rs = result(&["name", "id"], vec![vec![text("Ada"), text("7")]]);
        assert_eq!(key_columns(&structure(&["id"]), &rs), Ok(vec![1]));
        assert_eq!(
            row_key(&rs, &[1], 0),
            Some(RowKey(vec![("id".into(), "7".into())]))
        );
    }

    #[test]
    fn the_primary_key_is_not_known_by_its_name() {
        let rs = result(&["id"], vec![]);
        let mut s = structure(&["id"]);
        s.indexes[0].name = "users_pkey".into();
        assert_eq!(key_columns(&s, &rs), Ok(vec![0]));
        s.indexes[0].name = "PRIMARY".into();
        s.indexes[0].primary = false;
        assert!(key_columns(&s, &rs).is_err());
    }

    #[test]
    fn a_binary_key_far_down_is_found() {
        let mut cells = vec![vec![text("Ada"), text("7")]; 5_000];
        cells.push(vec![
            text("Bob"),
            Cell::Binary {
                len: 1,
                preview: "0xFF".into(),
            },
        ]);
        let mut rs = result(&["name", "id"], cells);
        let is_binary = |rs: &ResultSet| {
            let found = key_columns(&structure(&["id"]), rs);
            assert!(key_columns(&structure(&["name"]), rs).is_ok());
            found.is_err_and(|e| e.contains("binary"))
        };
        assert!(is_binary(&rs));
        let sort = Sort {
            column: 1,
            descending: false,
        };
        rs.rows = with_off_ui(|off| rs.rows.sorted(sort, off));
        assert!(is_binary(&rs));
    }

    #[test]
    fn no_primary_key_means_read_only() {
        let rs = result(&["id"], vec![]);
        let mut s = structure(&["id"]);
        s.indexes.clear();
        assert!(key_columns(&s, &rs).unwrap_err().contains("no primary key"));
    }

    #[test]
    fn key_column_must_be_in_the_result_and_not_binary() {
        let rs = result(&["name"], vec![]);
        assert!(key_columns(&structure(&["id"]), &rs).is_err());
        let binary = Cell::Binary {
            len: 1,
            preview: "0x00".into(),
        };
        let rs = result(&["id"], vec![vec![binary]]);
        assert!(
            key_columns(&structure(&["id"]), &rs)
                .unwrap_err()
                .contains("binary")
        );
    }

    #[test]
    fn a_null_key_value_has_no_row_key() {
        let rs = result(&["id"], vec![vec![Cell::Null]]);
        assert_eq!(row_key(&rs, &[0], 0), None);
    }

    fn spec(name: &str) -> FieldSpec {
        FieldSpec {
            name: name.into(),
            column_type: "varchar(50)".into(),
            nullable: true,
            is_key: false,
            auto_increment: false,
            default: None,
            binary: false,
            long_text: false,
            input: InputKind::Text,
            dialect: Dialect::MySql,
        }
    }

    fn column(column_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: "c".into(),
            column_type: column_type.into(),
            nullable: true,
            key: String::new(),
            default: None,
            extra: String::new(),
            comment: String::new(),
        }
    }

    #[test]
    fn column_types_pick_their_input() {
        for (ty, kind) in [
            ("tinyint(1)", InputKind::Bool),
            ("TINYINT(1) UNSIGNED", InputKind::Bool),
            ("tinyint(4)", InputKind::Text),
            ("int(1)", InputKind::Text),
            ("date", InputKind::Date),
            ("time", InputKind::Time),
            ("time(3)", InputKind::Time),
            ("datetime", InputKind::DateTime),
            ("datetime(6)", InputKind::DateTime),
            ("timestamp", InputKind::DateTime),
            ("varchar(20)", InputKind::Text),
            ("year(4)", InputKind::Text),
        ] {
            assert_eq!(FieldSpec::from_column(&column(ty)).input, kind, "{ty}");
        }
    }

    #[test]
    fn a_boolean_is_written_the_way_the_server_shows_it() {
        let mysql = FieldSpec::for_column(Dialect::MySql, &column("tinyint(1)"));
        assert_eq!((mysql.bool_text(true), mysql.bool_text(false)), ("1", "0"));
        let postgres = FieldSpec::for_column(Dialect::Postgres, &column("boolean"));
        assert_eq!(
            (postgres.bool_text(true), postgres.bool_text(false)),
            ("true", "false")
        );
    }

    #[test]
    fn postgres_types_pick_their_input() {
        use InputKind::*;
        for (ty, kind) in [
            ("boolean", Bool),
            ("date", Date),
            ("time without time zone", Time),
            ("time(3) without time zone", Time),
            ("timestamp without time zone", DateTime),
            ("timestamp(6) without time zone", DateTime),
            // The picker cannot read an offset and would drop it.
            ("time with time zone", Text),
            ("time(3) with time zone", Text),
            ("timestamp with time zone", Text),
            ("timestamp(6) with time zone", Text),
            ("boolean[]", Text),
            ("date[]", Text),
            ("timestamp without time zone[]", Text),
            // MySQL's name for a boolean, and types that only look like one.
            ("tinyint(1)", Text),
            ("date_range", Text),
            ("shop.date", Text),
            ("\"boolean\"", Text),
            ("interval", Text),
            ("integer", Text),
        ] {
            let spec = FieldSpec::for_column(Dialect::Postgres, &column(ty));
            assert_eq!(spec.input, kind, "{ty}");
            assert!(spec.writable() && !spec.long_text, "{ty}");
        }
    }

    #[test]
    fn only_bytea_is_binary_in_postgres() {
        let spec = |ty| FieldSpec::for_column(Dialect::Postgres, &column(ty));
        assert!(!spec("bytea").writable());
        assert!(spec("bytea").skipped_in_copy());
        for ty in ["checkpoint", "point", "polygon", "blob_kind", "bytea[]"] {
            assert!(spec(ty).writable(), "{ty}");
        }
    }

    #[test]
    fn long_postgres_types_get_several_lines() {
        let spec = |ty| FieldSpec::for_column(Dialect::Postgres, &column(ty));
        for ty in ["text", "json", "jsonb", "xml"] {
            assert!(spec(ty).long_text, "{ty}");
        }
        for ty in ["text[]", "character varying(50)", "context", "bytea"] {
            assert!(!spec(ty).long_text, "{ty}");
        }
    }

    fn input(value: EditValue, original: EditValue) -> FieldInput {
        FieldInput { value, original }
    }

    fn t(s: &str) -> EditValue {
        EditValue::Text(s.into())
    }

    #[test]
    fn update_holds_only_changed_writable_fields() {
        let (a, b, mut blob) = (spec("a"), spec("b"), spec("c"));
        blob.binary = true;
        let key = RowKey(vec![("id".into(), "1".into())]);
        let fields = [
            (&a, input(t("x"), t("x"))),
            (&b, input(t("new"), t("old"))),
            (&blob, input(t("?"), EditValue::Null)),
        ];
        assert_eq!(
            build_edit("d", "t", &Mode::Edit(key.clone()), &fields),
            Some(RowEdit::Update {
                database: "d".into(),
                table: "t".into(),
                key,
                set: vec![("b".into(), t("new"))],
            })
        );
    }

    #[test]
    fn unchanged_update_is_nothing_to_save() {
        let a = spec("a");
        let key = RowKey(vec![("id".into(), "1".into())]);
        let fields = [(&a, input(EditValue::Null, EditValue::Null))];
        assert_eq!(build_edit("d", "t", &Mode::Edit(key), &fields), None);
    }

    #[test]
    fn insert_leaves_empty_fields_to_the_default() {
        let (a, b, c) = (spec("a"), spec("b"), spec("c"));
        let fields = [
            (&a, input(t(""), EditValue::Null)),
            (&b, input(EditValue::Null, EditValue::Null)),
            (&c, input(t("x"), EditValue::Null)),
        ];
        let Some(RowEdit::Insert { values, .. }) =
            build_edit("d", "t", &Mode::Insert { from: None }, &fields)
        else {
            panic!("expected an insert")
        };
        assert_eq!(
            values,
            [("b".into(), EditValue::Null), ("c".into(), t("x"))]
        );
    }
}
