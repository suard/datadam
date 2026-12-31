//! The rows of a result. They can be many, so they are shared and never
//! copied: sorting only makes another order for the same rows.

use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock};

use super::{Bin, Cell};

/// Proof of not being on the UI thread: going through all rows of a result
/// needs one, as there can be a million. Only [`off_ui`] makes it.
///
/// It stays on the thread that got it:
///
/// ```compile_fail,E0277
/// datadam_core::domain::off_ui(|off| {
///     std::thread::scope(|scope| {
///         scope.spawn(|| drop(off));
///     });
/// });
/// ```
pub struct OffUi(PhantomData<*const ()>);

/// Runs `job` with an [`OffUi`]. Only call this on a thread that may be busy
/// for long. The app may not call it: that is for the jobs of the worker.
pub fn off_ui<T>(job: impl FnOnce(&OffUi) -> T) -> T {
    job(&OffUi(PhantomData))
}

/// Rows of cells. A clone shares them.
#[derive(Clone, Default)]
pub struct Rows {
    data: Arc<Data>,
    /// Which row comes where, when it is not the order they came in.
    order: Option<Arc<[u32]>>,
}

#[derive(Default)]
struct Data {
    rows: Vec<Vec<Cell>>,
    widest: OnceLock<Vec<usize>>,
    /// Per column, whether a value in it is binary.
    binary: Vec<bool>,
    bin: OnceLock<Bin>,
}

impl Drop for Data {
    fn drop(&mut self) {
        if let Some(bin) = self.bin.get() {
            bin.free(std::mem::take(&mut self.rows));
        }
    }
}

/// Sort on one result column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub descending: bool,
}

/// Rows that [`Rows::widest`] looks at.
const MEASURED_ROWS: usize = 200;
/// More characters than this don't make a column wider.
const MEASURED_CHARS: usize = 60;

impl From<Vec<Vec<Cell>>> for Rows {
    fn from(rows: Vec<Vec<Cell>>) -> Self {
        let mut binary = Vec::new();
        for row in &rows {
            if binary.len() < row.len() {
                binary.resize(row.len(), false);
            }
            for (binary, cell) in binary.iter_mut().zip(row) {
                *binary |= matches!(cell, Cell::Binary { .. });
            }
        }
        let data = Data {
            rows,
            widest: OnceLock::new(),
            binary,
            bin: OnceLock::new(),
        };
        Self {
            data: Arc::new(data),
            order: None,
        }
    }
}

/// Values can be secret, and there can be many.
impl fmt::Debug for Rows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rows")
            .field("rows", &self.len())
            .field("columns", &self.row(0).map_or(0, <[Cell]>::len))
            .finish()
    }
}

impl Rows {
    /// Has the rows freed through `bin` once nobody uses them any more, neither
    /// here nor in a clone or another order.
    pub fn free_on(&mut self, bin: &Bin) {
        self.data.bin.get_or_init(|| bin.clone());
    }

    pub fn len(&self) -> usize {
        self.data.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.rows.is_empty()
    }

    /// In the order shown.
    pub fn row(&self, row: usize) -> Option<&[Cell]> {
        let cells = self.get(row)?;
        #[cfg(any(test, feature = "test-support"))]
        crate::testing::count_cells(cells.len());
        Some(cells)
    }

    pub fn cell(&self, row: usize, column: usize) -> Option<&Cell> {
        let cell = self.get(row)?.get(column)?;
        #[cfg(any(test, feature = "test-support"))]
        crate::testing::count_cells(1);
        Some(cell)
    }

    fn get(&self, row: usize) -> Option<&[Cell]> {
        let row = match &self.order {
            Some(order) => *order.get(row)? as usize,
            None => row,
        };
        self.data.rows.get(row).map(Vec::as_slice)
    }

    /// Characters of the widest value per column, of the first 200 rows as they
    /// came: at most 60 of a first line, 4 for NULL, 18 for binary. Worked out
    /// once, so it is the same in every order.
    pub fn widest(&self) -> &[usize] {
        self.data.widest.get_or_init(|| {
            let mut widest = Vec::new();
            for row in self.data.rows.iter().take(MEASURED_ROWS) {
                if widest.len() < row.len() {
                    widest.resize(row.len(), 0);
                }
                #[cfg(any(test, feature = "test-support"))]
                crate::testing::count_cells(row.len());
                for (widest, cell) in widest.iter_mut().zip(row) {
                    *widest = (*widest).max(shown_chars(cell));
                }
            }
            widest
        })
    }

    /// Whether a value in this column is binary. Worked out when the `Rows` is
    /// made.
    pub fn has_binary(&self, column: usize) -> bool {
        self.data.binary.get(column).is_some_and(|binary| *binary)
    }

