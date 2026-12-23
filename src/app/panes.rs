//! The panes and the open files together: splitting, moving the focus and closing.

use crate::panes::{self, Direction, Drop, Layout, PaneId, Panes};
use crate::ui::editor::Place;
use crate::{App, Document};
use std::path::Path;

impl App {
    pub(crate) fn tab_of(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.relative == path)
    }

    /// The tabs of a pane, in their order.
    pub(crate) fn strip(&self, pane: PaneId) -> Vec<usize> {
        let Some(pane) = self.panes.get(pane) else {
            return Vec::new();
        };
        (0..self.tabs.len())
            .filter(|index| pane.has(&self.tabs[*index].relative))
            .collect()
    }

    /// Brings the panes up to date with the open files and the active one, which much of
    /// the app changes without knowing about panes.
    pub(crate) fn sync_panes(&mut self) {
        let tabs = &self.tabs;
        self.panes
            .keep(|path| tabs.iter().any(|tab| tab.relative == path));
        for tab in tabs {
            self.panes.add(&tab.relative);
        }
        if let Some(tab) = self.active.and_then(|index| tabs.get(index)) {
            self.panes.follow(&tab.relative);
        }
        self.panes.close_empty();
        let panes = &self.panes;
        for tab in &mut self.tabs {
            let Document { view, relative, .. } = tab;
            view.keep_places(|place| has_place(panes, relative, place));
        }
    }

    /// Whether the view of a tab in this place is still there to be shown again.
    pub(crate) fn has_place(&self, index: usize, place: Place) -> bool {
        has_place(&self.panes, &self.tabs[index].relative, place)
    }

    pub(crate) fn restore_panes(&mut self, layout: Layout) {
        let tabs = &self.tabs;
        self.panes = Panes::restored(layout, |path| tabs.iter().any(|tab| tab.relative == path));
        if let Some(index) = self.panes.front().and_then(|path| self.tab_of(path)) {
            self.active = Some(index);
        }
        self.sync_panes();
    }

    /// Splits the pane with the focus. The new pane shows the same file, at the same caret.
    pub(crate) fn split_pane(&mut self, direction: Direction) {
        let Some(index) = self.active.filter(|_| self.panes_shown()) else {
            return;
        };
        self.sync_panes();
        let pane = self.panes.focused();
        let drawn = self.pane_rects.iter().find(|(id, _)| *id == pane);
        if drawn.is_some_and(|(_, rect)| !panes::has_room(*rect, direction)) {
            self.status = t!("panes.no_room").into_owned();
            return;
        }
        self.panes.split(direction);
        let tab = &mut self.tabs[index];
        if tab.pending_destination().is_none() {
            tab.jump_to(tab.view.cursor);
        }
        self.pane_focused();
        self.persist_session();
    }

    /// Moves a tab dragged out of the pane `from` to where it was dropped. The only tab of a
    /// pane dropped at its side stays there too, as when the pane is split.
    pub(crate) fn drop_tab(&mut self, index: usize, from: PaneId, target: Drop) {
        self.sync_panes();
        let path = self.tabs[index].relative.clone();
        let new = match target {
            Drop::Into(pane) => {
                let new = !self.panes.get(pane).is_some_and(|pane| pane.has(&path));
                self.panes.focus(pane);
                self.panes.show(&path);
                new
            }
            Drop::Beside(pane, side) => {
                self.panes.split_at(pane, side, Some(&path));
                true
            }
        };
        let only = self.strip(from).len() == 1;
        let stays = match target {
            Drop::Into(pane) => pane == from,
            Drop::Beside(pane, _) => pane == from && only,
        };
        if !stays {
            self.take_from_pane(from, index);
            self.panes.close_empty();
        }
        let tab = &mut self.tabs[index];
        if new && tab.pending_destination().is_none() {
            tab.jump_to(tab.view.cursor);
        }
        self.pane_focused();
        self.persist_session();
    }

    /// Gives the focus to a pane: commands act on the file in front of it from now on.
    pub(crate) fn focus_pane(&mut self, pane: PaneId) {
        self.sync_panes();
        if self.panes.focused() == pane {
            return;
        }
        self.panes.focus(pane);
        self.pane_focused();
        self.persist_session();
    }

    /// The next pane, or the previous one.
    pub(crate) fn step_pane(&mut self, forward: bool) {
        if self.panes_shown() {
            self.focus_pane(self.panes.step(forward));
        }
    }

    /// Closes a pane; its tabs go to the one beside it, so nothing is lost.
    pub(crate) fn close_pane(&mut self, pane: PaneId) {
        self.sync_panes();
        let focused = self.panes.focused();
        self.panes.close(pane);
        if self.panes.focused() != focused {
            self.pane_focused();
        }
        self.persist_session();
    }

    /// Takes a tab out of one pane, while another one has the file too.
    pub(crate) fn leave_pane(&mut self, pane: PaneId, index: usize) {
        let focused =
            (pane == self.panes.focused()).then(|| self.panes.front().map(Path::to_path_buf));
        self.take_from_pane(pane, index);
        self.panes.close_empty();
        if focused.is_some_and(|front| {
            self.panes.focused() != pane || self.panes.front() != front.as_deref()
        }) {
            self.pane_focused();
        }
        self.persist_session();
    }

    /// Takes the tab of a file that is closing out of every pane.
    pub(crate) fn leave_all_panes(&mut self, index: usize) {
        let panes: Vec<PaneId> = self.panes.all().iter().map(|pane| pane.id()).collect();
        for pane in panes {
            self.take_from_pane(pane, index);
        }
        let focused = self.panes.focused();
        self.panes.close_empty();
        if self.panes.focused() != focused {
            self.find.open = false;
            self.focus_editor = true;
        }
    }

    /// Takes a tab out of a pane. The next tab comes to the front in its place, or the one
    /// before the last.
    fn take_from_pane(&mut self, pane: PaneId, index: usize) {
        let strip = self.strip(pane);
        let Some(at) = strip.iter().position(|tab| *tab == index) else {
            return;
        };
        let next = strip
            .get(at + 1)
            .or_else(|| strip.get(at.checked_sub(1)?))
            .map(|next| self.tabs[*next].relative.as_path());
        if let Some(pane) = self.panes.get_mut(pane) {
            pane.remove(&self.tabs[index].relative, next);
        }
    }

    /// The focus came to another pane, or its front changed: the file there becomes the
    /// active one and its editor gets the keyboard.
    fn pane_focused(&mut self) {
        self.find.open = false;
        self.focus_editor = true;
        let Some(index) = self.panes.front().and_then(|path| self.tab_of(path)) else {
            return;
        };
        self.view_clock += 1;
        self.tabs[index].viewed = self.view_clock;
        if self.active == Some(index) {
            // The same file: what was open at the caret of the other view ends.
            self.reset_suggestions();
        } else {
            self.activate(index);
        }
    }

    /// Whether the panes are on screen, and not a tool or a message in their place.
    pub(crate) fn panes_shown(&self) -> bool {
        self.tool.is_none() && self.open_problem.is_none() && self.active.is_some()
    }
}

fn has_place(panes: &Panes, path: &Path, place: Place) -> bool {
    match place {
        Place::Tab(pane) => panes.get(pane).is_some_and(|pane| pane.has(path)),
        Place::Compare => true,
    }
}
