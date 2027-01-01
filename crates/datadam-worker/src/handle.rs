//! What each request does.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use datadam_core::domain::Script;
use datadam_core::domain::{ConnectionConfig, Dialect};
use datadam_core::error::{DbError, OnlyOnce, SecretError};
use datadam_core::ports::SecretStore;
use datadam_core::usecase::export_all::export_all;
use datadam_core::usecase::stop::STOPPED;
use datadam_core::usecase::update;

use futures_util::FutureExt;

use crate::data::{apply_edit, for_app, load_schema, row_lookup};
use crate::sessions::{
    after_run, close_all, close_connection, end_connection, forget, say_closed, session,
    session_database,
};
use crate::{
    EditError, Env, NoPassword, Request, Response, Results, Saved, SessionDatabase, asked,
    blocking, caught, downloading, err, finished, jobs, open_licenses, updating, version,
};

/// Fills in the password from the keychain. One that is not there is never
/// taken for an empty one.
async fn with_keychain_password(
    secrets: &Arc<dyn SecretStore>,
    mut cfg: ConnectionConfig,
    from_keychain: bool,
) -> Result<ConnectionConfig, NoPassword> {
    if from_keychain {
        let id = cfg.id;
        let secrets = secrets.clone();
        let saved = blocking(move || secrets.get(id)).await?;
        cfg.password = saved.ok_or(NoPassword::NotFound)?;
    }
    Ok(cfg)
}

