//! What fits at the caret, and in which order.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use super::matching::{self, Fit};
use super::resolve::{Col, Real, Resolver, called, path};
use super::scope::{Clause, Role, Scope, Source, Step, What};
use super::tokens::{Kind as TokKind, Tok};
use super::words::{self, Function};
use super::{Kind, MOST, Names, Suggestion};
use crate::domain::{Dialect, ForeignKey, SchemaTable, TableColumn, TableKind};

#[derive(Default)]
pub(super) struct Found {
    pub items: Vec<Suggestion>,
    pub opens: bool,
    pub wanted: Vec<String>,
}

/// `one_clause`: the outer query is written elsewhere, except for the clause at
/// the caret.
pub(super) fn find(
    dialect: Dialect,
    scope: &Scope<'_>,
    names: &Names<'_>,
    forced: bool,
    one_clause: bool,
) -> Found {
    let resolver = Resolver::new(dialect, scope, names);
    let steps = scope.steps();
    let typed = scope.statement.word.typed.as_str();
    let mut finder = Finder {
        dialect,
        scope,
        r: &resolver,
        sources: scope.sources(&steps),
        steps,
        typed,
        quoted: scope.statement.word.quoted,
        forced,
        one_clause,
        found: Vec::new(),
        opens: forced || !typed.is_empty(),
        least: 0,
    };
    finder.look();
    let enough = forced || typed.chars().count() >= finder.least;
    let opens = finder.opens;
    let items = if enough { finder.sorted() } else { Vec::new() };
    Found {
        items,
        opens,
        wanted: resolver.wanted.take(),
    }
}

/// How early a group of suggestions comes, when they match equally well.
mod tier {
    pub const FIRST: u8 = 0;
    pub const NEAR: u8 = 1;
    pub const OUTER: u8 = 2;
    pub const ALIAS: u8 = 3;
    pub const FUNCTION: u8 = 4;
    pub const LAST: u8 = 5;
}

