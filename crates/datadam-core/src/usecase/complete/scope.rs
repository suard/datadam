//! Reads a statement: its clauses, the tables in it and what the caret is at.
//! It knows the shape of SQL, not the grammar, so that a half written query is
//! as good as a finished one.

use super::tokens::{Kind, Statement, Tok};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Clause {
    /// Nothing yet, or right after the CTEs or a `UNION`.
    Start,
    With,
    Select,
    From,
    On,
    Using,
    Where,
    GroupBy,
    Having,
    OrderBy,
    Limit,
    Set,
    Values,
    Returning,
    /// After the table of `INSERT INTO`.
    Insert,
    /// `ON CONFLICT` and `ON DUPLICATE KEY`.
    Conflict,
    /// Between `DELETE` and `FROM`.
    Delete,
    /// After a table that is not in a `FROM`: `UPDATE t`, `DROP TABLE t`.
    Table,
    Alter,
    /// `CREATE INDEX i ON t`, and a column that `REFERENCES t`.
    Columns,
    Use,
    Other,
}

/// What a source of columns is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// A table or a CTE, with the names in front of it.
    Named(Vec<String>),
    /// A subquery: this group.
    Query(usize),
    /// Joins in parentheses: the sources of this group.
    Joins(usize),
    /// A function, or not written yet.
    Unknown,
}

#[derive(Clone, Debug)]
pub(super) struct Source {
    pub block: usize,
    /// The token it starts at.
    pub at: usize,
    pub what: What,
    pub alias: Option<String>,
    /// Names for its columns: `(VALUES …) v (id, name)`.
    pub columns: Vec<String>,
    /// The table of an `INSERT`: not one to select from.
    pub target: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Cte {
    pub name: String,
    pub at: usize,
    pub columns: Vec<String>,
    pub body: Option<usize>,
    pub recursive: bool,
}

/// What a group is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Query,
    /// A query in a `FROM`. Only with `LATERAL` it sees the tables next to it.
    Derived {
        lateral: bool,
    },
    Cte,
    Joins,
    /// New names.
    Names,
    /// Columns of the last source before it: `INSERT INTO t (`.
    ColumnsOf(usize),
    Using,
    /// A row of values.
    Row,
    /// Everything else: arguments, a list, an expression.
    Args,
}

/// One group, read.
#[derive(Debug)]
pub(super) struct Level {
    pub role: Role,
    /// Per node the clause it is in.
    pub clauses: Vec<Clause>,
    /// Per node the part between two `UNION`s it is in.
    pub blocks: Vec<usize>,
    pub sources: Vec<Source>,
    pub ctes: Vec<Cte>,
    /// `INSERT`, `SELECT`, …
    pub verb: String,
}

/// A table is expected at the caret, after these names and dots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TableSpot {
    pub join: bool,
    pub path: Vec<String>,
}

pub(super) struct Scope<'a> {
    pub statement: Statement<'a>,
    /// Per group.
    pub levels: Vec<Level>,
    pub table_spot: Option<TableSpot>,
}

/// Words that go on after a table, so they are not its alias.
const NOT_AN_ALIAS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP",
    "HAVING",
    "ORDER",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "FOR",
    "UNION",
    "EXCEPT",
    "INTERSECT",
    "WINDOW",
    "SET",
    "VALUES",
    "VALUE",
    "ON",
    "USING",
    "JOIN",
    "INNER",
    "LEFT",
    "RIGHT",
    "FULL",
    "CROSS",
    "NATURAL",
    "OUTER",
    "STRAIGHT_JOIN",
    "LATERAL",
    "FORCE",
    "USE",
    "IGNORE",
    "PARTITION",
    "TABLESAMPLE",
    "RETURNING",
    "INTO",
    "AS",
    "DEFAULT",
    "WHEN",
    "WITH",
    "LOCK",
    "ADD",
    "DROP",
    "ALTER",
    "MODIFY",
    "CHANGE",
    "RENAME",
    "LIKE",
    "READ",
    "WRITE",
    "CASCADE",
    "RESTRICT",
    "ONLY",
    "AND",
    "OR",
    "NOT",
    "BY",
    "PROCEDURE",
    "QUALIFY",
    "OVERRIDING",
    "DO",
];

