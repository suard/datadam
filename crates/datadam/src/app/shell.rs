//! The window around the work: view, subscriptions, animation, toasts, the log,
//! menus, the clipboard and quitting.

use iced::widget::operation::AbsoluteOffset;
use iced::{Element, Font, Subscription, event};

use super::keys::shortcut;
use super::*;
use crate::ui::connection_dialog::TestState;
use crate::ui::format::cut;
use crate::ui::log::{self, numbered};
use crate::ui::log_selection::{Selection, Unit};
use crate::ui::style;
use datadam_core::domain::{Settings, SettingsProblem, ViewSettings};

/// The largest part of the width for the navigator. In the smallest window the
/// tabs then keep 200 points.
const NAVIGATOR_MAX: f32 = 0.75;

/// A line for the log, with a text in it that can be long. Of that no more is
/// shown than the line has room for, and then how long it is.
pub(super) fn log_line(before: &str, long: &str, after: &str) -> String {
    let around = before.chars().count() + after.chars().count();
    match LOG_LINE.checked_sub(around) {
        Some(room) => format!("{before}{}{after}", cut(long, room)),
        None => cut(&format!("{before}{long}{after}"), LOG_LINE).into_owned(),
    }
}

impl App {
    pub(super) fn on_frame(&mut self) -> Task<Message> {
        self.expire_toasts();
        let motion = self.motion;
        for query in self.tabs.iter_mut().filter_map(|t| t.kind.query_mut()) {
            query.tick_export(motion);
        }
        self.show_first_rows()
    }

    pub(super) fn dismiss_toast(&mut self, id: u64) -> Task<Message> {
        if let Some(t) = self.toasts.iter_mut().find(|t| t.id == id) {
            t.closing.get_or_insert(self.motion.now);
        }
        self.expire_toasts();
        Task::none()
    }

    pub(super) fn toggle_animations(&mut self) -> Task<Message> {
        self.motion.enabled = !self.motion.enabled;
        let state = if self.motion.enabled { "on" } else { "off" };
        self.toast(ToastKind::Info, format!("Animations {state}"), "");
        self.save_settings();
        Task::none()
    }

    /// Closes the window on top: the last one that [`ui::view`] draws. One that
    /// is busy stays, and so does what is below it.
    pub(super) fn escape(&mut self) -> Task<Message> {
        // Only its button ends the waiting for an export. The question about
        // quitting is above that.
        if self.finishing_export() && !self.is_asked_before(PendingDiscard::Quit) {
            return Task::none();
        }
        if self.completion.is_some() {
            self.dismiss_completion();
        } else if self.confirm_discard.is_some() {
            self.confirm_discard = None;
        } else if self.cancel_leaving() {
        } else if self.menu.is_some() {
            self.menu = None;
        } else if self.fk_peek.is_some() {
            self.fk_peek = None;
        } else if self.confirm_delete.is_some() {
            if self.deleting.is_none() {
                self.confirm_delete = None;
            }
        } else if self.confirm_run.is_some() {
            self.confirm_run = None;
        } else if self.large_copy.is_some() {
            return self.large_copy_message(LargeCopyMessage::Cancel);
        } else if self.password_prompt.is_some() {
            return self.prompt_cancel();
        } else if self.escape_saved_queries() {
        } else if self.export_dialog.is_some() {
            self.export_dialog = None;
        } else if let Some(editor) = &mut self.row_editor {
            // The date picker closes first; the dialog stays.
            if !editor.close_picker() && !matches!(editor.status, Status::Saving) {
                self.close_row_editor();
            }
        } else if self.dialog.is_some() {
            self.dialog = None;
        } else if self.log_view.selection.is_some_and(|s| !s.is_empty()) {
            self.log_view.selection = None;
        } else if self.active_pane() == ActivePane::Grid
            && let Some(q) = self.active_query_mut()
        {
            q.selection = None;
        } else if self.active_pane() == ActivePane::Drawing {
            self.leave_drawing();
        } else if self.pane == ActivePane::Navigator && !self.nav_filter.is_empty() {
            // Not `active_pane`: that is the navigator too while a field in a tab
            // without rows has the focus.
            return self.clear_filter();
        }
        Task::none()
    }

