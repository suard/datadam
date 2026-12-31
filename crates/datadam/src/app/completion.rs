//! Suggestions while typing in the SQL editor and the fields of the data
//! viewer: when the list opens and closes,
//! choosing in it, and the names of tables and columns behind it. What is
//! suggested is up to [`datadam_core::usecase::complete`].

use datadam_core::domain::Schema;
use datadam_core::usecase::complete::{self, Completion, Names, Suggestion};
use iced::widget::text_editor::{Action as EditorAction, Edit};

use super::*;
use crate::ui::completion::{ROW_HEIGHT, VISIBLE_ROWS};

/// Where SQL is typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypedIn {
    pub tab: TabId,
    /// The field of a data tab, or `None` for the editor of a SQL tab.
    pub clause: Option<Clause>,
}

impl From<TabId> for TypedIn {
    fn from(tab: TabId) -> Self {
        Self { tab, clause: None }
    }
}

/// The list with suggestions.
pub struct OpenCompletion {
    pub at: TypedIn,
    pub found: Completion,
    pub chosen: usize,
    /// How far the list is scrolled, in lines.
    pub top: f32,
    /// The chosen line was picked with the keys, and is not just the first.
    picked: bool,
    /// Someone asked for it, for this word.
    forced: bool,
    pub opened: Instant,
    /// Names that belong in it are on their way.
    pub loading: bool,
    /// Why there are no names.
    pub error: Option<String>,
}

impl OpenCompletion {
    pub fn has_items(&self) -> bool {
        !self.found.items.is_empty()
    }

    /// Whether Enter inserts the chosen line. Not while that is just the first
    /// one, of a list that came by itself: then Enter ends the line, as it does
    /// without a list.
    pub fn takes_enter(&self) -> bool {
        self.picked || self.forced
    }

    fn choose(&mut self, at: usize) {
        self.chosen = at;
        self.picked = true;
        let at = at as f32;
        self.top = self.top.clamp(at + 1.0 - VISIBLE_ROWS as f32, at).max(0.0);
    }

    fn scroll(&mut self, lines: f32) {
        let most = self.found.items.len().saturating_sub(VISIBLE_ROWS);
        self.top = (self.top + lines).clamp(0.0, most as f32);
    }

