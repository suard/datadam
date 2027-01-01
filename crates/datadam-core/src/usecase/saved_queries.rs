//! Saving queries under a name: what a change does, what may be saved, and
//! finding one.

use crate::domain::sql::{is_write, split_statements};
use crate::domain::text::cut_short;
use crate::domain::{
    ConnId, Dialect, MAX_QUERY_NAME, MAX_SAVED_SQL, NotSavable, QueryChange, QueryHome, QueryId,
    QueryRefused, SavedQuery, new_id,
};

/// How much of a statement an error shows, in characters.
const SHOWN: usize = 200;

/// Makes one change. After an `Err` the queries are as they were.
pub fn apply(
    queries: &mut Vec<SavedQuery>,
    change: QueryChange,
) -> Result<Option<SavedQuery>, QueryRefused> {
    match change {
        QueryChange::Add {
            name,
            home,
            sql,
            replace,
        } => {
            let name = checked(&name)?;
            let taken = with_name(queries, home.conn, &name, None);
            if let Some(taken) = taken
                && replace != Some(taken)
            {
                return Err(QueryRefused::NameTaken(taken));
            }
            let opened = next_opened(queries);
            let old = taken.and_then(|id| position(queries, id).ok());
            let query = SavedQuery {
                id: taken.unwrap_or_else(|| free_id(queries)),
                name,
                conn: home.conn,
                conn_name: home.conn_name,
                driver: home.driver,
                conn_deleted: false,
                database: home.database,
                sql,
                change: old.map_or(1, |at| queries[at].change + 1),
                opened,
            };
            match old {
                Some(at) => queries[at] = query.clone(),
                None => queries.push(query.clone()),
            }
            Ok(Some(query))
        }
        QueryChange::Update {
            id,
            seen,
            sql,
            home,
        } => {
            let at = position(queries, id)?;
            if seen.is_some_and(|seen| seen != queries[at].change) {
                return Err(QueryRefused::ChangedElsewhere);
            }
            if let Some(home) = &home
                && let Some(taken) = with_name(queries, home.conn, &queries[at].name, Some(id))
            {
                return Err(QueryRefused::NameTaken(taken));
            }
            let query = &mut queries[at];
            let moved = home.is_some_and(|home| move_to(query, home));
            if moved || query.sql != sql {
                query.sql = sql;
                query.change += 1;
            }
            Ok(Some(query.clone()))
        }
        QueryChange::Rename { id, name } => {
            let at = position(queries, id)?;
            let name = checked(&name)?;
            if let Some(taken) = with_name(queries, queries[at].conn, &name, Some(id)) {
                return Err(QueryRefused::NameTaken(taken));
            }
            let query = &mut queries[at];
            if query.name != name {
                query.name = name;
                query.change += 1;
            }
            Ok(Some(query.clone()))
        }
        QueryChange::Delete { id } => {
            queries.remove(position(queries, id)?);
            Ok(None)
        }
        QueryChange::Opened { id } => {
            let at = position(queries, id)?;
            let opened = next_opened(queries);
            queries[at].opened = opened;
            Ok(Some(queries[at].clone()))
        }
        QueryChange::ConnectionDeleted { conn, name, keep } => {
            if keep {
                for query in queries.iter_mut().filter(|query| query.conn == conn) {
                    query.conn_deleted = true;
                    query.conn_name.clone_from(&name);
                }
            } else {
                queries.retain(|query| query.conn != conn);
            }
            Ok(None)
        }
    }
}

/// Puts a query on another connection or database. Says whether it was elsewhere.
fn move_to(query: &mut SavedQuery, home: QueryHome) -> bool {
    let moved = (query.conn, &query.database) != (home.conn, &home.database);
    query.conn = home.conn;
    query.conn_name = home.conn_name;
    query.driver = home.driver;
    query.conn_deleted = false;
    query.database = home.database;
    moved
}

fn checked(name: &str) -> Result<String, QueryRefused> {
    let name = name.trim();
    match name.chars().count() {
        1..=MAX_QUERY_NAME => Ok(name.to_owned()),
        _ => Err(QueryRefused::BadName),
    }
}

