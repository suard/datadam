//! What the server's catalog says about schemas, tables and keys.

use std::str::FromStr;

use datadam_core::domain::{
    ColumnInfo, Dialect, EditValue, ForeignKey, IncomingKey, IndexInfo, TableColumn, TableInfo,
    TableKind, TableProps, TableRelations, TableStructure,
};
use datadam_core::error::DbError;

use crate::ddl::{self, ColumnValue, Relation};
use crate::wire::{PgClient, TextRow};

fn string(s: &str) -> String {
    Dialect::Postgres.literal(&EditValue::Text(s.into()))
}

/// The values of a row in order.
struct Values(std::vec::IntoIter<Option<String>>);

impl Values {
    fn new(row: TextRow) -> Self {
        Self(row.into_iter())
    }

    fn opt(&mut self) -> Option<String> {
        self.0.next().flatten()
    }

    fn text(&mut self) -> String {
        self.opt().unwrap_or_default()
    }

    fn flag(&mut self) -> bool {
        self.opt().as_deref() == Some("t")
    }

    /// `None` for a negative number too, which here means unknown.
    fn number<T: FromStr>(&mut self) -> Option<T> {
        self.opt()?.parse().ok()
    }
}

pub async fn schemas(client: &PgClient) -> Result<Vec<String>, DbError> {
    let rows = client
        .rows(
            "SELECT nspname FROM pg_catalog.pg_namespace \
             WHERE nspname !~ '^pg_(toast|temp_)' \
             AND pg_catalog.has_schema_privilege(oid, 'USAGE') ORDER BY nspname",
        )
        .await?;
    Ok(rows.into_iter().map(|r| Values::new(r).text()).collect())
}

fn table_kind(relkind: &str, schema: &str) -> TableKind {
    match relkind {
        "v" if matches!(schema, "pg_catalog" | "information_schema") => TableKind::SystemView,
        "v" | "m" => TableKind::View,
        _ => TableKind::Table,
    }
}

/// Tables and views. A view has no rows of its own to estimate.
const RELATIONS: &str = "SELECT c.relname, c.relkind, am.amname, \
     CASE WHEN c.relkind <> 'v' THEN c.reltuples::bigint END, \
     pg_catalog.obj_description(c.oid, 'pg_class'), c.oid \
     FROM pg_catalog.pg_class c \
     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
     LEFT JOIN pg_catalog.pg_am am ON am.oid = c.relam \
     WHERE c.relkind IN ('r', 'p', 'f', 'v', 'm')";

pub async fn tables(client: &PgClient, schema: &str) -> Result<Vec<TableInfo>, DbError> {
    let sql = format!(
        "{RELATIONS} AND n.nspname = {} ORDER BY c.relname",
        string(schema)
    );
    let rows = client.rows(&sql).await?.into_iter();
    Ok(rows
        .map(|row| {
            let mut v = Values::new(row);
            TableInfo {
                name: v.text(),
                kind: table_kind(&v.text(), schema),
                engine: v.opt(),
                rows_estimate: v.number(),
                comment: v.text(),
            }
        })
        .collect())
}

/// A table or view that is there.
struct Found {
    oid: String,
    relkind: String,
    engine: Option<String>,
    rows_estimate: Option<u64>,
    comment: String,
}

async fn find(client: &PgClient, schema: &str, table: &str) -> Result<Found, DbError> {
    let sql = format!(
        "{RELATIONS} AND n.nspname = {} AND c.relname = {}",
        string(schema),
        string(table)
    );
    let Some(row) = client.rows(&sql).await?.pop() else {
        return Err(DbError::NotFound(format!(
            "Table {schema}.{table} not found"
        )));
    };
    let mut v = Values::new(row);
    v.text();
    Ok(Found {
        relkind: v.text(),
        engine: v.opt(),
        rows_estimate: v.number(),
        comment: v.text(),
        oid: v.text(),
    })
}

