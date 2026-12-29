//! Something a person added, such as a file in the context of the agent, with a button that takes
//! it away.

use egui::text::{LayoutJob, TextWrapping};
use egui::{FontId, Id, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2};

use crate::button::focus_ring_in;
use crate::pal;
use crate::theme::{chip, control, radius, text};
use crate::ui::menu_icons::{self, MenuIcon};

#[must_use = "a chip is only drawn by `show`"]
pub(crate) struct Chip {
    text: String,
    remove: String,
    hint: Option<String>,
}

impl Chip {
    /// `remove` is the name of the button for a screen reader, and says what it takes away:
    /// "Remove src/lib.rs from the context".
    pub(crate) fn new(text: impl Into<String>, remove: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            remove: remove.into(),
            hint: None,
        }
    }

    /// The tooltip of the button, when it is shorter than its name.
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Draws it, and says whether it was removed.
    pub(crate) fn show(self, ui: &mut Ui) -> bool {
        let around = chip::PADDING + chip::GAP + control::ICON + chip::END;
        let font = FontId::proportional(text::SMALL);
        let mut job = LayoutJob::simple_singleline(self.text.clone(), font, pal().ink);
        job.wrap = TextWrapping {
            // In a wrapping row it goes on the next line before it is cut.
            max_width: (ui.max_rect().width() - around).max(0.0),
            max_rows: 1,
            break_anywhere: true,
            ..TextWrapping::default()
        };
        let galley = ui.painter().layout_job(job);
        let size = vec2(galley.size().x + around, chip::HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(Role::Label, enabled, &self.text));
        let square = Rect::from_min_max(pos2(rect.right() - rect.height(), rect.top()), rect.max);
        let id: Id = response.id.with("remove");
        let button = ui.interact(square, id, Sense::click());
        button.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &self.remove));
        if ui.is_rect_visible(rect) {
            let line = Stroke::new(1.0_f32, pal().line);
            ui.painter()
                .rect(rect, radius::SMALL, pal().side, line, StrokeKind::Inside);
            let middle = pos2(
                rect.right() - chip::END - control::ICON / 2.0,
                rect.center().y,
            );
            let ink = if button.hovered() {
                let behind = Rect::from_center_size(middle, Vec2::splat(chip::HOVER));
                let fill = if button.is_pointer_button_down_on() {
                    pal().active
                } else {
                    pal().hover
                };
                ui.painter().rect_filled(behind, radius::CHECKBOX, fill);
                pal().ink
            } else {
                pal().muted
            };
            let icon = Rect::from_center_size(middle, Vec2::splat(control::ICON));
            menu_icons::paint(ui, icon, MenuIcon::X, ink);
            let ring = Rect::from_center_size(middle, Vec2::splat(chip::RING));
            focus_ring_in(ui, &button, ring, radius::SMALL);
            let at = pos2(
                rect.left() + chip::PADDING,
                rect.center().y - galley.size().y / 2.0,
            );
            if galley.elided {
                response.on_hover_text(&self.text);
            }
            ui.painter().galley(at, galley, pal().ink);
        }
        button
            .on_hover_text(self.hint.unwrap_or(self.remove))
            .clicked()
    }
}

#[cfg(test)]
mod tests;
