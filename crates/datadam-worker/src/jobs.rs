//! Work that takes longer the more rows a result has: sorting it, making text
//! of it and comparing it. The app asks for it and goes on meanwhile. What goes
//! through all rows needs an [`OffUi`], and only [`run`] gives one.

use std::sync::Arc;

use datadam_core::domain::export::{Block, Format, Options, export, row_to_tsv};
use datadam_core::domain::{Cell, OffUi, ResultSet, Rows, Sort, off_ui};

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

/// Runs `job` on a thread that may be busy with it for long. The app waits for
/// an answer, also when the job panics.
pub(crate) async fn run<T: Send + 'static>(
    job: impl FnOnce(&OffUi) -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(|| off_ui(job))
        .await
        .map_err(|_| "Something went wrong in Datadam".into())
}

pub(crate) async fn sort(rows: Rows, sort: Sort) -> Result<Rows, String> {
    run(move |off| rows.sorted(sort, off)).await
}

/// The text and its number of characters.
pub(crate) async fn make_text(what: TextOf) -> Result<(String, usize), String> {
    run(move |off| {
        let text = text_of(&what, off);
        let chars = text.chars().count();
        (text, chars)
    })
    .await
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
    use datadam_core::domain::{ColumnMeta, Dialect};

    use super::*;
    use crate::{Request, Response, Worker};

    fn text(s: &str) -> Cell {
        Cell::Text(s.into())
    }

    fn rows() -> Rows {
        vec![vec![text("2"), Cell::Null], vec![text("1"), text("é\tb")]].into()
    }

    async fn answer(request: Request) -> Response {
        Worker::new(datadam_core::testing::ports())
            .run(request)
            .await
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
            options: Options {
                header: true,
                null: "",
                table: String::new(),
                dialect: Dialect::MySql,
            },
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
        let result: Result<(), String> = run(|_| panic!("on purpose")).await;
        assert_eq!(result.unwrap_err(), "Something went wrong in Datadam");
    }
}