pub async fn properties(
    client: &PgClient,
    schema: &str,
    table: &str,
) -> Result<TableProps, DbError> {
    let found = find(client, schema, table).await?;
    let mut props = TableProps {
        kind: table_kind(&found.relkind, schema),
        engine: found.engine,
        rows_estimate: found.rows_estimate,
        comment: found.comment,
        ..TableProps::default()
    };
    // Partitioned and foreign tables hold no data themselves.
    if found.relkind == "r" {
        let sql = format!(
            "SELECT pg_catalog.pg_table_size({0}), pg_catalog.pg_indexes_size({0})",
            found.oid
        );
        if let Some(row) = client.rows(&sql).await?.pop() {
            let mut v = Values::new(row);
            props.data_length = v.number();
            props.index_length = v.number();
        }
    }
    props.auto_increment = next_value(client, &found.oid).await?;
    Ok(props)
}

/// The next value of the sequence a column of the table owns (`SERIAL` or
/// an identity), when the user may read it.
async fn next_value(client: &PgClient, table_oid: &str) -> Result<Option<u64>, DbError> {
    let sequence = client
        .rows(&format!(
            "SELECT n.nspname, c.relname, s.seqincrement \
             FROM pg_catalog.pg_depend d \
             JOIN pg_catalog.pg_class c ON c.oid = d.objid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_catalog.pg_sequence s ON s.seqrelid = c.oid \
             WHERE d.classid = 'pg_catalog.pg_class'::pg_catalog.regclass \
             AND d.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass \
             AND d.refobjid = {table_oid} AND d.deptype IN ('a', 'i') \
             AND pg_catalog.has_sequence_privilege(c.oid, 'SELECT') \
             AND pg_catalog.has_schema_privilege(n.oid, 'USAGE') \
             ORDER BY d.refobjsubid LIMIT 1"
        ))
        .await?
        .pop();
    let Some(row) = sequence else {
        return Ok(None);
    };
    let mut v = Values::new(row);
    let name = Dialect::Postgres.table_ref(&v.text(), &v.text());
    let increment = v.text();
    let next = client
        .rows(&format!(
            "SELECT CASE WHEN is_called THEN last_value::numeric + ({increment}) \
             ELSE last_value END FROM {name}"
        ))
        .await?;
    Ok(next
        .into_iter()
        .next()
        .and_then(|r| Values::new(r).number()))
}

/// Both sides of every foreign key: `c` and `n` declare it, `rc` and `rn` are
/// what it refers to.
const FOREIGN_KEYS: &str = "SELECT k.oid, n.nspname, k.conname, c.relname, a.attname, \
     rn.nspname, rc.relname, ra.attname \
     FROM pg_catalog.pg_constraint k \
     JOIN pg_catalog.pg_class c ON c.oid = k.conrelid \
     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
     JOIN pg_catalog.pg_class rc ON rc.oid = k.confrelid \
     JOIN pg_catalog.pg_namespace rn ON rn.oid = rc.relnamespace \
     CROSS JOIN LATERAL ROWS FROM (pg_catalog.unnest(k.conkey), pg_catalog.unnest(k.confkey)) \
         WITH ORDINALITY AS u(col, ref_col, ord) \
     JOIN pg_catalog.pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.col \
     JOIN pg_catalog.pg_attribute ra ON ra.attrelid = k.confrelid AND ra.attnum = u.ref_col \
     WHERE k.contype = 'f'";

/// The keys among [`FOREIGN_KEYS`] that pass `filter`.
async fn keys_where(client: &PgClient, filter: &str) -> Result<Vec<IncomingKey>, DbError> {
    let sql = format!(
        "{FOREIGN_KEYS} AND {filter} ORDER BY n.nspname, c.relname, k.conname, k.oid, u.ord"
    );
    let mut keys: Vec<IncomingKey> = Vec::new();
    let mut last = String::new();
    for row in client.rows(&sql).await? {
        let mut v = Values::new(row);
        let oid = v.text();
        let database = v.text();
        let key = ForeignKey {
            name: v.text(),
            table: v.text(),
            columns: vec![v.text()],
            ref_database: v.text(),
            ref_table: v.text(),
            ref_columns: vec![v.text()],
        };
        match keys.last_mut() {
            Some(k) if oid == last => {
                k.key.columns.extend(key.columns);
                k.key.ref_columns.extend(key.ref_columns);
            }
            _ => keys.push(IncomingKey { database, key }),
        }
        last = oid;
    }
    Ok(keys)
}

