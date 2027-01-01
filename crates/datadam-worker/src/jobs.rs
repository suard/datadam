//! Work that takes longer the more rows a result has: sorting it, making text
//! of it, writing it to a file and comparing it. And reading SQL, to run it or
//! to explain why it was refused, which takes longer the more text there is. The
//! app asks for it and goes on meanwhile. What goes through all of it needs an
//! [`OffUi`], and only [`run`] gives one.

use std::path::PathBuf;
use std::sync::Arc;

use datadam_core::domain::export::{Block, Format, Options, export, export_to, row_to_tsv};
use datadam_core::domain::failure::Failure;
use datadam_core::domain::{
    Cell, ConnectionMode, Dialect, OffUi, ResultSet, Rows, Script, Sort, off_ui, sql,
};
use datadam_core::error::{DbError, ExportError};
use datadam_core::ports::ExportFiles;
use datadam_core::usecase::run::{Decisions, check_table_select};
use datadam_core::usecase::stop::{STOPPED, Stop};

use crate::{PANICKED, Results};

/// What to make text of. Shares the rows, so it is of what the user chose,
/// whatever the tab shows by the time the text is there.
#[derive(Debug)]
pub enum TextOf {
    Cell(Cell),
    /// As TSV.
    Row {
        rows: Rows,
        row: usize,
    },
    Block {
        result: Arc<ResultSet>,
        block: Block,
        format: Format,
        options: Options,
        /// With the line break at its end.
        line_break: bool,
    },
}

/// The text of a SQL editor when the user asked to run it, and which part.
#[derive(Debug, Clone)]
pub struct Pick {
    pub text: String,
    /// A byte offset in `text`.
    pub cursor: usize,
    pub selection: Option<String>,
    /// All of it, whatever is selected.
    pub whole: bool,
}

/// What there is to run, and whether that may in each mode. `None`: nothing.
pub type Analysis = Option<(Arc<Script>, Box<Decisions>)>;

/// Runs `job` on a thread of its own, called `name`, that dies with the process:
/// the runtime would wait for it, and keep a Datadam that was quit alive. `None`
/// when it panicked, or when there is no thread to be had.
pub(crate) async fn on_own_thread<T: Send + 'static>(
    name: &str,
    job: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (answer, answered) = tokio::sync::oneshot::channel();
    // Both a panic and no thread drop `answer`.
    let _ = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = answer.send(job());
        });
    answered.await.ok()
}

/// Runs `job` with an [`OffUi`], [`on_own_thread`]. The app waits for an answer,
/// also when the job panics.
pub(crate) async fn run<T: Send + 'static>(
    name: &str,
    job: impl FnOnce(&OffUi) -> T + Send + 'static,
) -> Result<T, String> {
    let done = on_own_thread(name, || off_ui(job)).await;
    done.ok_or_else(|| PANICKED.into())
}

pub(crate) async fn sort(rows: Rows, sort: Sort) -> Result<Rows, String> {
    run("sort", move |off| rows.sorted(sort, off)).await
}

/// `text` with its line breaks as spaces, to put it behind `before`.
pub(crate) async fn one_line(
    dialect: Dialect,
    before: String,
    text: Arc<String>,
) -> Result<Option<String>, String> {
    run("paste", move |_| sql::on_one_line(dialect, &before, &text)).await
}

/// Picks the SQL to run, reads it and decides about it. What is read is exactly
/// what is run.
pub(crate) async fn analyse(pick: Pick, dialect: Dialect) -> Result<Analysis, String> {
    run("analysis", move |off| {
        let script = Script::analyse(dialect, sql_to_run(dialect, &pick)?, off);
        if script.is_empty() {
            return None;
        }
        let decisions = Decisions::new(&script, off);
        Some((Arc::new(script), Box::new(decisions)))
    })
    .await
}

