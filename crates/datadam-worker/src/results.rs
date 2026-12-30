//! What a run gave, summed up for the app: it does not go through the results
//! itself.

use std::collections::HashSet;
use std::sync::Arc;

use datadam_core::domain::{OffUi, ResultSet, Rows};
use datadam_core::usecase::paging::goes_on;

/// What a run gave, with what the app needs to know of all of it.
#[derive(Debug, Clone, Default)]
pub struct Results {
    pub sets: Vec<Arc<ResultSet>>,
    /// The set to show: the first that has rows, or else the last.
    pub shown: usize,
    pub rows: usize,
    pub affected: u64,
    pub has_rows: bool,
    pub truncated: bool,
    /// The databases that the columns come from, each once.
    pub databases: Vec<String>,
    /// The rows that were there are still the first ones. `true` without
    /// `after`.
    pub goes_on: bool,
}

impl From<Vec<ResultSet>> for Results {
    fn from(sets: Vec<ResultSet>) -> Self {
        let first = sets.iter().position(ResultSet::has_rows);
        Self {
            shown: first.unwrap_or(sets.len().saturating_sub(1)),
            rows: sets.iter().map(|s| s.rows.len()).sum(),
            affected: sets.iter().map(|s| s.affected_rows).sum(),
            has_rows: first.is_some(),
            truncated: sets.iter().any(|s| s.truncated),
            databases: databases(&sets),
            goes_on: true,
            sets: sets.into_iter().map(Arc::new).collect(),
        }
    }
}

fn databases(sets: &[ResultSet]) -> Vec<String> {
    let columns = sets.iter().flat_map(|s| &s.columns);
    let mut seen = HashSet::new();
    let found = columns.filter_map(|c| Some(&c.origin.as_ref()?.database));
    found.filter(|d| seen.insert(*d)).cloned().collect()
}

impl Results {
    /// For a run that asked for more rows than `old`.
    pub(crate) fn follow(&mut self, old: &Rows, off: &OffUi) {
        self.goes_on = goes_on(old, &self.sets, off);
    }
}

#[cfg(test)]
mod tests {
    use datadam_core::domain::{Cell, ColumnMeta, ColumnOrigin};
    use datadam_core::testing::with_off_ui;

    use super::*;

    fn rows(values: &[&str]) -> Rows {
        let row = |v: &&str| vec![Cell::Text((*v).into())];
        values.iter().map(row).collect::<Vec<_>>().into()
    }

    fn set(values: &[&str]) -> ResultSet {
        ResultSet {
            columns: vec![ColumnMeta {
                name: "a".into(),
                type_name: "TEXT".into(),
                origin: None,
            }],
            rows: rows(values),
            ..ResultSet::default()
        }
    }

    fn done(affected_rows: u64) -> ResultSet {
        ResultSet {
            affected_rows,
            ..ResultSet::default()
        }
    }

    #[test]
    fn the_first_set_with_rows_is_shown() {
        let cut = ResultSet {
            truncated: true,
            ..set(&["3"])
        };
        let results = Results::from(vec![done(2), set(&["1", "2"]), done(3), cut]);
        assert_eq!((results.shown, results.rows, results.affected), (1, 3, 5));
        assert!(results.has_rows && results.truncated && results.goes_on);
        assert_eq!(results.sets.len(), 4);

        // Without rows it is the last one.
        let results = Results::from(vec![done(1), done(1)]);
        assert_eq!(results.shown, 1);
        assert!(!results.has_rows && !results.truncated);
        assert_eq!(Results::from(vec![]).shown, 0);
    }

    #[test]
    fn each_database_of_the_columns_is_named_once() {
        let from = |database: Option<&str>| ColumnMeta {
            name: "a".into(),
            type_name: "TEXT".into(),
            origin: database.map(|database| ColumnOrigin {
                database: database.into(),
                table: "t".into(),
                column: "a".into(),
            }),
        };
        let set = |databases: &[Option<&str>]| ResultSet {
            columns: databases.iter().map(|d| from(*d)).collect(),
            ..ResultSet::default()
        };
        let sets = vec![
            set(&[Some("shop"), None, Some("shop")]),
            set(&[Some("stock"), Some("shop")]),
        ];
        assert_eq!(Results::from(sets).databases, ["shop", "stock"]);
    }

    #[test]
    fn more_rows_say_whether_they_go_on() {
        for (old, expect) in [(["1", "2"], true), (["2", "1"], false)] {
            let mut results = Results::from(vec![set(&["1", "2", "3"])]);
            with_off_ui(|off| results.follow(&rows(&old), off));
            assert_eq!(results.goes_on, expect, "{old:?}");
        }
    }
}
