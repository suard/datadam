//! The DDL of a table or view, put together from what the catalog holds.
//! PostgreSQL has no `SHOW CREATE TABLE`.

use datadam_core::domain::{Dialect, EditValue};

const SQL: Dialect = Dialect::Postgres;
const HEADER: &str = "-- Rebuilt from the catalog. Not included: owner, grants, triggers, policies, \
                      storage options, sequences and their options, options of foreign tables, and \
                      changes a child table or partition makes to inherited columns.";

/// What the catalog says about a table or view. Names in the SQL fragments
/// (types, expressions, definitions) are already quoted and qualified.
#[derive(Clone, Debug, Default)]
pub struct Relation {
    pub schema: String,
    pub name: String,
    pub kind: Kind,
    pub unlogged: bool,
    pub columns: Vec<Column>,
    /// Name and definition.
    pub constraints: Vec<(String, String)>,
    /// Parent tables, quoted and qualified.
    pub inherits: Vec<String>,
    /// For a partition: its parent (quoted and qualified) and its bounds.
    pub partition_of: Option<(String, String)>,
    /// `RANGE (at)`.
    pub partition_by: Option<String>,
    /// Foreign tables: the server's name.
    pub server: Option<String>,
    /// Views: the query.
    pub query: Option<String>,
    /// `CREATE INDEX …` of every index that is not a constraint's.
    pub indexes: Vec<String>,
    pub comment: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Table,
    ForeignTable,
    View,
    MaterializedView,
}

