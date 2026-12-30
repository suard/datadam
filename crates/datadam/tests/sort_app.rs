//! Sorting the rows of a query: that takes a while when there are many, and
//! the window goes on meanwhile.

use datadam::app::{Action, App, Menu, Message, QueryState};
use datadam::worker::Response;
use datadam_core::domain::{
    Cell, ColumnMeta, ConnectionConfig, Dialect, DriverKind, ResultSet, ServerInfo, Sort,
};
use datadam_core::testing::script;
use iced::Point;

mod window;
use window::{Done, app_with, run};

const UP: Sort = Sort {
    column: 0,
    descending: false,
};

struct Desk {
    app: App,
    tab: u64,
}

impl Desk {
    /// A SQL tab that shows a result.
    fn new() -> Self {
        let mut app = app_with(datadam_core::testing::ports());
        let cfg = ConnectionConfig::new(DriverKind::MariaDb);
        let conn = cfg.id;
        app.config.upsert(cfg);
        let info = ServerInfo {
            version: "11.4.5-MariaDB".into(),
            flavor: DriverKind::MariaDb,
        };
        let _ = app.update(Message::Worker(Response::Connected(conn, Ok(info))));
        let _ = app.update(Message::Do(Action::OpenSql {
            conn,
            database: None,
            sql: "SELECT 1".into(),
        }));
        let tab = app.active_tab.unwrap();
        let mut desk = Self { app, tab };
        desk.result(&["2a", "3c", "1b"]);
        desk
    }

    /// The tab gets another result: rows of two letters, one in each column.
    fn result(&mut self, rows: &[&str]) {
        let column = |name: &str| ColumnMeta {
            name: name.into(),
            type_name: "text".into(),
            origin: None,
        };
        let row = |row: &&str| row.chars().map(|c| Cell::Text(c.into())).collect();
        let set = ResultSet {
            columns: vec![column("x"), column("y")],
            rows: rows.iter().map(row).collect::<Vec<Vec<_>>>().into(),
            ..ResultSet::default()
        };
        let _ = self.app.update(Message::Worker(Response::QueryDone {
            tab: self.tab,
            sql: script(Dialect::MySql, "SELECT 1"),
            result: Ok(vec![set]),
            lost_session: false,
            in_transaction: None,
            session_database: None,
            goes_on: true,
        }));
    }

    /// Clicks the header of a column. The answer of the worker, if it was asked
    /// for something, is for the test to hand over.
    async fn click(&mut self, column: usize) -> Done {
        run(self.app.update(Message::SortColumn(self.tab, column))).await
    }

    /// Hands over the only answer of `done`.
    async fn answer(&mut self, done: Done) -> Done {
        let [message] = <[Message; 1]>::try_from(done.messages).expect("one answer");
        run(self.app.update(message)).await
    }

    fn query(&self) -> &QueryState {
        self.app.tab(self.tab).unwrap().kind.query().unwrap()
    }

    /// The rows in the order shown.
    fn rows(&self) -> Vec<String> {
        let rows = &self.query().selected_result().unwrap().rows;
        (0..rows.len())
            .map(|n| {
                rows.row(n)
                    .unwrap()
                    .iter()
                    .map(Cell::to_clipboard)
                    .collect()
            })
            .collect()
    }
}

#[tokio::test]
async fn a_sort_keeps_the_old_order_until_it_is_done() {
    let mut desk = Desk::new();
    let done = desk.click(0).await;
    assert_eq!(desk.query().sort, Some(UP), "the arrow is there at once");
    assert_eq!(desk.rows(), ["2a", "3c", "1b"]);
    let done = desk.answer(done).await;
    assert_eq!(desk.rows(), ["1b", "2a", "3c"]);
    assert!(done.messages.is_empty(), "nothing is left to do");
}

#[tokio::test]
async fn clicks_during_a_sort_end_at_the_last_one() {
    let mut desk = Desk::new();
    let first = desk.click(0).await;
    for _ in 0..2 {
        assert!(desk.click(1).await.messages.is_empty(), "one at a time");
    }
    let last = Sort {
        column: 1,
        descending: true,
    };
    assert_eq!(desk.query().sort, Some(last));
    let second = desk.answer(first).await;
    assert_eq!(
        desk.rows(),
        ["2a", "3c", "1b"],
        "nobody waits for the first"
    );
    let done = desk.answer(second).await;
    assert!(done.messages.is_empty());
    assert_eq!(desk.rows(), ["3c", "1b", "2a"]);
    assert_eq!(desk.query().sort, Some(last));
}

#[tokio::test]
async fn a_new_result_during_a_sort_is_not_sorted() {
    let mut desk = Desk::new();
    let old = desk.click(0).await;
    desk.result(&["9z", "8y"]);
    let done = desk.answer(old).await;
    assert!(done.messages.is_empty());
    assert_eq!(desk.query().sort, None);
    assert_eq!(desk.rows(), ["9z", "8y"]);

    // The same click on the new result waits for the old sort.
    let old = desk.click(0).await;
    desk.result(&["7x", "6w"]);
    assert!(desk.click(0).await.messages.is_empty());
    let new = desk.answer(old).await;
    assert_eq!(desk.rows(), ["7x", "6w"]);
    desk.answer(new).await;
    assert_eq!(desk.rows(), ["6w", "7x"]);
}

