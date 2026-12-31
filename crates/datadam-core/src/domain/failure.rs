//! What a server said when it refused a statement, and what that means for
//! the user: which kind of mistake it is, where it is in the SQL, and what to
//! do about it.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use super::sql::{TokenKind, split_statements, tokenize};
use super::{Dialect, OffUi, Script};
use crate::error::{DbError, OnlyOnce};

/// Lines around the mistake, and characters around it on a long line.
const LINES_BEFORE: usize = 2;
const LINES_AFTER: usize = 1;
const CHARS_AROUND: usize = 160;

/// An error as the server gave it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerError {
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    /// The number of a MySQL error, or the SQLSTATE of a PostgreSQL one.
    pub code: Option<String>,
    /// How many characters of the SQL come before the mistake. Only
    /// PostgreSQL says so.
    pub at: Option<usize>,
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if let Some(detail) = &self.detail {
            write!(f, "\nDetail: {detail}")?;
        }
        if let Some(hint) = &self.hint {
            write!(f, "\nHint: {hint}")?;
        }
        Ok(())
    }
}

impl From<String> for ServerError {
    fn from(message: String) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

impl From<&str> for ServerError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// A [`ServerError`] for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explained {
    pub title: &'static str,
    pub text: String,
    /// The mistake, as a byte range of the SQL. Empty when something is
    /// missing there.
    pub place: Option<Range<usize>>,
    pub tip: Option<String>,
}

/// Why a run gave nothing.
#[derive(Clone, Debug)]
pub struct Failure {
    /// What was run.
    pub sql: Arc<Script>,
    pub said: ServerError,
    pub explained: Explained,
    /// The lines to show of the SQL, when the mistake has a place in it.
    pub lines: Vec<Vec<Piece>>,
    /// Why it can never run again for more of its rows, when it was asked to.
    pub only_once: Option<OnlyOnce>,
    /// The server did not say how it ended: what was run can have been done.
    pub no_answer: bool,
}

impl Failure {
    /// [`Self::new`] for what a port says.
    pub fn of(sql: Arc<Script>, error: DbError, off: &OffUi) -> Self {
        let known = Self::unexplained(sql.clone(), error.clone());
        Self {
            only_once: known.only_once,
            no_answer: known.no_answer,
            ..Self::new(sql, error.into(), off)
        }
    }

    /// Like [`Self::of`], when nobody can read the SQL.
    pub fn unexplained(sql: Arc<Script>, error: DbError) -> Self {
        Self {
            only_once: match &error {
                DbError::OnlyOnce(why) => Some(why.clone()),
                _ => None,
            },
            no_answer: matches!(error, DbError::Unreachable(_)),
            ..Self::plain(sql, error.into())
        }
    }

    /// Reads all of the SQL, to find the mistake in it.
    pub fn new(sql: Arc<Script>, said: ServerError, _: &OffUi) -> Self {
        let dialect = sql.dialect();
        let explained = explain(dialect, sql.text(), &said);
        let lines = explained.place.as_ref();
        let lines = lines.map(|place| snippet(dialect, sql.text(), place));
        Self {
            lines: lines.unwrap_or_default(),
            only_once: None,
            no_answer: false,
            sql,
            said,
            explained,
        }
    }

    /// For an error that is not about a place in the SQL, such as one that
    /// Datadam itself says: nothing of the SQL is read.
    pub fn plain(sql: Arc<Script>, said: ServerError) -> Self {
        Self {
            explained: Explained {
                title: FAILED,
                text: said_text(&said),
                place: None,
                tip: said.hint.clone(),
            },
            lines: Vec::new(),
            only_once: None,
            no_answer: false,
            sql,
            said,
        }
    }

    /// The server can have done it, and did not say so: that is not the same as a query
    /// that failed.
    pub fn unknown(sql: Arc<Script>, why: &str) -> Self {
        let text = format!(
            "It is not known whether this was done. Look at the data before you run it again. \
             ({why})"
        );
        let mut failure = Self::plain(sql, text.as_str().into());
        failure.explained.title = MAYBE_NOT_DONE;
        failure.no_answer = true;
        failure
    }

    /// All that the server said, for the log and to copy.
    pub fn full_text(&self) -> String {
        match &self.said.code {
            Some(code) => format!("Error {code}: {}", self.said),
            None => format!("Error: {}", self.said),
        }
    }

    /// The short version, for a notification.
    pub fn summary(&self) -> String {
        let Explained {
            title, text, tip, ..
        } = &self.explained;
        match tip {
            Some(tip) => format!("{title}. {tip}"),
            None => format!("{title}. {text}"),
        }
    }
}

/// The message, with what the server said more about it.
fn said_text(error: &ServerError) -> String {
    match &error.detail {
        Some(detail) => format!("{}\n{detail}", error.message),
        None => error.message.clone(),
    }
}

