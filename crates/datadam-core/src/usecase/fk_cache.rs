//! The foreign keys of a connection's databases, loaded when a result needs
//! them, and the links they give a result's columns.

use std::collections::HashMap;

use crate::domain::fk::{ColumnLink, link_columns};
use crate::domain::{ColumnMeta, ForeignKey};

#[derive(Clone, Debug)]
enum Entry {
    Loading,
    Ready(Vec<ForeignKey>),
    Failed,
}

/// Foreign keys per database of one connection.
#[derive(Clone, Debug, Default)]
pub struct FkCache {
    by_database: HashMap<String, Entry>,
    changes: u64,
}

impl FkCache {
    /// Marks the databases not known (or asked for) yet as loading, and
    /// returns them: those are the ones to fetch.
    pub fn request(&mut self, databases: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut wanted = Vec::new();
        for database in databases {
            if database.is_empty() || self.by_database.contains_key(&database) {
                continue;
            }
            self.by_database.insert(database.clone(), Entry::Loading);
            wanted.push(database);
        }
        wanted
    }

    /// Stores what loading a database's foreign keys gave. A failure is
    /// remembered, so it is not asked again until [`FkCache::clear`].
    pub fn loaded(&mut self, database: String, result: Result<Vec<ForeignKey>, String>) {
        let entry = match result {
            Ok(keys) => Entry::Ready(keys),
            Err(_) => Entry::Failed,
        };
        self.by_database.insert(database, entry);
        self.changes += 1;
    }

    /// Loads that will never be answered (the connection failed) are
    /// forgotten, so they are asked again later.
    pub fn forget_loading(&mut self) {
        self.by_database.retain(|_, e| !matches!(e, Entry::Loading));
    }

    /// Forgets everything (refresh).
    pub fn clear(&mut self) {
        self.by_database.clear();
        self.changes += 1;
    }

    /// Goes up when other keys are known, so that the links can be kept until then.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    pub fn is_loading(&self, database: &str) -> bool {
        matches!(self.by_database.get(database), Some(Entry::Loading))
    }

    /// The foreign keys of a database, once loaded.
    pub fn get(&self, database: &str) -> Option<&[ForeignKey]> {
        match self.by_database.get(database) {
            Some(Entry::Ready(keys)) => Some(keys),
            _ => None,
        }
    }

    /// Foreign key link of each of `columns`.
    pub fn links(&self, columns: &[ColumnMeta]) -> Vec<Option<ColumnLink>> {
        link_columns(columns, |db| self.get(db))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fk() -> ForeignKey {
        ForeignKey {
            name: "fk".into(),
            table: "orders".into(),
            columns: vec!["customer_id".into()],
            ref_database: "shop".into(),
            ref_table: "customer".into(),
            ref_columns: vec!["id".into()],
        }
    }

    #[test]
    fn asks_each_database_once() {
        let mut cache = FkCache::default();
        assert_eq!(
            cache.request(["shop".into(), "".into(), "shop".into()]),
            ["shop"]
        );
        assert!(cache.is_loading("shop"));
        assert!(cache.request(["shop".into()]).is_empty());
        cache.loaded("shop".into(), Ok(vec![fk()]));
        assert_eq!(cache.get("shop"), Some(&[fk()][..]));
        assert!(cache.request(["shop".into()]).is_empty());
    }

    #[test]
    fn a_failed_load_is_not_retried_until_cleared() {
        let mut cache = FkCache::default();
        cache.request(["shop".into()]);
        cache.loaded("shop".into(), Err("denied".into()));
        assert_eq!(cache.get("shop"), None);
        assert!(cache.request(["shop".into()]).is_empty());
        cache.clear();
        assert_eq!(cache.request(["shop".into()]), ["shop"]);
    }

    #[test]
    fn forgetting_loads_keeps_what_arrived() {
        let mut cache = FkCache::default();
        cache.request(["a".into(), "b".into()]);
        cache.loaded("a".into(), Ok(vec![]));
        cache.forget_loading();
        assert!(!cache.is_loading("b"));
        assert!(cache.get("a").is_some());
        assert_eq!(cache.request(["b".into()]), ["b"]);
    }
}
