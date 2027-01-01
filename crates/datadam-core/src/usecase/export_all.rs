//! Exporting all rows of a query, and not only those that are loaded: it runs
//! again, and its rows go to a file or the clipboard part by part.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::domain::export::{Exporter, Format, Options};
use crate::domain::{ResultSet, Script, off_ui};
use crate::error::{DbError, ExportError};
use crate::ports::{ExportFile, ExportFiles, RowSink, Session};
use crate::usecase::stop::{STOPPED, Stop};

#[derive(Debug, Clone)]
pub struct ExportJob {
    pub sql: Arc<Script>,
    pub database: Option<String>,
    pub format: Format,
    pub options: Options,
    /// `None` for the clipboard.
    pub path: Option<PathBuf>,
    /// Whether the line break at the end of a text for the clipboard stays.
    pub line_break: bool,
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
    /// The number of characters of `text`.
    pub chars: usize,
    pub speed: Speed,
}

/// How long an export took, and what took that long.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Speed {
    pub total: Duration,
    /// Until the first part was there.
    pub first_rows: Duration,
    /// Making the text and writing it. The rest went to the server, the network
    /// and the driver.
    pub writing: Duration,
    /// Of the text, before it is compressed.
    pub text_bytes: u64,
    /// Of the file. 0 for the clipboard.
    pub file_bytes: u64,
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
    started: Instant,
    speed: Speed,
}

impl RowSink for Sink<'_> {
    fn rows(&mut self, part: &ResultSet) -> Result<(), ExportError> {
        if self.job.stop.is_stopped() {
            return Err(ExportError(STOPPED.into()));
        }
        let start = Instant::now();
        if self.speed.text_bytes == 0 {
            self.speed.first_rows = start - self.started;
        }
        let text = off_ui(|off| self.exporter.part(part, off));
        self.to.write(&text)?;
        self.speed.text_bytes += text.len() as u64;
        self.speed.writing += start.elapsed();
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
    let started = Instant::now();
    let failed = |e: ExportError| DbError::Other(e.to_string());
    let to = match &job.path {
        Some(path) => Target::File(files.create(path).map_err(failed)?),
        None => Target::Clipboard(String::new()),
    };
    let mut sink = Sink {
        exporter: Exporter::new(job.format, job.options.clone()),
        to,
        job,
        started,
        speed: Speed::default(),
    };
    session
        .read_all(job.sql.text(), job.database.as_deref(), &mut sink)
        .await?;
    let Sink {
        exporter,
        mut to,
        mut speed,
        ..
    } = sink;
    let ending = Instant::now();
    let end = exporter.end();
    to.write(end).map_err(failed)?;
    speed.text_bytes += end.len() as u64;
    let text = match to {
        Target::File(file) => {
            if !job.stop.finish() {
                return Err(DbError::Other(STOPPED.into()));
            }
            speed.file_bytes = file.finish().map_err(failed)?;
            String::new()
        }
        Target::Clipboard(mut text) => {
            if !job.line_break && text.ends_with('\n') {
                text.pop();
            }
            text
        }
    };
    let chars = text.chars().count();
    speed.writing += ending.elapsed();
    speed.total = started.elapsed();
    Ok(Exported {
        rows: job.written.load(Ordering::Relaxed),
        path: job.path.clone(),
        chars,
        speed,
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
    use crate::testing::{FakeDatabase, MemoryExports, script};

    /// The fakes never wait.
    fn now<T>(future: impl Future<Output = T>) -> T {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(done) => done,
            Poll::Pending => panic!("a fake waits"),
        }
    }

    fn job(path: Option<&str>) -> ExportJob {
        ExportJob {
            sql: script(Dialect::MySql, "SELECT id FROM t"),
            database: None,
            format: Format::Csv,
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
            path: path.map(PathBuf::from),
            line_break: true,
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
            rows: vec![vec![Cell::Text("é".into())], vec![Cell::Text("2".into())]].into(),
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
        assert_eq!(copied.text, "id\né\n2\n");
        assert_eq!(copied.chars, 7);
        assert!(files.saved.lock().unwrap().is_empty());
        let without = ExportJob {
            line_break: false,
            ..job(None)
        };
        let copied_without = now(export_all(&*session, &files, &without)).unwrap();
        assert_eq!(copied_without.text, "id\né\n2");
        assert_eq!(copied_without.chars, 6);

        let saved = now(export_all(&*session, &files, &job(Some("t.csv")))).unwrap();
        assert_eq!((saved.rows, saved.text.as_str()), (2, ""));
        let (speed, bytes) = (saved.speed, copied.text.len() as u64);
        assert_eq!((speed.text_bytes, speed.file_bytes), (bytes, bytes));
        assert!(speed.first_rows + speed.writing <= speed.total, "{speed:?}");
        assert_eq!(copied.speed.file_bytes, 0);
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
