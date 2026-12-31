//! Exporting all rows of a query, and not only those that are loaded: it runs
//! again, and its rows go to a file or the clipboard part by part.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::domain::ResultSet;
use crate::domain::export::{Exporter, Format, Options};
use crate::error::{DbError, ExportError};
use crate::ports::{ExportFile, ExportFiles, RowSink, Session};
use crate::usecase::stop::{STOPPED, Stop};

#[derive(Debug, Clone)]
pub struct ExportJob {
    pub sql: String,
    pub database: Option<String>,
    pub format: Format,
    pub options: Options,
    /// `None` for the clipboard.
    pub path: Option<PathBuf>,
    /// Counts the rows, to show how far it is.
    pub written: Arc<AtomicU64>,
    pub stop: Arc<Stop>,
}

#[derive(Debug, Clone)]
pub struct Exported {
    pub rows: u64,
    pub path: Option<PathBuf>,
    /// For the clipboard.
    pub text: String,
}

enum Target {
    File(Box<dyn ExportFile>),
    Clipboard(String),
}

impl Target {
    fn write(&mut self, text: &str) -> Result<(), ExportError> {
        match self {
            Self::File(file) => file.write(text),
            Self::Clipboard(all) => {
                all.push_str(text);
                Ok(())
            }
        }
    }
}

struct Sink<'a> {
    exporter: Exporter,
    to: Target,
    job: &'a ExportJob,
}

impl RowSink for Sink<'_> {
    fn rows(&mut self, part: &ResultSet) -> Result<(), ExportError> {
        if self.job.stop.is_stopped() {
            return Err(ExportError(STOPPED.into()));
        }
        self.to.write(&self.exporter.part(part))?;
        let rows = part.rows.len() as u64;
        self.job.written.fetch_add(rows, Ordering::Relaxed);
        Ok(())
    }
}

/// Runs the query of `job` on `session` and writes all its rows. When that
/// fails or is stopped, a file that was there before is still what it was. A
/// copy can be stopped until it is on the clipboard.
pub async fn export_all(
    session: &dyn Session,
    files: &dyn ExportFiles,
    job: &ExportJob,
) -> Result<Exported, DbError> {
    let failed = |e: ExportError| DbError::Other(e.to_string());
    let to = match &job.path {
        Some(path) => Target::File(files.create(path).map_err(failed)?),
        None => Target::Clipboard(String::new()),
    };
    let mut sink = Sink {
        exporter: Exporter::new(job.format, job.options.clone()),
        to,
        job,
    };
    session
        .read_all(&job.sql, job.database.as_deref(), &mut sink)
        .await?;
    let Sink {
        exporter, mut to, ..
    } = sink;
    to.write(exporter.end()).map_err(failed)?;
    let text = match to {
        Target::File(file) => {
            if !job.stop.finish() {
                return Err(DbError::Other(STOPPED.into()));
            }
            file.finish().map_err(failed)?;
            String::new()
        }
        Target::Clipboard(text) => text,
    };
    Ok(Exported {
        rows: job.written.load(Ordering::Relaxed),
        path: job.path.clone(),
        text,
    })
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::domain::{Cell, ColumnMeta, Dialect};
    use crate::ports::Database;
    use crate::testing::{FakeDatabase, MemoryExports};

    /// The fakes never wait.
    fn now<T>(future: impl Future<Output = T>) -> T {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(done) => done,
            Poll::Pending => panic!("a fake waits"),
        }
    }

    fn job(path: Option<&str>) -> ExportJob {
        ExportJob {
            sql: "SELECT id FROM t".into(),
            database: None,
            format: Format::Csv,
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
            path: path.map(PathBuf::from),
            written: Arc::default(),
            stop: Arc::default(),
        }
    }

    fn two_rows() -> FakeDatabase {
        let id = ColumnMeta {
            name: "id".into(),
            type_name: "INT".into(),
            origin: None,
        };
        let mut db = FakeDatabase::default();
        db.result = ResultSet {
            columns: vec![id],
            rows: vec![vec![Cell::Text("1".into())], vec![Cell::Text("2".into())]],
            ..ResultSet::default()
        };
        db
    }

    #[test]
    fn all_rows_go_to_the_clipboard_or_a_file() {
        let (db, files) = (two_rows(), MemoryExports::default());
        let session = now(db.open_session()).unwrap();
        let copied = now(export_all(&*session, &files, &job(None))).unwrap();
        assert_eq!((copied.rows, copied.path), (2, None));
        assert!(files.saved.lock().unwrap().is_empty());

        let saved = now(export_all(&*session, &files, &job(Some("t.csv")))).unwrap();
        assert_eq!((saved.rows, saved.text.as_str()), (2, ""));
        let files = files.saved.lock().unwrap();
        assert_eq!(files[&PathBuf::from("t.csv")], copied.text);
        assert_eq!(copied.text.lines().count(), 3, "{}", copied.text);
    }

    #[test]
    fn a_query_that_fails_leaves_the_old_file() {
        let (db, files) = (two_rows(), MemoryExports::default());
        let path = PathBuf::from("t.csv");
        files
            .saved
            .lock()
            .unwrap()
            .insert(path.clone(), "old".into());
        let session = now(db.open_session()).unwrap();
        *db.session_error.lock().unwrap() = Some(DbError::Query("no".into()));
        let result = now(export_all(&*session, &files, &job(Some("t.csv"))));
        assert_eq!(result.unwrap_err(), DbError::Query("no".into()));
        assert_eq!(files.saved.lock().unwrap()[&path], "old");
    }

    #[test]
    fn a_stopped_export_takes_no_rows_and_leaves_the_old_file() {
        let (db, files) = (two_rows(), MemoryExports::default());
        let path = PathBuf::from("t.csv");
        let old = |path: &PathBuf| {
            let mut saved = files.saved.lock().unwrap();
            saved.insert(path.clone(), "old".into());
        };
        old(&path);
        let session = now(db.open_session()).unwrap();
        let job = job(Some("t.csv"));
        job.stop.stop();
        let result = now(export_all(&*session, &files, &job));
        assert_eq!(result.unwrap_err(), DbError::Other(STOPPED.into()));
        assert_eq!(job.written.load(Ordering::Relaxed), 0);
        assert_eq!(files.saved.lock().unwrap()[&path], "old");
    }

    #[test]
    fn a_file_is_stopped_or_there() {
        let (db, files) = (two_rows(), MemoryExports::default());
        let session = now(db.open_session()).unwrap();
        let done = job(Some("t.csv"));
        now(export_all(&*session, &files, &done)).unwrap();
        assert!(!done.stop.stop(), "too late: the file is there");
        // The clipboard is still to come.
        let copy = job(None);
        now(export_all(&*session, &files, &copy)).unwrap();
        assert!(copy.stop.stop());
    }
}
