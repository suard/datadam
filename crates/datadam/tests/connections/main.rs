//! Connections, the navigator, and what is around the panes: menus, tabs,
//! questions, settings, updates and quitting.
//!
//! One program for many files: cargo runs their tests side by side, and links
//! the app only once. What needs a process of its own is a file in `tests/`.

#[path = "../navigator/mod.rs"]
mod navigator;
#[path = "../window/mod.rs"]
mod window;

mod connection_app;
mod log_selection_app;
mod menu_bar_app;
mod navigator_app;
mod navigator_filter_app;
mod navigator_scroll_app;
mod new_connection_app;
mod place_app;
mod question_app;
mod quit_app;
mod tab_strip_app;
mod tip_app;
mod updates_app;
mod view_settings_app;
