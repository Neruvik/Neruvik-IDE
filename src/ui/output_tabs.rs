//! The tabs of the panels that share a place at the bottom: the history with the branches, and the
//! results.

use crate::tabs::{Shown, Tab, TabStrip};
use crate::tool_windows::{Panel, RESULTS, tabs_of};
use crate::{App, Dock, Ui};

impl App {
    /// Draws the tabs of the panel that `front` shares with others, and shows the one that was
    /// clicked. Gives the shown tab.
    pub(super) fn dock_tabs(&mut self, ui: &mut Ui, front: Dock) -> Shown<Dock> {
        let docks = tabs_of(front.into()).iter().copied().filter_map(dock_of);
        let (name, views) = if tabs_of(RESULTS).contains(&front.into()) {
            // The one in front stays, even with nothing in it.
            let there = self.result_docks();
            let docks = docks.filter(|dock| *dock == front || there.contains(dock));
            (t!("dock.tab.results"), docks.collect::<Vec<_>>())
        } else {
            (t!("dock.tab.history"), docks.collect())
        };
        let tabs = views.into_iter();
        let tabs = tabs.map(|view| Tab::new(view, super::dock::dock_title(view)).about(view));
        let mut shown = front;
        let strip = TabStrip::new(name, tabs).show(ui, &mut shown);
        if strip.pressed {
            self.show_panel(shown.into());
        }
        strip
    }
}

fn dock_of(panel: Panel) -> Option<Dock> {
    match panel {
        Panel::Dock(dock) => Some(dock),
        _ => None,
    }
}