/// What can be between a word such as `TABLE` and the name.
const BEFORE_A_TABLE: &[&str] = &[
    "ONLY",
    "LATERAL",
    "TABLE",
    "IF",
    "NOT",
    "EXISTS",
    "IGNORE",
    "LOW_PRIORITY",
    "QUICK",
    "HIGH_PRIORITY",
    "DELAYED",
    "INTO",
    "CONCURRENTLY",
];

struct Reader<'s, 'a> {
    s: &'s Statement<'a>,
    group: usize,
    level: Level,
    clause: Clause,
    block: usize,
    /// The roles found for the groups in this one.
    roles: Vec<(usize, Role)>,
    table_spot: Option<TableSpot>,
}

pub(super) fn read(statement: Statement<'_>) -> Scope<'_> {
    let mut roles = vec![Role::Args; statement.groups.len()];
    roles[0] = Role::Query;
    let mut levels = Vec::with_capacity(roles.len());
    let mut table_spot = None;
    for group in 0..statement.groups.len() {
        let mut reader = Reader {
            s: &statement,
            group,
            level: Level {
                role: roles[group],
                clauses: Vec::new(),
                blocks: Vec::new(),
                sources: Vec::new(),
                ctes: Vec::new(),
                verb: String::new(),
            },
            clause: Clause::Start,
            block: 0,
            roles: Vec::new(),
            table_spot: None,
        };
        reader.read();
        for (inner, role) in reader.roles {
            roles[inner] = role;
        }
        table_spot = table_spot.or(reader.table_spot);
        levels.push(reader.level);
    }
    Scope {
        statement,
        levels,
        table_spot,
    }
}

impl<'a> Reader<'_, 'a> {
    fn tok(&self, node: usize) -> Option<&Tok<'a>> {
        self.s.tok(self.group, node)
    }

    fn is(&self, node: usize, word: &str) -> bool {
        self.tok(node).is_some_and(|t| t.is(word))
    }

    fn is_any(&self, node: usize, words: &[&str]) -> bool {
        self.tok(node).is_some_and(|t| t.is_any(words))
    }

    fn before(&self, node: usize, word: &str) -> bool {
        node.checked_sub(1).is_some_and(|n| self.is(n, word))
    }

    /// Notes the clause of every node up to this one.
    fn passed(&mut self, node: usize) {
        self.level.clauses.resize(node, self.clause);
        self.level.blocks.resize(node, self.block);
    }

    fn read(&mut self) {
        let len = self.s.nodes[self.group].len();
        let mut node = 0;
        match self.level.role {
            Role::Query | Role::Derived { .. } | Role::Cte => {}
            Role::Joins => {
                self.clause = Clause::From;
                node = self.tables(0, false);
            }
            // Only what is in there can be a query.
            _ => self.clause = Clause::Other,
        }
        let is_query = matches!(
            self.level.role,
            Role::Query | Role::Derived { .. } | Role::Cte | Role::Joins
        );
        while node < len {
            let next =
                if !is_query || node > 0 && self.tok(node - 1).is_some_and(|t| t.is_sign(".")) {
                    self.other(node)
                } else {
                    self.node(node)
                };
            self.passed(next);
            node = next;
        }
        self.passed(len);
    }

    /// A node that is not a part of a query.
    fn other(&mut self, node: usize) -> usize {
        if self.is(node, "REFERENCES") {
            return self.tables_of(node + 1, Clause::Columns, false);
        }
        if self.clause == Clause::Columns {
            let inner = self.s.group_at(self.group, node);
            let next = inner.map_or(node, |inner| self.parentheses(node, inner));
            self.set(next, Clause::Other);
            if inner.is_some() {
                return next;
            }
        }
        if let Some(inner) = self.s.group_at(self.group, node) {
            let role = if self.s.starts_query(self.s.nodes[self.group][node] + 1) {
                Role::Query
            } else {
                Role::Args
            };
            self.roles.push((inner, role));
        }
        node + 1
    }

    /// Reads one node, or more when they belong together. Returns the next.
    fn node(&mut self, node: usize) -> usize {
        let Some(tok) = self.tok(node).copied() else {
            return node + 1;
        };
        if let Some(inner) = self.s.group_at(self.group, node) {
            return self.parentheses(node, inner);
        }
        if tok.is_sign(",") {
            if matches!(self.clause, Clause::From | Clause::On | Clause::Using) {
                self.passed(node);
                self.clause = Clause::From;
                return self.tables(node + 1, false);
            }
            if self.clause == Clause::Table {
                return self.tables(node + 1, false);
            }
            return node + 1;
        }
        if tok.kind != Kind::Word {
            return node + 1;
        }
        let word = tok.text.to_ascii_uppercase();
        let at_start = self.clause == Clause::Start;
        if self.level.verb.is_empty()
            && !matches!(word.as_str(), "WITH" | "EXPLAIN" | "ANALYZE" | "VERBOSE")
        {
            self.level.verb.clone_from(&word);
        }
        // `LEFT(`, `VALUES(`, `REPLACE(` and such.
        let is_call = self.s.group_at(self.group, node + 1).is_some();
        let next = node + 1;
        let clause = match word.as_str() {
            "WITH" if at_start => {
                self.clause = Clause::With;
                return self.ctes(next);
            }
            "SELECT" => Clause::Select,
            "FROM" if self.before(node, "DISTINCT") && !self.before(node - 1, "SELECT") => {
                return next;
            }
            "FROM" => return self.tables_of(next, Clause::From, false),
            "STRAIGHT_JOIN" if self.clause == Clause::Select => return next,
            "JOIN" | "STRAIGHT_JOIN" => return self.tables_of(next, Clause::From, true),
            "USING" if self.level.verb == "MERGE" => {
                return self.tables_of(next, Clause::From, false);
            }
            "USING" if self.level.verb == "DELETE" && !is_call => {
                return self.tables_of(next, Clause::From, false);
            }
            "USING" if self.clause == Clause::From => Clause::Using,
            "ON" if self.is_any(next, &["DUPLICATE", "CONFLICT"]) => Clause::Conflict,
            "ON" if matches!(self.clause, Clause::Values | Clause::Insert) => Clause::Conflict,
            "ON" if self.level.verb == "CREATE" && self.clause == Clause::Other => {
                return self.tables_of(next, Clause::Columns, false);
            }
            "ON" if matches!(self.clause, Clause::From | Clause::Using) => Clause::On,
            "REFERENCES" => return self.tables_of(next, Clause::Columns, false),
            "WHERE" => Clause::Where,
            "HAVING" => Clause::Having,
            "BY" if self.before(node, "GROUP") => Clause::GroupBy,
            "BY" if self.before(node, "ORDER") => Clause::OrderBy,
            "LIMIT" | "OFFSET" | "FETCH" => Clause::Limit,
            "SET" => Clause::Set,
            "VALUES" | "VALUE" if self.clause == Clause::Insert || at_start => Clause::Values,
            "RETURNING" => Clause::Returning,
            "UPDATE" if self.clause == Clause::Conflict && self.before(node, "KEY") => Clause::Set,
            "UPDATE" if at_start => return self.tables_of(next, Clause::Table, false),
            "INTO" if matches!(self.level.verb.as_str(), "INSERT" | "REPLACE" | "MERGE") => {
                return self.tables_of(next, Clause::Insert, false);
            }
            "DELETE" if at_start => Clause::Delete,
            "TRUNCATE" | "DESCRIBE" | "DESC" | "COPY" if at_start => {
                return self.tables_of(next, Clause::Table, false);
            }
            "TABLE" | "VIEW" | "TABLES"
                if matches!(
                    self.level.verb.as_str(),
                    "DROP"
                        | "SHOW"
                        | "ANALYZE"
                        | "OPTIMIZE"
                        | "LOCK"
                        | "CHECK"
                        | "REPAIR"
                        | "REFRESH"
                        | "COMMENT"
                        | "RENAME"
                ) && !(word == "TABLES" && self.level.verb == "SHOW") =>
            {
                return self.tables_of(next, Clause::Table, false);
            }
            "TABLE" | "VIEW" if self.level.verb == "ALTER" => {
                return self.tables_of(next, Clause::Alter, false);
            }
            "LIKE" if self.level.verb == "CREATE" && self.clause == Clause::Other => {
                return self.tables_of(next, Clause::Table, false);
            }
            "USE" if at_start => Clause::Use,
            "UNION" | "INTERSECT" | "EXCEPT" => {
                self.block += 1;
                self.passed(node);
                Clause::Start
            }
            "ALL" | "DISTINCT" | "EXPLAIN" | "ANALYZE" | "VERBOSE" if at_start => return next,
            _ if at_start => Clause::Other,
            _ => return next,
        };
        self.set(next, clause)
    }

    /// The clause that starts at the node `from`.
    fn set(&mut self, from: usize, clause: Clause) -> usize {
        self.passed(from);
        self.clause = clause;
        from
    }

    fn tables_of(&mut self, from: usize, clause: Clause, join: bool) -> usize {
        self.set(from, clause);
        self.tables(from, join)
    }

    fn parentheses(&mut self, node: usize, inner: usize) -> usize {
        let query = self.s.starts_query(self.s.nodes[self.group][node] + 1);
        let last = self.level.sources.len().checked_sub(1);
        let role = match (self.clause, last) {
            _ if query => Role::Query,
            (Clause::Insert | Clause::Columns, Some(last))
                if self.level.sources[last].block == self.block =>
            {
                Role::ColumnsOf(last)
            }
            (Clause::Conflict, _) => {
                let target = self.level.sources.iter().position(|s| s.target);
                target.map_or(Role::Args, Role::ColumnsOf)
            }
            (Clause::Using, _) => Role::Using,
            (Clause::Values, _) => Role::Row,
            _ => Role::Args,
        };
        self.roles.push((inner, role));
        node + 1
    }

    /// `a AS (…), b (x, y) AS (…)`
    fn ctes(&mut self, mut node: usize) -> usize {
        self.passed(node);
        let recursive = self.is(node, "RECURSIVE");
        if recursive {
            node += 1;
        }
        loop {
            let Some(name) = self.tok(node).copied() else {
                return node;
            };
            if !(name.is_name() || name.kind == Kind::Caret)
                || name.is_any(&["SELECT", "INSERT", "UPDATE", "DELETE"])
            {
                break;
            }
            let mut cte = Cte {
                name: name.name(),
                at: self.s.nodes[self.group][node],
                columns: Vec::new(),
                body: None,
                recursive,
            };
            node += 1;
            if let Some(inner) = self.s.group_at(self.group, node) {
                self.roles.push((inner, Role::Names));
                cte.columns = self.names_in(inner);
                node += 1;
            }
            while self.is_any(node, &["AS", "NOT", "MATERIALIZED"]) {
                node += 1;
            }
            if self.tok(node).is_some_and(|t| t.kind == Kind::Caret) {
                node += 1;
            }
            if let Some(inner) = self.s.group_at(self.group, node) {
                self.roles.push((inner, Role::Cte));
                cte.body = Some(inner);
                node += 1;
            }
            self.level.ctes.push(cte);
            if self.tok(node).is_some_and(|t| t.is_sign(",")) {
                node += 1;
            } else {
                break;
            }
        }
        self.set(node, Clause::Start)
    }

    fn names_in(&self, group: usize) -> Vec<String> {
        let nodes = self.s.nodes[group].iter().map(|i| &self.s.toks[*i]);
        nodes.filter(|t| t.is_name()).map(Tok::name).collect()
    }

    /// Reads one table with its alias, where a table has to be.
    fn tables(&mut self, mut node: usize, join: bool) -> usize {
        let mut lateral = false;
        while self.is_any(node, BEFORE_A_TABLE) {
            lateral |= self.is(node, "LATERAL");
            node += 1;
        }
        let Some(first) = self.tok(node).copied() else {
            return node;
        };
        let at = self.s.nodes[self.group][node];
        let mut source = Source {
            block: self.block,
            at,
            what: What::Unknown,
            alias: None,
            columns: Vec::new(),
            target: self.clause == Clause::Insert,
        };
        if let Some(inner) = self.s.group_at(self.group, node) {
            let role = if self.s.starts_query(at + 1) {
                source.what = What::Query(inner);
                Role::Derived { lateral }
            } else {
                source.what = What::Joins(inner);
                Role::Joins
            };
            self.roles.push((inner, role));
            node += 1;
        } else if first.is_name() && !first.is_any(NOT_AN_ALIAS) || first.kind == Kind::Caret {
            node = self.path(node, join, &mut source);
        } else {
            return node;
        }
        if self.clause == Clause::From && self.s.group_at(self.group, node).is_some() {
            source.what = What::Unknown;
            node = self.other(node);
        }
        node = self.alias(node, &mut source);
        self.level.sources.push(source);
        node
    }

    /// `database.table`, where the caret can take the place of a name.
    fn path(&mut self, mut node: usize, join: bool, source: &mut Source) -> usize {
        let mut names = Vec::new();
        while let Some(tok) = self.tok(node).copied() {
            if tok.kind == Kind::Caret {
                self.table_spot = Some(TableSpot { join, path: names });
                return node + 1;
            }
            if !tok.is_name() {
                break;
            }
            names.push(tok.name());
            node += 1;
            if !self.tok(node).is_some_and(|t| t.is_sign(".")) {
                break;
            }
            node += 1;
        }
        source.what = What::Named(names);
        node
    }

    fn alias(&mut self, mut node: usize, source: &mut Source) -> usize {
        let explicit = self.is(node, "AS");
        if explicit {
            node += 1;
        }
        if let Some(t) = self.tok(node)
            && t.is_name()
            && !t.is_any(NOT_AN_ALIAS)
        {
            source.alias = Some(t.name());
            node += 1;
            if self.clause == Clause::From
                && let Some(inner) = self.s.group_at(self.group, node)
            {
                self.roles.push((inner, Role::Names));
                source.columns = self.names_in(inner);
                node += 1;
            }
        }
        node
    }
}

