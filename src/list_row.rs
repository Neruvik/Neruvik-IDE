//! The row of a list or a tree: its height, its surface in every state, and its name for a screen
//! reader. What is on it is laid out by the list.

use egui::{Color32, FontId, Rect, Response, Role, Sense, Ui, WidgetInfo, vec2};

use crate::button::focus_ring_in;
use crate::chrome::text_cell;
use crate::pal;
use crate::theme::{radius, row};

#[derive(Clone, Copy)]
#[must_use = "a row is only drawn by `show` or `surface`"]
pub(crate) struct ListRow {
    selected: Option<bool>,
    marked: bool,
    quiet: bool,
    expanded: Option<bool>,
    height: f32,
    sense: Sense,
}

impl ListRow {
    /// A row of a tree or another dense list, which can be pressed.
    pub(crate) fn new() -> Self {
        Self {
            selected: None,
            marked: false,
            quiet: false,
            expanded: None,
            height: row::DENSE,
            sense: Sense::click(),
        }
    }

    /// One of [`row::DENSE`], [`row::NORMAL`] and [`row::TALL`].
    pub(crate) fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// One row of the list is chosen, and this one is or is not.
    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// It is picked beside the chosen one, or chosen in a panel without the focus.
    pub(crate) fn marked(mut self, marked: bool) -> Self {
        self.marked = marked;
        self
    }

    /// Its text is muted: there is less to do with it than with the others.
    pub(crate) fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    /// It is a branch of a tree that is open or closed.
    pub(crate) fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    /// For a row that can be dragged too, or one that Tab passes by.
    pub(crate) fn sense(mut self, sense: Sense) -> Self {
        self.sense = sense;
        self
    }

    /// The color of its text.
    pub(crate) fn ink(self) -> Color32 {
        if self.selected == Some(true) {
            pal().active_ink
        } else if self.quiet {
            pal().muted
        } else {
            pal().ink
        }
    }

    /// Takes the room of the row and draws its surface. A screen reader says `name`.
    pub(crate) fn show(self, ui: &mut Ui, name: &str) -> (Rect, Response) {
        let size = vec2(ui.available_width(), self.height);
        let (rect, response) = ui.allocate_exact_size(size, self.sense);
        self.describe(ui, &response, name);
        self.surface(ui, &response);
        (rect, response)
    }

    /// Draws a row with one line of text, cut where it does not fit and whole in the tooltip.
    pub(crate) fn line(self, ui: &mut Ui, text: &str, font: FontId, left: f32) -> Response {
        let (rect, response) = self.show(ui, text);
        let room = (rect.left() + left, rect.width() - left - row::PADDING);
        if text_cell(ui, rect, room, (text, font, self.ink())) {
            response.on_hover_text(text)
        } else {
            response
        }
    }

    /// Says to a screen reader what the row is, and what state it is in.
    pub(crate) fn describe(self, ui: &Ui, response: &Response, name: &str) {
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.selected {
            Some(selected) => WidgetInfo::selected(Role::Button, enabled, selected, name),
            None => WidgetInfo::labeled(Role::Button, enabled, name),
        });
        if let Some(expanded) = self.expanded {
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_expanded(expanded));
        }
    }

    /// Draws only the surface of a row that takes its room and names itself.
    pub(crate) fn surface(self, ui: &Ui, response: &Response) {
        let rect = response.rect;
        self.fill(ui, rect, response.hovered());
        focus_ring_in(ui, response, rect.shrink(1.0), radius::SMALL);
    }

    /// Draws only the fill, for a row with several targets, of which any can be hovered.
    pub(crate) fn fill(self, ui: &Ui, rect: Rect, hovered: bool) {
        let fill = if self.selected == Some(true) {
            pal().active
        } else if self.marked {
            pal().soft_line
        } else if hovered {
            pal().hover
        } else {
            return;
        };
        ui.painter().rect_filled(rect, radius::SMALL, fill);
    }
}

#[cfg(test)]
mod tests;
