//! What can be written at the caret in the SQL editor: tables, columns, joins
//! and SQL itself, from the names in the database and the query so far.

mod candidates;
mod matching;
mod resolve;
mod scope;
mod tokens;
mod words;

use std::ops::Range;

use crate::domain::{Dialect, Schema};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Table,
    View,
    Column,
    PrimaryKey,
    ForeignKey,
    /// A table by the name it has in this query, or a column of a CTE.
    Alias,
    /// A whole condition, from a foreign key.
    Join,
    Function,
    Keyword,
    Database,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: Kind,
    pub label: String,
    /// The parts of `label` that match what was typed.
    pub matched: Vec<Range<usize>>,
    /// Where it comes from.
    pub detail: String,
    /// What there is to say about it, in one line.
    pub about: String,
    /// What takes the place of the word at the caret.
    pub insert: String,
    /// How many characters before the end of that the caret goes.
    pub caret_back: usize,
}

/// The names that are known.
pub struct Names<'n> {
    pub databases: &'n [String],
    /// The database of names without one in front.
    pub default: Option<&'n str>,
    /// `None` when it is not loaded yet.
    pub schema: &'n dyn Fn(&str) -> Option<&'n Schema>,
    /// How often this was inserted before.
    pub used: &'n dyn Fn(&str) -> u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// What a suggestion replaces, in bytes: the word around the caret.
    pub word: Range<usize>,
    /// The part of the word before the caret, in the characters of the text.
    pub typed: String,
    /// The best first.
    pub items: Vec<Suggestion>,
    /// Whether to show them without being asked to.
    pub opens: bool,
    /// Databases that this query needs and that are not loaded.
    pub wanted: Vec<String>,
}

/// More than anyone will scroll through.
const MOST: usize = 200;

/// The suggestions at `caret`, a position in bytes. `forced`: someone asked for
/// them, so rather too much than nothing.
///
/// `None` where there is nothing to suggest: in a string or a comment, where a
/// new name is made up, or when nothing fits.
pub fn complete(
    dialect: Dialect,
    text: &str,
    caret: usize,
    names: &Names<'_>,
    forced: bool,
) -> Option<Completion> {
    complete_part(dialect, text, caret, names, forced, false)
}

/// The clauses of the data viewer that have a field of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableClause {
    Where,
    OrderBy,
}

impl TableClause {
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Where => "WHERE",
            Self::OrderBy => "ORDER BY",
        }
    }
}

/// The same for the `text` of one clause, without its keyword, of a query on
/// `table`, in `database`. It suggests no other clauses.
pub fn complete_clause(
    dialect: Dialect,
    (database, table): (&str, &str),
    clause: TableClause,
    text: &str,
    caret: usize,
    names: &Names<'_>,
    forced: bool,
) -> Option<Completion> {
    let table = dialect.table_ref(database, table);
    let start = format!("SELECT * FROM {table} {} ", clause.keyword());
    let query = format!("{start}{text}");
    let found = complete_part(dialect, &query, start.len() + caret, names, forced, true)?;
    let word = found.word.start - start.len()..found.word.end - start.len();
    Some(Completion { word, ..found })
}

fn complete_part(
    dialect: Dialect,
    text: &str,
    caret: usize,
    names: &Names<'_>,
    forced: bool,
    one_clause: bool,
) -> Option<Completion> {
    let statement = tokens::read(dialect, text, caret)?;
    let word = statement.word.clone();
    let scope = scope::read(statement);
    let found = candidates::find(dialect, &scope, names, forced, one_clause);
    let now = &text[word.range.clone()];
    let is_there = |s: &Suggestion| s.insert == now || s.label.eq_ignore_ascii_case(now);
    let complete = found.items.iter().any(is_there);
    if found.items.is_empty() && found.wanted.is_empty() {
        return None;
    }
    Some(Completion {
        opens: found.opens && !(complete && found.items.len() == 1),
        typed: text[word.range.start..caret].to_string(),
        word: word.range,
        items: found.items,
        wanted: found.wanted,
    })
}

/// The database of names without one in front: the one `chosen` for the query,
/// or else where the session is. In PostgreSQL it is a schema, and then `public`:
/// `current` only counts in MySQL.
pub fn default_database(
    dialect: Dialect,
    chosen: Option<String>,
    current: Option<String>,
) -> Option<String> {
    chosen.or(match dialect {
        Dialect::MySql => current.filter(|d| !d.is_empty()),
        Dialect::Postgres => Some("public".into()),
    })
}

#[cfg(test)]
mod tests;