/// Explains why the server refused `sql`.
pub(super) fn explain(dialect: Dialect, sql: &str, error: &ServerError) -> Explained {
    let code = error.code.as_deref().unwrap_or_default();
    let title = match dialect {
        Dialect::MySql => mysql_title(code),
        Dialect::Postgres => postgres_title(code, &error.message),
    };
    let words = Words::of(dialect, sql);
    let start = match (error.at, title) {
        (Some(at), _) => Some(byte_offset(sql, at)),
        (None, SYNTAX) => near(sql, dialect, &error.message),
        _ => None,
    };
    let start = start.map(|at| words.start_of(at));
    let mut place = match start {
        Some(at) => Some(words.around(at)),
        None if dialect == Dialect::MySql => words.named_in(code, &error.message),
        None => None,
    };
    let mut tip = None;
    if let Some(Tip { text, range }) = place
        .as_ref()
        .and_then(|place| words.tip(dialect, title, place))
    {
        tip = Some(text);
        place = Some(range);
    }
    // What PostgreSQL says about its syntax is short and to the point.
    let unclear = title == SYNTAX && dialect == Dialect::MySql;
    let text = match &place {
        Some(place) if unclear && place.is_empty() => {
            "The SQL stops here, but the server expected more.".into()
        }
        Some(_) if unclear => "The server could not read the SQL from here on.".into(),
        _ => said_text(error),
    };
    let tip = tip
        .or_else(|| error.hint.clone())
        .or_else(|| general_tip(dialect, code).map(Into::into));
    Explained {
        title,
        text,
        place,
        tip,
    }
}

const SYNTAX: &str = "Syntax error";
const NO_COLUMN: &str = "Unknown column";
const NO_TABLE: &str = "Unknown table";
const NO_DATABASE: &str = "Unknown database";
const NO_FUNCTION: &str = "Unknown function";
const NO_OPERATOR: &str = "Unknown operator";
const AMBIGUOUS: &str = "In more than one table";
const DUPLICATE: &str = "Duplicate value";
const STILL_USED: &str = "Other rows refer to this";
const NOTHING_THERE: &str = "Refers to a row that is not there";
const MISSING: &str = "A value is missing";
const TOO_LONG: &str = "Value too long";
const OUT_OF_RANGE: &str = "Value out of range";
const WRONG_TYPE: &str = "Wrong type of value";
const COUNT: &str = "Not as many values as columns";
const NOT_GROUPED: &str = "Not in GROUP BY";
const EXISTS: &str = "Already exists";
const LOCKED: &str = "Waited too long for a lock";
const DEADLOCK: &str = "Deadlock";
const NOT_ALLOWED: &str = "Not allowed";
const READ_ONLY: &str = "Read only";
const STOPPED: &str = "Stopped";
const FAILED: &str = "The query failed";
pub const MAYBE_NOT_DONE: &str = "Maybe not done";

fn mysql_title(code: &str) -> &'static str {
    match code {
        "1064" | "1149" => SYNTAX,
        "1054" => NO_COLUMN,
        "1051" | "1109" | "1146" => NO_TABLE,
        "1049" => NO_DATABASE,
        "1305" => NO_FUNCTION,
        "1052" => AMBIGUOUS,
        "1062" | "1586" => DUPLICATE,
        "1217" | "1451" => STILL_USED,
        "1216" | "1452" => NOTHING_THERE,
        "1048" | "1364" => MISSING,
        "1406" => TOO_LONG,
        "1264" | "1690" => OUT_OF_RANGE,
        "1292" | "1366" => WRONG_TYPE,
        "1058" | "1136" => COUNT,
        "1055" | "1140" => NOT_GROUPED,
        "1007" | "1050" | "1060" | "1061" => EXISTS,
        "1205" => LOCKED,
        "1213" => DEADLOCK,
        "1044" | "1142" | "1143" | "1227" | "1370" => NOT_ALLOWED,
        "1290" | "1792" => READ_ONLY,
        "1317" | "1969" | "3024" => STOPPED,
        _ => FAILED,
    }
}

fn postgres_title(code: &str, message: &str) -> &'static str {
    match code {
        // Also for what is wrong but not in the wrong place, such as an
        // INSERT with too few values.
        "42601" => SYNTAX,
        "42703" => NO_COLUMN,
        "42P01" => NO_TABLE,
        "3D000" | "3F000" => NO_DATABASE,
        // The text can be in another language, but not the operator.
        "42883" if !message.contains('(') => NO_OPERATOR,
        "42883" => NO_FUNCTION,
        "42702" => AMBIGUOUS,
        "23505" => DUPLICATE,
        "23502" => MISSING,
        "22001" => TOO_LONG,
        "22003" => OUT_OF_RANGE,
        "22007" | "22008" | "22P02" | "42804" => WRONG_TYPE,
        "42803" => NOT_GROUPED,
        "42701" | "42710" | "42P04" | "42P06" | "42P07" => EXISTS,
        "55P03" => LOCKED,
        "40P01" => DEADLOCK,
        "42501" => NOT_ALLOWED,
        "25006" => READ_ONLY,
        "57014" => STOPPED,
        _ => FAILED,
    }
}

fn general_tip(dialect: Dialect, code: &str) -> Option<&'static str> {
    Some(match (dialect, code) {
        (_, "1052" | "42702") => "Put the name of the table in front of it, as in table.column.",
        (_, "1055" | "1140" | "42803") => {
            "Add the column to GROUP BY, or put it in a function such as MAX()."
        }
        (_, "1111") => "WHERE cannot use a function over a group, such as COUNT(). HAVING can.",
        (_, "1217" | "1451") => "Change or delete the rows that refer to it first.",
        (_, "1216" | "1452") => "Add the row it refers to first.",
        (Dialect::MySql, "1213") => {
            "Two sessions waited for each other. The server rolled this one back: run it again."
        }
        _ => return None,
    })
}