fn position(queries: &[SavedQuery], id: QueryId) -> Result<usize, QueryRefused> {
    let at = queries.iter().position(|query| query.id == id);
    at.ok_or(QueryRefused::Gone)
}

/// The query of `conn` with this name, where capitals make no difference. Not `own`.
fn with_name(
    queries: &[SavedQuery],
    conn: ConnId,
    name: &str,
    own: Option<QueryId>,
) -> Option<QueryId> {
    let name = name.to_lowercase();
    let found = queries.iter().find(|query| {
        query.conn == conn && Some(query.id) != own && query.name.to_lowercase() == name
    });
    found.map(|query| query.id)
}

fn next_opened(queries: &[SavedQuery]) -> u64 {
    let last = queries.iter().map(|query| query.opened).max();
    last.unwrap_or(0).saturating_add(1)
}

/// [`new_id`] is the time, so it can give one twice.
fn free_id(queries: &[SavedQuery]) -> QueryId {
    let mut id = new_id();
    while position(queries, id).is_ok() {
        id = id.wrapping_add(1);
    }
    id
}

/// Whether `sql` has something to save, and only reads in each of `dialects`. A
/// guard against mistakes, with the limits of [`is_write`]. Takes longer for more
/// text: that is a job of the worker.
pub fn may_save(sql: &str, dialects: &[Dialect]) -> Result<(), NotSavable> {
    if sql.len() > MAX_SAVED_SQL {
        return Err(NotSavable::TooLarge);
    }
    if sql.trim().is_empty() {
        return Err(NotSavable::Empty);
    }
    for &dialect in dialects {
        let statements = split_statements(dialect, sql);
        if statements.is_empty() {
            return Err(NotSavable::Empty);
        }
        let statements = statements.into_iter().map(|range| &sql[range]);
        for statement in statements {
            if is_write(dialect, statement) {
                let statement = cut_short(statement, SHOWN).into_owned();
                return Err(NotSavable::Writes { statement });
            }
        }
    }
    Ok(())
}