#[tokio::test]
async fn a_new_run_during_a_sort_forgets_it() {
    let mut desk = Desk::new();
    let old = desk.click(0).await;
    let tab = desk.tab;
    let _ = window::run_sql(&mut desk.app, tab, false);
    assert!(desk.query().running);
    assert_eq!(desk.query().sort, None);
    assert!(desk.answer(old).await.messages.is_empty());
    assert!(desk.click(0).await.messages.is_empty());
    assert_eq!(desk.query().sort, None, "no sorting while it runs");
}

#[tokio::test]
async fn turning_a_sort_off_is_immediate() {
    let mut desk = Desk::new();
    for _ in 0..2 {
        let done = desk.click(0).await;
        desk.answer(done).await;
    }
    assert_eq!(desk.rows(), ["3c", "2a", "1b"]);
    let done = desk.click(0).await;
    assert!(done.messages.is_empty(), "no worker is needed");
    assert_eq!(desk.query().sort, None);
    assert_eq!(desk.rows(), ["2a", "3c", "1b"]);

    // Also when the worker is still at it.
    let old = desk.click(0).await;
    for _ in 0..2 {
        assert!(desk.click(0).await.messages.is_empty());
    }
    assert_eq!(desk.query().sort, None);
    assert!(desk.answer(old).await.messages.is_empty());
    assert_eq!(desk.rows(), ["2a", "3c", "1b"]);
}

#[tokio::test]
async fn sorting_clears_the_selection_when_it_is_done() {
    let mut desk = Desk::new();
    let tab = desk.tab;
    let cell = Message::CellPress {
        tab,
        row: 1,
        col: 1,
    };
    let _ = desk.app.update(cell);
    let menu = Menu::Cell {
        tab,
        row: 1,
        col: 1,
    };
    let _ = desk.app.update(Message::ShowMenuAt(menu, Point::ORIGIN));
    let done = desk.click(0).await;
    assert_eq!(done.operations, 0, "it does not scroll yet");
    assert!(desk.query().selection.is_some() && desk.app.menu.is_some());
    let done = desk.answer(done).await;
    assert!(desk.query().selection.is_none());
    assert!(desk.app.menu.is_none(), "it was for a row that moved");
    assert_eq!(done.operations, 2, "the header and the rows");
}

#[tokio::test]
async fn a_sort_that_fails_leaves_the_rows_as_they_were() {
    let mut desk = Desk::new();
    let done = desk.click(0).await;
    desk.answer(done).await;
    let failed = |desk: &Desk, sort| {
        Message::Worker(Response::Sorted {
            tab: desk.tab,
            generation: desk.query().generation,
            sort,
            rows: Err("no memory".into()),
        })
    };
    let _ = desk.click(0).await;
    let down = desk.query().sort.unwrap();
    let done = run(desk.app.update(failed(&desk, down))).await;
    assert!(done.messages.is_empty(), "it is not tried again");
    assert_eq!(desk.rows(), ["1b", "2a", "3c"]);
    assert_eq!(desk.query().sort, Some(UP), "how the rows are");
    assert_eq!(desk.app.log.last().unwrap(), "Sorting failed: no memory");
    assert!(!desk.app.tab(desk.tab).unwrap().kind.is_busy());

    // What was asked for meanwhile is still done.
    let _ = desk.click(0).await;
    let _ = desk.click(1).await;
    let done = run(desk.app.update(failed(&desk, down))).await;
    desk.answer(done).await;
    assert_eq!(desk.rows(), ["2a", "1b", "3c"]);
}

#[tokio::test]
async fn a_failed_sort_is_only_told_to_who_waits_for_it() {
    // Another result came, or another column was chosen.
    for another_result in [true, false] {
        let mut desk = Desk::new();
        let _ = desk.click(0).await;
        let failed = Message::Worker(Response::Sorted {
            tab: desk.tab,
            generation: desk.query().generation,
            sort: UP,
            rows: Err("no memory".into()),
        });
        if another_result {
            desk.result(&["5e", "4d"]);
        } else {
            let _ = desk.click(1).await;
        }
        desk.app.toasts.clear();
        let _ = desk.app.update(failed);
        assert!(desk.app.toasts.is_empty(), "{another_result}");
        assert_eq!(desk.app.log.last().unwrap(), "Sorting failed: no memory");
    }

    let mut desk = Desk::new();
    let _ = desk.click(0).await;
    let failed = Message::Worker(Response::Sorted {
        tab: desk.tab,
        generation: desk.query().generation,
        sort: UP,
        rows: Err("no memory".into()),
    });
    let _ = desk.app.update(failed);
    assert_eq!(desk.app.toasts.last().unwrap().title, "Sorting failed");
}
