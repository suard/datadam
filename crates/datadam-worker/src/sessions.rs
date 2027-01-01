//! The sessions of the tabs: opened when needed, and closed once.

use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use datadam_core::domain::Script;
use datadam_core::domain::{ConnId, Dialect};
use datadam_core::error::{DbError, OnlyOnce};
use datadam_core::ports::{Database, Session};

use futures_util::FutureExt;
use futures_util::future::join_all;

use crate::conns::{Conns, Open};

use crate::{CLOSE_TIMEOUT, SessionDatabase, TabId, caught};

/// The session of a SQL tab.
#[derive(Clone)]
pub(super) struct TabSession {
    conn: ConnId,
    /// Which connect it is of.
    attempt: u64,
    pub(super) session: Arc<dyn Session>,
    /// What the server said last: a transaction is open.
    in_transaction: bool,
}

/// The sessions of the SQL tabs, and the tabs that were closed: tab ids are
/// never reused, so a closed tab must never get a session again (a run still
/// on its way would otherwise leave one open, with its locks).
#[derive(Default)]
pub(super) struct Sessions {
    pub(super) open: HashMap<TabId, TabSession>,
    pub(super) closed: HashSet<TabId>,
}

impl Sessions {
    /// The sessions that `which` picks. Their tabs have none any more.
    pub(super) fn take(
        &mut self,
        which: impl Fn(TabId, &TabSession) -> bool,
    ) -> Vec<Arc<dyn Session>> {
        let taken = self.open.extract_if(|tab, s| which(*tab, s));
        taken.map(|(_, s)| s.session).collect()
    }
}

pub(super) type SessionMap = Arc<Mutex<Sessions>>;

/// The tab's session on `conn`, opened if it has none (or one on another
/// connection, which is closed first). An idle session is checked first and
/// quietly replaced when the server dropped it; one with an open transaction
/// is used as it is, so losing it is reported. With `not_on_new` it is not
/// replaced: that is then the error.
///
/// `used` is what was asked something, also when this fails or panics. The
/// connection can end meanwhile, and the tab can get a session on the next one:
/// that is not for what was asked before.
pub(super) async fn session(
    conns: &Conns,
    sessions: &SessionMap,
    (conn, tab): (ConnId, TabId),
    not_on_new: Option<String>,
    used: &mut Option<Arc<dyn Session>>,
) -> Result<Arc<dyn Session>, DbError> {
    let gone = || DbError::Other("The tab or its connection was closed".into());
    let asked_on = conns.open(conn).map(|o| o.attempt);
    let existing = sessions.lock().unwrap().open.get(&tab).cloned();
    if let Some(t) = existing {
        if t.conn == conn {
            *used = Some(t.session.clone());
            if t.in_transaction {
                return Ok(t.session);
            }
            match t.session.in_transaction().await {
                Ok(open) if set_in_transaction(sessions, tab, &t.session, open) => {
                    return Ok(t.session);
                }
                Ok(_) => return Err(gone()),
                Err(DbError::Unreachable(_)) => {}
                Err(e) => return Err(e),
            }
        }
        forget(sessions, tab, &t.session).await;
    }
    if sessions.lock().unwrap().closed.contains(&tab) {
        return Err(DbError::Other("The tab was closed".into()));
    }
    let Some(Open { attempt, db, .. }) = conns.open(conn) else {
        return Err(DbError::Unreachable("Not connected".into()));
    };
    if asked_on != Some(attempt) {
        return Err(gone());
    }
    if let Some(reason) = not_on_new {
        return Err(DbError::OnlyOnce(OnlyOnce::SessionClosed(reason)));
    }
    let s = db.open_session().await?;
    // The tab may have closed, or the connection gone, while it opened.
    let kept = {
        let mut map = sessions.lock().unwrap();
        let current = conns.open(conn);
        let still = !map.closed.contains(&tab)
            && !map.open.contains_key(&tab)
            && current.is_some_and(|o| o.attempt == attempt);
        if still {
            map.open.insert(
                tab,
                TabSession {
                    conn,
                    attempt,
                    session: s.clone(),
                    in_transaction: false,
                },
            );
        }
        still
    };
    if !kept {
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, s.close()).await;
        return Err(gone());
    }
    *used = Some(s.clone());
    Ok(s)
}

/// Whether the tab still has this session.
fn is_of(sessions: &Sessions, tab: TabId, session: &Arc<dyn Session>) -> bool {
    let open = sessions.open.get(&tab);
    open.is_some_and(|t| Arc::ptr_eq(&t.session, session))
}

/// Remembers what `session` said of itself. Says whether it is still the tab's.
fn set_in_transaction(
    sessions: &SessionMap,
    tab: TabId,
    session: &Arc<dyn Session>,
    open: bool,
) -> bool {
    let mut map = sessions.lock().unwrap();
    let current = is_of(&map, tab, session);
    if let Some(t) = map.open.get_mut(&tab).filter(|_| current) {
        t.in_transaction = open;
    }
    current
}

/// Drops `session` from the tab (if it is still the tab's) and closes it.
pub(super) async fn forget(sessions: &SessionMap, tab: TabId, session: &Arc<dyn Session>) {
    {
        let mut map = sessions.lock().unwrap();
        if is_of(&map, tab, session) {
            map.open.remove(&tab);
        }
    }
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, session.close()).await;
}