    /// All rows, in the order shown.
    ///
    /// ```
    /// use datadam_core::domain::{Rows, off_ui};
    /// let rows = Rows::default();
    /// assert_eq!(off_ui(|off| rows.iter(off).count()), 0);
    /// ```
    ///
    /// Without an [`OffUi`] it does not compile:
    ///
    /// ```compile_fail,E0061
    /// use datadam_core::domain::Rows;
    /// let rows = Rows::default();
    /// assert_eq!(rows.iter().count(), 0);
    /// ```
    pub fn iter(&self, _: &OffUi) -> impl ExactSizeIterator<Item = &[Cell]> {
        (0..self.len()).map(|row| self.get(row).expect("the order has every row once"))
    }

    /// The same rows in another order. Equal values stay in the order they came
    /// in, whatever order these rows have now. A row without a cell in the
    /// column comes before NULL.
    pub fn sorted(&self, sort: Sort, _: &OffUi) -> Rows {
        let rows = &self.data.rows;
        let count =
            u32::try_from(rows.len()).expect("memory is full before there are this many rows");
        let mut order: Vec<u32> = (0..count).collect();
        let cell = |row: u32| rows[row as usize].get(sort.column);
        order.sort_by(|&a, &b| {
            let ord = match (cell(a), cell(b)) {
                (Some(a), Some(b)) => a.sort_cmp(b),
                (a, b) => a.is_some().cmp(&b.is_some()),
            };
            if sort.descending { ord.reverse() } else { ord }
        });
        Rows {
            data: self.data.clone(),
            order: Some(order.into()),
        }
    }

    /// The same rows in the order they came in.
    pub fn unsorted(&self) -> Rows {
        Rows {
            data: self.data.clone(),
            order: None,
        }
    }
}