fn byte_offset(sql: &str, chars: usize) -> usize {
    let mut offsets = sql.char_indices().map(|(i, _)| i);
    offsets.nth(chars).unwrap_or(sql.len())
}

/// MySQL shows at most this many bytes of the SQL from the mistake on.
const NEAR: usize = 80;

/// Where the text is that MySQL says the mistake is near to. It has no other
/// way to say where, besides the line within the statement.
fn near(sql: &str, dialect: Dialect, message: &str) -> Option<usize> {
    let (rest, line) = message.rsplit_once("' at line ")?;
    let line: usize = line.trim().parse().ok()?;
    let (_, near) = rest.split_once(" near '")?;
    // MariaDB shows with dots that it cut the text.
    let near = match near.strip_suffix("...") {
        Some(cut) if cut.len() >= NEAR - 4 => cut,
        _ => near,
    };
    let near = near.trim_end_matches('\u{fffd}');
    let whole = sql.trim_end().trim_end_matches(';').trim_end();
    if near.trim().is_empty() {
        return Some(whole.len());
    }
    // It goes on to the end, unless it was cut there.
    let near = near.trim_end().trim_end_matches(';').trim_end();
    if whole.ends_with(near) && near.len() < NEAR - 4 {
        return Some(whole.len() - near.len());
    }
    let starts: Vec<usize> = split_statements(dialect, sql)
        .into_iter()
        .map(|statement| statement.start)
        .collect();
    let on_line = |at: usize| {
        let mut before = starts.iter().filter(|start| **start <= at);
        before.any(|start| sql[*start..at].matches('\n').count() + 1 == line)
    };
    let found: Vec<usize> = sql.match_indices(near).map(|(at, _)| at).collect();
    let mut likely = found.iter().copied().filter(|at| on_line(*at));
    match (likely.next(), likely.next()) {
        (Some(at), None) => Some(at),
        (None, _) if found.len() == 1 => Some(found[0]),
        // Better nothing than the wrong place.
        _ => None,
    }
}

/// A piece of a line of SQL in one colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub kind: TokenKind,
    pub marked: bool,
}

/// The lines to show of the SQL, cut into pieces.
fn snippet(dialect: Dialect, sql: &str, place: &Range<usize>) -> Vec<Vec<Piece>> {
    let line_of = |at: usize| sql[..at].matches('\n').count();
    let first = line_of(place.start).saturating_sub(LINES_BEFORE);
    let last = line_of(place.start) + LINES_AFTER;
    let tokens = tokenize(dialect, sql);
    let mut start = 0;
    let mut lines = Vec::new();
    for (i, line) in sql.split('\n').enumerate() {
        let whole = start..start + line.len();
        start = whole.end + 1;
        if (first..=last).contains(&i) {
            let shown = around(sql, &whole, place);
            let mut pieces = Vec::new();
            if shown.start > whole.start {
                pieces.push(dots());
            }
            for token in &tokens {
                cut(sql, token.kind, &token.range, &shown, place, &mut pieces);
            }
            if place.is_empty() && place.start == shown.end {
                pieces.push(missing());
            }
            if shown.end < whole.end {
                pieces.push(dots());
            }
            lines.push(pieces);
        }
    }
    // Empty lines at the edges say nothing.
    let blank = |line: &Vec<Piece>| line.iter().all(|p| !p.marked && p.text.trim().is_empty());
    while lines.first().is_some_and(blank) {
        lines.remove(0);
    }
    while lines.last().is_some_and(blank) {
        lines.pop();
    }
    lines
}

fn dots() -> Piece {
    Piece {
        text: "…".into(),
        kind: TokenKind::Comment,
        marked: false,
    }
}

/// Where the server expected more.
fn missing() -> Piece {
    Piece {
        text: " ".into(),
        kind: TokenKind::Whitespace,
        marked: true,
    }
}

/// The part of a line that is shown: all of it, or what is near the mistake.
fn around(sql: &str, line: &Range<usize>, place: &Range<usize>) -> Range<usize> {
    let middle = place.start.clamp(line.start, line.end);
    let before = sql[line.start..middle].char_indices().rev();
    let after = sql[middle..line.end].char_indices();
    let start = before.take(CHARS_AROUND).last();
    let end = after.map(|(i, _)| i).nth(CHARS_AROUND);
    start.map_or(line.start, |(i, _)| line.start + i)..end.map_or(line.end, |i| middle + i)
}

/// Adds the shown part of a token, in up to three pieces: before, in and after
/// the mistake.
fn cut(
    sql: &str,
    kind: TokenKind,
    token: &Range<usize>,
    shown: &Range<usize>,
    place: &Range<usize>,
    pieces: &mut Vec<Piece>,
) {
    let (from, to) = (token.start.max(shown.start), token.end.min(shown.end));
    if from >= to {
        return;
    }
    let (a, b) = (place.start.clamp(from, to), place.end.clamp(from, to));
    for (part, marked) in [(from..a, false), (a..b, true), (b..to, false)] {
        let text = sql[part.clone()].replace('\t', "    ").replace('\r', "");
        match pieces.last_mut() {
            _ if text.is_empty() => {}
            // One mark around the whole mistake.
            Some(last) if marked && last.marked => last.text += &text,
            _ => pieces.push(Piece { text, kind, marked }),
        }
        if !marked && part.end == a && place.is_empty() && place.start == a && a > from && a < to {
            pieces.push(missing());
        }
    }
}

