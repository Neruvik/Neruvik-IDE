//! The top of a panel: its title and its actions, with room for a choice between them. The button that
//! hides the panel is always the last.

use crate::badge::Badge;
use crate::pal;
use crate::theme::{panel, text};
use crate::ui::parts;
use egui::{Align, Layout, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

#[must_use = "a header is only drawn by `show`"]
pub(crate) struct PanelHeader<'a> {
    title: &'a str,
    count: Option<usize>,
    inset: f32,
}

impl<'a> PanelHeader<'a> {
    pub(crate) fn new(title: &'a str) -> Self {
        Self {
            title,
            count: None,
            inset: 0.0,
        }
    }

    /// How many things are in the panel, beside its title.
    pub(crate) fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }

    /// The panel keeps this much room at the sides of its content, which the header does not have.
    pub(crate) fn inset(mut self, inset: f32) -> Self {
        self.inset = inset;
        self
    }

    /// Draws it across the panel. `actions` are laid out from the right, so the one that hides the
    /// panel comes first. The room between the title and them is given back, for a choice such as
    /// which agent answers.
    pub(crate) fn show<R>(self, ui: &mut Ui, actions: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
        let size = vec2(ui.available_width(), panel::HEADER);
        let (place, _) = ui.allocate_exact_size(size, Sense::hover());
        let rect = place.expand2(vec2(self.inset, 0.0));
        let inner = |left: f32, right: f32| {
            Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom()))
        };
        let end = rect.right() - panel::BUTTON_EDGE;
        let left = rect.left() + panel::TITLE;
        let builder = UiBuilder::new()
            .id_salt("actions")
            .max_rect(inner(left, end))
            .layout(Layout::right_to_left(Align::Center));
        let mut part = ui.new_child(builder);
        part.spacing_mut().item_spacing.x = 0.0;
        let shown = actions(&mut part);
        let end = part.min_rect().left().min(end) - panel::GAP;

        // Painted: the panel around it has the same name for a screen reader.
        let format = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
        let title = parts::text(ui, self.title, format, end - left);
        let middle = rect.center().y;
        parts::paint_text(ui, &title, left, middle);
        let mut after = left + title.size().x + panel::GAP;
        if let Some(count) = self.count {
            let count = Badge::count(count.to_string(), false).lay_out(ui.painter());
            if after + count.width() <= end {
                after = count.paint(ui.painter(), after, middle).right() + panel::GAP;
            }
        }
        let line = Stroke::new(1.0_f32, pal().line);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        (shown, inner(after.min(end), end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::button::IconButton;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    #[test]
    fn it_is_as_wide_as_the_panel_and_the_button_that_hides_is_last() {
        let page = |ui: &mut Ui, height: &mut f32| {
            crate::theme::apply(ui.ctx(), "material");
            ui.set_max_width(200.0);
            let top = ui.cursor().top();
            let header = PanelHeader::new("A title that is much longer than the panel");
            header.inset(8.0).show(ui, |ui| {
                ui.add(IconButton::close("Hide"));
                ui.add(IconButton::new(
                    crate::ui::menu_icons::MenuIcon::Plus,
                    "New",
                ));
            });
            *height = ui.min_rect().bottom() - top;
        };
        let mut harness = Harness::new_ui_state(page, 0.0);
        harness.run_steps(3);
        let rect = |name| harness.get_by_label(name).rect();
        assert!((*harness.state() - panel::HEADER).abs() < 0.1);
        assert!(rect("New").right() <= rect("Hide").left());
        // From 8 on, 200 wide, and 8 more of the panel at the right.
        assert!((rect("Hide").right() - (216.0 - panel::BUTTON_EDGE)).abs() < 0.1);
    }
}
