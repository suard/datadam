//! Back and forward, with the buttons on the side of the mouse: through the
//! rows of the peek window, and through the tabs and the filters of data tabs.

use super::*;

const MAX_PLACES: usize = 100;

/// What the user was looking at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    tab: TabId,
    /// The filter the rows were loaded with (data tabs).
    filter: Option<String>,
}

#[derive(Default)]
pub(super) struct History {
    back: Vec<Place>,
    forward: Vec<Place>,
}

impl History {
    /// The user left `place` for a new one, so there is no way forward anymore.
    fn left(&mut self, place: Place) {
        self.forward.clear();
        self.back.push(place);
        if self.back.len() > MAX_PLACES {
            self.back.remove(0);
        }
    }

    fn side(&mut self, forward: bool) -> &mut Vec<Place> {
        if forward {
            &mut self.forward
        } else {
            &mut self.back
        }
    }
}

impl App {
    pub(super) fn whereabouts(&self) -> Option<Place> {
        let tab = self.tab(self.active_tab?)?;
        let filter = match &tab.kind {
            TabKind::Data(d) => Some(d.loaded_filter.clone()),
            _ => None,
        };
        Some(Place {
            tab: tab.id,
            filter,
        })
    }

    /// Remembers `before` when the user is somewhere else now. A closed tab is
    /// not a place to go back to.
    pub(super) fn remember(&mut self, before: Option<Place>) {
        if let Some(before) = before
            && self.tab(before.tab).is_some()
            && self.whereabouts().as_ref() != Some(&before)
        {
            self.history.left(before);
        }
    }

    /// The back or forward button of the mouse.
    pub(super) fn navigate(&mut self, forward: bool) -> Task<Message> {
        if self.modal_open() {
            return Task::none();
        }
        self.menu = None;
        if let Some(peek) = &mut self.fk_peek {
            if forward {
                peek.forward();
            } else if !peek.back() {
                // Back from the first row is back to the table.
                self.fk_peek = None;
            }
            return Task::none();
        }
        let Some(here) = self.whereabouts() else {
            return Task::none();
        };
        while let Some(place) = self.history.side(forward).pop() {
            // Closing tabs can leave places that are gone, or lead to here.
            let Some(tab) = self.tab(place.tab).filter(|_| place != here) else {
                continue;
            };
            let refilter = match (&tab.kind, &place.filter) {
                (TabKind::Data(d), Some(filter)) if d.loaded_filter != *filter => {
                    if d.query.running {
                        // It can't load other rows now: stay, and keep the way.
                        self.history.side(forward).push(place);
                        return Task::none();
                    }
                    true
                }
                _ => false,
            };
            self.history.side(!forward).push(here);
            self.handle_action(Action::ActivateTab(place.tab));
            if refilter
                && let Some(filter) = place.filter
                && let Some(Tab {
                    kind: TabKind::Data(d),
                    ..
                }) = self.tab_mut(place.tab)
            {
                d.filter.set(&filter);
                self.handle_action(Action::ReloadData(place.tab));
            }
            break;
        }
        Task::none()
    }
}