fn shown_chars(cell: &Cell) -> usize {
    match cell {
        Cell::Null => 4,
        Cell::Text(s) => {
            let line = s.lines().next().unwrap_or("");
            line.chars().take(MEASURED_CHARS).count()
        }
        Cell::Binary { .. } => 18,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::domain::FirstRows;
    use crate::testing::with_off_ui;

    fn text(s: &str) -> Cell {
        Cell::Text(s.into())
    }

    fn blob(len: usize) -> Cell {
        Cell::Binary {
            len,
            preview: "0x…".into(),
        }
    }

    /// Each cell with the number of its row behind it.
    fn numbered(cells: &[Cell]) -> Rows {
        let row = |(n, cell): (usize, &Cell)| vec![cell.clone(), text(&n.to_string())];
        Rows::from(cells.iter().enumerate().map(row).collect::<Vec<_>>())
    }

    /// The numbers of the rows, in the order shown.
    fn numbers(rows: &Rows) -> Vec<String> {
        with_off_ui(|off| rows.iter(off).map(|r| r[1].to_clipboard()).collect())
    }

    fn sorted(rows: &Rows, sort: Sort) -> Rows {
        with_off_ui(|off| rows.sorted(sort, off))
    }

    fn by_first(descending: bool) -> Sort {
        Sort {
            column: 0,
            descending,
        }
    }

    #[test]
    fn sorting_keeps_the_data() {
        let rows = numbered(&[text("2"), text("1")]);
        let sorted = sorted(&rows, by_first(false));
        assert_eq!(numbers(&sorted), ["1", "0"]);
        for other in [&sorted, &sorted.unsorted(), &rows.clone()] {
            assert!(Arc::ptr_eq(&rows.data, &other.data));
        }
        assert_eq!(numbers(&rows), ["0", "1"], "it keeps its own order");
    }

    #[test]
    fn sorts_like_before() {
        let rows = numbered(&[
            blob(9),
            text("b"),
            text("10"),
            Cell::Null,
            text("A"),
            text("9"),
            blob(2),
            text("9"),
            Cell::Null,
        ]);
        let up = ["3", "8", "5", "7", "2", "4", "1", "6", "0"];
        assert_eq!(numbers(&sorted(&rows, by_first(false))), up);
        // Equal values keep their order here too.
        let down = ["0", "6", "1", "4", "2", "5", "7", "3", "8"];
        assert_eq!(numbers(&sorted(&rows, by_first(true))), down);
    }

    #[test]
    fn unsorted_is_the_order_it_came_in() {
        let rows = numbered(&[text("2"), text("3"), text("1")]);
        let sorted = sorted(&rows, by_first(true));
        assert_eq!(numbers(&sorted), ["1", "0", "2"]);
        assert_eq!(numbers(&sorted.unsorted()), ["0", "1", "2"]);
    }

    #[test]
    fn sorting_twice_starts_from_the_first_order() {
        let rows = numbered(&[text("1"), text("2"), text("1")]);
        let by_second = Sort {
            column: 1,
            descending: true,
        };
        let twice = sorted(&sorted(&rows, by_second), by_first(false));
        assert_eq!(numbers(&twice), ["0", "2", "1"]);
    }

    /// Such as from a server that leaves out what is at the end of a row.
    #[test]
    fn a_missing_cell_comes_before_all_others() {
        let mut cells = Vec::new();
        for n in 0..100 {
            let number = text(&n.to_string());
            cells.push(vec![number.clone(), text(&(100 - n).to_string())]);
            cells.push(vec![number.clone()]);
            cells.push(vec![number, Cell::Null]);
        }
        let rows = Rows::from(cells);
        let by_second = |descending| {
            let sort = Sort {
                column: 1,
                descending,
            };
            let rows = sorted(&rows, sort);
            let second = (0..rows.len()).map(|row| match rows.cell(row, 1) {
                None => -2,
                Some(Cell::Text(s)) => s.parse().unwrap(),
                Some(_) => -1,
            });
            second.collect::<Vec<i32>>()
        };
        let mut up = [[-2; 100], [-1; 100]].concat();
        up.extend(1..=100);
        assert_eq!(by_second(false), up);
        up.reverse();
        assert_eq!(by_second(true), up);
    }

    #[test]
    fn a_binary_value_far_down_is_found() {
        let mut cells = vec![vec![text("a"), Cell::Null, text("b")]; 5_000];
        cells.push(vec![blob(1), Cell::Null]);
        let rows = Rows::from(cells);
        let up = sorted(&rows, by_first(false));
        let down = sorted(&rows, by_first(true));
        for rows in [&rows, &up, &down, &up.unsorted()] {
            let found = [0, 1, 2, 3].map(|column| rows.has_binary(column));
            assert_eq!(found, [true, false, false, false]);
        }
    }

    #[test]
    fn widest_stops_at_200_rows_and_60_characters() {
        let mut cells = vec![vec![text("é"), Cell::Null, blob(1), text(&"x".repeat(61))]; 200];
        cells[199][0] = text("four\nand a longer line");
        cells.push(vec![text("too late")]);
        let rows = Rows::from(cells);
        assert_eq!(rows.widest(), [4, 4, 18, 60]);
        // Sorting brings the last row to the top.
        assert_eq!(sorted(&rows, by_first(true)).widest(), [4, 4, 18, 60]);
        assert!(Rows::default().widest().is_empty());
    }

    #[test]
    fn a_short_row_has_no_cell() {
        let rows = Rows::from(vec![vec![text("a"), text("b")], vec![text("c")]]);
        assert_eq!((rows.len(), rows.is_empty()), (2, false));
        assert_eq!(rows.cell(0, 1), Some(&text("b")));
        assert_eq!(rows.cell(1, 1), None);
        assert_eq!(rows.row(1), Some(&[text("c")][..]));
        assert_eq!((rows.row(2), rows.cell(2, 0)), (None, None));
    }

    #[test]
    fn the_cells_that_were_read_are_counted() {
        use crate::testing::cells_read;
        let rows = Rows::from(vec![vec![text("a"), text("b")], vec![text("c")]]);
        let read = |finds: &dyn Fn() -> bool| {
            let before = cells_read();
            (finds(), cells_read() - before)
        };
        assert_eq!(read(&|| rows.row(0).is_some()), (true, 2));
        assert_eq!(read(&|| rows.row(1).is_some()), (true, 1));
        assert_eq!(read(&|| rows.cell(0, 1).is_some()), (true, 1));
        assert_eq!(read(&|| rows.row(2).is_some()), (false, 0));
        assert_eq!(read(&|| rows.cell(1, 1).is_some()), (false, 0));
        assert_eq!(read(&|| rows.widest() == [1, 1]), (true, 3));
        assert_eq!(read(&|| rows.widest() == [1, 1]), (true, 0));
    }

    #[test]
    fn debug_does_not_print_values() {
        let rows = numbered(&[text("secret"), text("secret")]);
        assert_eq!(format!("{rows:?}"), "Rows { rows: 2, columns: 2 }");
    }

    #[test]
    fn first_rows_know_their_widest_values() {
        let first = FirstRows::default();
        first.offer(Instant::now(), &[], &vec![vec![text("abc")]; 200]);
        let rows = first.take().unwrap().rows;
        assert_eq!(rows.data.widest.get(), Some(&vec![3]));
    }
}
