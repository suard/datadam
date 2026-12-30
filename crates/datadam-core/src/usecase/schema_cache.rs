//! The names in a connection's databases, for the suggestions in the SQL
//! editor. Loaded once per database, and again when the tables changed.

use std::collections::HashMap;
use std::sync::Arc;

use crate::domain::Schema;

#[derive(Clone, Debug, Default)]
struct Entry {
    /// What was loaded last; it stays until something newer is there.
    schema: Option<Arc<Schema>>,
    loading: bool,
    /// The tables changed after what is loading now was asked for.
    again: bool,
    error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SchemaCache {
    by_database: HashMap<String, Entry>,
}

impl SchemaCache {
    /// Whether to load this database: nobody asked for it yet. A failure is
    /// not asked again by itself.
    #[must_use]
    pub fn request(&mut self, database: &str) -> bool {
        if database.is_empty() || self.by_database.contains_key(database) {
            return false;
        }
        let entry = self.by_database.entry(database.into()).or_default();
        entry.loading = true;
        true
    }

    /// The tables changed: the databases to load again. What is known stays
    /// until then.
    #[must_use]
    pub fn outdated(&mut self) -> Vec<String> {
        let mut wanted = Vec::new();
        for (database, entry) in &mut self.by_database {
            if entry.loading {
                entry.again = true;
            } else {
                entry.loading = true;
                wanted.push(database.clone());
            }
        }
        wanted
    }

    /// Stores the answer. Returns whether to load it once more, because the
    /// tables changed in the meantime.
    #[must_use]
    pub fn loaded(&mut self, database: &str, result: Result<Arc<Schema>, String>) -> bool {
        let entry = self.by_database.entry(database.into()).or_default();
        match result {
            Ok(schema) => {
                entry.schema = Some(schema);
                entry.error = None;
            }
            Err(e) => entry.error = Some(e),
        }
        entry.loading = std::mem::take(&mut entry.again);
        entry.loading
    }

    /// Loads that will never be answered (the connection failed) are
    /// forgotten, so they are asked again later.
    pub fn forget_loading(&mut self) {
        self.by_database.retain(|_, e| {
            let waited = std::mem::take(&mut e.loading);
            e.again = false;
            !waited || e.schema.is_some()
        });
    }

    /// Forgets everything (refresh).
    pub fn clear(&mut self) {
        self.by_database.clear();
    }

    pub fn get(&self, database: &str) -> Option<&Schema> {
        self.by_database.get(database)?.schema.as_deref()
    }

    pub fn is_loading(&self, database: &str) -> bool {
        self.by_database.get(database).is_some_and(|e| e.loading)
    }

    /// Why there are no names of this database.
    pub fn error(&self, database: &str) -> Option<&str> {
        self.by_database.get(database)?.error.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_is_loaded_once() {
        let mut cache = SchemaCache::default();
        assert!(cache.request("shop"));
        assert!(!cache.request("shop"), "on its way");
        assert!(cache.is_loading("shop"));
        assert!(!cache.loaded("shop", Ok(Arc::default())));
        assert!(!cache.request("shop"));
        assert!(cache.get("shop").is_some());
        assert!(!cache.request(""));
    }

    #[test]
    fn a_failure_is_remembered_until_a_refresh() {
        let mut cache = SchemaCache::default();
        assert!(cache.request("shop"));
        assert!(!cache.loaded("shop", Err("denied".into())));
        assert_eq!(cache.error("shop"), Some("denied"));
        assert!(!cache.request("shop"));
        cache.clear();
        assert!(cache.request("shop"));
    }

    #[test]
    fn what_is_known_stays_while_it_loads_again() {
        let mut cache = SchemaCache::default();
        assert!(cache.request("shop"));
        assert!(cache.outdated().is_empty(), "already on its way");
        assert!(cache.loaded("shop", Ok(Arc::default())), "but too early");
        assert!(!cache.loaded("shop", Ok(Arc::default())));
        assert_eq!(cache.outdated(), ["shop"]);
        assert!(cache.get("shop").is_some());
        assert!(!cache.loaded("shop", Err("gone".into())));
        assert!(cache.get("shop").is_some());
    }

    #[test]
    fn a_load_without_an_answer_is_asked_again() {
        let mut cache = SchemaCache::default();
        assert!(cache.request("shop"));
        cache.forget_loading();
        assert!(!cache.is_loading("shop"));
        assert!(cache.request("shop"));
    }
}
