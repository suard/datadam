//! The schema, changed rows and looked-up rows of a connection.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use datadam_core::domain::ConnId;
use datadam_core::domain::{Bin, ResultSet, RowEdit, Schema};
use datadam_core::error::DbError;
use datadam_core::ports::Database;
use datadam_core::usecase::row_graph::{Answer, Lookup, LookupError, Wanted};

use futures_util::FutureExt;

use crate::conns::Conns;

use crate::{CLOSE_TIMEOUT, EditError, PANICKED, asked, err};

pub(super) async fn load_schema(
    conn: &dyn Database,
    database: &str,
    bin: &Bin,
) -> Result<Arc<Schema>, DbError> {
    let tables = conn.list_tables(database).await?;
    let columns = conn.columns(database).await?;
    // Without the keys there are still names to suggest.
    let keys = conn.foreign_keys(database).await.unwrap_or_default();
    let mut schema = Schema::new(tables, columns, keys);
    schema.free_on(bin);
    Ok(Arc::new(schema))
}

/// `sets` as they go to the app. It asks for the widest values when it draws the
/// rows: they are worked out here, once. And the rows go to `bin` in the end.
pub(super) fn for_app(mut sets: Vec<ResultSet>, bin: &Bin) -> Vec<ResultSet> {
    for set in &mut sets {
        set.rows.widest();
        set.rows.free_on(bin);
    }
    sets
}

/// Changes a row. The app waits for the answer with a dialog that can do nothing else,
/// so there always is one: also when the driver panics, and when the server does not
/// answer and the connection ends.
pub(super) async fn apply_edit(
    conns: &Conns,
    conn: ConnId,
    edit: &RowEdit,
) -> Result<u64, EditError> {
    let Some(mut open) = conns.open(conn) else {
        return Err("Not connected".into());
    };
    let db = open.db.clone();
    let change = AssertUnwindSafe(db.apply_edit(edit)).catch_unwind();
    let given_up = async {
        open.ended().await;
        // As long as closing takes, it may still be done.
        tokio::time::sleep(CLOSE_TIMEOUT).await;
    };
    tokio::select! {
        biased;
        done = change => match done {
            Ok(Ok(count)) => Ok(count),
            // The server can have made the change before it was gone.
            Ok(Err(e @ DbError::Unreachable(_))) => Err(EditError::Unknown(err(e))),
            Ok(Err(e)) => Err(EditError::Failed(err(e))),
            Err(_) => Err(EditError::Unknown(PANICKED.into())),
        },
        () = given_up => Err(EditError::Unknown("The connection was closed".into())),
    }
}

pub(super) async fn row_lookup(conns: &Conns, conn: ConnId, lookup: &Lookup) -> Answer {
    let failed = |e| match e {
        DbError::TimedOut(_) => LookupError::TimedOut,
        e => LookupError::Failed(err(e)),
    };
    let time = lookup.time_limit;
    match &lookup.wanted {
        Wanted::Relations { database, table } => {
            let found = async {
                conns
                    .get(conn)?
                    .table_relations(database, table, time)
                    .await
            };
            Answer::Relations(asked(found).await.map_err(failed))
        }
        Wanted::Row {
            database,
            table,
            key,
        } => {
            let found = async {
                let db = conns.get(conn)?;
                db.fetch_referenced(database, table, key, Some(time)).await
            };
            Answer::Row(asked(found).await.map_err(failed))
        }
        Wanted::Referring {
            database,
            table,
            key,
            limit,
        } => {
            let found = async {
                let db = conns.get(conn)?;
                db.fetch_referring(database, table, key, *limit, time).await
            };
            Answer::Referring(asked(found).await.map_err(failed))
        }
    }
}