/// The node with the caret, or with the group that has the caret in it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    pub group: usize,
    pub node: usize,
}

impl Scope<'_> {
    /// From the caret outwards.
    pub fn steps(&self) -> Vec<Step> {
        let s = &self.statement;
        let mut group = s.caret_group;
        let mut at = s.toks.iter().position(|t| t.kind == Kind::Caret);
        let mut steps = Vec::new();
        while let Some(token) = at {
            let Some(node) = s.nodes[group].iter().position(|i| *i == token) else {
                break;
            };
            steps.push(Step { group, node });
            at = s.groups[group].open;
            group = s.groups[group].parent;
        }
        steps
    }

    /// The sources that can be seen from the caret with how far out they are,
    /// the nearest first.
    pub fn sources(&self, steps: &[Step]) -> Vec<(usize, &Source)> {
        let mut out = Vec::new();
        for (depth, step) in steps.iter().enumerate() {
            let level = &self.levels[step.group];
            // From inside a `FROM (…)` the tables next to it are not there.
            let hidden = depth > 0
                && matches!(
                    self.levels[steps[depth - 1].group].role,
                    Role::Derived { lateral: false } | Role::Cte | Role::Joins
                );
            if hidden {
                continue;
            }
            let block = level.blocks[step.node];
            let clause = level.clauses[step.node];
            let before = |s: &Source| {
                // A condition can only use the tables up to there.
                clause != Clause::On || s.at < self.statement.nodes[step.group][step.node]
            };
            let sees_target = matches!(
                clause,
                Clause::Set | Clause::Conflict | Clause::Returning | Clause::Insert
            );
            for source in &level.sources {
                if source.block == block && before(source) && (!source.target || sees_target) {
                    self.add_source(depth, source, &mut out);
                }
            }
        }
        out
    }

    /// A source, or those in its parentheses.
    pub fn add_source<'s>(
        &'s self,
        depth: usize,
        source: &'s Source,
        out: &mut Vec<(usize, &'s Source)>,
    ) {
        match source.what {
            What::Joins(group) => {
                for inner in &self.levels[group].sources {
                    self.add_source(depth, inner, out);
                }
            }
            _ => out.push((depth, source)),
        }
    }

    /// The CTEs that a query at this token of this group can use, the nearest
    /// first.
    pub fn ctes(&self, mut group: usize, mut at: usize) -> Vec<&Cte> {
        let mut out = Vec::new();
        loop {
            let level = &self.levels[group];
            let inside = |c: &Cte| {
                c.body
                    .and_then(|b| self.statement.groups[b].open)
                    .is_some_and(|open| open == at)
            };
            let usable = |c: &&Cte| c.at < at && (c.recursive || !inside(c));
            out.extend(level.ctes.iter().rev().filter(usable));
            let Some(open) = self.statement.groups[group].open else {
                return out;
            };
            at = open;
            group = self.statement.groups[group].parent;
        }
    }
}