/// Decides which SQL to run (like DBeaver):
/// selection > statement under the cursor > everything (for a script).
fn sql_to_run(dialect: Dialect, pick: &Pick) -> Option<&str> {
    let selection = pick.selection.as_deref().filter(|s| !s.trim().is_empty());
    let picked = match selection {
        _ if pick.whole => &pick.text,
        Some(selection) => selection,
        None => &pick.text[sql::statement_at(dialect, &pick.text, pick.cursor)?],
    };
    // Run nothing if there are only comments or whitespace. Trimmed, a comment
    // can be something else: MySQL wants a space after the dashes.
    if sql::split_statements(dialect, picked).is_empty() {
        return None;
    }
    Some(picked.trim())
}

/// Explains why `sql` gave nothing. That reads all of it.
pub(crate) async fn explain(sql: Arc<Script>, said: DbError) -> Box<Failure> {
    let plain = (sql.clone(), said.clone());
    let explained = run("error", move |off| Failure::of(sql, said, off)).await;
    // What the server said is told also when explaining it panicked.
    Box::new(explained.unwrap_or_else(|_| Failure::unexplained(plain.0, plain.1)))
}

/// Compares the rows that were there with those of `results`.
pub(crate) async fn follow(old: Rows, mut results: Results) -> Results {
    let mut unknown = results.clone();
    // Without an answer they may have changed place.
    unknown.goes_on = false;
    let followed = run("compare", move |off| {
        results.follow(&old, off);
        results
    });
    followed.await.unwrap_or(unknown)
}

/// Reads the query for the rows of a table, which has the filter and order that
/// were typed, and checks it. An error says why it may not run.
pub(crate) async fn read_table_select(
    dialect: Dialect,
    sql: String,
    limit: usize,
    mode: ConnectionMode,
) -> (Arc<Script>, Result<(), String>) {
    let read = run("analysis", move |off| {
        let allowed = check_table_select(dialect, &sql, mode);
        (
            Arc::new(Script::of_table(dialect, &sql, limit, off)),
            allowed,
        )
    });
    read.await
        .unwrap_or_else(|e| (Script::empty(dialect), Err(e)))
}

/// The text and its number of characters.
pub(crate) async fn make_text(what: TextOf) -> Result<(String, usize), String> {
    run("text", move |off| {
        let text = text_of(&what, off);
        let chars = text.chars().count();
        (text, chars)
    })
    .await
}

/// Loaded rows to write to a file. Shares them, so they stay as they were when the
/// user asked for it, whatever the tab shows by the time they are written.
#[derive(Debug, Clone)]
pub struct LoadedExport {
    pub result: Arc<ResultSet>,
    pub block: Block,
    pub format: Format,
    pub options: Options,
    pub path: PathBuf,
    pub stop: Arc<Stop>,
}

/// Writes piece by piece: the whole text never has to be in memory. When it fails or
/// is stopped, a file that was there before is still what it was.
pub(crate) async fn export_loaded(
    files: Arc<dyn ExportFiles>,
    export: LoadedExport,
) -> Result<PathBuf, String> {
    let write = move |off: &OffUi| {
        let LoadedExport {
            result,
            block,
            format,
            options,
            path,
            stop,
        } = export;
        let stopped = || ExportError(STOPPED.into());
        // Closed while the user chose the file.
        if stop.is_stopped() {
            return Err(stopped());
        }
        let mut file = files.create(&path)?;
        let sink = |piece: &str| match stop.is_stopped() {
            true => Err(stopped()),
            false => file.write(piece),
        };
        export_to(&result, &block, format, &options, sink, off)?;
        if !stop.finish() {
            return Err(stopped());
        }
        file.finish()?;
        Ok(path)
    };
    let written: Result<_, ExportError> = run("export", write).await?;
    written.map_err(|e| e.to_string())
}

