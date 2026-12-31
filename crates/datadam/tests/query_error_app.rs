//! An SQL error on the screen: the mistake, the tip and what can be copied.

mod window;

use datadam::app::{Action, Message, TabKind};
use datadam::worker::Response;
use datadam_core::domain::{ConnectionConfig, DriverKind, ServerError};
use datadam_core::testing::{failure, script};
use window::{Window, app_with};

const SQL: &str = "SELECT * FROM item WHERE YEAR(item.created) == YEAR(NOW())";

/// An SQL tab whose run of `sql` ended with this error.
fn failed(driver: DriverKind, sql: &str, e: ServerError) -> Window {
    let mut app = app_with(datadam_core::testing::ports());
    app.motion.enabled = false;
    let mut cfg = ConnectionConfig::new(driver);
    cfg.name = "Shop".into();
    let conn = cfg.id;
    app.config.upsert(cfg);
    let _ = app.update(Message::Do(Action::OpenSql {
        conn,
        database: None,
        sql: sql.into(),
    }));
    let tab = app.active_tab.unwrap();
    let run = script(driver.dialect(), sql);
    let _ = app.update(Message::Worker(Response::QueryDone {
        tab,
        sql: run.clone(),
        result: Err(failure(&run, e)),
        lost_session: false,
        in_transaction: Some(false),
        session_database: None,
    }));
    Window::new(app, (1280.0, 800.0))
}

fn syntax_error() -> ServerError {
    ServerError {
        code: Some("1064".into()),
        ..ServerError::from(
            "You have an error in your SQL syntax; check the manual that corresponds to your \
             MySQL server version for the right syntax to use near '== YEAR(NOW())' at line 1",
        )
    }
}

#[test]
fn a_syntax_error_shows_the_mistake_and_a_tip() {
    let window = failed(DriverKind::MySql, SQL, syntax_error());
    for label in [
        "Syntax error",
        "Error 1064",
        "==",
        "SQL compares with one =, not with ==.",
    ] {
        assert!(window.shows(label), "{label}");
    }
    let manual = |t: &String| t.contains("check the manual") && !t.contains("Error 1064");
    assert!(!window.texts().iter().any(manual), "{:?}", window.texts());
    // The log keeps all of it, once.
    let log = window.app.log.last().unwrap();
    assert_eq!(log.matches("check the manual").count(), 1, "{log}");
}

#[test]
fn copy_gives_all_that_the_server_said() {
    let mut window = failed(DriverKind::MySql, SQL, syntax_error());
    window.click("Copy");
    let copied = window.sent.iter().find_map(|m| match m {
        Message::Copy(text, _) => Some(text.as_str()),
        _ => None,
    });
    let copied = copied.expect("copies");
    assert!(
        copied.starts_with("Error 1064: You have an error"),
        "{copied}"
    );
}

#[test]
fn another_error_shows_what_was_said() {
    let window = failed(
        DriverKind::MySql,
        "SELECT 1",
        "The connection is closed".into(),
    );
    assert!(window.shows("The query failed"));
    assert!(window.shows("The connection is closed"));
    let app = &window.app;
    let Some(TabKind::Sql(s)) = app.active_tab.and_then(|t| app.tab(t)).map(|t| &t.kind) else {
        panic!("an SQL tab");
    };
    assert_eq!(s.query.error_text(), Some("The connection is closed"));
}

#[test]
fn postgres_errors_are_read_as_postgres() {
    let sql = "SELECT $$a b$$ FORM item";
    let e = ServerError {
        code: Some("42601".into()),
        at: Some(sql.find("item").unwrap()),
        ..ServerError::from("syntax error at or near \"item\"")
    };
    let window = failed(DriverKind::Postgres, sql, e);
    // The title goes by the code, and the string is one piece of the SQL.
    for label in ["Syntax error", "$$a b$$", "item"] {
        assert!(window.shows(label), "{label}: {:?}", window.texts());
    }
}

/// Longer than what is drawn of one text.
fn long_error() -> ServerError {
    ServerError {
        detail: Some("ö".repeat(10_000)),
        hint: Some("ü".repeat(10_000)),
        ..ServerError::from("é".repeat(10_000))
    }
}

#[test]
fn a_long_error_is_cut_on_screen() {
    let window = failed(DriverKind::MySql, "SELECT 1", long_error());
    let texts = window.texts();
    let cut = |c: &str| format!("{}…", c.repeat(4_000));
    // Each on its own: a long message does not hide the detail.
    let said = format!("{}\n{}", cut("é"), cut("ö"));
    assert!(texts.contains(&said));
    assert!(texts.contains(&cut("ü")));
}

#[test]
fn a_message_and_a_detail_are_each_cut_on_their_own() {
    let (message, detail) = ("é".repeat(2_500), "ö".repeat(2_500));
    let e = ServerError {
        detail: Some(detail.clone()),
        ..ServerError::from(message.as_str())
    };
    let window = failed(DriverKind::MySql, "SELECT 1", e);
    assert!(window.texts().contains(&format!("{message}\n{detail}")));
}

#[test]
fn copy_gives_the_whole_error() {
    let mut window = failed(DriverKind::MySql, "SELECT 1", long_error());
    window.click("Copy");
    let copied = window.sent.iter().find_map(|m| match m {
        Message::Copy(text, _) => Some(text.as_str()),
        _ => None,
    });
    let expect = format!("Error: {}", long_error());
    assert!(copied == Some(expect.as_str()), "cut or nothing");
}