    /// Takes over what was chosen in the list that this one replaces.
    fn follow(&mut self, old: &Self) {
        self.opened = old.opened;
        if !old.picked || old.found.word.start != self.found.word.start {
            return;
        }
        let is_it = |s: &Suggestion| {
            let old = &old.found.items[old.chosen];
            s.kind == old.kind && s.insert == old.insert && s.detail == old.detail
        };
        if let Some(at) = self.found.items.iter().position(is_it) {
            // On the same line of the list as it was.
            self.scroll(at as f32 - old.chosen as f32 + old.top);
            self.choose(at);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum CompletionMessage {
    /// Opens the list, wherever the caret is.
    Ask,
    /// One line down or up, around the ends.
    Move {
        down: bool,
    },
    /// As many lines as are in view.
    Page {
        down: bool,
    },
    /// Inserts the chosen line.
    Insert,
    /// Inserts this line.
    Click(usize),
    Scroll(iced::mouse::ScrollDelta),
}

/// What an action in the editor means for the suggestions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Typed {
    Letter,
    Erased,
    /// Nothing was typed and the caret stayed.
    Nothing,
    /// The caret went elsewhere, or it is not about a word.
    Other,
}

impl Typed {
    pub(super) fn by(action: &EditorAction) -> Self {
        match action {
            EditorAction::Edit(Edit::Insert(_)) => Self::Letter,
            EditorAction::Edit(Edit::Backspace) => Self::Erased,
            EditorAction::Scroll { .. } => Self::Nothing,
            _ => Self::Other,
        }
    }
}

impl App {
    pub(super) fn completion_message(
        &mut self,
        at: TypedIn,
        message: CompletionMessage,
    ) -> Task<Message> {
        if let CompletionMessage::Ask = message {
            self.dismissed = None;
            self.suggest(at, true);
            return Task::none();
        }
        let Some(list) = self.completion.as_mut().filter(|c| c.at == at) else {
            return Task::none();
        };
        let len = list.found.items.len();
        if len == 0 {
            return Task::none();
        }
        let page = VISIBLE_ROWS;
        match message {
            CompletionMessage::Ask => {}
            CompletionMessage::Move { down: true } => list.choose((list.chosen + 1) % len),
            CompletionMessage::Move { down: false } => {
                list.choose((list.chosen + len - 1) % len);
            }
            CompletionMessage::Page { down: true } => {
                list.choose((list.chosen + page).min(len - 1));
            }
            CompletionMessage::Page { down: false } => {
                list.choose(list.chosen.saturating_sub(page));
            }
            CompletionMessage::Insert => {
                let chosen = list.chosen;
                self.insert_suggestion(chosen);
            }
            CompletionMessage::Click(line) => self.insert_suggestion(line),
            CompletionMessage::Scroll(delta) => list.scroll(match delta {
                iced::mouse::ScrollDelta::Lines { y, .. } => -y * 2.0,
                iced::mouse::ScrollDelta::Pixels { y, .. } => -y / ROW_HEIGHT,
            }),
        }
        Task::none()
    }

    fn insert_suggestion(&mut self, at: usize) {
        let Some(mut list) = self.completion.take() else {
            return;
        };
        if at >= list.found.items.len() {
            return;
        }
        let item = list.found.items.swap_remove(at);
        let word = list.found.word;
        // `caret_back` is about `()`, so characters are bytes.
        let caret = word.start + item.insert.len() - item.caret_back;
        let kind = self.tab_mut(list.at.tab).map(|t| &mut t.kind);
        match (kind, list.at.clause) {
            (Some(TabKind::Sql(s)), None) if !s.is_filling() => {
                s.history.insert(&mut s.editor, word, &item.insert, caret);
                self.keep_filling(FillTarget::Sql(list.at.tab));
            }
            (Some(TabKind::Data(d)), Some(clause)) => {
                d.change(clause, |text| text.insert(word, &item.insert, caret));
                self.free_old_clauses(list.at.tab);
            }
            _ => return,
        }
        *self.inserted.entry(item.label).or_default() += 1;
    }

    pub(super) fn follow_typing(&mut self, at: TypedIn, typed: Typed) {
        match typed {
            Typed::Nothing => {}
            Typed::Other => self.completion = None,
            Typed::Letter => self.suggest(at, false),
            Typed::Erased if self.completion.is_some() => self.suggest(at, false),
            Typed::Erased => {}
        }
    }

    pub(super) fn dismiss_completion(&mut self) {
        if let Some(list) = self.completion.take() {
            self.dismissed = Some((list.at, list.found.word.start));
        }
    }

    /// Closes the list when something else came on top or another tab in view.
    pub(super) fn close_stale_completion(&mut self) {
        let Some(list) = &self.completion else { return };
        let gone = self.active_tab != Some(list.at.tab)
            || self.modal_open()
            || self.menu.is_some()
            || self.fk_peek.is_some();
        if gone {
            self.completion = None;
        }
    }

    /// Opens, refreshes or closes the list for the word at the caret.
    fn suggest(&mut self, at: TypedIn, asked: bool) {
        let old = self.completion.take().filter(|c| c.at == at);
        if matches!(self.tab(at.tab).map(|t| &t.kind), Some(TabKind::Sql(s)) if s.is_filling()) {
            // The caret is not where the user left it.
            return;
        }
        let was_forced = old.as_ref().is_some_and(|c| c.forced);
        let asked_for = match &old {
            _ if asked => complete::Asked::Now,
            Some(old) if old.forced => complete::Asked::ForWordAt(old.found.word.start),
            _ => complete::Asked::No,
        };
        let Some(found) = self.find_suggestions(at, asked_for) else {
            self.dismissed = self.dismissed.filter(|(other, _)| *other != at);
            return;
        };
        let same_word = old.as_ref().map(|c| c.found.word.start) == Some(found.word.start);
        let forced = asked || was_forced && same_word;
        let word = (at, found.word.start);
        if self.dismissed != Some(word) {
            self.dismissed = None;
        }
        // Also when nothing is shown, so that it is there for the next letter.
        let conn = self.tab(at.tab).map(|t| t.conn);
        for database in &found.wanted {
            if let Some(conn) = conn {
                self.load_schema(conn, database);
            }
        }
        if self.dismissed.is_some() || !(found.opens || forced) {
            return;
        }
        let state = conn.and_then(|c| self.conns.get(&c));
        let schemas = state.map(|s| &s.schemas);
        let loading = |d: &String| schemas.is_some_and(|s| s.is_loading(d));
        let error = |d: &String| schemas.and_then(|s| s.error(d)).map(String::from);
        let mut list = OpenCompletion {
            at,
            chosen: 0,
            top: 0.0,
            picked: false,
            forced,
            opened: self.motion.now,
            loading: found.wanted.iter().any(loading),
            error: found.wanted.iter().find_map(error),
            found,
        };
        if !list.has_items() && !list.loading && !(forced && list.error.is_some()) {
            return;
        }
        match old {
            Some(old) if same_word => list.follow(&old),
            _ => self.animate(150),
        }
        self.completion = Some(list);
    }

    fn find_suggestions(&self, at: TypedIn, asked: complete::Asked) -> Option<Completion> {
        let t = self.tab(at.tab)?;
        let dialect = self.dialect(t.conn);
        let state = self.conns.get(&t.conn);
        let default = self.names_database(at.tab);
        let schema = |name: &str| state.and_then(|s| s.schemas.get(name));
        let used = |name: &str| self.inserted.get(name).copied().unwrap_or(0);
        let names = Names {
            databases: state.map_or(&[], ConnState::database_names),
            default: default.as_deref(),
            schema: &schema,
            used: &used,
        };
        match (&t.kind, at.clause) {
            (TabKind::Sql(s), None) => {
                let text = s.history.text();
                let caret = s.editor.cursor().position;
                let caret = edit_history::offset_of(&s.editor, caret, text.len());
                complete::complete(dialect, text, caret, &names, asked)
            }
            (TabKind::Data(d), Some(clause)) => {
                let text = d.clause(clause);
                if text.is_reading() {
                    return None;
                }
                complete::complete_clause(
                    dialect,
                    (&d.database, &d.table),
                    clause,
                    text.text(),
                    text.caret(),
                    &names,
                    asked,
                )
            }
            _ => None,
        }
    }

    // ---- Names ----

    /// The database of names without one in front.
    fn names_database(&self, tab: TabId) -> Option<String> {
        let t = self.tab(tab)?;
        let s = match &t.kind {
            TabKind::Sql(s) => s,
            TabKind::Data(d) => return Some(d.database.clone()),
            _ => return None,
        };
        let current = match &s.session_database {
            SessionDatabase::FromSettings => self.config.get(t.conn)?.default_schema(),
            SessionDatabase::In(database) => database.clone(),
            SessionDatabase::Unknown => None,
        };
        complete::default_database(self.dialect(t.conn), s.database.clone(), current)
    }

    /// Loads the names for a tab where SQL is typed, unless they are there. Never connects for
    /// it.
    pub(super) fn load_names(&mut self, tab: TabId) {
        let database = self.names_database(tab);
        if let (Some(database), Some(conn)) = (database, self.tab(tab).map(|t| t.conn)) {
            self.load_schema(conn, &database);
        }
    }

    pub(super) fn load_names_for_tabs(&mut self, conn: ConnId) {
        // A data tab does it once someone uses its fields.
        let tabs = self.tabs.iter().filter(|t| t.conn == conn);
        let tabs = tabs.filter(|t| matches!(t.kind, TabKind::Sql(_)));
        let tabs: Vec<TabId> = tabs.map(|t| t.id).collect();
        for tab in tabs {
            self.load_names(tab);
        }
    }

    fn load_schema(&mut self, conn: ConnId, database: &str) {
        let Some(state) = self.conns.get_mut(&conn).filter(|s| s.is_connected()) else {
            return;
        };
        if state.schemas.request(database) {
            let round = state.round;
            self.send(Request::LoadSchema {
                conn,
                round,
                database: database.to_string(),
            });
        }
    }

    /// Loads the names again when a tab changed tables, once that is there for
    /// other connections too.
    pub(super) fn reload_changed_names(&mut self, tab: TabId) {
        let Some(t) = self.tab_mut(tab) else { return };
        let conn = t.conn;
        let TabKind::Sql(s) = &mut t.kind else {
            return;
        };
        if s.tx.open || !std::mem::take(&mut s.tables_changed) {
            return;
        }
        let Some(state) = self.conns.get_mut(&conn).filter(|s| s.is_connected()) else {
            return;
        };
        let round = state.round;
        for database in state.schemas.outdated() {
            self.send(Request::LoadSchema {
                conn,
                round,
                database,
            });
        }
    }

    pub(super) fn names_loaded(
        &mut self,
        conn: ConnId,
        round: u64,
        database: &str,
        result: Result<Arc<Schema>, String>,
    ) {
        if let Err(e) = &result {
            self.log(format!("Loading the names in {database} failed: {e}"));
        }
        let Some(state) = self.conns.get_mut(&conn).filter(|s| s.round == round) else {
            return;
        };
        if state.schemas.loaded(database, result) {
            self.send(Request::LoadSchema {
                conn,
                round,
                database: database.to_string(),
            });
        }
        self.refresh_completion(conn);
    }

    /// New names came in: they belong in the list that is open.
    pub(super) fn refresh_completion(&mut self, conn: ConnId) {
        if let Some(at) = self.completion.as_ref().map(|c| c.at)
            && self.tab(at.tab).is_some_and(|t| t.conn == conn)
        {
            self.suggest(at, false);
        }
    }
}
