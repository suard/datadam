//! The strip under the menu bar that tells about a new version of Datadam,
//! and the Help menu.

use iced::widget::{button, column, container, progress_bar, row, scrollable, space, text};
use iced::{Alignment, Element, Fill};

use super::menus::Item;
use super::style;
use crate::app::updates::UpdateMessage;
use crate::app::{App, Message};
use crate::version;
use datadam_core::domain::update::RELEASES_URL;
use datadam_core::domain::{Blocked, Release};
use datadam_core::usecase::update::State;

/// How high the unfolded notes get before they scroll.
const NOTES_HEIGHT: f32 = 200.0;

/// Always in the layout, with height 0 when there is nothing to say: widget
/// state goes by position, so a strip that comes or goes would reset the panes.
pub fn strip(app: &App) -> Element<'_, Message> {
    let updates = &app.updates;
    let updater = &updates.updater;
    let content = if updater.notice() { notice(app) } else { None };
    let Some((line, notes)) = content else {
        // Empty, not `height(0)`: a column leaves out what has a fixed size of 0.
        return container(space()).into();
    };
    let mut body = column![line].spacing(6);
    if let State::Preparing {
        release, progress, ..
    } = updater.state()
    {
        body = body.push(
            progress_bar(0.0..=release.size as f32, progress.done() as f32)
                .girth(6)
                .style(style::notice_progress),
        );
    }
    if let Some(release) = notes.filter(|_| updates.notes) {
        body = body
            .push(
                container(scrollable(text(&release.notes).width(Fill)).width(Fill))
                    .max_height(NOTES_HEIGHT),
            )
            .push(
                text("After an update macOS may ask for your keychain password once.")
                    .size(style::size::SMALL)
                    .style(style::notice_small_print),
            );
    }
    let failed = matches!(updater.state(), State::Failed { .. });
    column![
        container(space().height(1))
            .width(Fill)
            .style(style::notice_line(failed)),
        container(body)
            .padding([6, 10])
            .width(Fill)
            .style(style::notice(failed)),
    ]
    .into()
}

/// The text with its buttons, and the release whose notes can be unfolded.
fn notice(app: &App) -> Option<(Element<'_, Message>, Option<&Release>)> {
    let updater = &app.updates.updater;
    let primary = |label, message: Option<UpdateMessage>| {
        button(label)
            .style(style::primary)
            .on_press_maybe(message.map(Message::Update))
    };
    let other = |label, message| button(label).style(style::notice_button).on_press(message);
    let whats_new = || other("What's new", Message::Update(UpdateMessage::ToggleNotes));
    let later = || other("Later", Message::Update(UpdateMessage::Dismiss));
    let restart = || {
        let ready = !app.updates.relaunching;
        primary("Restart now", ready.then_some(UpdateMessage::Restart))
    };
    let (line, buttons, notes) = match updater.state() {
        State::Idle | State::Checking { .. } => return None,
        State::Available(release) => {
            let found = format!("Datadam {} is available", release.version);
            let (line, buttons) = match updater.blocked() {
                Some(Blocked::NotWritable(folder)) => {
                    let link = Message::Copy(RELEASES_URL.into(), "Link to the releases".into());
                    (
                        format!(
                            "{found}, but you may not change {folder}. Download it from the \
                             releases page."
                        ),
                        vec![whats_new(), other("Copy link", link), later()],
                    )
                }
                Some(blocked) => (format!("{found}. {blocked}."), vec![whats_new(), later()]),
                None => {
                    let update = primary("Update", Some(UpdateMessage::Update));
                    (found, vec![whats_new(), update, later()])
                }
            };
            (line, buttons, Some(release))
        }
        State::Preparing {
            release, progress, ..
        } => {
            let mb = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
            let line = format!(
                "Downloading Datadam {}… {:.1} of {:.1} MB",
                release.version,
                mb(progress.done()),
                mb(release.size)
            );
            let cancel = (!progress.is_cancelled()).then_some(UpdateMessage::Cancel);
            let cancel = primary("Cancel", cancel).style(style::notice_button);
            (line, vec![cancel], None)
        }
        State::Installing { release, .. } => (
            format!("Installing Datadam {}…", release.version),
            vec![],
            None,
        ),
        State::Staged(release) => (
            format!(
                "Datadam {} is ready. It is installed when you quit.",
                release.version
            ),
            vec![whats_new(), restart(), later()],
            Some(release),
        ),
        State::Installed(version) => (
            format!("Datadam {version} is installed. Restart to use it."),
            vec![restart(), later()],
            None,
        ),
        State::Failed {
            installed, error, ..
        } => {
            let reason = error.to_string();
            let line = format!(
                "Updating failed: {}. You can keep using this version.",
                reason.trim_end_matches('.')
            );
            let again = match installed {
                Some(_) => restart(),
                None => primary("Try again", Some(UpdateMessage::Update)),
            };
            (line, vec![again, later()], None)
        }
    };
    let line = row![text(line).width(Fill)]
        .extend(buttons.into_iter().map(Element::from))
        .spacing(8)
        .align_y(Alignment::Center);
    Some((line.into(), notes))
}

pub(super) fn help_menu(app: &App) -> Vec<Item> {
    let updater = &app.updates.updater;
    let settings = updater.settings();
    let blocked = updater.blocked().filter(|b| !b.allows_check());
    let on = blocked.is_none();
    let setting = |label: &str, checked: bool, message: UpdateMessage| {
        Item::Check(
            label.into(),
            checked,
            on.then_some(Message::Update(message)),
        )
    };
    let checking = matches!(updater.state(), State::Checking { .. });
    let mut items = vec![
        Item::Entry(
            "Check for updates…".into(),
            (on && !checking).then_some(Message::Update(UpdateMessage::CheckNow)),
        ),
        setting(
            "Check automatically",
            settings.check_updates,
            UpdateMessage::SetCheck(!settings.check_updates),
        ),
        setting(
            "Update automatically",
            settings.auto_update,
            UpdateMessage::SetAuto(!settings.auto_update),
        ),
    ];
    if let Some(blocked) = blocked {
        items.push(Item::Entry(blocked.to_string(), None));
    }
    items.push(Item::Separator);
    // Without the file there is nothing to do about it, so nothing to tell.
    if app.has_licenses {
        items.push(Item::Entry("Licenses".into(), Some(Message::OpenLicenses)));
    }
    items.push(Item::Entry(format!("Datadam {}", version()), None));
    items
}
