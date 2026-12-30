//! Work that takes longer the more rows a result has: sorting it, making text
//! of it, writing it to a file and comparing it. The app asks for it and goes on
//! meanwhile. What goes through all rows needs an [`OffUi`], and only [`run`]
//! gives one.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use datadam_core::domain::export::{Block, Format, Options, export, export_to, row_to_tsv};
use datadam_core::domain::{Cell, OffUi, ResultSet, Rows, Sort, off_ui};
use datadam_core::error::ExportError;
use datadam_core::ports::ExportFiles;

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
    done.ok_or_else(|| "Something went wrong in Datadam".into())
}

pub(crate) async fn sort(rows: Rows, sort: Sort) -> Result<Rows, String> {
    run("sort", move |off| rows.sorted(sort, off)).await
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

/// Rows that are loaded, to write to a file.
pub(crate) struct Loaded {
    pub result: Arc<ResultSet>,
    pub block: Block,
    pub format: Format,
    pub options: Options,
    pub path: PathBuf,
}

/// Writes piece by piece: the whole text never has to be in memory. Fails soon
/// after `stop` is set, and then leaves no file either.
pub(crate) async fn export_loaded(
    files: Arc<dyn ExportFiles>,
    export: Loaded,
    stop: Arc<AtomicBool>,
) -> Result<PathBuf, String> {
    let write = move |off: &OffUi| {
        let Loaded {
            result,
            block,
            format,
            options,
            path,
        } = export;
        let go_on = || match stop.load(Ordering::Relaxed) {
            true => Err(ExportError("The export was stopped".into())),
            false => Ok(()),
        };
        let mut file = files.create(&path)?;
        let sink = |piece: &str| {
            go_on()?;
            file.write(piece)
        };
        export_to(&result, &block, format, &options, sink, off)?;
        go_on()?;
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
    use std::sync::mpsc::TryRecvError;
    use std::time::{Duration, Instant};

    use datadam_core::domain::{Bin, ColumnMeta, Dialect, FirstRows, Schema};
    use datadam_core::ports::Ports;
    use datadam_core::testing::{MemoryExports, ports, with_off_ui};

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
        let request = Request::ExportLoaded {
            result: result.clone(),
            block: Block::all(&result),
            format: Format::Csv,
            options: csv(),
            path: "t.csv".into(),
            stop: Arc::default(),
        };
        (result, request)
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
        let Request::ExportLoaded { stop, .. } = &request else {
            panic!();
        };
        stop.store(true, Ordering::Relaxed);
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
}