    pub(super) fn show_menu(&mut self, menu: Menu) -> Task<Message> {
        self.fk_peek = None;
        if let Menu::Table(conn, db, table) = &menu {
            self.selected = Some(Node::Table(*conn, db.clone(), table.clone()));
        }
        // Right-click outside the selection selects that cell instead.
        if let Menu::Cell { tab, row, col } = menu
            && self
                .selection_block(tab)
                .is_none_or(|b| !b.contains(row, col))
            && let Some(q) = self.tab_mut(tab).and_then(|t| t.kind.query_mut())
        {
            q.selection = Some(GridSelection {
                anchor: (row, col),
                focus: (row, col),
                dragging: false,
            });
        }
        let at = self.pointer.position();
        self.open_menu(menu, at);
        Task::none()
    }

    pub(super) fn show_menu_at(&mut self, menu: Menu, at: Point) -> Task<Message> {
        if self.menu.as_ref().is_some_and(|open| open.menu == menu) {
            return self.close_menu();
        }
        self.open_menu(menu, at);
        Task::none()
    }

    pub(super) fn move_to_menu(&mut self, menu: Menu, at: Point, focus: bool) -> Task<Message> {
        if let Some(open) = &mut self.menu
            && open.menu != menu
        {
            // It does not pop open again: `opened` stays.
            open.menu = menu;
            open.at = at;
            open.focus = focus;
            open.submenu = None;
            open.over = None;
            open.resting = focus.then(|| self.pointer.position());
        }
        Task::none()
    }

    pub(super) fn close_menu(&mut self) -> Task<Message> {
        self.menu = None;
        Task::none()
    }

    pub(super) fn open_submenu(&mut self, menu: Menu, focus: bool) -> Task<Message> {
        if let Some(open) = &mut self.menu
            && open.submenu.as_ref().is_none_or(|sub| sub.menu != menu)
        {
            open.submenu = Some(OpenSubmenu {
                menu,
                focus,
                opened: self.motion.now,
            });
            self.animate(200);
        }
        Task::none()
    }

    pub(super) fn hover_submenu(&mut self, menu: Menu) -> Task<Message> {
        let at = self.pointer.position();
        if self.menu.as_ref().is_some_and(|m| m.resting == Some(at)) {
            return Task::none();
        }
        self.open_submenu(menu, false)
    }

    pub(super) fn close_submenu(&mut self) -> Task<Message> {
        if let Some(open) = &mut self.menu {
            open.submenu = None;
        }
        Task::none()
    }

    pub(super) fn over_menu_entry(&mut self, index: usize, on: bool) -> Task<Message> {
        if let Some(open) = &mut self.menu {
            if on {
                open.over = Some(index);
            } else if open.over == Some(index) {
                // Otherwise the mouse is on another entry already.
                open.over = None;
            }
        }
        Task::none()
    }

    pub(super) fn set_theme(&mut self, theme: ThemeChoice) -> Task<Message> {
        self.theme = theme;
        self.save_settings();
        Task::none()
    }

    pub(super) fn toggle_mono_grid(&mut self) -> Task<Message> {
        self.mono_grid = !self.mono_grid;
        self.save_settings();
        Task::none()
    }

    /// Keeps the user's choices for the next start.
    pub(super) fn save_settings(&mut self) {
        let settings = Settings {
            updates: self.updates.updater.settings().clone(),
            view: ViewSettings {
                theme: self.theme,
                mono_grid: self.mono_grid,
                animations: self.motion.enabled,
            },
        };
        self.save(|number| Request::SaveSettings { number, settings });
    }

    /// Once, at the start.
    pub(super) fn say_settings_problem(&mut self, problem: &SettingsProblem) {
        let (title, body) = match problem {
            SettingsProblem::Unreadable(why) => {
                self.log(format!("The settings could not be read: {why}"));
                let body = "Standard settings are used, also for updates. Your old file is kept \
                            when you change one.";
                ("Your settings could not be read", body.to_string())
            }
            SettingsProblem::Values(names) => {
                let names = names.join(", ");
                let body = format!("Datadam uses the standard value for: {names}.");
                self.log(format!("Not understood in the settings: {names}"));
                ("Not all settings could be read", body)
            }
        };
        self.toast(ToastKind::Error, title, body);
    }

    /// The font of a result.
    pub(crate) fn grid_font(&self) -> Font {
        if self.mono_grid {
            style::MONO
        } else {
            style::SANS
        }
    }