impl Kind {
    fn sql(self) -> &'static str {
        match self {
            Kind::Table => "TABLE",
            Kind::ForeignTable => "FOREIGN TABLE",
            Kind::View => "VIEW",
            Kind::MaterializedView => "MATERIALIZED VIEW",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Column {
    pub name: String,
    pub ty: String,
    /// When it is not the type's own.
    pub collation: Option<String>,
    pub value: ColumnValue,
    pub not_null: bool,
    /// Only from a parent table, which then declares it.
    pub inherited: bool,
    pub comment: String,
}

/// Where a column gets its value from when none is given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ColumnValue {
    #[default]
    None,
    Default(String),
    IdentityAlways,
    IdentityByDefault,
    Stored(String),
    Virtual(String),
}

pub fn render(r: &Relation) -> String {
    let name = SQL.table_ref(&r.schema, &r.name);
    let mut out = format!("{HEADER}\n");
    match r.kind {
        Kind::View | Kind::MaterializedView => {
            let query = r.query.as_deref().unwrap_or_default();
            let query = query.trim_end().trim_end_matches(';');
            out += &format!("CREATE {} {name} AS\n{query};\n", r.kind.sql());
        }
        Kind::Table | Kind::ForeignTable => out += &create_table(r, &name),
    }
    for index in &r.indexes {
        out += &format!("\n{index};\n");
    }
    if !r.comment.is_empty() {
        out += &format!(
            "\nCOMMENT ON {} {name} IS {};\n",
            r.kind.sql(),
            string(&r.comment)
        );
    }
    for c in r.columns.iter().filter(|c| !c.comment.is_empty()) {
        out += &format!(
            "\nCOMMENT ON COLUMN {name}.{} IS {};\n",
            SQL.quote_ident(&c.name),
            string(&c.comment)
        );
    }
    out
}

fn create_table(r: &Relation, name: &str) -> String {
    let unlogged = if r.unlogged { "UNLOGGED " } else { "" };
    let mut out = format!("CREATE {unlogged}{} {name}", r.kind.sql());
    let columns = r
        .columns
        .iter()
        // A partition takes its columns from its parent.
        .filter(|c| !c.inherited && r.partition_of.is_none())
        .map(column);
    let constraints = r
        .constraints
        .iter()
        .map(|(name, def)| format!("CONSTRAINT {} {def}", SQL.quote_ident(name)));
    let parts: Vec<String> = columns
        .chain(constraints)
        .map(|p| format!("    {p}"))
        .collect();
    let body = match parts.is_empty() {
        true => "()".to_string(),
        false => format!("(\n{}\n)", parts.join(",\n")),
    };
    match &r.partition_of {
        Some((parent, bounds)) => {
            out += &format!(" PARTITION OF {parent}");
            if !parts.is_empty() {
                out += &format!(" {body}");
            }
            out += &format!("\n{bounds}");
        }
        None => out += &format!(" {body}"),
    }
    if !r.inherits.is_empty() {
        out += &format!("\nINHERITS ({})", r.inherits.join(", "));
    }
    if let Some(by) = &r.partition_by {
        out += &format!("\nPARTITION BY {by}");
    }
    if let Some(server) = &r.server {
        out += &format!("\nSERVER {}", SQL.quote_ident(server));
    }
    out + ";\n"
}

fn column(c: &Column) -> String {
    let mut out = format!("{} {}", SQL.quote_ident(&c.name), c.ty);
    if let Some(collation) = &c.collation {
        out += &format!(" COLLATE {collation}");
    }
    match &c.value {
        ColumnValue::None => {}
        ColumnValue::Default(e) => out += &format!(" DEFAULT {e}"),
        ColumnValue::IdentityAlways => out += " GENERATED ALWAYS AS IDENTITY",
        ColumnValue::IdentityByDefault => out += " GENERATED BY DEFAULT AS IDENTITY",
        ColumnValue::Stored(e) => out += &format!(" GENERATED ALWAYS AS ({e}) STORED"),
        ColumnValue::Virtual(e) => out += &format!(" GENERATED ALWAYS AS ({e}) VIRTUAL"),
    }
    if c.not_null {
        out += " NOT NULL";
    }
    out
}

fn string(s: &str) -> String {
    SQL.literal(&EditValue::Text(s.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str) -> Column {
        Column {
            name: name.into(),
            ty: ty.into(),
            ..Column::default()
        }
    }

    fn relation(name: &str) -> Relation {
        Relation {
            schema: "s".into(),
            name: name.into(),
            ..Relation::default()
        }
    }

    /// The DDL without its first line.
    fn body(r: &Relation) -> String {
        let ddl = render(r);
        let (header, body) = ddl.split_once('\n').unwrap();
        assert_eq!(
            header,
            "-- Rebuilt from the catalog. Not included: owner, grants, triggers, policies, \
             storage options, sequences and their options, options of foreign tables, and \
             changes a child table or partition makes to inherited columns."
        );
        body.into()
    }

    #[test]
    fn a_table_with_everything() {
        let r = Relation {
            unlogged: true,
            columns: vec![
                Column {
                    value: ColumnValue::IdentityAlways,
                    not_null: true,
                    ..col("id", "bigint")
                },
                Column {
                    collation: Some("pg_catalog.\"C\"".into()),
                    value: ColumnValue::Default("'x'::text".into()),
                    comment: "it's odd".into(),
                    ..col("odd \"name", "text")
                },
                Column {
                    value: ColumnValue::Stored("id * 2".into()),
                    ..col("twice", "bigint")
                },
                Column {
                    value: ColumnValue::Virtual("id * 3".into()),
                    ..col("thrice", "bigint")
                },
                Column {
                    value: ColumnValue::IdentityByDefault,
                    ..col("n", "integer")
                },
            ],
            constraints: vec![("t_pkey".into(), "PRIMARY KEY (id)".into())],
            indexes: vec!["CREATE INDEX i ON s.t USING btree (n)".into()],
            comment: "a table".into(),
            ..relation("t")
        };
        assert_eq!(
            body(&r),
            r#"CREATE UNLOGGED TABLE "s"."t" (
    "id" bigint GENERATED ALWAYS AS IDENTITY NOT NULL,
    "odd ""name" text COLLATE pg_catalog."C" DEFAULT 'x'::text,
    "twice" bigint GENERATED ALWAYS AS (id * 2) STORED,
    "thrice" bigint GENERATED ALWAYS AS (id * 3) VIRTUAL,
    "n" integer GENERATED BY DEFAULT AS IDENTITY,
    CONSTRAINT "t_pkey" PRIMARY KEY (id)
);

CREATE INDEX i ON s.t USING btree (n);

COMMENT ON TABLE "s"."t" IS 'a table';

COMMENT ON COLUMN "s"."t"."odd ""name" IS 'it''s odd';
"#
        );
    }

    #[test]
    fn tables_that_build_on_others() {
        let inherited = Column {
            inherited: true,
            ..col("id", "integer")
        };
        let child = Relation {
            columns: vec![inherited.clone(), col("extra", "integer")],
            inherits: vec!["s.a".into(), "s.b".into()],
            ..relation("child")
        };
        assert_eq!(
            body(&child),
            "CREATE TABLE \"s\".\"child\" (\n    \"extra\" integer\n)\nINHERITS (s.a, s.b);\n"
        );
        let parted = Relation {
            columns: vec![col("id", "integer")],
            partition_by: Some("RANGE (id)".into()),
            ..relation("parted")
        };
        assert_eq!(
            body(&parted),
            "CREATE TABLE \"s\".\"parted\" (\n    \"id\" integer\n)\nPARTITION BY RANGE (id);\n"
        );
        let part = Relation {
            columns: vec![inherited],
            partition_of: Some(("s.parted".into(), "FOR VALUES FROM (1) TO (2)".into())),
            ..relation("part")
        };
        assert_eq!(
            body(&part),
            "CREATE TABLE \"s\".\"part\" PARTITION OF s.parted\nFOR VALUES FROM (1) TO (2);\n"
        );
        let foreign = Relation {
            kind: Kind::ForeignTable,
            server: Some("far".into()),
            ..relation("f")
        };
        assert_eq!(
            body(&foreign),
            "CREATE FOREIGN TABLE \"s\".\"f\" ()\nSERVER \"far\";\n"
        );
    }

    #[test]
    fn views_show_their_query() {
        let view = |kind| Relation {
            kind,
            query: Some(" SELECT 1;".into()),
            ..relation("v")
        };
        assert_eq!(
            body(&view(Kind::View)),
            "CREATE VIEW \"s\".\"v\" AS\n SELECT 1;\n"
        );
        assert_eq!(
            body(&view(Kind::MaterializedView)),
            "CREATE MATERIALIZED VIEW \"s\".\"v\" AS\n SELECT 1;\n"
        );
    }
}
