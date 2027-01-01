//! Which rows Copy all and Export take of a table: all that belong to those in
//! view, and never those of another question without saying so.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::window::Window;
use datadam::app::{Action, Clause, ClauseEdit, Message};
use datadam::ui::export_dialog::ExportMessage;
use datadam::worker::{Response, TabId};
use datadam_core::domain::{
    Cell, ColumnMeta, ConnectionConfig, DriverKind, ResultSet, Script, ServerError,
};
use datadam_core::ports::Database;
use datadam_core::testing::FakeDatabase;
use datadam_core::usecase::export_all::Exported;
use iced::widget::text_editor::{self, Edit};

/// As many as the limit, so there can be more.
const LIMIT: usize = 200;
const BUSY: &str = "The tab is busy";
const NOT_APPLIED: &str = "From before what you typed, which is not applied yet.";
const PART: &str = "There can be more, but the query can't run again to get them.";

struct Table {
    window: Window,
    tab: TabId,
    conn: u64,
    driver: DriverKind,
}

impl Table {
    /// The table `item`, with the rows that `filter` and `order_by` give.
    async fn new(driver: DriverKind, filter: &str, order_by: &str) -> Self {
        let mut app = crate::window::app_with(datadam_core::testing::ports());
        app.motion.enabled = false;
        let mut c = ConnectionConfig::new(driver);
        c.password = "secret".into();
        let conn = c.id;
        app.config.upsert(c);
        let mut table = Self {
            window: Window::new(app, (1280.0, 800.0)),
            tab: 0,
            conn,
            driver,
        };
        table.connected();
        table.update(Message::Do(Action::OpenData {
            conn,
            database: "shop".into(),
            table: "item".into(),
        }));
        table.tab = table.window.app.active_tab.unwrap();
        table.answer("", "");
        table.write(Clause::Where, filter);
        table.write(Clause::OrderBy, order_by);
        table.load();
        table.answer(filter, order_by);
        table
    }

    async fn plain() -> Self {
        Self::new(DriverKind::MySql, "id > 1", "").await
    }

    /// Starts something that the test answers itself.
    fn update(&mut self, message: Message) {
        let _ = self.window.app.update(message);
    }

    fn connected(&mut self) {
        let info = FakeDatabase::with_flavor(self.driver).server_info().clone();
        self.update(Message::Worker(Response::Connected(self.conn, Ok(info))));
    }

    fn write(&mut self, clause: Clause, text: &str) {
        let edit = match text {
            "" => Edit::Delete,
            _ => Edit::Paste(Arc::new(text.into())),
        };
        for action in [
            text_editor::Action::SelectAll,
            text_editor::Action::Edit(edit),
        ] {
            self.update(Message::Clause {
                tab: self.tab,
                clause,
                edit: ClauseEdit::Do(action),
            });
        }
    }

    fn load(&mut self) {
        self.update(Message::Do(Action::ReloadData(self.tab)));
    }

    fn answer(&mut self, filter: &str, order_by: &str) {
        let dialect = self.driver.dialect();
        let sql = dialect.select_table("shop", "item", filter, order_by, LIMIT);
        self.answer_to(&sql, Ok(vec![rows()]));
    }

    fn answer_to(&mut self, sql: &str, result: Result<Vec<ResultSet>, ServerError>) {
        let table = (self.driver.dialect(), LIMIT);
        self.update(crate::window::table_done(self.tab, table, sql, result));
    }

    async fn exported(&mut self) {
        let done = Response::Exported {
            tab: self.tab,
            sql: Script::empty(self.driver.dialect()),
            copy: Some(1),
            result: Ok(Exported {
                rows: 5000,
                path: None,
                text: "id".into(),
                chars: 2,
                speed: Default::default(),
            }),
            lost_session: false,
            in_transaction: None,
        };
        self.window.update(Message::Worker(done)).await;
    }

    /// The query that an export of all rows would run now.
    fn all_of(&self) -> Option<&str> {
        let query = self.window.app.tab(self.tab)?.kind.query()?;
        query.unread().map(|ran| ran.sql.text())
    }

    /// Copy all; what the notification says, when it is there at once.
    async fn copy_all(&mut self) -> Option<(String, String)> {
        self.window.app.toasts.clear();
        self.window.update(Message::CopyResult(self.tab)).await;
        self.told()
    }

    fn told(&self) -> Option<(String, String)> {
        let toast = self.window.app.toasts.last()?;
        Some((toast.title.clone(), toast.body.clone()))
    }
}

fn rows() -> ResultSet {
    ResultSet {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "int".into(),
            origin: None,
        }],
        rows: (0..LIMIT)
            .map(|n| vec![Cell::Text(n.to_string())])
            .collect::<Vec<_>>()
            .into(),
        ..ResultSet::default()
    }
}

/// The limit is on a line of its own then.
#[tokio::test]
async fn a_comment_at_the_end_of_a_field_keeps_no_rows_back() {
    for driver in DriverKind::ALL {
        for (filter, order_by) in [
            ("id > 1 -- laatste deel", ""),
            ("", "id DESC -- nieuwste eerst"),
            ("id > 1 -- deel", "id -- eerst"),
            ("id > 1 /* deel */", ""),
        ] {
            let mut t = Table::new(driver, filter, order_by).await;
            let sql = t.all_of().expect("all rows").to_string();
            assert!(!sql.contains("LIMIT"), "{sql}");
            assert!(sql.ends_with(if order_by.is_empty() {
                filter
            } else {
                order_by
            }));
            t.window.update(Message::OpenExport(t.tab)).await;
            assert!(!t.window.shows("All (200 rows)"), "{sql}");
        }
    }
}