fn text_of(what: &TextOf, off: &OffUi) -> String {
    match what {
        TextOf::Cell(cell) => cell.to_clipboard(),
        TextOf::Row { rows, row } => {
            let row = rows.row(*row).unwrap_or_default();
            row_to_tsv(row, off)
        }
        TextOf::Block {
            result,
            block,
            format,
            options,
            line_break,
        } => {
            let mut text = export(result, block, *format, options, off);
            if !line_break && text.ends_with('\n') {
                text.pop();
            }
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::TryRecvError;
    use std::time::{Duration, Instant};

    use datadam_core::domain::{Bin, ColumnMeta, ConnectionMode, FirstRows, Schema};
    use datadam_core::ports::{ExportFile, Ports};
    use datadam_core::testing::{MemoryExports, ports, with_off_ui};
    use datadam_core::usecase::complete::TableClause;
    use datadam_core::usecase::run::RunDecision;
    use datadam_infra::DiskExports;

    use super::*;
    use crate::{Request, Response, Worker};

    fn text(s: &str) -> Cell {
        Cell::Text(s.into())
    }

    fn rows() -> Rows {
        vec![vec![text("2"), Cell::Null], vec![text("1"), text("é\tb")]].into()
    }

    async fn answer(request: Request) -> Response {
        Worker::new(ports()).run(request).await
    }

    #[tokio::test]
    async fn a_sort_comes_back_with_what_it_was_for() {
        let sort = Sort {
            column: 0,
            descending: false,
        };
        let request = Request::Sort {
            tab: 3,
            generation: 7,
            rows: rows(),
            sort,
        };
        let Response::Sorted {
            tab: 3,
            generation: 7,
            sort: sorted,
            rows: Ok(rows),
        } = answer(request).await
        else {
            panic!("another answer");
        };
        assert_eq!(sorted, sort);
        assert_eq!(rows.cell(0, 0), Some(&text("1")));
        assert_eq!(rows.cell(1, 0), Some(&text("2")));
    }

    #[tokio::test]
    async fn texts_come_with_their_number_of_characters() {
        let result = Arc::new(ResultSet {
            columns: vec![ColumnMeta {
                name: "id".into(),
                type_name: "INT".into(),
                origin: None,
            }],
            rows: rows(),
            ..ResultSet::default()
        });
        let block = |line_break| TextOf::Block {
            block: Block::all(&result),
            result: result.clone(),
            format: Format::Csv,
            options: csv(),
            line_break,
        };
        let row = |row| TextOf::Row { rows: rows(), row };
        for (what, expect) in [
            (TextOf::Cell(Cell::Null), "NULL"),
            (TextOf::Cell(text("é\tb")), "é\tb"),
            (row(0), "2\tNULL"),
            (row(1), "1\té b"),
            (block(true), "id\n2\n1\n"),
            (block(false), "id\n2\n1"),
        ] {
            let request = Request::MakeText {
                number: 4,
                what,
                label: "It".into(),
            };
            let Response::TextMade {
                number: 4,
                label,
                text: Ok((text, chars)),
            } = answer(request).await
            else {
                panic!("another answer");
            };
            assert_eq!((label.as_str(), text.as_str()), ("It", expect));
            assert_eq!(chars, expect.chars().count());
        }
    }

    #[tokio::test]
    async fn a_paste_becomes_one_line_or_nothing() {
        for (text, expect) in [("a\n= 1", Some("a = 1")), ("'a\nb'", None)] {
            let request = Request::OneLine {
                tab: 3,
                clause: TableClause::Where,
                number: 5,
                dialect: Dialect::MySql,
                before: "b AND ".into(),
                text: Arc::new(text.into()),
            };
            let Response::OnOneLine {
                tab: 3,
                clause: TableClause::Where,
                number: 5,
                line: Ok(line),
            } = answer(request).await
            else {
                panic!("another answer");
            };
            assert_eq!(line.as_deref(), expect);
        }
    }

    #[tokio::test]
    async fn a_job_that_panics_gives_an_answer() {
        let result: Result<(), String> = run("test", |_| panic!("on purpose")).await;
        assert_eq!(result.unwrap_err(), "Something went wrong in Datadam");
    }

    /// A result with this many rows, and what exports all of it to a file.
    fn export_of(rows: usize) -> (Arc<ResultSet>, Request) {
        let rows = (0..rows).map(|i| vec![text(&format!("é \"{i}\""))]);
        let result = Arc::new(ResultSet {
            columns: vec![ColumnMeta {
                name: "a".into(),
                type_name: "TEXT".into(),
                origin: None,
            }],
            rows: rows.collect::<Vec<_>>().into(),
            ..ResultSet::default()
        });
        let export = LoadedExport {
            result: result.clone(),
            block: Block::all(&result),
            format: Format::Csv,
            options: csv(),
            path: "t.csv".into(),
            stop: Arc::default(),
        };
        (result, Request::ExportLoaded(export))
    }

    fn csv() -> Options {
        Options {
            header: true,
            null: "",
            table: String::new(),
            dialect: Dialect::MySql,
        }
    }

    fn worker_with(exports: MemoryExports) -> Worker {
        Worker::new(Ports {
            exports: Arc::new(exports),
            ..ports()
        })
    }

    async fn exported(worker: &Worker, request: Request) -> Result<PathBuf, String> {
        match worker.run(request).await {
            Response::ExportedLoaded(result) => result,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn an_export_is_the_text_of_the_format() {
        let exports = MemoryExports::default();
        let saved = exports.saved.clone();
        let worker = worker_with(exports);
        let path = PathBuf::from("t.csv");
        // The last is written by threads.
        for rows in [0, 3, 120_000] {
            let (result, request) = export_of(rows);
            assert_eq!(exported(&worker, request).await, Ok(path.clone()));
            let all = Block::all(&result);
            let expect = with_off_ui(|off| export(&result, &all, Format::Csv, &csv(), off));
            assert!(saved.lock().unwrap()[&path] == expect, "{rows} rows");
        }
    }

    /// The tab shows other rows by the time the file is written.
    #[tokio::test]
    async fn a_new_result_does_not_change_an_export() {
        let exports = MemoryExports::default();
        let saved = exports.saved.clone();
        let worker = worker_with(exports);
        let (mut result, request) = export_of(2);
        let export = worker.run(request);
        *Arc::make_mut(&mut result) = ResultSet::default();
        drop(result);
        assert!(matches!(export.await, Response::ExportedLoaded(Ok(_))));
        let saved = saved.lock().unwrap();
        assert_eq!(
            saved[&PathBuf::from("t.csv")],
            "a\n\"é \"\"0\"\"\"\n\"é \"\"1\"\"\"\n"
        );
    }

    #[tokio::test]
    async fn an_export_that_is_stopped_leaves_no_file() {
        let exports = MemoryExports::default();
        let saved = exports.saved.clone();
        let (_, request) = export_of(3);
        let Request::ExportLoaded(export) = &request else {
            panic!();
        };
        export.stop.stop();
        assert!(exported(&worker_with(exports), request).await.is_err());
        assert!(saved.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_export_that_fails_says_why() {
        let exports = MemoryExports::default();
        *exports.error.lock().unwrap() = Some(ExportError("t.csv: disk full".into()));
        let (_, request) = export_of(3);
        let result = exported(&worker_with(exports), request).await;
        assert_eq!(result, Err("t.csv: disk full".into()));
    }

    /// A folder on the disk with the older file that an export replaces.
    struct Folder(PathBuf, &'static str);

    impl Folder {
        fn new(name: &str, file: &'static str) -> Self {
            let dir = std::env::temp_dir().join(format!("datadam-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(file), "old").unwrap();
            Self(dir, file)
        }

        fn file(&self) -> PathBuf {
            self.0.join(self.1)
        }

        fn has_only_the_old_file(&self) {
            assert_eq!(std::fs::read_to_string(self.file()).unwrap(), "old");
            assert_eq!(std::fs::read_dir(&self.0).unwrap().count(), 1);
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The tab is closed while the piece with this number is written.
    struct ClosedAt(usize, Arc<Stop>);

    struct ClosedFile(Box<dyn ExportFile>, usize, Arc<Stop>);

    impl ExportFiles for ClosedAt {
        fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
            let file = DiskExports.create(path)?;
            Ok(Box::new(ClosedFile(file, self.0, self.1.clone())))
        }
    }

    impl ExportFile for ClosedFile {
        fn write(&mut self, text: &str) -> Result<(), ExportError> {
            self.1 = self.1.wrapping_sub(1);
            if self.1 == 0 {
                self.2.stop();
            }
            self.0.write(text)
        }

        fn finish(self: Box<Self>) -> Result<u64, ExportError> {
            self.0.finish()
        }
    }

    async fn export_to_disk(
        files: impl ExportFiles + 'static,
        folder: &Folder,
        rows: usize,
        stop: Arc<Stop>,
    ) -> Result<PathBuf, String> {
        let (_, Request::ExportLoaded(mut export)) = export_of(rows) else {
            panic!("another request");
        };
        export.path = folder.file();
        export.stop = stop;
        let worker = Worker::new(Ports {
            exports: Arc::new(files),
            ..ports()
        });
        exported(&worker, Request::ExportLoaded(export)).await
    }

    #[tokio::test]
    async fn loaded_rows_do_not_replace_a_file_after_closing() {
        for name in ["t.csv", "t.csv.gz"] {
            let folder = Folder::new("closed", name);
            // The last piece too: after that there is nothing left to stop.
            for closed_at in 1.. {
                let stop = Arc::<Stop>::default();
                let files = ClosedAt(closed_at, stop.clone());
                let saved = export_to_disk(files, &folder, 3_000, stop.clone()).await;
                if !stop.is_stopped() {
                    assert!(closed_at > 3 && saved.is_ok(), "{name} {closed_at}");
                    break;
                }
                assert_eq!(saved, Err(STOPPED.into()), "{name} {closed_at}");
                folder.has_only_the_old_file();
            }
        }
    }

    /// The file is chosen, and the tab or its connection closed meanwhile.
    #[tokio::test]
    async fn a_file_chosen_too_late_is_not_written() {
        let folder = Folder::new("late", "t.csv");
        let stop = Arc::<Stop>::default();
        stop.stop();
        let saved = export_to_disk(DiskExports, &folder, 3, stop).await;
        assert_eq!(saved, Err(STOPPED.into()));
        folder.has_only_the_old_file();
    }

    /// The runtime waits for its blocking tasks, so a job may not be one.
    #[test]
    fn quitting_does_not_wait_for_a_job() {
        const LONG: Duration = Duration::from_secs(2);
        let (begun, begins) = std::sync::mpsc::channel();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.spawn(run("test", move |_| {
            begun.send(()).unwrap();
            std::thread::sleep(LONG);
        }));
        begins.recv().unwrap();
        let quit = Instant::now();
        drop(runtime);
        assert!(quit.elapsed() < LONG / 2, "{:?}", quit.elapsed());
    }

    #[test]
    fn the_last_rows_are_freed_on_the_other_thread() {
        let (bin, freed) = Bin::new();
        let mut rows = rows();
        rows.free_on(&bin);
        let sort = Sort {
            column: 0,
            descending: false,
        };
        let sorted = with_off_ui(|off| rows.sorted(sort, off));
        drop(rows.clone());
        drop(rows);
        assert_eq!(freed.try_recv().unwrap_err(), TryRecvError::Empty);
        drop(sorted);
        let data = freed.try_recv().unwrap();
        let data = data.downcast::<Vec<Vec<Cell>>>().unwrap();
        assert_eq!(data.len(), 2);
        drop(data);
        assert!(freed.try_recv().is_err(), "once");

        let mut schema = Schema::default();
        schema.free_on(&bin);
        let schema = Arc::new(schema);
        drop(schema.clone());
        assert!(freed.try_recv().is_err());
        drop(schema);
        assert!(freed.try_recv().is_ok());

        // Without a receiver it goes here.
        let mut rows = self::rows();
        rows.free_on(&bin);
        drop(freed);
        drop(rows);
    }

    #[test]
    fn first_rows_are_freed_on_the_other_thread() {
        let (bin, freed) = Bin::new();
        let first = FirstRows::default();
        first.free_on(&bin);
        first.offer(
            Instant::now(),
            &[],
            &vec![vec![text("a")]; FirstRows::COUNT],
        );
        drop(first.take().unwrap());
        assert!(freed.try_recv().is_ok());
    }

    fn pick(text: &str) -> Pick {
        Pick {
            text: text.into(),
            cursor: 0,
            selection: None,
            whole: false,
        }
    }

    #[test]
    fn the_selection_wins_from_the_statement_at_the_cursor() {
        let text = "SELECT 1;\nDELETE FROM t ;\n-- done\n";
        let mut pick = pick(text);
        assert_eq!(sql_to_run(Dialect::MySql, &pick), Some("SELECT 1"));
        pick.cursor = text.len();
        assert_eq!(sql_to_run(Dialect::MySql, &pick), Some("DELETE FROM t"));
        pick.selection = Some(" \n".into());
        assert_eq!(sql_to_run(Dialect::MySql, &pick), Some("DELETE FROM t"));
        pick.selection = Some(" FROM t; ".into());
        assert_eq!(sql_to_run(Dialect::MySql, &pick), Some("FROM t;"));
        pick.selection = Some("-- done".into());
        assert_eq!(sql_to_run(Dialect::MySql, &pick), None);
        pick.whole = true;
        assert_eq!(sql_to_run(Dialect::MySql, &pick), Some(text.trim()));
    }

    #[test]
    fn a_comment_does_not_run() {
        // Without the space MySQL would see no comment.
        for text in ["", " \n", "-- ", "/* a */;"] {
            for whole in [true, false] {
                let pick = Pick {
                    whole,
                    ..pick(text)
                };
                assert_eq!(sql_to_run(Dialect::MySql, &pick), None, "{text:?}");
            }
        }
    }

    async fn analysed(pick: Pick, dialect: Dialect) -> Analysis {
        let request = Request::Analyse {
            tab: 3,
            number: 7,
            pick,
            dialect,
        };
        let Response::Analysed {
            tab: 3,
            number: 7,
            found,
        } = answer(request).await
        else {
            panic!("another answer");
        };
        found.unwrap()
    }

    /// In MySQL this is one string.
    #[tokio::test]
    async fn an_analysis_is_of_what_runs_in_its_dialect_and_mode() {
        let mut pick = pick(r"SELECT 'a\'; DELETE FROM t; --'");
        pick.whole = true;
        for (dialect, mode, expect) in [
            (Dialect::MySql, ConnectionMode::ReadOnly, RunDecision::Run),
            (
                Dialect::Postgres,
                ConnectionMode::ReadOnly,
                RunDecision::Refuse {
                    statement: "DELETE FROM t".into(),
                },
            ),
            (
                Dialect::Postgres,
                ConnectionMode::Cautious,
                RunDecision::Confirm {
                    writes: vec!["DELETE FROM t".into()],
                    unbounded: vec!["DELETE FROM t".into()],
                },
            ),
        ] {
            let found = analysed(pick.clone(), dialect).await;
            let (script, decisions) = found.expect("something to run");
            assert_eq!(script.text(), pick.text);
            assert_eq!(decisions.into_mode(mode), expect);
        }
        pick.text = "-- a".into();
        let found = analysed(pick, Dialect::MySql).await;
        assert!(found.is_none());
    }
}