/// A key to a partitioned table has a copy per partition, on the same table;
/// those are not declared by anyone.
const DECLARED: &str = "NOT EXISTS (SELECT FROM pg_catalog.pg_constraint p \
     WHERE p.oid = k.conparentid AND p.conrelid = k.conrelid)";

pub async fn foreign_keys(client: &PgClient, schema: &str) -> Result<Vec<ForeignKey>, DbError> {
    let filter = format!("n.nspname = {} AND {DECLARED}", string(schema));
    let keys = keys_where(client, &filter).await?;
    Ok(keys.into_iter().map(|k| k.key).collect())
}

/// The columns of all tables and views in a schema.
pub async fn table_columns(client: &PgClient, schema: &str) -> Result<Vec<TableColumn>, DbError> {
    let sql = format!(
        "SELECT c.relname, a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), \
         a.attnotnull, coalesce(a.attnum = ANY (k.conkey), false), \
         pg_catalog.col_description(a.attrelid, a.attnum) \
         FROM pg_catalog.pg_attribute a \
         JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         LEFT JOIN pg_catalog.pg_constraint k ON k.conrelid = c.oid AND k.contype = 'p' \
         WHERE n.nspname = {} AND c.relkind IN ('r', 'p', 'f', 'v', 'm') \
         AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY c.relname, a.attnum",
        string(schema)
    );
    let rows = client.rows(&sql).await?.into_iter();
    Ok(rows
        .map(|row| {
            let mut v = Values::new(row);
            TableColumn {
                table: v.text(),
                name: v.text(),
                column_type: v.text(),
                nullable: !v.flag(),
                primary: v.flag(),
                comment: v.text(),
            }
        })
        .collect())
}

pub async fn relations(
    client: &PgClient,
    schema: &str,
    table: &str,
) -> Result<TableRelations, DbError> {
    let (schema, table) = (string(schema), string(table));
    let primary_key = names(
        client,
        &format!(
            "SELECT a.attname FROM pg_catalog.pg_constraint k \
             JOIN pg_catalog.pg_class c ON c.oid = k.conrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             CROSS JOIN LATERAL pg_catalog.unnest(k.conkey) WITH ORDINALITY AS u(col, ord) \
             JOIN pg_catalog.pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.col \
             WHERE k.contype = 'p' AND n.nspname = {schema} AND c.relname = {table} \
             ORDER BY u.ord"
        ),
    )
    .await?;
    let outgoing = format!("n.nspname = {schema} AND c.relname = {table} AND {DECLARED}");
    let outgoing = keys_where(client, &outgoing).await?;
    // The partitions of a table have a copy of its keys; the table itself
    // stands for them all.
    let incoming = format!(
        "rn.nspname = {schema} AND rc.relname = {table} \
         AND NOT EXISTS (SELECT FROM pg_catalog.pg_constraint p \
                         WHERE p.oid = k.conparentid AND p.confrelid = k.confrelid)"
    );
    Ok(TableRelations {
        primary_key,
        outgoing: outgoing.into_iter().map(|k| k.key).collect(),
        incoming: keys_where(client, &incoming).await?,
    })
}

