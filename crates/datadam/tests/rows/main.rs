//! Rows: the grid, one row, related rows, copying and exporting.
//!
//! One program for many files: cargo runs their tests side by side, and links
//! the app only once. What needs a process of its own is a file in `tests/`.

#[path = "../window/mod.rs"]
mod window;

mod big_data_app;
mod cell_popup_app;
mod copy_app;
mod export_dialog_app;
mod fk_app;
mod from_before_app;
mod grid_layout_app;
mod large_copy_app;
mod mono_grid_app;
mod more_rows_app;
mod row_graph_app;
mod row_input_app;
mod sort_app;
mod sort_icon_app;
mod table_export_app;
mod table_info_app;
mod table_rows_app;
mod type_change_app;
