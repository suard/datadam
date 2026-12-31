//! Which columns the tables of a query have, through its CTEs and subqueries.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::Names;
use super::scope::{Clause, Scope, Source, What};
use super::tokens::{Kind, Tok};
use crate::domain::{Dialect, Schema, SchemaTable, TableColumn};

/// Queries in queries, before we stop looking.
const DEEPEST: usize = 32;
/// Of one query. A `SELECT *` of a `SELECT *` can double them every time.
const MOST_COLUMNS: usize = 5_000;

#[derive(Clone, Debug)]
pub(super) struct Col<'n> {
    pub name: Cow<'n, str>,
    /// The column it comes from, as far as that is clear.
    pub info: Option<&'n TableColumn>,
}

/// A table of the server.
#[derive(Clone, Copy)]
pub(super) struct Real<'n> {
    pub database: &'n str,
    pub schema: &'n Schema,
    pub table: &'n SchemaTable,
}

pub(super) struct Resolver<'s, 'a, 'n> {
    pub dialect: Dialect,
    pub scope: &'s Scope<'a>,
    pub names: &'s Names<'n>,
    /// Databases in the query that are not loaded yet.
    pub wanted: RefCell<Vec<String>>,
    /// Per group with a query. `None` while we are at it.
    known: RefCell<HashMap<usize, Option<Rc<Vec<Col<'n>>>>>>,
}

impl<'s, 'a, 'n> Resolver<'s, 'a, 'n> {
    pub fn new(dialect: Dialect, scope: &'s Scope<'a>, names: &'s Names<'n>) -> Self {
        Self {
            dialect,
            scope,
            names,
            wanted: RefCell::default(),
            known: RefCell::default(),
        }
    }

    /// The database with this name, as the server writes it. The default one is
    /// there for sure, also while the list is not.
    pub fn database(&self, name: &str) -> Option<&'n str> {
        let listed = self.names.databases.iter().map(String::as_str);
        let mut all = listed.chain(self.names.default);
        all.clone()
            .find(|d| *d == name)
            .or_else(|| all.find(|d| d.eq_ignore_ascii_case(name)))
    }

    /// The names in a database; asks for them when they are not there yet.
    pub fn schema(&self, database: &str) -> Option<&'n Schema> {
        let found = (self.names.schema)(database);
        if found.is_none() {
            let mut wanted = self.wanted.borrow_mut();
            if !wanted.iter().any(|w| w == database) {
                wanted.push(database.to_string());
            }
        }
        found
    }

    pub fn default_schema(&self) -> Option<(&'n str, &'n Schema)> {
        let database = self.names.default?;
        Some((database, self.schema(database)?))
    }

    pub fn table(&self, path: &[String]) -> Option<Real<'n>> {
        let (name, before) = path.split_last()?;
        let (database, schema) = match before.last() {
            Some(database) => {
                let database = self.database(database)?;
                (database, self.schema(database)?)
            }
            None => self.default_schema()?,
        };
        let table = schema.table(name)?;
        Some(Real {
            database,
            schema,
            table,
        })
    }

    /// The table of the server that a source is, not a CTE with that name.
    pub fn real(&self, source: &Source) -> Option<Real<'n>> {
        match &source.what {
            What::Named(path) if self.cte(path, source.at).is_none() => self.table(path),
            _ => None,
        }
    }

    fn cte(&self, path: &[String], at: usize) -> Option<&'s super::scope::Cte> {
        let [name] = path else { return None };
        let group = self.group_of(at);
        let ctes = self.scope.ctes(group, at);
        ctes.into_iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }

    fn group_of(&self, token: usize) -> usize {
        let nodes = &self.scope.statement.nodes;
        // Tokens in a group are in order.
        (0..nodes.len())
            .find(|g| nodes[*g].binary_search(&token).is_ok())
            .unwrap_or(0)
    }

    pub fn columns(&self, source: &Source) -> Rc<Vec<Col<'n>>> {
        self.columns_at(source, 0)
    }

    fn columns_at(&self, source: &Source, depth: usize) -> Rc<Vec<Col<'n>>> {
        let found = match &source.what {
            What::Named(path) => match self.cte(path, source.at) {
                Some(cte) => {
                    let body = cte.body.map(|b| self.query(b, depth + 1));
                    renamed(body.unwrap_or_default(), &cte.columns)
                }
                None => Rc::new(self.table(path).map_or_else(Vec::new, |real| {
                    let columns = real.table.columns.iter();
                    columns
                        .map(|c| Col {
                            name: Cow::Borrowed(c.name.as_str()),
                            info: Some(c),
                        })
                        .collect()
                })),
            },
            What::Query(group) => self.query(*group, depth + 1),
            What::Joins(_) | What::Unknown => Rc::default(),
        };
        renamed(found, &source.columns)
    }

    /// The columns that a query in parentheses gives, as far as they have a
    /// name.
    fn query(&self, group: usize, depth: usize) -> Rc<Vec<Col<'n>>> {
        if let Some(known) = self.known.borrow().get(&group) {
            return known.clone().unwrap_or_default();
        }
        if depth > DEEPEST {
            return Rc::default();
        }
        self.known.borrow_mut().insert(group, None);
        let statement = &self.scope.statement;
        let columns = match statement.group_at(group, 0) {
            // `((SELECT …) UNION (SELECT …))`
            Some(inner) => self.query(inner, depth + 1),
            None => {
                let mut sources = Vec::new();
                for source in &self.scope.levels[group].sources {
                    if source.block == 0 && !source.target {
                        self.scope.add_source(0, source, &mut sources);
                    }
                }
                let sources: Vec<_> = sources
                    .into_iter()
                    .map(|(_, s)| (s, self.columns_at(s, depth)))
                    .collect();
                let mut out = Vec::new();
                for item in self.select_list(group, 0) {
                    given_by(self.dialect, &item, &sources, &mut out);
                    if out.len() > MOST_COLUMNS {
                        break;
                    }
                }
                Rc::new(out)
            }
        };
        self.known.borrow_mut().insert(group, Some(columns.clone()));
        columns
    }

    /// The parts between the commas after `SELECT`.
    fn select_list(&self, group: usize, block: usize) -> Vec<Vec<Tok<'a>>> {
        let level = &self.scope.levels[group];
        let nodes = &self.scope.statement.nodes[group];
        let is_in =
            |n: usize| level.blocks.get(n) == Some(&block) && level.clauses[n] == Clause::Select;
        let mut items = vec![Vec::new()];
        for (n, i) in nodes.iter().enumerate() {
            // The word that starts the next clause still counts as in this one.
            let ends = level.blocks.get(n + 1) == Some(&block) && !is_in(n + 1);
            if !is_in(n) || ends {
                continue;
            }
            let tok = self.scope.statement.toks[*i];
            if tok.is_sign(",") {
                items.push(Vec::new());
            } else if tok.kind != Kind::Caret && !tok.is_any(&["DISTINCT", "ALL"]) {
                items.last_mut().expect("starts with one").push(tok);
            }
        }
        items
    }

    /// The names a select list gives to its columns itself.
    pub fn aliases(&self, group: usize, block: usize) -> Vec<String> {
        let items = self.select_list(group, block);
        let named = items.iter().filter_map(|i| alias(self.dialect, i));
        named.map(|(name, _)| name).collect()
    }
}