pub async fn structure(
    client: &PgClient,
    schema: &str,
    table: &str,
) -> Result<TableStructure, DbError> {
    let found = find(client, schema, table).await?;
    let indexes = indexes(client, &found.oid).await?;
    let key: &[String] = indexes
        .iter()
        .find(|i| i.primary)
        .map_or(&[], |i| &i.columns);
    let columns = columns(client, &found.oid)
        .await?
        .into_iter()
        .map(|c| {
            let (default, extra) = match c.value {
                ColumnValue::None => (None, ""),
                ColumnValue::Default(e) if e.starts_with("nextval(") => (Some(e), "auto_increment"),
                ColumnValue::Default(e) => (Some(e), ""),
                ColumnValue::IdentityAlways | ColumnValue::IdentityByDefault => {
                    (None, "auto_increment")
                }
                ColumnValue::Stored(e) | ColumnValue::Virtual(e) => (Some(e), "generated"),
            };
            ColumnInfo {
                key: if key.contains(&c.name) { "PRI" } else { "" }.into(),
                name: c.name,
                column_type: c.ty,
                nullable: !c.not_null,
                default,
                extra: extra.into(),
                comment: c.comment,
            }
        })
        .collect();
    let ddl = ddl::render(&relation(client, schema, table, &found).await?);
    Ok(TableStructure {
        columns,
        indexes,
        ddl,
    })
}

async fn columns(client: &PgClient, table_oid: &str) -> Result<Vec<ddl::Column>, DbError> {
    let rows = client
        .rows(&format!(
            "SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull, \
             NOT a.attislocal, pg_catalog.pg_get_expr(d.adbin, d.adrelid), a.attidentity, \
             a.attgenerated, pg_catalog.col_description(a.attrelid, a.attnum), \
             cn.nspname, co.collname \
             FROM pg_catalog.pg_attribute a \
             JOIN pg_catalog.pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             LEFT JOIN pg_catalog.pg_collation co \
                 ON co.oid = a.attcollation AND a.attcollation <> t.typcollation \
             LEFT JOIN pg_catalog.pg_namespace cn ON cn.oid = co.collnamespace \
             WHERE a.attrelid = {table_oid} AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum"
        ))
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut v = Values::new(row);
            let (name, ty, not_null, inherited) = (v.text(), v.text(), v.flag(), v.flag());
            let (expression, identity, generated) = (v.opt(), v.text(), v.text());
            let value = match (identity.as_str(), generated.as_str(), expression) {
                ("a", _, _) => ColumnValue::IdentityAlways,
                ("d", _, _) => ColumnValue::IdentityByDefault,
                (_, "s", Some(e)) => ColumnValue::Stored(e),
                (_, "v", Some(e)) => ColumnValue::Virtual(e),
                (_, _, Some(e)) => ColumnValue::Default(e),
                _ => ColumnValue::None,
            };
            let comment = v.text();
            let collation = v
                .opt()
                .zip(v.opt())
                .map(|(schema, name)| Dialect::Postgres.table_ref(&schema, &name));
            ddl::Column {
                name,
                ty,
                collation,
                value,
                not_null,
                inherited,
                comment,
            }
        })
        .collect())
}

/// The primary key first. Key columns only: `INCLUDE` columns are not
/// searched on.
async fn indexes(client: &PgClient, table_oid: &str) -> Result<Vec<IndexInfo>, DbError> {
    let rows = client
        .rows(&format!(
            "SELECT i.indexrelid, c.relname, i.indisunique, i.indisprimary, am.amname, \
             coalesce(a.attname, pg_catalog.pg_get_indexdef(i.indexrelid, k.n, true)) \
             FROM pg_catalog.pg_index i \
             JOIN pg_catalog.pg_class c ON c.oid = i.indexrelid \
             JOIN pg_catalog.pg_am am ON am.oid = c.relam \
             CROSS JOIN LATERAL pg_catalog.generate_series(1, i.indnkeyatts::int) AS k(n) \
             LEFT JOIN pg_catalog.pg_attribute a \
                 ON a.attrelid = i.indrelid AND a.attnum = i.indkey[k.n - 1] AND a.attnum <> 0 \
             WHERE i.indrelid = {table_oid} \
             ORDER BY i.indisprimary DESC, c.relname, k.n"
        ))
        .await?;
    let mut indexes: Vec<IndexInfo> = Vec::new();
    let mut last = String::new();
    for row in rows {
        let mut v = Values::new(row);
        let oid = v.text();
        let index = IndexInfo {
            name: v.text(),
            unique: v.flag(),
            primary: v.flag(),
            index_type: v.text(),
            columns: vec![v.text()],
        };
        match indexes.last_mut() {
            Some(i) if oid == last => i.columns.extend(index.columns),
            _ => indexes.push(index),
        }
        last = oid;
    }
    Ok(indexes)
}

