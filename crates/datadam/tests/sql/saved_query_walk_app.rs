//! Somebody types, saves, closes and quits at any moment, while saves come late,
//! in any order, and fail. Nothing of a saved query may be lost without a question,
//! and no save may fail without a word.
//!
//! The steps look random and are the same every time. For a longer run:
//! `DATADAM_TEST_WALKS=20000`. For one walk, by its number: `DATADAM_TEST_WALK=3`.

use std::collections::HashMap;
use std::sync::Arc;

use datadam::app::{Action, App, LeaveQuestion, Message, SavedQueryMessage as Query, TabKind};
use datadam::worker::{Response, TabId};
use datadam_core::domain::{ConnId, DriverKind};
use datadam_core::ports::Ports;
use datadam_core::testing::MemoryQueries;
use iced::Task;

use crate::window::{app_with, changed_query, connected, retype, run};

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }
}

struct Walk {
    app: App,
    conn: ConnId,
    queries: Arc<MemoryQueries>,
    dice: Dice,
    tasks: Vec<Task<Message>>,
    held: Vec<Message>,
    /// The text that the user agreed to lose, of each tab.
    dropped: HashMap<TabId, String>,
    steps: Vec<String>,
}

impl Walk {
    async fn new(seed: u64) -> Self {
        let queries = Arc::new(MemoryQueries::default());
        let mut app = app_with(Ports {
            queries: queries.clone(),
            ..datadam_core::testing::ports()
        });
        app.motion.enabled = false;
        let conn = connected(&mut app, DriverKind::MariaDb);
        changed_query(&mut app, conn, "a", "SELECT 1").await;
        changed_query(&mut app, conn, "b", "SELECT 1").await;
        Self {
            app,
            conn,
            queries,
            dice: Dice((seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
            tasks: Vec::new(),
            held: Vec::new(),
            dropped: HashMap::new(),
            steps: Vec::new(),
        }
    }

    /// The tabs with a change that is not saved, and its text.
    fn changed(&self) -> HashMap<TabId, String> {
        let tabs = self.app.tabs.iter().filter_map(|t| match &t.kind {
            TabKind::Sql(s) if s.has_unsaved_query() => Some((t.id, s.editor.text())),
            _ => None,
        });
        tabs.collect()
    }

    fn told(&self, step: &str) -> String {
        format!("{step}\n{}", self.steps.join("\n"))
    }

    fn lost(&self, tab: TabId, text: &str) -> bool {
        self.dropped.get(&tab).map(String::as_str) != Some(text)
    }

    fn send(&mut self, message: Message) {
        let step = format!("{message:.120?}");
        let failed = matches!(
            &message,
            Message::Worker(Response::QueryChanged { result: Err(_), .. })
        );
        // Its tab can close with the answer.
        let saved = match &message {
            Message::Worker(Response::QueryChanged {
                result: Ok(changed),
                ..
            }) => changed.query.as_ref().map(|query| query.sql.clone()),
            _ => None,
        };
        let naming = |app: &App| app.queries.naming.as_ref().is_some_and(|n| n.is_saving());
        let named = naming(&self.app);
        let before = self.changed();
        if matches!(message, Message::SavedQueries(Query::DontSave))
            && let Some(LeaveQuestion::Unsaved { tabs, .. }) = self.app.leave_question()
        {
            for tab in tabs {
                if let Some(TabKind::Sql(s)) = self.app.tab(*tab).map(|t| &t.kind) {
                    self.dropped.insert(*tab, s.editor.text());
                }
            }
        }
        let task = self.app.update(message);
        self.tasks.push(task);
        self.steps.push(step.clone());
        for (tab, text) in before {
            let is_saved = saved.as_deref().map(str::trim_end) == Some(text.trim_end());
            let closed = self.app.tab(tab).is_none() && !is_saved;
            assert!(!closed || !self.lost(tab, &text), "{}", self.told(&step));
        }
        // The window with the name says why, and nothing is above it.
        if failed && named && !naming(&self.app) {
            let window = self.app.queries.naming.as_ref().expect("the name is there");
            assert!(window.problem.is_some() || window.taken.is_some());
            let above = self.app.leave_question().is_some() || self.app.confirm_discard.is_some();
            assert!(!above, "{}", self.told(&step));
        }
    }

    /// Lets the worker do something, or hears one of its answers. Says whether
    /// Datadam quit.
    async fn work(&mut self) -> bool {
        if !self.tasks.is_empty() && (self.held.is_empty() || self.dice.below(2) == 0) {
            let at = self.dice.below(self.tasks.len());
            let done = run(self.tasks.swap_remove(at)).await;
            self.held.extend(done.messages);
            return done.quit;
        }
        if !self.held.is_empty() {
            let at = self.dice.below(self.held.len());
            let answer = self.held.swap_remove(at);
            self.send(answer);
        }
        false
    }

    fn step(&mut self) {
        let ids: Vec<TabId> = self.app.tabs.iter().map(|t| t.id).collect();
        let some = (!ids.is_empty()).then(|| ids[self.dice.below(ids.len())]);
        let text = format!("SELECT {}", self.dice.below(4));
        let message = match (self.dice.below(17), some) {
            (0..=3, Some(tab)) => {
                for action in retype(&text) {
                    self.send(Message::Editor(tab, action));
                }
                return;
            }
            (4, Some(tab)) => Message::Do(Action::ActivateTab(tab)),
            (5, Some(tab)) => Message::Do(Action::CloseTab(tab)),
            (6, _) => Message::Do(Action::OpenSql {
                conn: self.conn,
                database: None,
                sql: text,
            }),
            (7, _) => {
                let mut error = self.queries.error.lock().unwrap();
                *error = match *error {
                    Some(_) => None,
                    None => Some("No space left on device".into()),
                };
                return;
            }
            (8, _) => Message::SavedQueries(Query::Save),
            (9, _) => {
                self.send(Message::SavedQueries(Query::SaveAs));
                let name = ["a", "b", "c", "d"][self.dice.below(4)];
                self.send(Message::SavedQueries(Query::Name(name.into())));
                Message::SavedQueries(Query::SaveName)
            }
            (10, _) => Message::SavedQueries(Query::SaveAndClose),
            (11, _) => Message::SavedQueries(Query::DontSave),
            (12, _) => Message::SavedQueries(Query::ReplaceName),
            (13, _) => Message::SavedQueries(Query::Replace),
            (14, _) => Message::Escape,
            _ => Message::CloseRequested,
        };
        self.send(message);
    }
}

#[tokio::test]
async fn nothing_is_lost_at_any_moment() {
    let number = |name: &str| std::env::var(name).ok().map(|n| n.parse::<u64>().unwrap());
    let walks = match number("DATADAM_TEST_WALK") {
        Some(one) => one..one + 1,
        None => 0..number("DATADAM_TEST_WALKS").unwrap_or(400),
    };
    let (all, mut quits, mut late) = (walks.end - walks.start, 0, 0);
    for seed in walks {
        let mut walk = Walk::new(seed).await;
        for _ in 0..90 {
            let quit = if walk.dice.below(2) == 0 {
                walk.work().await
            } else {
                walk.step();
                false
            };
            if quit {
                quits += 1;
                late += usize::from(!walk.held.is_empty());
                for (tab, text) in walk.changed() {
                    assert!(!walk.lost(tab, &text), "walk {seed}: {}", walk.told("quit"));
                }
                let naming = walk.app.queries.naming.as_ref();
                assert!(!naming.is_some_and(|n| n.is_saving()), "walk {seed}");
                break;
            }
        }
    }
    println!("{quits} of {all} walks quit, {late} with answers still out");
    assert!(all < 100 || quits > all / 10, "{quits} of {all}");
}