fn renamed<'n>(columns: Rc<Vec<Col<'n>>>, names: &[String]) -> Rc<Vec<Col<'n>>> {
    if names.is_empty() {
        return columns;
    }
    let own = names.iter().enumerate().map(|(i, name)| Col {
        name: Cow::Owned(name.clone()),
        info: columns.get(i).and_then(|c| c.info),
    });
    let rest = columns.iter().skip(names.len()).cloned();
    Rc::new(own.chain(rest).collect())
}

/// The alias of an item in a select list, and what is before it.
fn alias<'i, 'a>(dialect: Dialect, item: &'i [Tok<'a>]) -> Option<(String, &'i [Tok<'a>])> {
    let (last, before) = item.split_last()?;
    let previous = before.last()?;
    if !last.is_name() {
        return None;
    }
    if previous.is("AS") {
        return Some((last.name(), &before[..before.len() - 1]));
    }
    let after_value = previous.kind != Kind::Sign || previous.is_sign("(") || previous.is_sign("]");
    let is_word = last.kind == Kind::Word && (dialect.is_reserved(last.text) || last.is("END"));
    let after_word = previous.kind == Kind::Word
        && dialect.is_reserved(previous.text)
        && !previous.is_any(&["NULL", "TRUE", "FALSE", "END"]);
    (after_value && !is_word && !after_word).then(|| (last.name(), before))
}

/// The names in `a.b.c`.
pub(super) fn path(toks: &[Tok<'_>]) -> Option<Vec<String>> {
    let fits = |(i, t): (usize, &Tok<'_>)| {
        if i % 2 == 0 {
            t.is_name()
        } else {
            t.is_sign(".")
        }
    };
    (toks.len() % 2 == 1 && toks.iter().enumerate().all(fits))
        .then(|| toks.iter().step_by(2).map(Tok::name).collect())
}

/// How a query calls a source.
pub(super) fn called(source: &Source) -> Option<&str> {
    source.alias.as_deref().or(match &source.what {
        What::Named(path) => path.last().map(String::as_str),
        _ => None,
    })
}

type Given<'x, 'n> = [(&'x Source, Rc<Vec<Col<'n>>>)];

/// The columns that one item of a select list gives.
fn given_by<'n>(dialect: Dialect, item: &[Tok<'_>], from: &Given<'_, 'n>, out: &mut Vec<Col<'n>>) {
    let of = |name: &str| {
        let mut all = from.iter();
        all.find(|(s, _)| called(s).is_some_and(|c| c.eq_ignore_ascii_case(name)))
    };
    let find = |toks: &[Tok<'_>]| {
        let names = path(toks)?;
        let (column, before) = names.split_last()?;
        let is_it = |c: &&Col<'n>| c.name.eq_ignore_ascii_case(column);
        match before.last() {
            Some(source) => of(source)?.1.iter().find(is_it)?.info,
            None => from.iter().find_map(|(_, c)| c.iter().find(is_it))?.info,
        }
    };
    if let [.., last] = item
        && last.is_sign("*")
    {
        match item {
            [_] => out.extend(from.iter().flat_map(|(_, c)| c.iter().cloned())),
            [.., source, dot, _] if dot.is_sign(".") => {
                if let Some((_, columns)) = of(&source.name()) {
                    out.extend(columns.iter().cloned());
                }
            }
            _ => {}
        }
    } else if let Some((name, value)) = alias(dialect, item) {
        out.push(Col {
            name: Cow::Owned(name),
            info: find(value),
        });
    } else if let Some(names) = path(item)
        && let Some(name) = names.last()
    {
        out.push(Col {
            name: Cow::Owned(name.clone()),
            info: find(item),
        });
    }
}
