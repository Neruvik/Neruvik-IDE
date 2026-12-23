//! The panes and the open files together: splitting, moving the focus and closing.

use crate::panes::{self, Direction, Drop, Layout, PaneId, Panes, Side};
use crate::tools::Tool;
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
        if self.tools.is_empty() {
            self.panes.set_tools(None);
        } else if self.panes.tools().is_none() {
            self.panes.set_tools(Some(self.panes.focused()));
        }
        // With a tool in front the active file is one that was in front before.
        let tool = self.tool.is_some() && self.panes.tools() == Some(self.panes.focused());
        if let Some(tab) = self
            .active
            .and_then(|index| tabs.get(index))
            .filter(|_| !tool)
        {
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
        if !self.panes_shown() {
            return;
        }
        self.sync_panes();
        let pane = self.panes.focused();
        let tool = self.tool_focused();
        let index = self.active.filter(|_| tool.is_none());
        if index.is_none() && (tool.is_none() || self.strip(pane).is_empty()) {
            return;
        }
        let drawn = self.pane_rects.iter().find(|(id, _)| *id == pane);
        if drawn.is_some_and(|(_, rect)| !panes::has_room(*rect, direction)) {
            self.status = t!("panes.no_room").into_owned();
            return;
        }
        let Some(index) = index else {
            // A tool is there once: it goes to the new pane, and leaves the files.
            let side = match direction {
                Direction::Right => Side::Right,
                Direction::Down => Side::Down,
            };
            self.panes.split_at(pane, side, None);
            self.panes.set_tools(Some(self.panes.focused()));
            self.pane_focused();
            return;
        };
        self.panes.split(direction);
        let tab = &mut self.tabs[index];
        if tab.pending_destination().is_none() && !self.panes.previewing() {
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
        let preview = self
            .panes
            .get(from)
            .is_some_and(|pane| pane.previews(&path));
        if let Drop::Into(pane) = target
            && self.panes.tools() == Some(pane)
        {
            self.tool = None;
        }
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
        if new && let Some(pane) = self.panes.get_mut(self.panes.focused()) {
            pane.set_preview(&path, preview);
        }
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
        if new && tab.pending_destination().is_none() && !self.panes.previewing() {
            tab.jump_to(tab.view.cursor);
        }
        self.pane_focused();
        self.persist_session();
    }

    /// Moves the tabs of the tools to where one of them was dropped, with that one in front.
    pub(crate) fn drop_tool(&mut self, tool: Tool, from: PaneId, target: Drop) {
        self.sync_panes();
        match target {
            Drop::Into(pane) => self.panes.focus(pane),
            Drop::Beside(pane, _) if pane == from && self.strip(from).is_empty() => return,
            Drop::Beside(pane, side) => self.panes.split_at(pane, side, None),
        }
        self.panes.set_tools(Some(self.panes.focused()));
        self.tool = Some(tool);
        self.panes.close_empty();
        self.pane_focused();
        self.persist_session();
    }

    /// The tool in front of the pane with the focus: commands for files wait then.
    pub(crate) fn tool_focused(&self) -> Option<Tool> {
        let here = self
            .panes
            .tools()
            .is_none_or(|pane| pane == self.panes.focused());
        self.tool.filter(|_| here)
    }

    /// The tools with a tab in this pane.
    pub(crate) fn tools_in(&self, pane: PaneId) -> &[Tool] {
        let here = self.panes.tools().is_none_or(|tools| tools == pane);
        if here { &self.tools } else { &[] }
    }

    /// The tool in front of this pane.
    pub(crate) fn tool_in(&self, pane: PaneId) -> Option<Tool> {
        self.tool.filter(|_| self.panes.tools() == Some(pane))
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
        if self.tool_focused().is_some() {
            self.reset_suggestions();
            return;
        }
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

    /// Whether the panes are on screen, and not a message in their place.
    pub(crate) fn panes_shown(&self) -> bool {
        let any = self.active.is_some() || !self.tools.is_empty();
        any && (self.tool.is_some() || self.open_problem.is_none())
    }
}

fn has_place(panes: &Panes, path: &Path, place: Place) -> bool {
    match place {
        Place::Tab(pane) => panes.get(pane).is_some_and(|pane| pane.has(path)),
        Place::Compare => true,
    }
}