struct Word<'a> {
    kind: TokenKind,
    range: Range<usize>,
    text: &'a str,
}

impl Word<'_> {
    fn is(&self, text: &str) -> bool {
        self.text.eq_ignore_ascii_case(text)
    }

    fn is_name(&self) -> bool {
        use TokenKind::{Keyword, QuotedIdent, Word};
        matches!(self.kind, Word | Keyword | QuotedIdent)
    }

    fn name(&self) -> &str {
        self.text.trim_matches(['`', '"'])
    }
}

struct Tip {
    text: String,
    range: Range<usize>,
}

/// The SQL without its spaces and comments.
struct Words<'a> {
    words: Vec<Word<'a>>,
    /// Which words each statement has.
    statements: Vec<Range<usize>>,
}

impl<'a> Words<'a> {
    fn of(dialect: Dialect, sql: &'a str) -> Self {
        let words = tokenize(dialect, sql)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
            .map(|t| Word {
                kind: t.kind,
                text: &sql[t.range.clone()],
                range: t.range,
            })
            .collect();
        Self {
            words,
            statements: split_statements(dialect, sql),
        }
    }

    /// The word at or after this place.
    fn index(&self, at: usize) -> usize {
        self.words.partition_point(|w| w.range.end <= at)
    }

    /// MariaDB points at the second `=` of `==`.
    fn start_of(&self, at: usize) -> usize {
        let i = self.index(at);
        match (i.checked_sub(1).map(|i| &self.words[i]), self.words.get(i)) {
            (Some(before), Some(word))
                if before.text == "=" && word.text == "=" && before.range.end == at =>
            {
                before.range.start
            }
            _ => at,
        }
    }

    /// What to mark for a mistake that starts here: a word, with the table in
    /// front of it, or an operator.
    fn around(&self, at: usize) -> Range<usize> {
        let mut i = self.index(at);
        let Some(first) = self.words.get(i).filter(|w| w.kind != TokenKind::Semicolon) else {
            // Something is missing after the last word.
            let end = match i.checked_sub(1) {
                Some(last) => self.words[last].range.end,
                None => 0,
            };
            return end..end;
        };
        let mut range = at.max(first.range.start)..first.range.end;
        while let Some(next) = self.words.get(i + 1)
            && next.range.start == range.end
            && (self.words[i].is_name() && next.text == "."
                || self.words[i].text == "." && next.is_name()
                || is_operator(&self.words[i]) && is_operator(next))
        {
            range.end = next.range.end;
            i += 1;
        }
        range
    }

    /// The place of the name in a MySQL message, such as `Unknown column 'x'
    /// in 'where clause'`.
    fn named_in(&self, code: &str, message: &str) -> Option<Range<usize>> {
        let mut quoted = message.split('\'').skip(1).step_by(2);
        let name = match code {
            "1054" | "1052" | "1146" | "1051" | "1109" | "1048" | "1364" => quoted.next()?,
            "1406" => quoted.next()?,
            "1305" => message.split_whitespace().nth(1)?,
            _ => return None,
        };
        let clause = matches!(code, "1054").then(|| quoted.next()).flatten();
        // The server puts the database in front of a table or function.
        let name = match code {
            "1146" | "1051" | "1305" => name.rsplit('.').next()?,
            _ => name,
        };
        let parts: Vec<&str> = name.split('.').collect();
        let after = match clause {
            Some(clause) => self.clause(clause),
            None => 0,
        };
        let any_table = matches!(code, "1146" | "1051" | "1305");
        let found: Vec<usize> = (after..self.words.len())
            .filter(|i| self.names(*i, &parts, any_table))
            .collect();
        let first = *found.first()?;
        // With more statements it could be the name in another one.
        let statement = |i: usize| {
            let at = self.words[i].range.start;
            self.statements.iter().position(|s| s.contains(&at))
        };
        if found.iter().any(|i| statement(*i) != statement(first)) {
            return None;
        }
        let last = first + 2 * (parts.len() - 1);
        Some(self.words[first].range.start..self.words[last].range.end)
    }

    /// Whether these words are the name `parts`. With another name in front
    /// of it, it is only the same when `any_table`.
    fn names(&self, i: usize, parts: &[&str], any_table: bool) -> bool {
        let same = parts.iter().enumerate().all(|(n, part)| {
            let word = self.words.get(i + 2 * n);
            let dot = n == 0 || self.words.get(i + 2 * n - 1).is_some_and(|w| w.text == ".");
            dot && word.is_some_and(|w| w.is_name() && w.name().eq_ignore_ascii_case(part))
        });
        let before = i.checked_sub(1).map(|i| &self.words[i]);
        let given = before.is_some_and(|w| w.is("AS"));
        same && !given && (any_table || before.is_none_or(|w| w.text != "."))
    }