/// Where the queries are that have each word of `typed` in their name, connection
/// or database, the one that was opened last first. `names` gives the name of the
/// connection, as it is shown.
pub fn find<'q>(
    queries: &'q [SavedQuery],
    names: impl Fn(&'q SavedQuery) -> &'q str,
    typed: &str,
) -> Vec<usize> {
    let typed = typed.to_lowercase();
    let words: Vec<&str> = typed.split_whitespace().collect();
    let has_all = |query: &'q SavedQuery| {
        if words.is_empty() {
            return true;
        }
        let database = query.database.as_deref().unwrap_or_default();
        let texts = [&query.name, names(query), database].map(str::to_lowercase);
        words
            .iter()
            .all(|word| texts.iter().any(|text| text.contains(word)))
    };
    let mut found: Vec<usize> = (0..queries.len())
        .filter(|&at| has_all(&queries[at]))
        .collect();
    found.sort_by_key(|&at| std::cmp::Reverse((queries[at].opened, queries[at].id)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::DriverKind;

    fn home(conn: ConnId, database: Option<&str>) -> QueryHome {
        QueryHome {
            conn,
            conn_name: format!("Connection {conn}"),
            driver: DriverKind::MySql,
            database: database.map(str::to_owned),
        }
    }

    fn add(conn: ConnId, name: &str) -> QueryChange {
        QueryChange::Add {
            name: name.into(),
            home: home(conn, None),
            sql: "SELECT 1".into(),
            replace: None,
        }
    }

    fn update(id: QueryId, seen: Option<u64>, sql: &str, home: Option<QueryHome>) -> QueryChange {
        QueryChange::Update {
            id,
            seen,
            sql: sql.into(),
            home,
        }
    }

    /// Queries with these names, each on its connection.
    fn saved(names: &[(ConnId, &str)]) -> Vec<SavedQuery> {
        let mut queries = Vec::new();
        for &(conn, name) in names {
            apply(&mut queries, add(conn, name)).unwrap();
        }
        queries
    }

    /// A change that must be refused, and change nothing.
    fn refused(queries: &[SavedQuery], change: QueryChange) -> QueryRefused {
        let mut after = queries.to_vec();
        let error = apply(&mut after, change).unwrap_err();
        assert_eq!(after, queries);
        error
    }

    #[test]
    fn a_new_query_is_kept_as_it_was_given() {
        let mut queries = Vec::new();
        let change = QueryChange::Add {
            name: "  Orders \n".into(),
            home: home(7, Some("shop")),
            sql: " SELECT 1 ".into(),
            replace: None,
        };
        let query = apply(&mut queries, change).unwrap().unwrap();
        assert_eq!(queries, std::slice::from_ref(&query));
        assert_eq!((&*query.name, &*query.sql), ("Orders", " SELECT 1 "));
        assert_eq!((query.conn, &*query.conn_name), (7, "Connection 7"));
        assert_eq!(query.database.as_deref(), Some("shop"));
        assert!(!query.conn_deleted);
    }

    #[test]
    fn a_name_has_1_to_100_characters() {
        let queries = saved(&[(1, "a")]);
        for bad in ["", "  ", &"é".repeat(101)] {
            assert_eq!(refused(&queries, add(1, bad)), QueryRefused::BadName);
            let rename = QueryChange::Rename {
                id: queries[0].id,
                name: bad.into(),
            };
            assert_eq!(refused(&queries, rename), QueryRefused::BadName);
        }
        assert!(apply(&mut queries.clone(), add(1, &"é".repeat(100))).is_ok());
    }

    #[test]
    fn a_name_is_unique_for_its_connection() {
        let mut queries = saved(&[(1, "Élan"), (1, "b")]);
        let (first, second) = (queries[0].id, queries[1].id);
        let taken = QueryRefused::NameTaken(first);
        assert_eq!(refused(&queries, add(1, " éLAN ")), taken);
        let rename = |name: &str| QueryChange::Rename {
            id: second,
            name: name.into(),
        };
        assert_eq!(refused(&queries, rename("élan")), taken);
        // On another connection it may be used, and its own name is not taken.
        let other = apply(&mut queries, add(2, "élan")).unwrap().unwrap();
        let renamed = apply(&mut queries, rename("B")).unwrap().unwrap();
        assert_eq!((&*renamed.name, renamed.change), ("B", 2));
        // Nor may it move to where the name is taken.
        let moved = update(other.id, None, "SELECT 2", Some(home(1, None)));
        assert_eq!(refused(&queries, moved), taken);
    }

    #[test]
    fn a_query_replaces_only_the_one_that_was_asked_about() {
        let mut queries = saved(&[(1, "a"), (1, "b")]);
        let (a, b) = (queries[0].id, queries[1].id);
        let replace = |id| QueryChange::Add {
            name: "A".into(),
            home: home(1, Some("x")),
            sql: "SELECT 2".into(),
            replace: Some(id),
        };
        assert_eq!(refused(&queries, replace(b)), QueryRefused::NameTaken(a));
        let query = apply(&mut queries, replace(a)).unwrap().unwrap();
        // A tab that has the old one open sees that it was changed.
        assert_eq!((query.id, query.change, &*query.sql), (a, 2, "SELECT 2"));
        assert_eq!(queries.len(), 2);
        // The other one was deleted or renamed meanwhile: nothing to replace.
        queries.retain(|query| query.id != a);
        let query = apply(&mut queries, replace(a)).unwrap().unwrap();
        assert_eq!((query.change, queries.len()), (1, 2));
        assert!(queries.iter().any(|query| query.id == b));
    }

    #[test]
    fn an_update_knows_of_a_change_elsewhere() {
        let mut queries = saved(&[(1, "a")]);
        let id = queries[0].id;
        let change = |sql: &str, seen| update(id, seen, sql, None);
        let first = apply(&mut queries, change("SELECT 2", Some(1)));
        assert_eq!(first.unwrap().unwrap().change, 2);
        let second = refused(&queries, change("SELECT 3", Some(1)));
        assert_eq!(second, QueryRefused::ChangedElsewhere);
        // Replace: whatever is there.
        let query = apply(&mut queries, change("SELECT 3", None));
        let query = query.unwrap().unwrap();
        assert_eq!((query.change, &*query.sql), (3, "SELECT 3"));
        // The same again is no change.
        let same = apply(&mut queries, change("SELECT 3", Some(3)));
        assert_eq!(same.unwrap().unwrap().change, 3);
    }

    #[test]
    fn an_update_leaves_the_connection_unless_it_gives_one() {
        let mut queries = saved(&[(1, "a")]);
        let id = queries[0].id;
        queries[0].database = Some("shop".into());
        let query = apply(&mut queries, update(id, None, "SELECT 2", None));
        let query = query.unwrap().unwrap();
        assert_eq!((query.conn, query.database.as_deref()), (1, Some("shop")));
        let moved = update(id, None, "SELECT 2", Some(home(1, None)));
        let query = apply(&mut queries, moved).unwrap().unwrap();
        assert_eq!((query.change, query.database), (3, None));
    }

    #[test]
    fn what_was_deleted_elsewhere_is_gone() {
        let mut queries = saved(&[(1, "a"), (1, "b")]);
        let id = queries[0].id;
        assert_eq!(apply(&mut queries, QueryChange::Delete { id }), Ok(None));
        assert_eq!(queries.len(), 1);
        let name = String::from("c");
        for change in [
            update(id, None, "SELECT 2", None),
            QueryChange::Rename { id, name },
            QueryChange::Delete { id },
            QueryChange::Opened { id },
        ] {
            assert_eq!(refused(&queries, change), QueryRefused::Gone);
        }
    }

    #[test]
    fn a_deleted_connection_leaves_or_takes_its_queries() {
        let queries = saved(&[(1, "a"), (2, "a"), (1, "b")]);
        let deleted = |keep| QueryChange::ConnectionDeleted {
            conn: 1,
            name: "Shop".into(),
            keep,
        };
        let mut gone = queries.clone();
        assert_eq!(apply(&mut gone, deleted(false)), Ok(None));
        assert_eq!(gone, [queries[1].clone()]);

        let mut kept = queries.clone();
        assert_eq!(apply(&mut kept, deleted(true)), Ok(None));
        assert_eq!(kept[1], queries[1]);
        for at in [0, 2] {
            assert!(kept[at].conn_deleted);
            assert_eq!(kept[at].conn_name, "Shop");
            // An open tab can still save it.
            assert_eq!(kept[at].change, queries[at].change);
        }
        // Saving it on another connection makes that its own.
        let moved = update(kept[0].id, Some(1), "SELECT 1", Some(home(3, None)));
        let query = apply(&mut kept, moved).unwrap().unwrap();
        assert_eq!(
            (query.conn, query.conn_deleted, query.change),
            (3, false, 2)
        );
        assert_eq!(query.conn_name, "Connection 3");
    }

    #[test]
    fn an_id_is_never_given_twice() {
        let mut queries = Vec::new();
        for n in 0..1000 {
            apply(&mut queries, add(1, &n.to_string())).unwrap();
        }
        let ids: std::collections::HashSet<_> = queries.iter().map(|query| query.id).collect();
        assert_eq!(ids.len(), 1000);
    }

    fn names<'a>(queries: &'a [SavedQuery], typed: &str) -> Vec<&'a str> {
        let found = find(queries, |query| &query.conn_name, typed);
        found.into_iter().map(|at| &*queries[at].name).collect()
    }

    #[test]
    fn what_was_opened_last_comes_first() {
        let mut queries = saved(&[(1, "a"), (1, "b"), (1, "c")]);
        // One that was never opened counts from when it was saved.
        assert_eq!(names(&queries, ""), ["c", "b", "a"]);
        let id = queries[0].id;
        let opened = apply(&mut queries, QueryChange::Opened { id }).unwrap();
        // That is no change of the query itself.
        assert_eq!(opened.unwrap().change, 1);
        assert_eq!(names(&queries, " "), ["a", "c", "b"]);
        apply(&mut queries, add(1, "d")).unwrap();
        assert_eq!(names(&queries, ""), ["d", "a", "c", "b"]);
    }

    #[test]
    fn each_word_has_to_be_somewhere() {
        let mut queries = saved(&[(1, "Orders without payment"), (2, "Payments per month")]);
        queries[0].conn_name = "Shop ÉÉN".into();
        queries[1].database = Some("archive".into());
        queries[1].sql = "SELECT secret".into();
        for (typed, found) in [
            ("PAY", &["Payments per month", "Orders without payment"][..]),
            ("month pay", &["Payments per month"]),
            ("pay  één", &["Orders without payment"]),
            ("arch pay", &["Payments per month"]),
            ("arch orders", &[]),
            ("secret", &[]),
        ] {
            assert_eq!(names(&queries, typed), found, "{typed:?}");
        }
    }

    const MYSQL: &[Dialect] = &[Dialect::MySql];
    const POSTGRES: &[Dialect] = &[Dialect::Postgres];
    const BOTH: &[Dialect] = &[Dialect::MySql, Dialect::Postgres];

    /// The statement that is in the way.
    fn writes(sql: &str, dialects: &[Dialect]) -> String {
        match may_save(sql, dialects) {
            Err(NotSavable::Writes { statement }) => statement,
            other => panic!("{sql}: {other:?}"),
        }
    }

    #[test]
    fn only_what_reads_may_be_saved() {
        for sql in [
            "SELECT 1",
            "select a from t; -- and\nselect b from t;",
            "EXPLAIN SELECT 1",
            "SHOW search_path",
            "SELECT 'DELETE FROM t'",
        ] {
            assert_eq!(may_save(sql, BOTH), Ok(()), "{sql}");
        }
        assert_eq!(may_save("SHOW TABLES; USE shop", MYSQL), Ok(()));
        for sql in ["UPDATE t SET a = 1", "SET a = 1", "BEGIN", "DROP TABLE t"] {
            assert_eq!(writes(sql, MYSQL), sql);
            assert_eq!(writes(sql, POSTGRES), sql);
        }
        let outfile = "SELECT 1 INTO OUTFILE '/tmp/x'";
        assert_eq!(writes(outfile, BOTH), outfile);
    }

    #[test]
    fn it_has_to_read_in_each_dialect() {
        let next = "SELECT nextval('s')";
        assert_eq!(may_save(next, MYSQL), Ok(()));
        assert_eq!(writes(next, POSTGRES), next);
        assert_eq!(writes(next, BOTH), next);
        assert_eq!(writes("DESCRIBE t", BOTH), "DESCRIBE t");
    }

    #[test]
    fn the_statement_that_writes_is_named() {
        let sql = "SELECT 1;\n  DELETE FROM t WHERE a = 1 ;SELECT 2";
        assert_eq!(writes(sql, MYSQL), "DELETE FROM t WHERE a = 1");
        let long = format!("UPDATE t SET a = '{}'", "é".repeat(300));
        let shown = writes(&long, MYSQL);
        assert_eq!(shown.chars().count(), SHOWN + 1);
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn there_has_to_be_a_statement() {
        for sql in ["", " \n", "-- only this", "/* a */ ; ;"] {
            assert_eq!(may_save(sql, BOTH), Err(NotSavable::Empty), "{sql:?}");
        }
    }

    #[test]
    fn a_megabyte_may_be_saved_and_no_more() {
        let mut sql = format!("SELECT '{}'", "x".repeat(MAX_SAVED_SQL - 9));
        assert_eq!(sql.len(), 1_048_576);
        assert_eq!(may_save(&sql, BOTH), Ok(()));
        sql.push(' ');
        assert_eq!(may_save(&sql, BOTH), Err(NotSavable::TooLarge));
    }
}