    pub(super) fn resize_panes(&mut self, e: pane_grid::ResizeEvent) -> Task<Message> {
        // The bar above a tab needs room for the name and the mode.
        let beside = matches!(self.panes.layout(),
            pane_grid::Node::Split { id, .. } if *id == e.split);
        let ratio = if beside {
            e.ratio.min(NAVIGATOR_MAX)
        } else {
            e.ratio
        };
        self.panes.resize(e.split, ratio);
        Task::none()
    }

    pub fn view(&self) -> Element<'_, Message> {
        ui::view(self)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            window::close_requests().map(|_| Message::CloseRequested),
            event::listen_with(shortcut),
        ];
        #[cfg(target_os = "macos")]
        subs.push(Subscription::run(crate::platform::quit_requests).map(Message::QuitRequested));
        subs.extend(self.updates.subscription());
        let waiting = self.is_busy() || !self.toasts.is_empty();
        if self.motion.enabled && (waiting || self.motion.now < self.animate_until) {
            // Draw every frame while something moves.
            subs.push(window::frames().map(Message::Frame));
        } else if waiting {
            // Still update elapsed times and expire toasts, just less often.
            subs.push(iced::time::every(Duration::from_millis(200)).map(Message::Frame));
        }
        Subscription::batch(subs)
    }

    /// Something is waiting for the worker (spinners need frames).
    pub(super) fn is_busy(&self) -> bool {
        self.tabs.iter().any(|t| t.kind.is_busy())
            || self.conns.values().any(ConnState::is_busy)
            || self
                .dialog
                .as_ref()
                .is_some_and(|d| matches!(d.test, TestState::Running))
            || self.updates.is_busy()
            || self.completion.as_ref().is_some_and(|c| c.loading)
            || self.finishing_export()
    }

    /// Keeps frames coming for a one-shot animation of `ms` milliseconds.
    pub(super) fn animate(&mut self, ms: u64) {
        let until = self.motion.now + Duration::from_millis(ms);
        self.animate_until = self.animate_until.max(until);
    }

    pub(super) fn toast(
        &mut self,
        kind: ToastKind,
        title: impl Into<String>,
        body: impl Into<String>,
    ) {
        let ttl = match kind {
            ToastKind::Error => Duration::from_secs(8),
            _ => Duration::from_millis(3500),
        };
        let (title, body, height) = ui::toasts::fitted(kind, title.into(), body.into());
        self.toasts.push(Toast {
            id: self.next_toast_id,
            kind,
            title,
            body,
            height,
            born: self.motion.now,
            ttl,
            closing: None,
        });
        self.next_toast_id += 1;
        // Too many: let the oldest one leave.
        let open: Vec<usize> = (0..self.toasts.len())
            .filter(|&i| self.toasts[i].closing.is_none())
            .collect();
        if open.len() > MAX_TOASTS {
            self.toasts[open[0]].closing = Some(self.motion.now);
        }
    }

    /// Starts the exit of expired toasts and drops the ones that are gone.
    pub(super) fn expire_toasts(&mut self) {
        let now = self.motion.now;
        for t in &mut self.toasts {
            if t.closing.is_none() && now.saturating_duration_since(t.born) >= t.ttl {
                t.closing = Some(now);
            }
        }
        let exit = Duration::from_millis(TOAST_EXIT_MS);
        let animated = self.motion.enabled;
        self.toasts.retain(|t| match t.closing {
            Some(c) => animated && now.saturating_duration_since(c) < exit,
            None => true,
        });
    }

    /// A long line is cut. What must be seen of it does not go at its end: for
    /// that there is [`log_line`].
    pub(super) fn log(&mut self, msg: impl AsRef<str>) {
        self.log_cut(log_line("", msg.as_ref(), ""));
    }

    /// Logs a line about a tab, with its name before it. Nothing when it is closed.
    pub(super) fn log_in(&mut self, tab: TabId, what: &str) {
        if let Some(label) = self.tab(tab).map(|t| self.tab_label(t)) {
            self.log(format!("[{label}] {what}"));
        }
    }

    /// Logs what [`log_line`] made.
    pub(super) fn log_cut(&mut self, line: String) {
        self.log_at = Some(self.motion.now);
        self.animate(1500);
        self.log.push(line);
        self.log_view.logged += 1;
        if self.log.len() > MAX_LOG {
            self.log.remove(0);
        }
    }

    pub(super) fn log_scrolled(&mut self, from_end: f32) -> Task<Message> {
        self.log_view.from_end = from_end;
        Task::none()
    }

    pub(super) fn log_select(&mut self, select: LogSelect) -> Task<Message> {
        let lines = numbered(self);
        let mut selection = self.log_view.selection;
        let mut scroll = None;
        match (select, &mut selection) {
            (LogSelect::Leave, _) => selection = None,
            (LogSelect::Press(at, Unit::Character), Some(old)) if self.modifiers.shift() => {
                old.extend(lines, at);
            }
            (LogSelect::Press(at, unit), _) => {
                selection = Some(Selection::new(lines, at, unit));
                self.completion = None;
            }
            (LogSelect::Drag(to, from_end), Some(selection)) => {
                selection.extend(lines, to);
                scroll = from_end;
            }
            (LogSelect::Drag(..), None) => {}
        }
        self.log_view.selection = selection;
        let Some(from_end) = scroll else {
            return Task::none();
        };
        self.log_view.from_end = from_end;
        let y = Some(from_end);
        operation::scroll_to(log::scroll_id(), AbsoluteOffset { x: None, y })
    }

    /// What is selected in the log, when that was clicked last.
    pub(super) fn selected_in_log(&self) -> Option<String> {
        let text = self.log_view.selection?.text(numbered(self));
        (!text.is_empty()).then_some(text)
    }

    pub(super) fn open_menu(&mut self, menu: Menu, at: Point) {
        self.menu = Some(OpenMenu {
            menu,
            at,
            opened: self.motion.now,
            focus: false,
            submenu: None,
            over: None,
            resting: None,
        });
        self.animate(200);
    }

    pub(super) fn copy(&mut self, text: String, what: &str) -> Task<Message> {
        self.copied_elsewhere();
        self.copied_to_clipboard(what, text.chars().count());
        iced::clipboard::write(text)
    }

    pub(super) fn copied_to_clipboard(&mut self, what: &str, chars: usize) {
        self.toast(
            ToastKind::Info,
            "Copied to clipboard",
            format!("{what} · {chars} characters"),
        );
    }

    /// Quits, after asking about saved queries with changes and open transactions.
    pub(super) fn request_quit(&mut self) -> Task<Message> {
        if self.quitting || self.ask_before_discard(PendingDiscard::Quit) {
            return Task::none();
        }
        self.quit()
    }

    /// Like the close button, but Datadam may be hidden, minimized or behind
    /// other windows, where nobody would see the question, or what it waits for.
    pub(super) fn system_quit(&mut self, logout: Option<Logout>) -> Task<Message> {
        if logout.is_some() {
            self.logout = logout;
        }
        let quit = self.request_quit();
        if !self.is_asked_before(PendingDiscard::Quit) && !self.finishing_export() {
            return quit;
        }
        crate::platform::come_forward();
        window::latest().and_then(|id| window::minimize(id, false))
    }

    /// Cancels a waiting logout once nothing here leads to quitting any more,
    /// however the question went away.
    pub(super) fn release_logout(&mut self) {
        if !self.quitting
            && !self.is_asked_before(PendingDiscard::Quit)
            && let Some(logout) = self.logout.take()
        {
            logout.answer(false);
        }
    }

    /// Quits, once what has to finish first has done so.
    pub(super) fn quit(&mut self) -> Task<Message> {
        // Once is enough: everything is closed only once.
        if self.quitting {
            return Task::none();
        }
        self.quitting = true;
        // A download must not go on to an install while quitting waits.
        self.updates.updater.cancel();
        self.leave(Leaving::Quit)
    }

    /// The end. For a logout macOS ends the app itself: that is how it knows
    /// that it can go on.
    pub(super) fn exit(&mut self) -> Task<Message> {
        match self.logout.take() {
            Some(logout) => {
                logout.answer(true);
                Task::none()
            }
            None => iced::exit(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_behind_a_long_text_stays_in_its_line() {
        assert_eq!(
            log_line("[a] ", "SELECT 1", " · 3 rows"),
            "[a] SELECT 1 · 3 rows"
        );
        let line = log_line("[a] ", &"é".repeat(5_000), " · 3 rows");
        let start = format!("[a] {}", "é".repeat(LOG_LINE - 4 - 9));
        assert_eq!(line, format!("{start}… (5,000 characters) · 3 rows"));
        // Even when that is what is long.
        let line = log_line(&"a".repeat(3_000), "SELECT 1", "");
        assert_eq!(
            line,
            format!("{}… (3,008 characters)", "a".repeat(LOG_LINE))
        );
    }
}