    /// Where the clause starts that a message is about. MySQL says `where
    /// clause`, MariaDB says `WHERE`.
    fn clause(&self, clause: &str) -> usize {
        let word = clause.split_whitespace().next().unwrap_or_default();
        if !["WHERE", "ON", "HAVING", "ORDER", "GROUP"]
            .iter()
            .any(|w| w.eq_ignore_ascii_case(word))
        {
            return 0;
        }
        self.words.iter().position(|w| w.is(word)).unwrap_or(0)
    }

    /// What is probably wrong at `place`.
    fn tip(&self, dialect: Dialect, title: &str, place: &Range<usize>) -> Option<Tip> {
        let i = self.index(place.start);
        let tip = |text: String, range: &Range<usize>| {
            Some(Tip {
                text,
                range: range.clone(),
            })
        };
        let word = self.words.get(i).filter(|w| w.range.start >= place.start);
        if let Some(word) = word
            && word.text.starts_with('=')
            && (word.text == "==" || self.words.get(i + 1).is_some_and(|w| w.text == "="))
            && matches!(title, SYNTAX | NO_OPERATOR)
        {
            return tip("SQL compares with one =, not with ==.".into(), place);
        }
        if title == NO_COLUMN {
            let word = word?;
            if dialect == Dialect::Postgres && word.text.starts_with('"') {
                let text = format!(
                    "Double quotes are for names. Text goes in single quotes: '{}'.",
                    word.name()
                );
                return tip(text, place);
            }
            let given = self.words.windows(2).any(|w| {
                w[0].is("AS") && w[1].is_name() && w[1].name().eq_ignore_ascii_case(word.name())
            });
            let in_where = self.clause("WHERE");
            if given && in_where > 0 && i > in_where {
                let text = "WHERE does not know names given with AS. Repeat what it stands for, \
                            or use HAVING.";
                return tip(text.into(), place);
            }
            return None;
        }
        if title != SYNTAX {
            return None;
        }

        let before = i.checked_sub(1).and_then(|i| self.words.get(i));
        // A quote that is not closed takes in all that follows.
        if let Some(open) = [word, before].into_iter().flatten().find(|w| is_open(w)) {
            let quote = &open.text[..1];
            let start = open.range.start;
            return tip(
                format!("The quote {quote} is opened here, but never closed."),
                &(start..start + 1),
            );
        }
        if let (Some(before), Some(word)) = (before, word)
            && before.text == ","
            && (word.text == ")" || CLAUSES.iter().any(|c| word.is(c)))
        {
            let what = word.text.to_uppercase();
            return tip(
                format!("There is a comma too many before {what}."),
                &before.range,
            );
        }
        // Before the brackets, as a word that was misread can hide one.
        for word in [word, before].into_iter().flatten() {
            if let Some(meant) = misspelled(word) {
                return tip(format!("Did you mean {meant}?"), &word.range);
            }
        }
        let statement = self.statement_of(i);
        if place.is_empty()
            && let Some(open) = open_bracket(statement)
        {
            return tip("This ( is opened, but never closed.".into(), &open.range);
        }
        let word = word?;
        if word.text == ")" && open_bracket_before(statement, word) == 0 {
            return tip("This ) closes nothing.".into(), place);
        }
        let before = before?;
        if !["FROM", "JOIN", "INTO", "UPDATE", "TABLE"]
            .iter()
            .any(|w| before.is(w))
        {
            return None;
        }
        let next_is_by = self.words.get(i + 1).is_some_and(|w| w.is("BY"));
        if CLAUSES.iter().any(|c| word.is(c))
            && (next_is_by || !word.is("ORDER") && !word.is("GROUP"))
        {
            let before = before.text.to_uppercase();
            return tip(
                format!("The name of a table is missing after {before}."),
                place,
            );
        }
        if word.kind == TokenKind::Keyword || word.is("ORDER") || word.is("GROUP") {
            let quoted = dialect.quote_ident(word.text);
            return tip(
                format!(
                    "{} is a word of SQL itself. As a name it needs quotes: {quoted}.",
                    word.text.to_uppercase()
                ),
                place,
            );
        }
        None
    }

    /// The words of the statement that this word is in or directly after.
    fn statement_of(&self, i: usize) -> &[Word<'a>] {
        let i = i.min(self.words.len());
        let semicolon = |w: &Word<'_>| w.kind == TokenKind::Semicolon;
        let start = self.words[..i].iter().rposition(semicolon);
        let end = self.words[i..].iter().position(semicolon);
        let start = start.map_or(0, |at| at + 1);
        &self.words[start..end.map_or(self.words.len(), |at| i + at)]
    }
}

/// What can come after the columns or the table of a query.
const CLAUSES: [&str; 11] = [
    "FROM", "WHERE", "GROUP", "ORDER", "HAVING", "LIMIT", "SET", "VALUES", "ON", "JOIN", "UNION",
];

fn is_operator(word: &Word<'_>) -> bool {
    word.kind == TokenKind::Punct && word.text.chars().all(|c| "=<>!&|".contains(c))
}

