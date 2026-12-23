//! Which result columns are foreign keys, and which row a value refers to.

use crate::domain::{Cell, ColumnMeta, ForeignKey, RowKey};

/// A result column that is (part of) a foreign key whose columns are all in
/// the result.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnLink {
    pub fk: ForeignKey,
    /// Result column of each of `fk.columns`, in the same order.
    pub positions: Vec<usize>,
}

impl ColumnLink {
    /// The referenced row's key for a result row; `None` when a part is NULL
    /// or binary (it then refers to nothing we can look up).
    pub fn key(&self, row: &[Cell]) -> Option<RowKey> {
        self.fk
            .ref_columns
            .iter()
            .zip(&self.positions)
            .map(|(name, &i)| match row.get(i)? {
                Cell::Text(v) => Some((name.clone(), v.clone())),
                Cell::Null | Cell::Binary { .. } => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(RowKey)
    }
}

/// For each result column, its foreign key link. `fks_of` gives the known
/// foreign keys of a database (`None` while they are not loaded).
pub fn link_columns<'a>(
    columns: &[ColumnMeta],
    fks_of: impl Fn(&str) -> Option<&'a [ForeignKey]>,
) -> Vec<Option<ColumnLink>> {
    columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let origin = c.origin.as_ref()?;
            fks_of(&origin.database)?
                .iter()
                .filter(|fk| fk.table == origin.table && fk.columns.contains(&origin.column))
                .find_map(|fk| {
                    let positions = fk
                        .columns
                        .iter()
                        .map(|key_col| {
                            // The column itself first, so a table joined twice
                            // links each copy to its own key.
                            if *key_col == origin.column {
                                return Some(i);
                            }
                            columns.iter().position(|other| {
                                other.origin.as_ref().is_some_and(|o| {
                                    o.database == origin.database
                                        && o.table == origin.table
                                        && o.column == *key_col
                                })
                            })
                        })
                        .collect::<Option<Vec<_>>>()?;
                    Some(ColumnLink {
                        fk: fk.clone(),
                        positions,
                    })
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ColumnOrigin;

    fn col(name: &str, table: &str, column: &str) -> ColumnMeta {
        ColumnMeta {
            name: name.into(),
            type_name: "INT".into(),
            origin: Some(ColumnOrigin {
                database: "shop".into(),
                table: table.into(),
                column: column.into(),
            }),
        }
    }

    fn fk(
        name: &str,
        table: &str,
        cols: &[&str],
        ref_table: &str,
        ref_cols: &[&str],
    ) -> ForeignKey {
        ForeignKey {
            name: name.into(),
            table: table.into(),
            columns: cols.iter().map(|c| c.to_string()).collect(),
            ref_database: "shop".into(),
            ref_table: ref_table.into(),
            ref_columns: ref_cols.iter().map(|c| c.to_string()).collect(),
        }
    }

    fn keys() -> Vec<ForeignKey> {
        vec![
            fk(
                "fk_customer",
                "orders",
                &["customer_id"],
                "customer",
                &["id"],
            ),
            fk("fk_ab", "b", &["ax", "ay"], "a", &["x", "y"]),
        ]
    }

    fn links(columns: &[ColumnMeta]) -> Vec<Option<ColumnLink>> {
        let keys = keys();
        link_columns(columns, |db| (db == "shop").then_some(keys.as_slice()))
    }

    #[test]
    fn links_single_column_key() {
        let l = links(&[
            col("id", "orders", "id"),
            col("customer_id", "orders", "customer_id"),
        ]);
        assert_eq!(l[0], None);
        let link = l[1].as_ref().expect("linked");
        assert_eq!(link.fk.ref_table, "customer");
        assert_eq!(link.positions, [1]);
    }

    #[test]
    fn composite_key_needs_all_columns() {
        let partial = links(&[col("id", "b", "id"), col("ax", "b", "ax")]);
        assert_eq!(partial, vec![None, None]);
        let full = links(&[col("ay", "b", "ay"), col("ax", "b", "ax")]);
        assert_eq!(full[0].as_ref().unwrap().positions, [1, 0]);
        assert_eq!(full[0], full[1]);
    }

    #[test]
    fn alias_keeps_origin_link() {
        let l = links(&[col("c", "orders", "customer_id")]);
        assert!(l[0].is_some());
    }

    #[test]
    fn expressions_and_unknown_databases_have_no_link() {
        let mut expr = col("x", "orders", "customer_id");
        expr.origin = None;
        let mut other = col("customer_id", "orders", "customer_id");
        other.origin.as_mut().unwrap().database = "elsewhere".into();
        assert_eq!(links(&[expr, other]), vec![None, None]);
    }

    #[test]
    fn key_of_a_row() {
        let l = links(&[col("ay", "b", "ay"), col("ax", "b", "ax")]);
        let link = l[0].as_ref().unwrap();
        let row = [Cell::Text("2".into()), Cell::Text("1".into())];
        assert_eq!(
            link.key(&row),
            Some(RowKey(vec![
                ("x".into(), "1".into()),
                ("y".into(), "2".into())
            ]))
        );
    }

    #[test]
    fn null_value_has_no_key() {
        let l = links(&[col("customer_id", "orders", "customer_id")]);
        assert_eq!(l[0].as_ref().unwrap().key(&[Cell::Null]), None);
    }
}
