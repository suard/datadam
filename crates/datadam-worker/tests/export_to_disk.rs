//! Exporting loaded rows to a real file.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datadam_core::domain::export::{Block, Format, Options};
use datadam_core::domain::{Cell, ColumnMeta, Dialect, ResultSet};
use datadam_core::error::ExportError;
use datadam_core::ports::{ExportFile, ExportFiles, Ports};
use datadam_core::testing;
use datadam_infra::DiskExports;
use datadam_worker::{LoadedExport, Request, Response, TextOf, Worker};
use flate2::read::GzDecoder;

fn result(rows: usize) -> Arc<ResultSet> {
    let rows: Vec<_> = (0..rows)
        .map(|i| vec![Cell::Text(format!("é \"{i}\""))])
        .collect();
    Arc::new(ResultSet {
        columns: vec![ColumnMeta {
            name: "a".into(),
            type_name: "TEXT".into(),
            origin: None,
        }],
        rows: rows.into(),
        ..ResultSet::default()
    })
}

fn options() -> Options {
    Options {
        header: true,
        null: "",
        table: String::new(),
        dialect: Dialect::MySql,
    }
}

/// Writes the loaded rows of `result` to a file.
async fn save(
    exports: impl ExportFiles + 'static,
    result: &Arc<ResultSet>,
    path: &Path,
) -> Result<PathBuf, String> {
    let worker = Worker::new(Ports {
        exports: Arc::new(exports),
        ..testing::ports()
    });
    let export = LoadedExport {
        block: Block::all(result),
        result: result.clone(),
        format: Format::Csv,
        options: options(),
        path: path.to_path_buf(),
        stop: Arc::default(),
    };
    match worker.run(Request::ExportLoaded(export)).await {
        Response::ExportedLoaded(result) => result,
        _ => panic!("another answer"),
    }
}

async fn copy(result: &Arc<ResultSet>) -> String {
    let request = Request::MakeText {
        number: 1,
        what: TextOf::Block {
            block: Block::all(result),
            result: result.clone(),
            format: Format::Csv,
            options: options(),
            line_break: true,
        },
        label: String::new(),
    };
    match Worker::new(testing::ports()).run(request).await {
        Response::TextMade { text, .. } => text.unwrap().0,
        _ => panic!("another answer"),
    }
}

#[tokio::test]
async fn a_saved_file_has_the_same_text_as_a_copy() {
    let dir = std::env::temp_dir().join(format!("datadam-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.csv");
    std::fs::write(&path, "x".repeat(10_000)).unwrap();
    // The first replaces a longer file, the last is written by threads.
    for rows in [0, 3, 120_000] {
        let result = result(rows);
        save(DiskExports, &result, &path).await.unwrap();
        assert!(std::fs::read_to_string(&path).unwrap() == copy(&result).await);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        save(DiskExports, &result(3), &path).await.is_err(),
        "the folder is gone"
    );
}

#[tokio::test]
async fn a_compressed_file_has_the_same_text_as_a_copy() {
    let dir = std::env::temp_dir().join(format!("datadam-export-gz-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.csv.gz");
    for rows in [0, 3, 120_000] {
        let result = result(rows);
        save(DiskExports, &result, &path).await.unwrap();
        let mut text = String::new();
        let file = std::fs::File::open(&path).unwrap();
        // It checks the end of the file too.
        GzDecoder::new(file).read_to_string(&mut text).unwrap();
        assert!(text == copy(&result).await, "{rows}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The disk is full after the first piece.
struct FullDisk;

struct FullFile(Box<dyn ExportFile>, bool);

impl ExportFiles for FullDisk {
    fn create(&self, path: &Path) -> Result<Box<dyn ExportFile>, ExportError> {
        Ok(Box::new(FullFile(DiskExports.create(path)?, false)))
    }
}

impl ExportFile for FullFile {
    fn write(&mut self, text: &str) -> Result<(), ExportError> {
        if std::mem::replace(&mut self.1, true) {
            return Err(ExportError("the disk is full".into()));
        }
        self.0.write(text)
    }

    fn finish(self: Box<Self>) -> Result<u64, ExportError> {
        self.0.finish()
    }
}

#[tokio::test]
async fn a_failing_export_of_loaded_rows_leaves_the_old_file() {
    let dir = std::env::temp_dir().join(format!("datadam-full-{}", std::process::id()));
    for name in ["t.csv", "t.csv.gz"] {
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, "old").unwrap();
        let failed = save(FullDisk, &result(120_000), &path).await;
        assert!(failed.unwrap_err().contains("the disk is full"), "{name}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