#[tokio::test]
async fn a_table_query_that_is_not_recognised_says_there_can_be_more() {
    let mut t = Table::plain().await;
    t.load();
    t.answer_to("SELECT * FROM item FETCH FIRST 200 ROWS", Ok(vec![rows()]));
    assert_eq!(t.all_of(), None);
    let (title, body) = t.copy_all().await.unwrap();
    assert_eq!(title, "Copied to clipboard");
    assert!(body.contains(PART), "{body}");
    t.window.update(Message::OpenExport(t.tab)).await;
    assert!(t.window.shows(PART));
}

/// Refresh, a sort click and another filter.
#[tokio::test]
async fn while_rows_load_nothing_of_the_older_question_is_taken() {
    for change in ["refresh", "sort", "filter"] {
        let mut t = Table::plain().await;
        let (filter, order_by) = match change {
            "sort" => ("id > 1", "`id` ASC"),
            "filter" => ("id > 7", ""),
            _ => ("id > 1", ""),
        };
        if change == "sort" {
            t.update(Message::SortColumn(t.tab, 0));
        } else {
            t.write(Clause::Where, filter);
            t.load();
        }
        let (title, _) = t.copy_all().await.expect("why not");
        assert_eq!(title, BUSY, "{change}");
        t.window.app.toasts.clear();
        t.update(Message::OpenExport(t.tab));
        assert!(t.window.app.export_dialog.is_none());
        assert_eq!(t.told().expect("why not").0, BUSY, "{change}");

        t.answer(filter, order_by);
        let sql = t.all_of().expect("all rows");
        assert!(sql.ends_with(if order_by.is_empty() {
            filter
        } else {
            order_by
        }));
    }
}

/// The error is in view then, but a menu can still be open, and the rows from
/// before are kept.
#[tokio::test]
async fn after_a_load_that_failed_there_is_nothing_to_take() {
    for lost in [false, true] {
        let mut t = Table::plain().await;
        t.write(Clause::Where, "id > 7");
        t.load();
        if lost {
            let gone = Response::Connected(t.conn, Err("gone".into()));
            t.update(Message::Worker(gone));
            t.connected();
        } else {
            t.answer_to("", Err("no such column".into()));
        }
        assert_eq!(t.all_of(), None, "{lost}");
        assert_eq!(t.copy_all().await, None, "{lost}");
        t.update(Message::OpenExport(t.tab));
        assert!(t.window.app.export_dialog.is_none(), "{lost}");
        // Nor while the next try has no rows yet.
        t.load();
        t.copy_all().await;
        assert!(t.told().is_none_or(|(title, _)| title == BUSY), "{lost}");
        assert!(t.window.app.export_dialog.is_none());
    }
}

/// Also when all of the older rows were loaded, so nothing had to run for them.
#[tokio::test]
async fn older_rows_that_are_out_of_view_are_not_copied() {
    let mut t = Table::plain().await;
    t.load();
    let mut few = rows();
    few.rows = (0..3)
        .map(|n| vec![Cell::Text(n.to_string())])
        .collect::<Vec<_>>()
        .into();
    t.answer_to("SELECT * FROM item LIMIT 200", Ok(vec![few]));
    t.write(Clause::Where, "id > 7");
    t.load();
    let gone = Response::Connected(t.conn, Err("gone".into()));
    t.update(Message::Worker(gone));
    t.connected();
    t.load();
    assert_eq!(t.copy_all().await.expect("why not").0, BUSY);
}

/// It says what was true when the rows were asked for.
#[tokio::test]
async fn a_copy_of_all_rows_says_that_they_are_from_before() {
    for dialog in [false, true] {
        for typed in [false, true] {
            let mut t = Table::plain().await;
            if typed {
                t.write(Clause::Where, "id > 7");
            }
            if dialog {
                t.window.update(Message::OpenExport(t.tab)).await;
                assert_eq!(t.window.shows(NOT_APPLIED), typed);
                t.update(Message::Export(ExportMessage::Copy));
            } else {
                t.update(Message::CopyResult(t.tab));
            }
            // What happens meanwhile does not change what is copied.
            t.write(Clause::Where, if typed { "id > 1" } else { "id > 7" });
            t.exported().await;
            let (title, body) = t.told().unwrap();
            assert_eq!(title, "Copied to clipboard");
            assert!(body.starts_with("5,000 rows"), "{body}");
            assert_eq!(body.contains(NOT_APPLIED), typed, "{body}");
        }
    }
}

#[tokio::test]
async fn an_export_only_says_how_long_it_takes_until_there_are_rows() {
    let mut t = Table::plain().await;
    t.update(Message::CopyResult(t.tab));
    let started = Instant::now();
    let says = |t: &Table| {
        let texts = t.window.texts().into_iter();
        let texts: Vec<_> = texts.filter(|s| s.starts_with("exporting")).collect();
        texts
    };
    assert_eq!(says(&t), ["exporting… 0.0 s"]);
    t.update(Message::Frame(started + Duration::from_millis(1500)));
    assert_eq!(says(&t), ["exporting… 1.5 s"]);
}