/// Everything the DDL is made of.
async fn relation(
    client: &PgClient,
    schema: &str,
    table: &str,
    found: &Found,
) -> Result<Relation, DbError> {
    // With nothing to search, the server writes every name out in full. The
    // pool undoes this when the connection is used again.
    client.batch("SET search_path TO ''").await?;
    let oid = &found.oid;
    let mut relation = Relation {
        schema: schema.into(),
        name: table.into(),
        kind: match found.relkind.as_str() {
            "v" => ddl::Kind::View,
            "m" => ddl::Kind::MaterializedView,
            "f" => ddl::Kind::ForeignTable,
            _ => ddl::Kind::Table,
        },
        columns: columns(client, oid).await?,
        comment: found.comment.clone(),
        ..Relation::default()
    };
    let facts = client
        .rows(&format!(
            "SELECT c.relpersistence = 'u', \
             CASE WHEN c.relkind IN ('v', 'm') THEN pg_catalog.pg_get_viewdef(c.oid, true) END, \
             CASE WHEN c.relkind = 'p' THEN pg_catalog.pg_get_partkeydef(c.oid) END, \
             pg_catalog.pg_get_expr(c.relpartbound, c.oid), \
             (SELECT s.srvname FROM pg_catalog.pg_foreign_table f \
              JOIN pg_catalog.pg_foreign_server s ON s.oid = f.ftserver WHERE f.ftrelid = c.oid) \
             FROM pg_catalog.pg_class c WHERE c.oid = {oid}"
        ))
        .await?;
    let bounds = facts.into_iter().next().and_then(|row| {
        let mut v = Values::new(row);
        relation.unlogged = v.flag();
        relation.query = v.opt();
        relation.partition_by = v.opt();
        let bounds = v.opt();
        relation.server = v.opt();
        bounds
    });
    let mut parents = names(
        client,
        &format!(
            "SELECT i.inhparent::pg_catalog.regclass FROM pg_catalog.pg_inherits i \
             WHERE i.inhrelid = {oid} ORDER BY i.inhseqno"
        ),
    )
    .await?;
    match bounds {
        Some(bounds) if !parents.is_empty() => {
            relation.partition_of = Some((parents.remove(0), bounds));
        }
        _ => relation.inherits = parents,
    }
    // What a parent declares comes from the parent. NOT NULL is with the
    // columns, also where the server keeps it as a constraint (18 and up).
    relation.constraints = client
        .rows(&format!(
            "SELECT conname, pg_catalog.pg_get_constraintdef(oid) FROM pg_catalog.pg_constraint \
             WHERE conrelid = {oid} AND contype IN ('p', 'u', 'c', 'f', 'x') \
             AND conislocal AND conparentid = 0 \
             ORDER BY pg_catalog.array_position(ARRAY['p', 'u', 'x', 'c', 'f'], contype::text), \
             conname"
        ))
        .await?
        .into_iter()
        .map(|row| {
            let mut v = Values::new(row);
            (v.text(), v.text())
        })
        .collect();
    relation.indexes = names(
        client,
        &format!(
            "SELECT pg_catalog.pg_get_indexdef(i.indexrelid) FROM pg_catalog.pg_index i \
             JOIN pg_catalog.pg_class c ON c.oid = i.indexrelid \
             WHERE i.indrelid = {oid} AND NOT c.relispartition \
             AND NOT EXISTS (SELECT FROM pg_catalog.pg_constraint k \
                             WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x')) \
             ORDER BY c.relname"
        ),
    )
    .await?;
    Ok(relation)
}

/// The first column of each row.
async fn names(client: &PgClient, sql: &str) -> Result<Vec<String>, DbError> {
    let rows = client.rows(sql).await?;
    Ok(rows.into_iter().map(|r| Values::new(r).text()).collect())
}