/// What the tab has after something was done on a session.
enum Now {
    /// That session.
    Same(Arc<dyn Session>),
    /// None: it was closed, or never came.
    None,
    /// One of a later connection, of which that says nothing.
    Another,
}

fn now(sessions: &SessionMap, tab: TabId, used: Option<&Arc<dyn Session>>) -> Now {
    let map = sessions.lock().unwrap();
    match (map.open.get(&tab), used) {
        (None, _) => Now::None,
        (Some(t), Some(used)) if Arc::ptr_eq(&t.session, used) => Now::Same(t.session.clone()),
        (Some(_), _) => Now::Another,
    }
}

/// Where the session of a run in `chosen` is after it. The server is only asked
/// when nothing was chosen; else it is there, as far as the SQL can tell.
pub(super) async fn session_database(
    conns: &Conns,
    sessions: &SessionMap,
    (conn, tab): (ConnId, TabId),
    used: Option<&Arc<dyn Session>>,
    chosen: Option<&str>,
    sql: &Script,
    ok: bool,
) -> Option<SessionDatabase> {
    let session = match now(sessions, tab, used) {
        Now::Same(session) => session,
        Now::None => return Some(SessionDatabase::FromSettings),
        Now::Another => return None,
    };
    let dialect = conns.get(conn).ok()?.server_info().flavor.dialect();
    if dialect != Dialect::MySql {
        return None;
    }
    Some(match chosen.filter(|d| !d.is_empty()) {
        None => match session.current_database().await {
            Ok(database) => SessionDatabase::In(database),
            Err(_) => SessionDatabase::Unknown,
        },
        Some(chosen) if ok && !sql.may_change_database() => {
            SessionDatabase::In(Some(chosen.into()))
        }
        // A run that failed may not even have come there.
        Some(_) => SessionDatabase::Unknown,
    })
}

/// Closes sessions, all at the same time: a server that does not answer costs one
/// time limit, not one for each.
pub(super) async fn close_all(closing: Vec<Arc<dyn Session>>) {
    let closing = closing
        .iter()
        .map(|s| tokio::time::timeout(CLOSE_TIMEOUT, s.close()));
    join_all(closing).await;
}

/// Ends the connects up to this one: from now on nothing starts on what they opened,
/// and no tab goes on in a session of it. What comes back closes all that. A driver
/// that panics stops nothing there: there is somebody who waits for the answer.
pub(super) fn end_connection(
    conns: &Conns,
    sessions: &SessionMap,
    id: ConnId,
    up_to: u64,
) -> impl Future<Output = ()> + Send + 'static {
    // Forgotten first, so no session opens on it anymore.
    let conn = conns.end(id, up_to);
    let of_it = |_, s: &TabSession| s.conn == id && s.attempt <= up_to;
    let closing = sessions.lock().unwrap().take(of_it);
    async move {
        let close = async {
            if let Some(conn) = conn {
                close_connection(&*conn).await;
            }
        };
        tokio::join!(caught(close_all(closing)), close);
    }
}

pub(super) async fn close_connection(conn: &dyn Database) {
    caught(tokio::time::timeout(CLOSE_TIMEOUT, conn.close())).await;
}

/// Whether the session was lost in a run that ended with the server `unreachable`,
/// which closes it, and whether a transaction is open on it now. A session that
/// panicked, in the run (`None`) or here, may be halfway through something: that is
/// closed too.
///
/// All of that is about the session that was `used`. A run can outlive its
/// connection, and then its transaction is gone, whatever the tab has by now: that
/// can be another session, with a transaction that this must not end.
pub(super) async fn after_run(
    sessions: &SessionMap,
    tab: TabId,
    used: Option<&Arc<dyn Session>>,
    unreachable: Option<bool>,
) -> (bool, Option<bool>) {
    let session = match now(sessions, tab, used) {
        Now::Same(session) => session,
        Now::None | Now::Another => return (false, Some(false)),
    };
    if unreachable == Some(false) {
        let asked = AssertUnwindSafe(session.in_transaction()).catch_unwind();
        if let Ok(answer) = asked.await {
            let open = answer.ok();
            if let Some(open) = open {
                set_in_transaction(sessions, tab, &session, open);
            }
            // It can have been closed while it was asked.
            return match now(sessions, tab, used) {
                Now::Same(_) => (false, open),
                Now::None | Now::Another => (false, Some(false)),
            };
        }
    }
    let lost = is_of(&sessions.lock().unwrap(), tab, &session);
    // Forgotten before it is closed, which may panic as well.
    caught(forget(sessions, tab, &session)).await;
    (lost, lost.then_some(false))
}

/// A session that is lost while its query runs again gives the same reason as
/// one that was gone before.
pub(super) fn say_closed(e: DbError, reason: Option<String>) -> DbError {
    match (e, reason) {
        (DbError::Unreachable(_), Some(reason)) => {
            DbError::OnlyOnce(OnlyOnce::SessionClosed(reason))
        }
        (e, _) => e,
    }
}