/// A suggestion that is not worked out yet: there can be thousands.
enum Item<'n> {
    Table {
        table: &'n SchemaTable,
        database: &'n str,
        /// Write the database too.
        qualify: bool,
        via: Option<String>,
    },
    Column {
        column: Col<'n>,
        /// The table as the query calls it.
        of: Rc<str>,
        qualify: bool,
        link: Option<&'n ForeignKey>,
    },
    /// A name of the query itself, with what it is.
    Name(String, String),
    Join {
        condition: String,
        key: &'n ForeignKey,
    },
    Database(&'n str),
    Function(&'static Function),
    Word(&'static str),
}

type Key = (bool, bool, u8, Fit, Reverse<u32>, usize);

struct Candidate<'n> {
    key: Key,
    matched: Vec<Range<usize>>,
    item: Item<'n>,
}

struct Finder<'r, 's, 'a, 'n> {
    dialect: Dialect,
    scope: &'s Scope<'a>,
    r: &'r Resolver<'s, 'a, 'n>,
    /// What can be seen from the caret.
    sources: Vec<(usize, &'s Source)>,
    steps: Vec<Step>,
    typed: &'s str,
    quoted: bool,
    forced: bool,
    one_clause: bool,
    found: Vec<Candidate<'n>>,
    opens: bool,
    /// Letters to type before anything shows.
    least: usize,
}

impl<'s, 'a, 'n> Finder<'_, 's, 'a, 'n> {
    /// The node so many before the caret.
    fn back(&self, n: usize) -> Option<&Tok<'a>> {
        let step = self.steps.first()?;
        let node = step.node.checked_sub(n)?;
        self.scope.statement.tok(step.group, node)
    }

    fn look(&mut self) {
        let Some(step) = self.steps.first().copied() else {
            return;
        };
        let level = &self.scope.levels[step.group];
        if let Some(spot) = &self.scope.table_spot {
            match spot.path.as_slice() {
                [] => self.tables(spot.join, step),
                [.., database] => self.tables_in(database),
            }
            return;
        }
        let previous = self.back(1).copied();
        if previous.is_some_and(|t| t.is_sign(".")) {
            return self.after_dot(step);
        }
        if previous.is_some_and(|t| t.is_sign(":")) {
            return;
        }
        match level.role {
            Role::Names => return,
            Role::ColumnsOf(source) => {
                if previous.is_none_or(|t| t.is_sign(",")) {
                    let parent = self.scope.statement.groups[step.group].parent;
                    let used = self.names_in_level(step);
                    self.columns_of(&self.scope.levels[parent].sources[source], &used);
                }
                return;
            }
            Role::Using => return self.common(step),
            _ => {}
        }
        // The nearest query decides which clause this is.
        let is_query = |s: &Step| {
            matches!(
                self.scope.levels[s.group].role,
                Role::Query | Role::Derived { .. } | Role::Cte | Role::Joins | Role::Row
            )
        };
        let Some(at) = self.steps.iter().position(is_query) else {
            return;
        };
        let query = self.steps[at];
        let query_level = &self.scope.levels[query.group];
        let clause = query_level.clauses[query.node];
        let verb = query_level.verb.as_str();
        let inside = at > 0;

        if let Some(word) = previous.filter(|t| t.kind == TokKind::Word) {
            let word = word.text.to_ascii_uppercase();
            if self.after_word(&word, clause, verb) {
                return;
            }
        }
        if query_level.role == Role::Row {
            if self.wants_value(step) {
                self.functions();
                self.words(&["DEFAULT", "NULL", "TRUE", "FALSE", "CURRENT_TIMESTAMP"]);
            }
            return;
        }
        match clause {
            Clause::Start if query_level.blocks[query.node] > 0 => self.words(&["SELECT", "ALL"]),
            Clause::Start if inside || step.group > 0 => self.words(&["SELECT", "WITH"]),
            Clause::Start if !query_level.ctes.is_empty() || previous.is_some() => {
                self.words(&["SELECT", "INSERT INTO", "UPDATE", "DELETE FROM", "WITH"]);
            }
            Clause::Start => self.words(&words::statements(self.dialect)),
            Clause::With | Clause::Columns => {}
            Clause::Use => self.databases(tier::FIRST),
            Clause::Table | Clause::From | Clause::Using if !inside => {
                self.least = 2;
                self.words(&words::after_table(self.dialect, verb));
            }
            Clause::Insert => self.words(match self.dialect {
                Dialect::MySql => &["VALUES", "SELECT", "SET"],
                Dialect::Postgres => &["VALUES", "SELECT", "DEFAULT VALUES", "OVERRIDING"],
            }),
            Clause::Values | Clause::Conflict => self.words(match self.dialect {
                Dialect::MySql => &["ON DUPLICATE KEY UPDATE", "DUPLICATE KEY UPDATE"],
                Dialect::Postgres => &[
                    "ON CONFLICT",
                    "CONFLICT",
                    "DO UPDATE SET",
                    "DO NOTHING",
                    "RETURNING",
                ],
            }),
            Clause::Delete => {
                self.words(&["FROM"]);
                self.aliases();
            }
            Clause::Alter => self.alter(step),
            Clause::Other if inside => {
                self.least = 2;
                self.words(words::types(self.dialect));
                self.words(&words::other(self.dialect));
            }
            Clause::Other => {
                self.least = 2;
                self.words(&words::other(self.dialect));
            }
            Clause::Limit if !inside && self.wants_value(step) => {}
            _ if self.wants_value(step) => self.value(clause, step, query, inside),
            _ => {
                // `SELECT name n` can be on its way to an alias. That goes for
                // an `f` too, but there `FROM` is far likelier.
                if clause == Clause::Select && !inside && !self.typed.starts_with(['f', 'F']) {
                    self.least = 2;
                }
                let mut operators = words::operators(self.dialect, clause, inside);
                if self.one_clause && query.group == 0 {
                    operators.retain(|w| !words::OTHER_CLAUSES.contains(w));
                }
                self.words(&operators);
            }
        }
    }

    /// After words that leave little choice. Returns whether that is all.
    fn after_word(&mut self, word: &str, clause: Clause, verb: &str) -> bool {
        let callee = self.callee();
        match word {
            "AS" if callee.is_some_and(|c| c.is_any(&["CAST", "TRY_CAST"])) => {
                self.words(words::types(self.dialect));
            }
            "AS" if verb == "CREATE" => self.words(&["SELECT", "WITH"]),
            "AS" => {}
            "IS" => self.words(match self.dialect {
                Dialect::MySql => &["NULL", "NOT NULL", "TRUE", "FALSE", "NOT TRUE"],
                Dialect::Postgres => &[
                    "NULL",
                    "NOT NULL",
                    "TRUE",
                    "FALSE",
                    "DISTINCT FROM",
                    "NOT DISTINCT FROM",
                ],
            }),
            "NOT" if self.back(2).is_some_and(|t| t.is("IS")) => {
                self.words(&["NULL", "TRUE", "FALSE", "DISTINCT FROM"]);
            }
            "NOT" if self.back(2).is_some_and(|t| self.ends_value(t, 2)) => {
                self.words(&["IN", "LIKE", "BETWEEN", "REGEXP", "ILIKE"]);
            }
            "DROP" | "ALTER" if clause == Clause::Other => {
                self.words(words::after_drop(self.dialect));
            }
            "CREATE" | "SHOW" if clause != Clause::Other => return false,
            "INSERT" | "REPLACE" if clause != Clause::Other => return false,
            "FOR" | "DO" | "DUPLICATE" | "NULLS" | "GROUP" | "ORDER" | "PARTITION" | "NATURAL"
            | "INNER" | "CROSS" | "OUTER" | "LEFT" | "RIGHT" | "FULL" | "CREATE" | "SHOW"
            | "INSERT" => match words::after(self.dialect, word) {
                Some(next) => self.words(next),
                None => return false,
            },
            "DELETE" => {
                self.words(&["FROM"]);
                self.aliases();
            }
            "ON" if clause == Clause::Conflict => self.words(match self.dialect {
                Dialect::MySql => &["DUPLICATE KEY UPDATE"],
                Dialect::Postgres => &["CONFLICT"],
            }),
            _ => return false,
        }
        true
    }

    /// The word before the parentheses around the caret.
    fn callee(&self) -> Option<Tok<'a>> {
        let open = self.scope.statement.groups[self.steps.first()?.group].open?;
        Some(self.scope.statement.toks[open.checked_sub(1)?])
    }

    /// Whether a value has to come here, and not something to do with the one
    /// before it.
    fn wants_value(&self, step: Step) -> bool {
        let first = step.node == 0;
        first || !self.back(1).is_some_and(|t| self.ends_value(t, 1))
    }

    /// Whether a value can end with this token, `n` before the caret.
    fn ends_value(&self, tok: &Tok<'_>, n: usize) -> bool {
        match tok.kind {
            TokKind::Word => {
                self.back(n + 1).is_some_and(|t| t.is_sign("."))
                    || tok.is_any(&[
                        "NULL",
                        "TRUE",
                        "FALSE",
                        "END",
                        "CURRENT_TIMESTAMP",
                        "CURRENT_DATE",
                        "CURRENT_TIME",
                        "CURRENT_USER",
                        "DEFAULT",
                        "ASC",
                        "DESC",
                    ])
                    || !self.dialect.is_reserved(tok.text)
                        && !tok.is_any(&["DISTINCT", "ALL", "BY", "SET", "RETURNING", "OFFSET"])
            }
            TokKind::Quoted | TokKind::Value => true,
            // A group is there as its `(`.
            TokKind::Sign if tok.text == "(" || tok.text == "]" => true,
            // `SELECT *` and `t.*`, but not `a * b`.
            TokKind::Sign if tok.text == "*" => self.back(n + 1).is_none_or(|t| {
                t.is_sign(".") || t.is_sign(",") || t.is_any(&["SELECT", "DISTINCT", "ALL"])
            }),
            TokKind::Sign | TokKind::Caret => false,
        }
    }

    fn value(&mut self, clause: Clause, step: Step, query: Step, inside: bool) {
        if step.node == 0 && self.callee().is_some_and(|c| c.is("OVER")) {
            return self.words(&["PARTITION BY", "ORDER BY"]);
        }
        if step.node == 0 && self.callee().is_some_and(|c| c.is("EXISTS")) {
            return self.words(&["SELECT", "WITH"]);
        }
        let previous = self.back(1).copied();
        let after = |word: &str| previous.is_some_and(|t| t.is(word));
        let comma = previous.is_some_and(|t| t.is_sign(","));
        if clause == Clause::Set && !inside && (after("SET") || after("UPDATE") || comma) {
            return self.assigned(step);
        }
        if clause == Clause::On && !inside && (after("ON") || after("AND")) {
            self.conditions(after("ON"));
        }
        if previous.is_some_and(|t| t.is_sign("=")) {
            self.other_side(step);
        }
        self.columns();
        if matches!(clause, Clause::GroupBy | Clause::OrderBy | Clause::Having) {
            let block = self.scope.levels[query.group].blocks[query.node];
            // What was given a name for this is likelier than a bare column.
            let tier = match clause {
                Clause::GroupBy => tier::NEAR,
                _ => tier::FIRST,
            };
            for name in self.r.aliases(query.group, block) {
                self.offer(tier, Item::Name(name, "in this query".into()));
            }
        }
        self.aliases();
        self.functions();
        if after("SELECT") || inside && step.node == 0 {
            self.words(&["DISTINCT"]);
        }
        if inside && step.node == 0 {
            let is_call = self
                .callee()
                .is_some_and(|c| c.is_name() && !c.is("IN") && !self.dialect.is_reserved(c.text));
            let tier = if is_call { tier::LAST } else { tier::FIRST };
            self.words_at(tier, &["SELECT"]);
        }
        self.words(words::operands(self.dialect));
    }

    // ---- Tables ----

    fn tables(&mut self, join: bool, step: Step) {
        if step.node == 0 {
            self.words_at(tier::FIRST, &["SELECT"]);
        }
        let related = if join {
            self.related(step)
        } else {
            HashMap::new()
        };
        self.opens |= !related.is_empty();
        let at = self.scope.statement.nodes[step.group][step.node];
        let mut seen = HashSet::new();
        for cte in self.scope.ctes(step.group, at) {
            if !cte.name.is_empty() && seen.insert(cte.name.to_lowercase()) {
                let item = Item::Name(cte.name.clone(), "in this query".into());
                self.offer(tier::FIRST, item);
            }
        }
        if let Some((database, schema)) = self.r.default_schema() {
            for table in &schema.tables {
                let via = related.get(table.name.as_str()).cloned();
                let tier = if via.is_some() {
                    tier::FIRST
                } else {
                    tier::NEAR
                };
                let item = Item::Table {
                    table,
                    database,
                    qualify: false,
                    via,
                };
                self.offer(tier, item);
            }
        }
        self.databases(tier::ALIAS);
    }

    /// The tables with a foreign key to or from one before the caret, and the
    /// columns it goes by.
    fn related(&self, step: Step) -> HashMap<&'n str, String> {
        let mut out: HashMap<&str, String> = HashMap::new();
        let level = &self.scope.levels[step.group];
        let at = self.scope.statement.nodes[step.group][step.node];
        let mut before = Vec::new();
        for source in level.sources.iter().rev() {
            if source.at < at && source.block == level.blocks[step.node] {
                self.scope.add_source(0, source, &mut before);
            }
        }
        for real in before.iter().filter_map(|(_, s)| self.r.real(s)) {
            if Some(real.database) != self.r.names.default {
                continue;
            }
            for key in &real.schema.foreign_keys {
                if key.ref_database != real.database {
                    continue;
                }
                let other = if key.table == real.table.name {
                    &key.ref_table
                } else if key.ref_table == real.table.name {
                    &key.table
                } else {
                    continue;
                };
                out.entry(other)
                    .or_insert_with(|| format!("via {}", key.columns.join(", ")));
            }
        }
        out
    }

    fn tables_in(&mut self, database: &str) {
        let Some(database) = self.r.database(database) else {
            return;
        };
        self.opens = true;
        if let Some(schema) = self.r.schema(database) {
            for table in &schema.tables {
                let item = Item::Table {
                    table,
                    database,
                    qualify: false,
                    via: None,
                };
                self.offer(tier::FIRST, item);
            }
        }
    }

    fn databases(&mut self, tier: u8) {
        for name in self.r.names.databases {
            self.offer(tier, Item::Database(name));
        }
    }

    // ---- Columns ----

    fn after_dot(&mut self, step: Step) {
        let nodes = &self.scope.statement.nodes[step.group];
        let toks: Vec<Tok<'_>> = nodes[..step.node - 1]
            .iter()
            .map(|i| self.scope.statement.toks[*i])
            .collect();
        // The longest path that ends here.
        let mut start = toks.len();
        while start > 0 && toks[start - 1].is_name() {
            start -= 1;
            if start == 0 || !toks[start - 1].is_sign(".") {
                break;
            }
            start -= 1;
        }
        let Some(names) = path(&toks[start..]) else {
            return;
        };
        let in_list = start == 0
            || toks[start - 1].is_sign(",")
            || toks[start - 1].is_any(&["SELECT", "DISTINCT"]);
        let is_it = |s: &&(usize, &'s Source)| {
            let called = called(s.1);
            names.len() == 1 && called.is_some_and(|c| c.eq_ignore_ascii_case(&names[0]))
        };
        let source = self.sources.iter().find(is_it).map(|(_, s)| *s);
        if let Some(source) = source {
            self.opens = true;
            self.columns_of(source, &[]);
        } else if names.len() == 1
            && names[0].eq_ignore_ascii_case("excluded")
            && let Some(target) = self.target()
        {
            self.opens = true;
            self.columns_of(target, &[]);
        } else if let Some(real) = self.r.table(&names) {
            self.opens = true;
            self.real_columns(real, &links(real), tier::FIRST);
        } else if let [database] = names.as_slice() {
            return self.tables_in(database);
        }
        let level = &self.scope.levels[step.group];
        if in_list && level.clauses[step.node] == Clause::Select && self.typed.is_empty() {
            self.offer(tier::LAST, Item::Word("*"));
        }
    }

    fn target(&self) -> Option<&'s Source> {
        let levels = self.steps.iter().map(|s| &self.scope.levels[s.group]);
        levels.flat_map(|l| &l.sources).find(|s| s.target)
    }

    fn real_columns(&mut self, real: Real<'n>, links: &Links<'n>, tier: u8) {
        let of: Rc<str> = real.table.name.as_str().into();
        for info in &real.table.columns {
            let item = Item::Column {
                link: links.get(info.name.as_str()).copied(),
                column: Col {
                    name: info.name.as_str().into(),
                    info: Some(info),
                },
                of: of.clone(),
                qualify: false,
            };
            self.offer(tier, item);
        }
    }

    /// The columns of one table, without its name in front.
    fn columns_of(&mut self, source: &Source, used: &[String]) {
        let links = self.r.real(source).map(links).unwrap_or_default();
        let of: Rc<str> = called(source).unwrap_or("").into();
        for column in self.r.columns(source).iter() {
            if used.iter().any(|u| u.eq_ignore_ascii_case(&column.name)) {
                continue;
            }
            let item = Item::Column {
                link: links.get(column.name.as_ref()).copied(),
                column: column.clone(),
                of: of.clone(),
                qualify: false,
            };
            self.offer(tier::FIRST, item);
        }
    }

    /// The columns of everything that can be seen from here.
    fn columns(&mut self) {
        let nearest = self.sources.first().map(|(depth, _)| *depth);
        let sources: Vec<_> = self
            .sources
            .iter()
            .map(|(depth, s)| (Some(*depth) == nearest, *s, self.r.columns(s)))
            .collect();
        let mut count: HashMap<String, usize> = HashMap::new();
        for (_, _, columns) in sources.iter().filter(|(near, ..)| *near) {
            for c in columns.iter() {
                *count.entry(c.name.to_lowercase()).or_default() += 1;
            }
        }
        for (near, source, columns) in &sources {
            let links = self.r.real(source).map(links).unwrap_or_default();
            let of: Rc<str> = called(source).unwrap_or("").into();
            for column in columns.iter() {
                let shared = count
                    .get(&column.name.to_lowercase())
                    .is_some_and(|n| *n > 1);
                let item = Item::Column {
                    link: links.get(column.name.as_ref()).copied(),
                    column: column.clone(),
                    qualify: !of.is_empty() && (!near || shared),
                    of: of.clone(),
                };
                let tier = if *near { tier::NEAR } else { tier::OUTER };
                self.offer(tier, item);
            }
        }
        if self.sources.is_empty()
            && self.forced
            && let Some((database, schema)) = self.r.default_schema()
        {
            let mut links: HashMap<&str, Links<'_>> = HashMap::new();
            for key in &schema.foreign_keys {
                let of_table = links.entry(&key.table).or_default();
                of_table.extend(key.columns.iter().map(|c| (c.as_str(), key)));
            }
            let none = Links::new();
            for table in &schema.tables {
                let real = Real {
                    database,
                    schema,
                    table,
                };
                let links = links.get(table.name.as_str()).unwrap_or(&none);
                self.real_columns(real, links, tier::OUTER);
            }
        }
    }

    fn names_in_level(&self, step: Step) -> Vec<String> {
        let statement = &self.scope.statement;
        let toks = statement.nodes[step.group]
            .iter()
            .map(|i| &statement.toks[*i]);
        toks.filter(|t| t.is_name()).map(Tok::name).collect()
    }

    /// `SET |`: the columns that have no value yet.
    fn assigned(&mut self, step: Step) {
        let statement = &self.scope.statement;
        let level = &self.scope.levels[step.group];
        let nodes = &statement.nodes[step.group];
        let used: Vec<String> = (1..nodes.len())
            .filter(|n| level.clauses[*n] == Clause::Set)
            .filter(|n| statement.toks[nodes[*n]].is_sign("="))
            .map(|n| statement.toks[nodes[n - 1]].name())
            .collect();
        if let Some(target) = self.target() {
            return self.columns_of(target, &used);
        }
        if let [(_, only)] = self.sources[..] {
            return self.columns_of(only, &used);
        }
        self.columns();
        self.aliases();
    }

    /// `USING (|`: the columns that are on both sides.
    fn common(&mut self, step: Step) {
        let parent = self.scope.statement.groups[step.group].parent;
        let open = self.scope.statement.groups[step.group].open;
        let level = &self.scope.levels[parent];
        let mut before = Vec::new();
        for source in level.sources.iter().filter(|s| Some(s.at) < open) {
            self.scope.add_source(0, source, &mut before);
        }
        let Some(((_, last), others)) = before.split_last() else {
            return;
        };
        let others: HashSet<String> = others
            .iter()
            .flat_map(|(_, s)| {
                self.r
                    .columns(s)
                    .iter()
                    .map(|c| c.name.to_lowercase())
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut used = self.names_in_level(step);
        let own = self.r.columns(last);
        let apart = own
            .iter()
            .filter(|c| !others.contains(&c.name.to_lowercase()));
        used.extend(apart.map(|c| c.name.to_string()));
        self.opens = true;
        self.columns_of(last, &used);
    }

    fn alter(&mut self, step: Step) {
        let previous = self.back(1).copied();
        let after = |words: &[&str]| previous.is_some_and(|t| t.is_any(words));
        let adds = self.back(2).is_some_and(|t| t.is("ADD"));
        let source = self.scope.levels[step.group].sources.last();
        if after(&["COLUMN", "MODIFY", "CHANGE", "AFTER"]) {
            if let Some(source) = source.filter(|_| !adds) {
                self.columns_of(source, &[]);
            }
            return;
        }
        if after(&["ADD", "DROP", "ALTER", "RENAME"]) {
            // `COLUMN` can be left out.
            if let Some(source) = source.filter(|_| !after(&["ADD"])) {
                self.columns_of(source, &[]);
            }
            return self.words(&[
                "COLUMN",
                "INDEX",
                "CONSTRAINT",
                "PRIMARY KEY",
                "FOREIGN KEY",
                "UNIQUE",
                "TO",
            ]);
        }
        self.words(words::alter(self.dialect));
        if self.back(2).is_some_and(|t| t.is_any(&["ADD", "COLUMN"])) {
            self.words(words::types(self.dialect));
        }
    }

    // ---- Joins ----

    /// The sources before the caret that are tables, the newest first.
    fn joined(&self) -> Vec<(&'s Source, Real<'n>)> {
        let mut near: Vec<_> = self
            .sources
            .iter()
            .filter(|(depth, _)| *depth == 0)
            .filter_map(|(_, s)| Some((*s, self.r.real(s)?)))
            .collect();
        near.reverse();
        near
    }

    /// `ON |`: whole conditions, from the foreign keys.
    fn conditions(&mut self, first: bool) {
        let joined = self.joined();
        let Some(((new, new_table), others)) = joined.split_first() else {
            return;
        };
        for (old, old_table) in others {
            for (from, from_table, to, to_table, new_refers) in [
                (new, new_table, old, old_table, true),
                (old, old_table, new, new_table, false),
            ] {
                for key in keys_between(*from_table, *to_table) {
                    let (Some(from), Some(to)) = (called(from), called(to)) else {
                        continue;
                    };
                    let pairs = key.columns.iter().zip(&key.ref_columns).map(|(c, r)| {
                        let own = self.qualified(from, c);
                        let other = self.qualified(to, r);
                        if new_refers {
                            format!("{own} = {other}")
                        } else {
                            format!("{other} = {own}")
                        }
                    });
                    let condition = pairs.collect::<Vec<_>>().join(" AND ");
                    self.opens |= first;
                    self.offer(tier::FIRST, Item::Join { condition, key });
                }
            }
        }
    }

    fn qualified(&self, table: &str, column: &str) -> String {
        format!(
            "{}.{}",
            self.dialect.ident(table),
            self.dialect.ident(column)
        )
    }

    /// `o.customer_id = |`: the column that the foreign key goes to or comes
    /// from.
    fn other_side(&mut self, step: Step) {
        let statement = &self.scope.statement;
        let nodes = &statement.nodes[step.group][..step.node - 1];
        let toks: Vec<_> = nodes.iter().map(|i| statement.toks[*i]).collect();
        let Some(name) = toks.last().filter(|t| t.is_name()).map(Tok::name) else {
            return;
        };
        let table = match &toks[..] {
            [.., table, dot, _] if dot.is_sign(".") => Some(table.name()),
            _ => None,
        };
        let joined = self.joined();
        let is_left = |(source, real): &&(&Source, Real<'n>)| match &table {
            Some(t) => called(source).is_some_and(|c| c.eq_ignore_ascii_case(t)),
            None => real
                .table
                .columns
                .iter()
                .any(|c| c.name.eq_ignore_ascii_case(&name)),
        };
        let Some((left, left_table)) = joined.iter().find(is_left) else {
            return;
        };
        for (right, right_table) in joined.iter().filter(|(s, _)| s.at != left.at) {
            let there =
                keys_between(*left_table, *right_table).map(|k| (k, &k.columns, &k.ref_columns));
            let back =
                keys_between(*right_table, *left_table).map(|k| (k, &k.ref_columns, &k.columns));
            for (key, own, other) in there.chain(back) {
                let pair = own
                    .iter()
                    .zip(other)
                    .find(|(o, _)| o.eq_ignore_ascii_case(&name));
                if let (Some((_, column)), Some(right)) = (pair, called(right)) {
                    let condition = self.qualified(right, column);
                    self.offer(tier::FIRST, Item::Join { condition, key });
                }
            }
        }
    }

    // ---- Names and words ----

    fn aliases(&mut self) {
        for i in 0..self.sources.len() {
            let source = self.sources[i].1;
            if let Some(name) = called(source).filter(|n| !n.is_empty()) {
                let of = match &source.what {
                    What::Named(path) if source.alias.is_some() => path.join("."),
                    What::Named(_) => "in this query".into(),
                    _ => "subquery".into(),
                };
                self.offer(tier::ALIAS, Item::Name(name.to_string(), of));
            }
        }
    }

    fn functions(&mut self) {
        for function in words::functions(self.dialect) {
            self.offer(tier::FUNCTION, Item::Function(function));
        }
    }

    fn words(&mut self, words: &[&'static str]) {
        self.words_at(tier::LAST, words);
    }

    fn words_at(&mut self, tier: u8, words: &[&'static str]) {
        for word in words {
            self.offer(tier, Item::Word(word));
        }
    }

    fn offer(&mut self, tier: u8, item: Item<'n>) {
        let label: &str = match &item {
            Item::Table { table, .. } => &table.name,
            Item::Column { column, .. } => &column.name,
            Item::Name(name, _) => name,
            Item::Join { condition, .. } => condition,
            Item::Database(name) => name,
            Item::Function((name, ..)) => name,
            Item::Word(word) => word,
        };
        // A keyword cannot be in quotes.
        if self.quoted && matches!(item, Item::Word(_) | Item::Function(_) | Item::Join { .. }) {
            return;
        }
        let Some((fit, matched)) = matching::find(self.typed, label) else {
            return;
        };
        let fits = match item {
            Item::Word(_) => fit <= Fit::Prefix,
            Item::Function(_) | Item::Join { .. } => fit <= Fit::Parts,
            _ => true,
        };
        if !fits {
            return;
        }
        // A finished alias is only half of what someone wants to write, and to
        // insert it does nothing: columns go first.
        let half = tier == tier::ALIAS || matches!(item, Item::Function(_));
        let exact = fit == Fit::Exact && !half;
        let used = (self.r.names.used)(label);
        let key = (
            !exact,
            !fit.is_good(),
            tier,
            fit,
            Reverse(used),
            self.found.len(),
        );
        self.found.push(Candidate { key, matched, item });
    }

    fn sorted(mut self) -> Vec<Suggestion> {
        self.found.sort_unstable_by_key(|c| c.key);
        let mut seen = HashSet::new();
        let found = std::mem::take(&mut self.found);
        found
            .into_iter()
            .map(|c| self.suggestion(c))
            // The same text twice is of no use, whatever it stands for.
            .filter(|s| seen.insert(s.insert.clone()))
            .take(MOST)
            .collect()
    }

    fn cased(&self, word: &str) -> String {
        if self.scope.statement.lowercase {
            word.to_lowercase()
        } else {
            word.to_string()
        }
    }

    /// An identifier as it is inserted. Quotes that were opened are closed.
    fn ident(&self, name: &str) -> String {
        if self.quoted {
            self.dialect.quote_ident(name)
        } else {
            self.dialect.ident(name)
        }
    }

    fn suggestion(&self, candidate: Candidate<'n>) -> Suggestion {
        let mut out = Suggestion {
            kind: Kind::Keyword,
            label: String::new(),
            matched: candidate.matched,
            detail: String::new(),
            about: String::new(),
            insert: String::new(),
            caret_back: 0,
        };
        match candidate.item {
            Item::Table {
                table,
                database,
                qualify,
                via,
            } => {
                out.kind = match table.kind {
                    TableKind::Table => Kind::Table,
                    TableKind::View | TableKind::SystemView => Kind::View,
                };
                out.label.clone_from(&table.name);
                out.detail = via.unwrap_or_default();
                out.about = about_table(table);
                out.insert = self.ident(&table.name);
                if qualify {
                    out.insert = format!("{}.{}", self.dialect.ident(database), out.insert);
                }
            }
            Item::Column {
                column,
                of,
                qualify,
                link,
            } => {
                out.kind = match column.info {
                    _ if link.is_some() => Kind::ForeignKey,
                    Some(c) if c.primary => Kind::PrimaryKey,
                    _ => Kind::Column,
                };
                out.insert = self.ident(&column.name);
                if qualify {
                    out.insert = format!("{}.{}", self.dialect.ident(&of), out.insert);
                }
                let kind = column.info.map_or("", |c| c.column_type.as_str());
                out.detail = match (of.is_empty(), kind.is_empty()) {
                    (true, _) => kind.to_string(),
                    (false, true) => of.to_string(),
                    (false, false) => format!("{of} · {kind}"),
                };
                out.about = about_column(column.info, link);
                out.label = column.name.into_owned();
            }
            Item::Name(name, detail) => {
                out.kind = Kind::Alias;
                out.insert = self.ident(&name);
                out.label = name;
                out.detail = detail;
            }
            Item::Join { condition, key } => {
                out.kind = Kind::Join;
                out.detail = "foreign key".into();
                out.about.clone_from(&key.name);
                out.insert.clone_from(&condition);
                out.label = condition;
            }
            Item::Database(name) => {
                out.kind = Kind::Database;
                out.label = name.to_string();
                out.insert = self.ident(name);
            }
            Item::Function((name, arguments, about)) => {
                out.kind = Kind::Function;
                out.label = self.cased(name);
                out.detail = format!("({arguments})");
                out.about = (*about).to_string();
                out.insert.clone_from(&out.label);
                if !self.scope.statement.before_paren {
                    out.insert.push_str("()");
                    out.caret_back = usize::from(!arguments.is_empty());
                }
            }
            Item::Word(word) => {
                out.label = self.cased(word);
                out.insert.clone_from(&out.label);
            }
        }
        out
    }
}

/// The foreign key that each column is a part of.
type Links<'n> = HashMap<&'n str, &'n ForeignKey>;

fn links(real: Real<'_>) -> Links<'_> {
    let mut out = HashMap::new();
    for key in &real.schema.foreign_keys {
        if key.table == real.table.name {
            for column in &key.columns {
                out.entry(column.as_str()).or_insert(key);
            }
        }
    }
    out
}

fn keys_between<'n>(from: Real<'n>, to: Real<'n>) -> impl Iterator<Item = &'n ForeignKey> {
    from.schema.foreign_keys.iter().filter(move |k| {
        k.table == from.table.name && k.ref_table == to.table.name && k.ref_database == to.database
    })
}

fn about_table(table: &SchemaTable) -> String {
    let rows = table.rows.map(|n| match n {
        1 => "about 1 row".to_string(),
        n => format!("about {} rows", grouped(n)),
    });
    let columns = match table.columns.len() {
        0 => None,
        1 => Some("1 column".to_string()),
        n => Some(format!("{n} columns")),
    };
    let comment = (!table.comment.is_empty()).then(|| table.comment.clone());
    let parts: Vec<_> = [columns, rows, comment].into_iter().flatten().collect();
    one_line(&parts.join(" · "))
}

fn about_column(info: Option<&TableColumn>, link: Option<&ForeignKey>) -> String {
    let Some(info) = info else {
        return String::new();
    };
    let mut parts = vec![info.column_type.clone()];
    if info.primary {
        parts.push("primary key".into());
    }
    if let Some(key) = link {
        let at = key.columns.iter().position(|c| *c == info.name);
        let column = at.and_then(|i| key.ref_columns.get(i));
        parts.push(format!(
            "→ {}.{}",
            key.ref_table,
            column.map_or("", String::as_str)
        ));
    }
    if info.nullable {
        parts.push("can be NULL".into());
    }
    if !info.comment.is_empty() {
        parts.push(info.comment.clone());
    }
    one_line(&parts.join(" · "))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