/// Whether this is a quoted text or name without its last quote.
fn is_open(word: &Word<'_>) -> bool {
    let quoted = matches!(word.kind, TokenKind::String | TokenKind::QuotedIdent);
    let mut chars = word.text.chars();
    match chars.next() {
        Some(quote @ ('\'' | '"' | '`')) if quoted => {
            let rest = chars.as_str();
            let closing = rest.chars().rev().take_while(|c| *c == quote).count();
            closing % 2 == 0
        }
        _ => false,
    }
}

/// The last `(` that is not closed.
fn open_bracket<'w, 'a>(words: &'w [Word<'a>]) -> Option<&'w Word<'a>> {
    let mut open = Vec::new();
    for word in words {
        match word.text {
            "(" => open.push(word),
            ")" => drop(open.pop()),
            _ => {}
        }
    }
    open.pop()
}

/// How many brackets are open where `word` is.
fn open_bracket_before(words: &[Word<'_>], word: &Word<'_>) -> usize {
    let before = words
        .iter()
        .take_while(|w| w.range.start < word.range.start);
    before.fold(0, |open: usize, w| match w.text {
        "(" => open + 1,
        ")" => open.saturating_sub(1),
        _ => open,
    })
}

/// The keyword that this word was probably meant to be.
fn misspelled(word: &Word<'_>) -> Option<&'static str> {
    const MEANT: [&str; 16] = [
        "SELECT", "FROM", "WHERE", "UPDATE", "DELETE", "INSERT", "VALUES", "GROUP", "ORDER",
        "HAVING", "LIMIT", "INNER", "LEFT", "RIGHT", "JOIN", "BETWEEN",
    ];
    if word.kind != TokenKind::Word {
        return None;
    }
    let text = word.text.to_ascii_uppercase();
    MEANT
        .into_iter()
        .find(|meant| one_slip(text.as_bytes(), meant.as_bytes()))
}

/// Whether one letter is missing, extra or wrong, or two changed places.
fn one_slip(a: &[u8], b: &[u8]) -> bool {
    let same = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let (a, b) = (&a[same..], &b[same..]);
    match (a, b) {
        ([], []) => false,
        ([x, a @ ..], [y, b @ ..]) if a == b && x != y => true,
        ([a1, a2, a @ ..], [b1, b2, b @ ..]) if a1 == b2 && a2 == b1 && a == b => true,
        _ => !a.is_empty() && a[1..] == *b || !b.is_empty() && b[1..] == *a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{script, with_off_ui};

    const MY: Dialect = Dialect::MySql;
    const PG: Dialect = Dialect::Postgres;

    fn refused(code: &str, message: &str) -> ServerError {
        ServerError {
            code: Some(code.into()),
            ..message.into()
        }
    }

    fn mysql_syntax(near: &str, line: usize) -> ServerError {
        let message = format!(
            "You have an error in your SQL syntax; check the manual that corresponds to your \
             MySQL server version for the right syntax to use near '{near}' at line {line}"
        );
        refused("1064", &message)
    }

    /// The marked part of the SQL, and the tip.
    fn marked(dialect: Dialect, sql: &str, e: &ServerError) -> (Option<String>, Option<String>) {
        let explained = explain(dialect, sql, e);
        let place = explained.place.map(|p| sql[p].to_string());
        (place, explained.tip)
    }

    /// Every mistake with what MySQL 8.4 says it is near to, what has to be
    /// marked, and a part of the tip.
    #[test]
    fn common_syntax_errors_have_a_place_and_a_tip() {
        let cases = [
            (
                "SELECT * FROM item WHERE YEAR(created) == YEAR(NOW())",
                "== YEAR(NOW())",
                "==",
                "one =",
            ),
            // MariaDB.
            (
                "SELECT * FROM item WHERE YEAR(created) == YEAR(NOW())",
                "= YEAR(NOW())",
                "==",
                "one =",
            ),
            (
                "SELECT id, name, FROM item",
                "FROM item",
                ",",
                "comma too many before FROM",
            ),
            (
                "INSERT INTO item (id, name,) VALUES (1)",
                ") VALUES (1)",
                ",",
                "comma too many before )",
            ),
            (
                "SELCT * FROM item",
                "SELCT * FROM item",
                "SELCT",
                "mean SELECT",
            ),
            ("SELECT * FORM item", "FORM item", "FORM", "mean FROM"),
            (
                "SELECT * FROM item WEHRE id = 1",
                "id = 1",
                "WEHRE",
                "mean WHERE",
            ),
            ("SELECT * FROM item WHERE (id = 1", "", "(", "never closed"),
            (
                "SELECT * FROM item WHERE id = 1)",
                ")",
                ")",
                "closes nothing",
            ),
            (
                "SELECT * FROM item WHERE name = 'ball",
                "'ball",
                "'",
                "never closed",
            ),
            (
                "SELECT * FROM order WHERE id = 1",
                "order WHERE id = 1",
                "order",
                "`order`",
            ),
            (
                "SELECT * FROM WHERE id = 1",
                "WHERE id = 1",
                "WHERE",
                "missing after FROM",
            ),
            (
                "SELECT * FROM ORDER BY id",
                "ORDER BY id",
                "ORDER",
                "missing after FROM",
            ),
        ];
        for (sql, near, place, tip) in cases {
            let (marked, said) = marked(MY, sql, &mysql_syntax(near, 1));
            assert_eq!(marked.as_deref(), Some(place), "{sql}");
            assert!(
                said.as_deref().is_some_and(|t| t.contains(tip)),
                "{sql}: {said:?}"
            );
        }
    }

    #[test]
    fn sql_that_stops_too_early_is_marked_at_its_end() {
        for sql in ["SELECT * FROM item WHERE", "SELECT * FROM item WHERE ;\n"] {
            let explained = explain(MY, sql, &mysql_syntax("", 1));
            assert_eq!(explained.place, Some(24..24), "{sql:?}");
            assert_eq!(explained.tip, None);
            assert!(explained.text.contains("expected more"));
        }
    }

    #[test]
    fn a_text_that_is_there_twice_is_found_by_its_line() {
        let long = "x".repeat(100);
        let sql = format!("SELECT 1;\n\nSELECT a b c,\n b c {long};\nSELECT 2");
        // Cut by the server; the lines count from the start of the statement.
        let near = &format!("c {long}")[..80];
        for near in [near.to_string(), format!("{near}...")] {
            let explained = explain(MY, &sql, &mysql_syntax(&near, 2));
            assert_eq!(explained.place.map(|p| p.start), sql.find("c xxx"));
        }

        // The same text on the same line: no guess.
        let sql = format!("SELECT a FROM (c {long}) JOIN (c {long})");
        assert_eq!(explain(MY, &sql, &mysql_syntax(near, 1)).place, None);
    }

    #[test]
    fn a_later_statement_of_a_script_is_found() {
        let sql = "SELECT 1;\nSELECT *\nFROM item\nWHERE id == 1;\nSELECT 3";
        let e = mysql_syntax("== 1;\nSELECT 3", 3);
        assert_eq!(marked(MY, sql, &e).0.as_deref(), Some("=="));
    }

    #[test]
    fn mysql_names_are_found_in_the_sql() {
        let cases = [
            (
                "1054",
                "SELECT nme FROM item",
                "Unknown column 'nme' in 'field list'",
                Some("nme"),
            ),
            (
                "1054",
                "SELECT i.nme FROM item i",
                "Unknown column 'i.nme' in 'SELECT'",
                Some("i.nme"),
            ),
            (
                "1146",
                "SELECT * FROM `itm`",
                "Table 'shop.itm' doesn't exist",
                Some("`itm`"),
            ),
            (
                "1146",
                "SELECT * FROM shop.itm",
                "Table 'shop.itm' doesn't exist",
                Some("itm"),
            ),
            (
                "1305",
                "SELECT foo(1)",
                "FUNCTION shop.foo does not exist",
                Some("foo"),
            ),
            (
                "1052",
                "SELECT c.id, id FROM c, d",
                "Column 'id' in field list is ambiguous",
                Some("id"),
            ),
            // Which of the two statements is it?
            (
                "1054",
                "SELECT a FROM t; SELECT a FROM u",
                "Unknown column 'a' in 'field list'",
                None,
            ),
            (
                "1062",
                "INSERT INTO t VALUES (1)",
                "Duplicate entry '1' for key 't.PRIMARY'",
                None,
            ),
        ];
        for (code, sql, message, place) in cases {
            let (found, _) = marked(MY, sql, &refused(code, message));
            assert_eq!(found.as_deref(), place, "{sql}: {message}");
        }
        let sql = "SELECT c.id, id FROM c, d";
        let e = refused("1052", "Column 'id' in field list is ambiguous");
        assert_eq!(explain(MY, sql, &e).place, Some(13..15));
    }

    #[test]
    fn a_name_given_with_as_is_not_known_in_where() {
        let sql = "SELECT price * 2 AS total FROM item WHERE total > 5";
        for clause in ["where clause", "WHERE"] {
            let e = refused("1054", &format!("Unknown column 'total' in '{clause}'"));
            let explained = explain(MY, sql, &e);
            assert_eq!(explained.place, Some(42..47));
            assert!(explained.tip.unwrap().contains("HAVING"));
        }
    }

    #[test]
    fn postgres_says_where_it_is() {
        let at = |code: &str, message: &str, at| ServerError {
            at: Some(at),
            ..refused(code, message)
        };
        let sql = "SELECT 'é€😀' AS a, 1 == 1";
        let e = ServerError {
            hint: Some("No operator matches".into()),
            ..at("42883", "operator does not exist: integer == integer", 22)
        };
        let explained = explain(PG, sql, &e);
        assert_eq!(explained.title, NO_OPERATOR);
        // The tip of our own is clearer than that of the server.
        assert!(explained.tip.unwrap().contains("one ="));
        assert_eq!(&sql[explained.place.unwrap()], "==");

        let sql = "SELECT * FROM item WHERE name = \"ball\"";
        let (place, tip) = marked(PG, sql, &at("42703", "column \"ball\" does not exist", 32));
        assert_eq!(place.as_deref(), Some("\"ball\""));
        assert!(tip.unwrap().contains("'ball'"));

        let e = ServerError {
            hint: Some("Perhaps you meant i.name".into()),
            ..at("42703", "column i.nme does not exist", 7)
        };
        let (place, tip) = marked(PG, "SELECT i.nme FROM item i", &e);
        assert_eq!(place.as_deref(), Some("i.nme"));
        assert_eq!(tip.as_deref(), Some("Perhaps you meant i.name"));
    }

    #[test]
    fn other_errors_keep_the_words_of_the_server() {
        let e = ServerError {
            detail: Some("Key (id)=(1) already exists.".into()),
            ..refused("23505", "duplicate key value")
        };
        let explained = explain(PG, "INSERT INTO t VALUES (1)", &e);
        assert_eq!(explained.title, DUPLICATE);
        assert_eq!(
            explained.text,
            "duplicate key value\nKey (id)=(1) already exists."
        );
        let explained = explain(MY, "SELECT 1", &"The connection is closed".into());
        assert_eq!(explained.title, FAILED);
        assert_eq!(explained.text, "The connection is closed");
        assert_eq!((explained.place, explained.tip), (None, None));
    }

    /// Whatever a server says, and wherever: no panic, and a place inside
    /// the SQL.
    #[test]
    fn any_message_about_any_sql_is_explained() {
        let parts = [
            "", "'", "é€", "=", "==", "(", ")", ",", ";", "a.b", "FROM", "\n", "--x", "`",
        ];
        let codes = [
            "1064", "1054", "1146", "1305", "42601", "42703", "42883", "x",
        ];
        for a in parts {
            for b in parts {
                for c in parts {
                    let sql = format!("{a} {b}{c}");
                    for code in codes {
                        for near in [a, b, c, &sql] {
                            for dialect in [MY, PG] {
                                for at in [None, Some(0), Some(2), Some(99)] {
                                    let said = [
                                        mysql_syntax(near, 1).message,
                                        format!("Unknown column '{near}' in 'where clause'"),
                                    ];
                                    for message in said {
                                        let e = ServerError {
                                            at,
                                            ..refused(code, &message)
                                        };
                                        if let Some(p) = explain(dialect, &sql, &e).place {
                                            let _ = &sql[p];
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// The lines with the mistake in brackets.
    fn shown(sql: &str, place: Range<usize>) -> Vec<String> {
        let line = |pieces: Vec<Piece>| {
            let text = |p: Piece| match p.marked {
                true => format!("[{}]", p.text),
                false => p.text,
            };
            pieces.into_iter().map(text).collect()
        };
        let lines = snippet(MY, sql, &place);
        lines.into_iter().map(line).collect()
    }

    #[test]
    fn the_mistake_is_marked_between_the_lines_around_it() {
        let sql = "SELECT *\nFROM item\n\nWHERE id == 1\nORDER BY id\nLIMIT 3";
        assert_eq!(
            shown(sql, 29..31),
            ["FROM item", "", "WHERE id [==] 1", "ORDER BY id"]
        );
        assert_eq!(shown("SELECT", 0..6), ["[SELECT]"]);
        // A part of a token.
        assert_eq!(shown("a = 'b", 4..5), ["a = [']b"]);
    }

    #[test]
    fn what_is_missing_is_a_gap() {
        assert_eq!(shown("SELECT * FROM", 13..13), ["SELECT * FROM[ ]"]);
        assert_eq!(shown("SELECT *\n", 8..8), ["SELECT *[ ]"]);
        assert_eq!(shown("", 0..0), ["[ ]"]);
    }

    #[test]
    fn a_long_line_is_cut_around_the_mistake() {
        let long = "é, ".repeat(200);
        let sql = format!("{long}x{long}");
        let lines = shown(&sql, long.len()..long.len() + 1);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with('…') && lines[0].ends_with('…'));
        assert!(lines[0].contains("[x]"));
        assert_eq!(lines[0].chars().count(), 2 * CHARS_AROUND + 4);
    }

    fn failure(dialect: Dialect, sql: &str, said: ServerError) -> Failure {
        let sql = script(dialect, sql);
        with_off_ui(|off| Failure::new(sql, said, off))
    }

    #[test]
    fn an_error_in_a_long_script_shows_only_its_lines() {
        // A megabyte, also on the lines around the mistake.
        let long = "é, ".repeat(100_000);
        let sql = format!("{long}\n{long}\n{long}x, {long}\n{long}\n{long}");
        let at = sql[..sql.find('x').unwrap()].chars().count();
        let said = ServerError {
            code: Some("42601".into()),
            at: Some(at),
            ..ServerError::from("syntax error at or near \"x\"")
        };
        assert!(sql.len() > 1_000_000);
        let failure = failure(PG, &sql, said);
        assert_eq!(failure.lines.len(), 4);
        for line in &failure.lines {
            let chars: usize = line.iter().map(|p| p.text.chars().count()).sum();
            assert!(chars <= 2 * CHARS_AROUND + 2, "{chars}");
        }
        assert!(
            failure
                .lines
                .iter()
                .flatten()
                .any(|p| p.marked && p.text == "x")
        );
    }

    #[test]
    fn an_error_without_a_place_needs_no_reading() {
        let said = ServerError {
            detail: Some("Because.".into()),
            hint: Some("Do not.".into()),
            ..ServerError::from("Not connected")
        };
        for dialect in [MY, PG] {
            let read = failure(dialect, "SELECT 1", said.clone());
            let plain = Failure::plain(Script::empty(dialect), said.clone());
            assert_eq!(plain.explained, read.explained);
            assert_eq!(plain.lines, read.lines);
        }
    }
}
