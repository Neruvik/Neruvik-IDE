//! A row of actions that puts what does not fit into a menu at its end. Nothing is cut, and
//! nothing goes into a second row.

use crate::button::{ActionButton, IconButton};
use crate::menu::{self, Item};
use crate::theme::control;
use crate::tooltip::tooltip;
use crate::ui::menu_icons::MenuIcon;
use crate::ui::menu_list;
use egui::accesskit::Role as Kind;
use egui::{KeyboardShortcut, Rect, Sense, Ui, UiBuilder, pos2, vec2};

/// Between two actions.
const GAP: f32 = 4.0;

/// One thing to do. Its order in the bar is that in the menu.
pub(crate) struct Action<T> {
    value: T,
    label: String,
    hint: String,
    icon: Option<MenuIcon>,
    shortcut: Option<KeyboardShortcut>,
    on: Option<bool>,
    enabled: bool,
    outlined: bool,
    rare: bool,
}

impl<T> Action<T> {
    /// `hint` is the tooltip, and can be empty.
    pub(crate) fn new(value: T, label: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
            hint: hint.into(),
            icon: None,
            shortcut: None,
            on: None,
            enabled: true,
            outlined: false,
            rare: false,
        }
    }

    /// The icon of its entry in the menu.
    pub(crate) fn icon(mut self, icon: MenuIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn shortcut(mut self, shortcut: KeyboardShortcut) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    /// It shows something while it is on. In the menu it has a tick.
    pub(crate) fn toggle(mut self, on: bool) -> Self {
        self.on = Some(on);
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// People press it the most. Add it first, so that it leaves the bar last.
    pub(crate) fn outlined(mut self) -> Self {
        self.outlined = true;
        self
    }

    /// It is only in the menu. Add it after those of the bar.
    pub(crate) fn rare(mut self) -> Self {
        self.rare = true;
        self
    }

    fn button(&self) -> ActionButton {
        let button = match self.on {
            Some(on) => ActionButton::toggle(&self.label, on),
            None if self.outlined => ActionButton::secondary(&self.label),
            None => ActionButton::quiet(&self.label),
        };
        button.toolbar().enabled(self.enabled)
    }

    fn entry(&self, ui: &Ui) -> Item {
        let mut item = Item::new(&self.label);
        if let Some(icon) = self.icon {
            item = item.icon(icon);
        }
        if let Some(on) = self.on {
            item = item.option(on);
        }
        if let Some(shortcut) = self.shortcut {
            item = item.shortcut(menu_list::keys(ui, shortcut));
        }
        item
    }

    fn explain(&self, response: egui::Response) -> egui::Response {
        if self.hint.is_empty() && self.shortcut.is_none() {
            return response;
        }
        let text = if self.hint.is_empty() {
            &self.label
        } else {
            &self.hint
        };
        tooltip(response, text, self.shortcut)
    }
}

#[must_use = "a toolbar is only drawn by `show` or `show_at_end`"]
pub(crate) struct Toolbar<T> {
    name: String,
    actions: Vec<Action<T>>,
}

impl<T: Clone> Toolbar<T> {
    /// `name` says to a screen reader what the actions are about.
    pub(crate) fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            actions: Vec::new(),
        }
    }

    pub(crate) fn action(mut self, action: Action<T>) -> Self {
        self.actions.push(action);
        self
    }

    /// How many actions fit in `room`, and how wide the bar is with them.
    fn fit(&self, ui: &Ui, room: f32) -> (usize, f32) {
        let menu = control::TOOLBAR;
        let widths = self.actions.iter().take_while(|action| !action.rare);
        let widths: Vec<_> = widths
            .map(|action| action.button().width(ui).ceil() + GAP)
            .collect();
        let whole: f32 = widths.iter().sum();
        if widths.len() == self.actions.len() && whole - GAP <= room {
            return (widths.len(), (whole - GAP).max(0.0));
        }
        let mut used = 0.0;
        let fits = widths.iter().take_while(|width| {
            let fits = used + **width + menu <= room;
            if fits {
                used += **width;
            }
            fits
        });
        (fits.count(), used + menu)
    }

    /// Draws it in a row, in as much of `room` as it needs. Returns what was picked.
    pub(crate) fn show(self, ui: &mut Ui, room: f32) -> Option<T> {
        let (count, width) = self.fit(ui, room);
        let size = vec2(width, control::TOOLBAR);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        self.draw(ui, rect, count)
    }

    /// Draws it at the right end of `area` of a bar that is laid out by hand. Returns what was
    /// picked, and where the bar begins.
    pub(crate) fn show_at_end(self, ui: &mut Ui, area: Rect) -> (Option<T>, f32) {
        if self.actions.is_empty() {
            return (None, area.right());
        }
        let (count, width) = self.fit(ui, area.width());
        let size = vec2(width, control::TOOLBAR);
        let corner = pos2(area.right() - width, area.center().y - size.y / 2.0);
        let rect = Rect::from_min_size(corner, size);
        (self.draw(ui, rect, count), rect.left())
    }

    fn draw(self, ui: &mut Ui, rect: Rect, count: usize) -> Option<T> {
        let builder = UiBuilder::new()
            .id_salt(("toolbar", &self.name))
            .max_rect(rect)
            .accessibility_role(Kind::Toolbar);
        let ui = &mut ui.new_child(builder);
        let id = ui.unique_id();
        ui.ctx()
            .accesskit_node_builder(id, |node| node.set_label(self.name.clone()));
        let mut picked = None;
        let mut left = rect.left();
        for (at, action) in self.actions.iter().take(count).enumerate() {
            let button = action.button();
            let size = vec2(button.width(ui).ceil(), control::TOOLBAR);
            let place = Rect::from_min_size(pos2(left, rect.top()), size);
            left = place.right() + GAP;
            let response = action.explain(button.show_at(ui, id.with(at), place));
            if response.clicked() {
                picked = Some(action.value.clone());
            }
        }
        if count == self.actions.len() {
            return picked;
        }
        let place = Rect::from_min_size(pos2(left, rect.top()), vec2(28.0, control::TOOLBAR));
        let more = IconButton::new(MenuIcon::Dots, t!("toolbar.more"));
        let more = more.show_at(ui, id.with("more"), place);
        menu::below(&more).show(|ui| {
            for (at, action) in self.actions.iter().enumerate().skip(count) {
                if action.rare && at > count && !self.actions[at - 1].rare {
                    menu::separator(ui);
                }
                let entry = action.entry(ui);
                let entry = ui.add_enabled(action.enabled, entry);
                let entry = if action.hint.is_empty() {
                    entry
                } else {
                    entry.on_hover_text(&action.hint)
                };
                if entry.clicked() {
                    picked = Some(action.value.clone());
                    ui.close();
                }
            }
        });
        picked
    }
}

#[cfg(test)]
mod tests;