pub(super) async fn handle(req: Request, env: Env) -> Response {
    let Env {
        conns,
        sessions,
        connector,
        secrets,
        releases,
        installer,
        exports,
        licenses,
        queries,
        bin,
        saving,
        installing,
    } = env;
    match req {
        Request::SaveConfig { number, config } => Response::Saved {
            what: Saved::Config,
            result: saving.config(number, config).await,
        },
        Request::SaveSettings { number, settings } => Response::Saved {
            what: Saved::Settings,
            result: saving.settings(number, settings).await,
        },
        Request::CheckUpdate => {
            Response::UpdateChecked(downloading(move || releases.latest()).await)
        }
        Request::PrepareUpdate(release, progress) => {
            let turn = installing.lock_owned().await;
            let prepare = move || {
                let _turn = turn;
                let current = version();
                update::prepare(&*releases, &*installer, current, &release, &progress)
            };
            Response::UpdatePrepared(downloading(prepare).await)
        }
        Request::InstallUpdate => {
            Response::UpdateInstalled(updating(installing, move || installer.install()).await)
        }
        Request::RelaunchUpdate => {
            Response::UpdateRelaunched(updating(installing, move || installer.relaunch()).await)
        }
        Request::CleanUpUpdate { staged_too } => {
            let clean_up = move || {
                if staged_too || installer.staged().is_none() {
                    installer.clean_up();
                }
                Ok(())
            };
            // Nothing depends on it: what is left goes the next time.
            let _ = updating(installing, clean_up).await;
            Response::UpdateCleanedUp
        }
        Request::ListQueries { number } => Response::Queries {
            number,
            result: queries.list().await,
        },
        Request::CheckQuery {
            number,
            sql,
            dialects,
        } => Response::QueryChecked {
            number,
            result: crate::queries::check(sql, dialects).await,
        },
        Request::ChangeQuery {
            number,
            change,
            check,
        } => Response::QueryChanged {
            number,
            result: queries.change(change, check).await,
        },
        Request::OpenLicenses => Response::LicensesOpened(open_licenses(licenses).await),
        Request::Connect {
            cfg,
            from_keychain,
            attempt,
        } => {
            let id = cfg.id;
            // The app does not wait for this answer any more.
            let given_up = || Response::Connected(id, Err("The connection was closed".into()));
            // A server that does not answer any more must not hold up the next one.
            let older = attempt.saturating_sub(1);
            tokio::spawn(end_connection(&conns, &sessions, id, older));
            let cfg = with_keychain_password(&secrets, cfg, from_keychain).await;
            // A password does not go to a server that was given up.
            if conns.is_over(id, attempt) {
                return given_up();
            }
            let cfg = match cfg {
                Ok(cfg) => cfg,
                Err(e) => return Response::NeedPassword(id, e),
            };
            let db = match asked(connector.connect(&cfg)).await {
                Ok(db) => db,
                Err(e) => return Response::Connected(id, Err(err(e))),
            };
            if !conns.keep(id, attempt, &db) {
                close_connection(&*db).await;
                return given_up();
            }
            Response::Connected(id, Ok(db.server_info().clone()))
        }
        // Always answered: the app sends no second one before it has the answer.
        Request::Disconnect { conn, up_to } => {
            end_connection(&conns, &sessions, conn, up_to).await;
            Response::Disconnected(conn)
        }
        Request::TestConnection { cfg, from_keychain } => {
            let cfg = match with_keychain_password(&secrets, cfg, from_keychain).await {
                Ok(cfg) => cfg,
                Err(e) => {
                    return Response::TestResult(Err(format!("{e}; type the password to test")));
                }
            };
            let result = match asked(connector.connect(&cfg)).await {
                Ok(c) => {
                    let info = c.server_info().clone();
                    close_connection(&*c).await;
                    Ok(info)
                }
                Err(e) => Err(err(e)),
            };
            Response::TestResult(result)
        }
        Request::SavePassword(id, password) => {
            let said = |e: SecretError| e.to_string();
            match password {
                Some(p) => {
                    let saved = blocking(move || secrets.set(id, &p)).await;
                    Response::PasswordSaved(id, saved.map_err(said))
                }
                None => {
                    let removed = blocking(move || secrets.delete(id)).await;
                    Response::PasswordRemoved(id, removed.map_err(said))
                }
            }
        }
        Request::ListDatabases(id) => {
            let result = asked(async { conns.get(id)?.list_databases().await })
                .await
                .map_err(err);
            Response::Databases(id, result)
        }
        Request::ListTables { conn, database } => {
            let result = asked(async { conns.get(conn)?.list_tables(&database).await })
                .await
                .map_err(err);
            Response::Tables(conn, database, result)
        }
        Request::LoadStructure {
            conn,
            tab,
            database,
            table,
        } => {
            let result = asked(async { conns.get(conn)?.table_structure(&database, &table).await })
                .await
                .map_err(err);
            Response::Structure(tab, result)
        }
        Request::TableProps {
            conn,
            tab,
            database,
            table,
        } => {
            let result =
                asked(async { conns.get(conn)?.table_properties(&database, &table).await })
                    .await
                    .map(Box::new)
                    .map_err(err);
            Response::TableProps(tab, result)
        }
        Request::CountRows {
            conn,
            tab,
            database,
            table,
        } => {
            let result = asked(async { conns.get(conn)?.count_rows(&database, &table).await })
                .await
                .map_err(err);
            Response::RowCount(tab, result)
        }
        Request::Analyse {
            tab,
            number,
            pick,
            dialect,
        } => Response::Analysed {
            tab,
            number,
            found: jobs::analyse(pick, dialect).await,
        },
        Request::Execute {
            conn,
            tab,
            database,
            sql,
            max_rows,
            begin,
            again,
            not_on_new,
            first,
            after,
        } => {
            first.free_on(&bin);
            let mut used = None;
            let at = (conn, tab);
            let run = async {
                let s = session(&conns, &sessions, at, not_on_new.clone(), &mut used).await?;
                let (text, database) = (sql.text(), database.as_deref());
                let sets = if again {
                    s.run_again(text, database, max_rows).await?
                } else {
                    if begin {
                        s.begin().await?;
                    }
                    s.run(text, database, max_rows, &first).await?
                };
                Ok(Results::from(for_app(sets, &bin)))
            };
            let (result, unreachable) = finished(run).await;
            let ok = result.is_ok();
            // The app knew of a transaction on the session that was gone. (What runs
            // again never does so in one.)
            let session_gone = matches!(
                &result,
                Err(DbError::OnlyOnce(OnlyOnce::SessionClosed(_))) if !again && !begin
            );
            let result = match result {
                Ok(results) => Ok(match after {
                    Some(old) => jobs::follow(old, results).await,
                    None => results,
                }),
                Err(e) => {
                    let e = say_closed(e, not_on_new.filter(|_| again));
                    let mut failure = jobs::explain(sql.clone(), e).await;
                    // Nor is it known after a panic.
                    failure.no_answer = unreachable != Some(false);
                    Err(failure)
                }
            };
            // Asked last: explaining takes a while, and the connection can
            // close meanwhile.
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, used.as_ref(), unreachable).await;
            let where_now = session_database(
                &conns,
                &sessions,
                at,
                used.as_ref(),
                database.as_deref(),
                &sql,
                ok,
            );
            let where_now = AssertUnwindSafe(where_now).catch_unwind().await;
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session: lost_session || session_gone,
                in_transaction,
                session_database: where_now.unwrap_or(Some(SessionDatabase::Unknown)),
            }
        }
        Request::Sort {
            tab,
            generation,
            rows,
            sort,
        } => Response::Sorted {
            tab,
            generation,
            sort,
            rows: jobs::sort(rows, sort).await,
        },
        Request::OneLine {
            tab,
            clause,
            number,
            dialect,
            before,
            text,
        } => Response::OnOneLine {
            tab,
            clause,
            number,
            line: jobs::one_line(dialect, before, text).await,
        },
        Request::MakeText {
            number,
            what,
            label,
        } => Response::TextMade {
            number,
            label,
            text: jobs::make_text(what).await,
        },
        Request::ExportLoaded(export) => {
            Response::ExportedLoaded(jobs::export_loaded(exports, export).await)
        }
        Request::ExportAll {
            conn,
            tab,
            job,
            copy,
            not_on_new,
            keep_session,
        } => {
            let mut used = None;
            let export = async {
                let at = (conn, tab);
                let s = session(&conns, &sessions, at, not_on_new.clone(), &mut used).await?;
                export_all(&*s, &*exports, &job).await
            };
            // The app counts the exports that are out, also for quitting: there
            // is an answer also when the driver panics.
            let ended = job.stop.unless_stopped(finished(export)).await;
            let Some((result, unreachable)) = ended.filter(|_| !job.stop.is_stopped()) else {
                // Its session is no use any more: closing it ends the query, or
                // the question whether it still works.
                if let Some(used) = &used {
                    caught(forget(&sessions, tab, used)).await;
                }
                return Response::Exported {
                    tab,
                    sql: job.sql,
                    copy,
                    result: Err(DbError::Other(STOPPED.into())),
                    lost_session: false,
                    in_transaction: Some(false),
                };
            };
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, used.as_ref(), unreachable).await;
            if let Some(used) = used.filter(|_| !keep_session && !lost_session) {
                caught(forget(&sessions, tab, &used)).await;
            }
            Response::Exported {
                tab,
                sql: job.sql,
                copy,
                result: result.map_err(|e| say_closed(e, not_on_new)),
                lost_session,
                in_transaction,
            }
        }
        Request::EndTransaction { tab, commit } => {
            let s = sessions
                .lock()
                .unwrap()
                .open
                .get(&tab)
                .map(|t| t.session.clone());
            let end = async {
                match &s {
                    Some(s) if commit => s.commit().await,
                    Some(s) => s.rollback().await,
                    None => Err(DbError::Other(
                        "No open transaction: the tab has no session".into(),
                    )),
                }
            };
            let (result, unreachable) = finished(end).await;
            // The server can have committed before it was gone. What it did not
            // commit it rolls back.
            let unknown = commit && unreachable != Some(false);
            let result = result.map_err(err).map_err(if unknown {
                EditError::Unknown
            } else {
                EditError::Failed
            });
            let (lost_session, in_transaction) =
                after_run(&sessions, tab, s.as_ref(), unreachable).await;
            Response::TransactionEnded {
                tab,
                commit,
                result,
                in_transaction,
                lost_session,
            }
        }
        Request::CloseSession(tab) => {
            let closing = {
                let mut map = sessions.lock().unwrap();
                map.closed.insert(tab);
                map.take(|t, _| t == tab)
            };
            caught(close_all(closing)).await;
            Response::SessionClosed(tab)
        }
        Request::SelectTable {
            conn,
            tab,
            database,
            table,
            filter,
            order_by,
            limit,
            mode,
        } => {
            let (sql, result) = match conns.get(conn) {
                Ok(c) => {
                    let dialect = c.server_info().flavor.dialect();
                    let sql = c.select_table_sql(&database, &table, &filter, &order_by, limit);
                    let (sql, allowed) = jobs::read_table_select(dialect, sql, limit, mode).await;
                    let result = match allowed {
                        Ok(()) => {
                            let sets = asked(c.execute(sql.text(), None, limit)).await;
                            sets.map(|sets| Results::from(for_app(sets, &bin)))
                        }
                        Err(e) => Err(DbError::Other(e)),
                    };
                    (sql, result)
                }
                // There is no SQL, so it does not matter whose it is.
                Err(e) => (Script::empty(Dialect::MySql), Err(e)),
            };
            let result = match result {
                Ok(results) => Ok(results),
                Err(e) => Err(jobs::explain(sql.clone(), e).await),
            };
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session: false,
                in_transaction: None,
                session_database: None,
            }
        }
        Request::FetchRow {
            conn,
            number,
            database,
            table,
            key,
        } => {
            let result = asked(async { conns.get(conn)?.fetch_row(&database, &table, &key).await })
                .await
                .map_err(err);
            Response::RowFetched { number, result }
        }
        Request::ForeignKeys {
            conn,
            round,
            database,
        } => {
            let result = asked(async { conns.get(conn)?.foreign_keys(&database).await })
                .await
                .map_err(err);
            Response::ForeignKeys {
                conn,
                round,
                database,
                result,
            }
        }
        Request::LoadSchema {
            conn,
            round,
            database,
        } => {
            let load = async { load_schema(&*conns.get(conn)?, &database, &bin).await };
            let result = asked(load).await.map_err(err);
            Response::SchemaLoaded {
                conn,
                round,
                database,
                result,
            }
        }
        Request::FetchReferenced {
            conn,
            peek,
            database,
            table,
            key,
        } => {
            let result = asked(async {
                conns
                    .get(conn)?
                    .fetch_referenced(&database, &table, &key, None)
                    .await
            })
            .await
            .map_err(err);
            Response::Referenced(peek, result)
        }
        Request::RowLookup {
            conn,
            tab,
            round,
            lookup,
        } => {
            let answer = row_lookup(&conns, conn, &lookup).await;
            Response::RowLookup {
                conn,
                tab,
                round,
                lookup,
                answer,
            }
        }
        Request::ApplyEdit {
            conn,
            tab,
            number,
            edit,
        } => {
            let result = apply_edit(&conns, conn, &edit).await;
            Response::EditDone {
                conn,
                tab,
                number,
                edit,
                result,
            }
        }
    }
}
