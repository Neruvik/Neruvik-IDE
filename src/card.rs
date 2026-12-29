//! A surface for one thing among others, such as a project or a task. A person can press it as a
//! whole, or use the controls in it.

use egui::{
    Color32, Frame, Id, InnerResponse, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui,
    WidgetInfo,
};

use crate::button::focus_ring;
use crate::pal;
use crate::theme::{card, radius};

#[derive(Clone, Copy)]
#[must_use = "a card is only drawn by `show`, `press` or `paint`"]
pub(crate) struct Card {
    padding: i8,
    selected: Option<bool>,
    problem: bool,
}

impl Card {
    pub(crate) fn new() -> Self {
        Self {
            padding: card::PADDING,
            selected: None,
            problem: false,
        }
    }

    /// For a panel or a list, with less room around the content.
    pub(crate) fn dense(mut self) -> Self {
        self.padding = card::DENSE;
        self
    }

    /// The content reaches the edges, such as rows with lines between them.
    pub(crate) fn flush(mut self) -> Self {
        self.padding = 0;
        self
    }

    /// One card of several can be chosen, and this one is or is not.
    pub(crate) fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// Something in it does not work. Its text says what.
    pub(crate) fn problem(mut self, problem: bool) -> Self {
        self.problem = problem;
        self
    }

    fn colors(self, hovered: bool) -> (Color32, Color32) {
        let selected = self.selected == Some(true);
        let fill = if selected {
            pal().active
        } else if hovered {
            pal().hover
        } else {
            pal().card
        };
        let line = if self.problem {
            pal().error
        } else if selected {
            pal().accent
        } else if hovered {
            pal().accent_line
        } else {
            pal().line
        };
        (fill, line)
    }

    /// The card as a frame, as wide as its content.
    pub(crate) fn frame(self) -> Frame {
        let (fill, line) = self.colors(false);
        Frame::new()
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, line))
            .corner_radius(radius::CONTROL)
            .inner_margin(self.padding)
    }

    /// Draws it with its content, as wide as the room there is.
    pub(crate) fn show<R>(self, ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> R) -> R {
        let show = |ui: &mut Ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        };
        self.frame().show(ui, show).inner
    }

    /// Draws a card that a person presses as a whole. A screen reader says `name`. There are no
    /// other controls in it.
    pub(crate) fn press<R>(
        self,
        ui: &mut Ui,
        name: &str,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        let behind = ui.painter().add(Shape::Noop);
        let around = Frame::new().inner_margin(self.padding + 1);
        let shown = around.show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui)
        });
        let id: Id = shown.response.id.with("card");
        let response = ui.interact(shown.response.rect, id, Sense::click());
        self.describe(ui, &response, name);
        ui.painter()
            .set(behind, self.shape(response.rect, response.hovered()));
        focus_ring(ui, &response, radius::CONTROL);
        InnerResponse::new(shown.inner, response)
    }

    /// Draws the empty card of `response`, whose content is laid out by hand.
    pub(crate) fn paint(self, ui: &Ui, response: &Response) {
        ui.painter()
            .add(self.shape(response.rect, response.hovered()));
        focus_ring(ui, response, radius::CONTROL);
    }

    /// Says to a screen reader what the card is, and whether it is chosen.
    pub(crate) fn describe(self, ui: &Ui, response: &Response, name: &str) {
        let enabled = ui.is_enabled();
        response.widget_info(|| match self.selected {
            Some(selected) => WidgetInfo::selected(Role::Button, enabled, selected, name),
            None => WidgetInfo::labeled(Role::Button, enabled, name),
        });
    }

    /// The surface alone, for what is no control.
    pub(crate) fn shape(self, rect: Rect, hovered: bool) -> Shape {
        let (fill, line) = self.colors(hovered);
        let line = Stroke::new(1.0_f32, line);
        egui::epaint::RectShape::new(rect, radius::CONTROL, fill, line, StrokeKind::Inside).into()
    }
}

#[cfg(test)]
mod tests;
