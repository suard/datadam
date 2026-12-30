//! Driver errors as [`DbError`]: the message is what the server said, the
//! kind says what went wrong.

use std::error::Error as _;
use std::io;

use datadam_core::domain::ServerError;
use datadam_core::error::DbError;
use tokio_postgres::Error;
use tokio_postgres::error::ErrorPosition;

/// A user name or password the server refused.
const INVALID_AUTHORIZATION: &str = "28";
const INSUFFICIENT_PRIVILEGE: &str = "42501";
const CONNECTION_EXCEPTION: &str = "08";
/// The server shut down, crashed or is starting up.
const SHUTDOWN: [&str; 3] = ["57P01", "57P02", "57P03"];

/// An error of an open connection.
pub fn db_error(e: Error) -> DbError {
    if let Some(code) = e.code().map(|c| c.code().to_string()) {
        return match (server_error(&code, message(&e)), e.as_db_error()) {
            (DbError::Query(_), Some(db)) => DbError::Query(ServerError {
                message: db.message().into(),
                detail: db.detail().map(Into::into),
                hint: db.hint().map(Into::into),
                code: Some(code),
                at: match db.position() {
                    // It counts from 1.
                    Some(ErrorPosition::Original(at)) => (*at as usize).checked_sub(1),
                    // In a query of a function, which is not in the SQL.
                    _ => None,
                },
            }),
            (e, _) => e,
        };
    }
    if e.is_closed() {
        return DbError::Unreachable("The connection to the server is closed".into());
    }
    match io_error(&e).map(io::Error::kind) {
        // The protocol ends its texts with a NUL, so the driver refuses one
        // inside.
        Some(io::ErrorKind::InvalidInput) => DbError::Query(NUL.into()),
        Some(_) => DbError::Unreachable(message(&e)),
        None => DbError::Other(message(&e)),
    }
}

/// An error while connecting: whatever else stops it, the server is out of
/// reach.
pub fn connect_error(e: Error) -> DbError {
    if e.code().is_some_and(|c| c.code() == INSUFFICIENT_PRIVILEGE) {
        return DbError::AccessDenied(message(&e));
    }
    match db_error(e) {
        DbError::Query(e) => DbError::Unreachable(e.to_string()),
        DbError::Other(m) => DbError::Unreachable(m),
        e => e,
    }
}

/// The server stopped a statement: a time limit, or someone cancelled it.
const QUERY_CANCELED: &str = "57014";

pub const NUL: &str = "PostgreSQL text cannot hold a NUL character (code 0)";

fn server_error(code: &str, message: String) -> DbError {
    if code.starts_with(INVALID_AUTHORIZATION) {
        DbError::AccessDenied(message)
    } else if code.starts_with(CONNECTION_EXCEPTION) || SHUTDOWN.contains(&code) {
        DbError::Unreachable(message)
    } else if code == QUERY_CANCELED {
        DbError::TimedOut(message)
    } else {
        DbError::Query(message.into())
    }
}

/// The driver itself only shows "db error".
fn message(e: &Error) -> String {
    if let Some(db) = e.as_db_error() {
        let mut out = db.message().to_string();
        if let Some(detail) = db.detail() {
            out += &format!("\nDetail: {detail}");
        }
        if let Some(hint) = db.hint() {
            out += &format!("\nHint: {hint}");
        }
        return out;
    }
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(e) = source {
        let text = e.to_string();
        if !out.ends_with(&text) {
            out += &format!(": {text}");
        }
        source = e.source();
    }
    out
}

fn io_error(e: &Error) -> Option<&io::Error> {
    let mut source = e.source();
    while let Some(e) = source {
        if let Some(io) = e.downcast_ref() {
            return Some(io);
        }
        source = e.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_states_say_what_went_wrong() {
        let kind = |code| server_error(code, String::new());
        for code in ["28P01", "28000"] {
            assert!(matches!(kind(code), DbError::AccessDenied(_)), "{code}");
        }
        for code in ["08006", "57P01", "57P02", "57P03"] {
            assert!(matches!(kind(code), DbError::Unreachable(_)), "{code}");
        }
        for code in ["42601", "42501", "25006"] {
            assert!(matches!(kind(code), DbError::Query(_)), "{code}");
        }
        assert!(matches!(kind("57014"), DbError::TimedOut(_)));
    }
}
