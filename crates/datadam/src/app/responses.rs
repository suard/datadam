//! Worker responses: what the app does when a request comes back.

use super::*;

impl App {
    pub(super) fn on_response(&mut self, resp: Response) -> Task<Message> {
        if let Response::UpdateRelaunched(result) = resp {
            return self.update_relaunched(result);
        }
        self.handle_response(resp);
        self.go_on_leaving()
    }

    pub(super) fn handle_response(&mut self, resp: Response) {
        match resp {
            Response::UpdateChecked(result) => self.update_checked(result),
            Response::UpdatePrepared(result) => self.update_prepared(result),
            Response::UpdateInstalled(result) => self.update_installed(result),
            Response::UpdateCleanedUp => self.update_cleaned_up(),
            Response::Saved { what, result } => self.saved(what, result),
            Response::LicensesOpened(Ok(())) => {}
            Response::LicensesOpened(Err(e)) => {
                self.log(format!("Could not open the licenses: {e}"));
                self.toast(
                    ToastKind::Error,
                    "Could not open the licenses",
                    e.to_string(),
                );
            }
            Response::Queries { number, result } => {
                if !self.queries_counted(number, &result) {
                    self.queries_listed(number, result);
                }
            }
            Response::QueryChecked { number, result } => self.query_checked(number, result),
            Response::QueryChanged { number, result } => self.query_changed(number, result),
            // Can quit the app: see `on_response`.
            Response::UpdateRelaunched(_) => {}
            Response::ForeignKeys {
                conn,
                round,
                database,
                result,
            } => self.foreign_keys_loaded(conn, round, database, result),
            Response::SchemaLoaded {
                conn,
                round,
                database,
                result,
            } => self.names_loaded(conn, round, &database, result),
            Response::RowLookup {
                conn,
                tab,
                round,
                lookup,
                answer,
            } => self.row_lookup_answered(conn, tab, round, lookup, answer),
            Response::Referenced(id, result) => {
                if let Some(peek) = &mut self.fk_peek {
                    peek.loaded(id, result);
                    self.animate(300);
                }
            }
            Response::Connected(id, result) => self.connect_ended(id, result),
            Response::NeedPassword(id, error) => self.password_needed(id, error),
            // These need more than the answer: see `password_answered`.
            Response::PasswordSaved(..) | Response::PasswordRemoved(..) => {}
            Response::TransactionEnded {
                tab,
                commit,
                result,
                in_transaction,
                lost_session,
            } => {
                self.transaction_ended(tab, commit, result, in_transaction, lost_session);
            }
            Response::SessionClosed(_) => {}
            // For the app it was closed already: see `disconnect`.
            Response::Disconnected(_) => {}
            Response::TestResult(result) => self.test_ended(result),
            Response::Databases(id, result) => self.databases_loaded(id, result),
            Response::Tables(id, db, result) => self.tables_loaded(id, db, result),
            Response::TableProps(tab, result) => self.props_loaded(tab, result),
            Response::RowCount(tab, result) => self.rows_counted(tab, result),
            Response::Structure(tab, result) => self.structure_loaded(tab, result),
            Response::RowFetched { number, result } => self.row_fetched(number, result),
            Response::EditDone {
                conn,
                tab,
                number,
                edit,
                result,
            } => self.edit_answered(conn, tab, number, &edit, result),
            Response::Analysed { tab, number, found } => self.analysed(tab, number, found),
            // Those of a file come through `export_answered`.
            Response::ExportedLoaded(result) => self.exported_loaded(result, false),
            Response::Exported { .. } => self.whole_export_answered(resp),
            Response::Sorted {
                tab,
                generation,
                sort,
                rows,
            } => self.sorted(tab, generation, sort, rows),
            Response::OnOneLine {
                tab,
                clause,
                number,
                line,
            } => self.on_one_line(tab, clause, number, line),
            Response::TextMade {
                number,
                label,
                text,
            } => self.text_made(number, &label, text),
            Response::QueryDone {
                tab,
                sql,
                result,
                lost_session,
                in_transaction,
                session_database,
            } => self.run_answered(
                tab,
                &sql,
                result,
                lost_session,
                in_transaction,
                session_database,
            ),
        }
    }
}
