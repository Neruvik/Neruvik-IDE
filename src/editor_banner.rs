//! A notice about the open file, across the top of the editor. It stays until it is answered.

use crate::button::ActionButton;
use crate::message::Tone;
use crate::pal;
use crate::theme::{banner, control, text};
use crate::ui::menu_icons;
use egui::{
    FontId, Rect, Sense, Stroke, TextWrapMode, Ui, UiBuilder, Vec2, WidgetText, pos2, vec2,
};

#[must_use = "a notice is only drawn by `show`"]
pub(crate) struct EditorBanner {
    tone: Tone,
    text: String,
    actions: Vec<String>,
}

impl EditorBanner {
    fn new(tone: Tone, text: impl Into<String>) -> Self {
        Self {
            tone,
            text: text.into(),
            actions: Vec::new(),
        }
    }

    /// Something to know, such as that the file is read-only.
    pub(crate) fn info(text: impl Into<String>) -> Self {
        Self::new(Tone::Info, text)
    }

    /// Something to decide before the work goes on.
    pub(crate) fn warning(text: impl Into<String>) -> Self {
        Self::new(Tone::Warning, text)
    }

    /// What a person can do about it. The one that keeps their work is the last.
    pub(crate) fn action(mut self, label: impl Into<String>) -> Self {
        self.actions.push(label.into());
        self
    }

    /// Draws it across the room there is. Returns which action was pressed.
    pub(crate) fn show(self, ui: &mut Ui) -> Option<usize> {
        let (color, icon) = self.tone.look();
        let (role, live) = self.tone.spoken();
        let width = ui.available_width();
        let buttons: Vec<_> = self
            .actions
            .into_iter()
            .map(|label| {
                let button = ActionButton::secondary(label).toolbar();
                let width = button.width(ui).ceil();
                (button, width)
            })
            .collect();
        let taken: f32 = buttons.iter().map(|(_, width)| width + control::GAP).sum();
        let beside = width - banner::TEXT - taken - control::GAP;
        // In a narrow pane the buttons are below the text.
        let below = !buttons.is_empty() && beside < banner::LEAST_TEXT;
        let room = if below {
            width - banner::TEXT - control::GAP
        } else {
            beside
        };
        let font = FontId::proportional(text::BODY);
        let words = WidgetText::from(self.text.as_str());
        let galley = words.into_galley(ui, Some(TextWrapMode::Wrap), room.max(1.0), font);
        let first = (galley.size().y + 2.0 * banner::ABOVE).max(banner::HEIGHT);
        let height = if below {
            first + control::TOOLBAR + banner::ABOVE
        } else {
            first
        };

        let builder = UiBuilder::new().accessibility_role(role);
        ui.scope_builder(builder, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            ui.painter()
                .rect_filled(rect, 0.0, color.gamma_multiply(0.12));
            let line = Stroke::new(1.0_f32, pal().line);
            ui.painter()
                .hline(rect.x_range(), rect.bottom() - 0.5, line);
            let middle = rect.top() + first / 2.0;
            let icon_at = pos2(rect.left() + banner::ICON, middle);
            let square = Rect::from_center_size(icon_at, Vec2::splat(control::ICON));
            menu_icons::paint(ui, square, icon, color);
            let at = pos2(rect.left() + banner::TEXT, middle - galley.size().y / 2.0);
            let place = Rect::from_min_size(at, galley.size());
            let words = ui.interact(place, ui.unique_id().with("text"), Sense::hover());
            words.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &self.text));
            ui.ctx()
                .accesskit_node_builder(words.id, |node| node.set_live(live));
            ui.painter().galley(at, galley, pal().ink);

            let (mut left, center) = if below {
                let center = rect.top() + first + control::TOOLBAR / 2.0;
                (rect.left() + banner::TEXT, center)
            } else {
                (rect.right() - taken, middle)
            };
            let mut pressed = None;
            for (at, (button, width)) in buttons.into_iter().enumerate() {
                let size = vec2(width, control::TOOLBAR);
                let place = Rect::from_min_size(pos2(left, center - size.y / 2.0), size);
                left = place.right() + control::GAP;
                if button.show_at(ui, ui.unique_id().with(at), place).clicked() {
                    pressed = Some(at);
                }
            }
            pressed
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    const TEXT: &str = "This file changed on disk, and you have unsaved changes.";

    fn harness(width: f32) -> Harness<'static, Option<usize>> {
        let page = |ui: &mut Ui, pressed: &mut Option<usize>| {
            crate::theme::apply(ui.ctx(), "material");
            let notice = EditorBanner::warning(TEXT).action("Compare");
            let notice = notice.action("Load").action("Keep mine");
            *pressed = pressed.or(notice.show(ui));
        };
        let mut harness = Harness::builder()
            .with_size(vec2(width, 300.0))
            .build_ui_state(page, None);
        harness.run_steps(3);
        harness
    }

    #[test]
    fn the_buttons_are_beside_the_text_and_below_it_without_room() {
        let wide = harness(800.0);
        let rect = |page: &Harness<'_, Option<usize>>, name| page.get_by_label(name).rect();
        assert!(rect(&wide, "Compare").left() > rect(&wide, TEXT).right());
        assert!(rect(&wide, "Keep mine").right() <= 800.0);
        let mut narrow = harness(320.0);
        assert!(rect(&narrow, "Compare").top() > rect(&narrow, TEXT).bottom());
        assert!(rect(&narrow, "Keep mine").right() <= 320.0);
        narrow.get_by_label("Keep mine").click();
        narrow.run_steps(2);
        assert_eq!(*narrow.state(), Some(2));
    }
}
