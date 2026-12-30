//! The pieces of the settings view, sized as in the design: rows with a label on the left and a
//! control on the right, toggles, segmented choices, drop-downs, fields and notes.

use crate::card::Card;
use crate::message::Message;
use crate::theme::text;
use crate::{Color32, FontId, RichText, Stroke, Ui, pal};
use egui::{Align, Layout, Rect, Role, Sense, UiBuilder, WidgetInfo, pos2, vec2};

/// The width of the settings column: rows, previews and notes all end there.
pub(crate) const COLUMN: f32 = 820.0;

/// The least width in which a setting has room beside its description.
pub(crate) const NARROWEST: f32 = 460.0;
/// The space between the label of a row and its control.
const GAP: f32 = 24.0;

/// The breadcrumbs, the title and the subtitle on top of a page.
pub(crate) fn page_header(ui: &mut Ui, crumbs: &[String], title: &str, subtitle: &str) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.spacing_mut().interact_size.y = 0.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for (index, crumb) in crumbs.iter().enumerate() {
                if index > 0 {
                    ui.label(RichText::new("›").size(text::SMALL).color(pal().muted));
                }
                let last = index + 1 == crumbs.len();
                let ink = if last { pal().ink } else { pal().muted };
                ui.label(RichText::new(crumb).size(text::SMALL).color(ink));
            }
        });
        let galley = ui.painter().layout_no_wrap(
            title.to_owned(),
            FontId::proportional(crate::theme::text::TITLE),
            pal().ink,
        );
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title));
        paint_semibold(
            ui,
            rect.left_top(),
            egui::Align2::LEFT_TOP,
            title,
            FontId::proportional(crate::theme::text::TITLE),
            pal().ink,
        );
        ui.label(RichText::new(subtitle).size(text::BODY).color(pal().muted));
    });
}

/// Text in a heavier weight than the fonts here have: drawn twice, a fraction of a point apart.
pub(crate) fn paint_semibold(
    ui: &Ui,
    pos: egui::Pos2,
    anchor: egui::Align2,
    text: &str,
    font: FontId,
    color: Color32,
) {
    ui.painter().text(pos, anchor, text, font.clone(), color);
    ui.painter()
        .text(pos + vec2(0.5, 0.0), anchor, text, font, color);
}

/// The second line of a row.
#[derive(Clone, Copy)]
pub(crate) struct Hint<'a> {
    text: &'a str,
    /// The dot of a state in front of the text.
    dot: Option<Color32>,
    /// It stays on one line. The whole text shows under the pointer.
    single: bool,
}

impl<'a> Hint<'a> {
    pub(crate) fn quiet(text: &'a str) -> Self {
        Self {
            text,
            dot: None,
            single: true,
        }
    }

    pub(crate) fn state(text: &'a str, color: Color32) -> Self {
        Self {
            dot: Some(color),
            ..Self::quiet(text)
        }
    }

    fn show(self, ui: &mut Ui) {
        let ink = pal().muted;
        let label = egui::Label::new(RichText::new(self.text).size(text::SMALL).color(ink));
        let label = if self.single { label.truncate() } else { label };
        let Some(color) = self.dot else {
            ui.add(label);
            return;
        };
        ui.spacing_mut().interact_size.y = 15.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, color);
            ui.add(label);
        });
    }
}

/// A row: the label (and a quieter hint under it) on the left, the controls on the right and a
/// line below.
///
/// `controls` add from the right edge to the left, so the last control on the screen comes
/// first. `control_height` is the height of the tallest of them.
pub(crate) fn setting_row(
    ui: &mut Ui,
    label: &str,
    hint: Option<&str>,
    control_height: f32,
    controls: impl FnOnce(&mut Ui),
) {
    let hint = hint.map(|text| Hint {
        single: false,
        ..Hint::quiet(text)
    });
    hint_row(ui, label, hint, control_height, controls);
}

/// A [`setting_row`] with a second line that says more than plain text.
pub(crate) fn hint_row(
    ui: &mut Ui,
    label: &str,
    hint: Option<Hint<'_>>,
    control_height: f32,
    controls: impl FnOnce(&mut Ui),
) {
    let width = ui.available_width().min(COLUMN);
    // A hint that wraps makes the row higher. Its height is known once the controls took their
    // room, so it is that of the last pass, and another pass follows when it changed.
    let key = ui.make_persistent_id(("setting-text-height", label));
    let least = if hint.is_some() { 35.0 } else { 16.0 };
    let text_height = ui.data(|data| data.get_temp(key)).unwrap_or(least);
    let inner = control_height.max(text_height);
    let (rect, _) = ui.allocate_exact_size(vec2(width, inner + 25.0), Sense::hover());
    let band = Rect::from_min_size(rect.min + vec2(0.0, 12.0), vec2(width, inner));
    let mut right = ui.new_child(
        UiBuilder::new()
            .id_salt(("setting-controls", label))
            .max_rect(band)
            .layout(Layout::right_to_left(Align::Center)),
    );
    right.spacing_mut().item_spacing.x = 8.0;
    controls(&mut right);
    let used = right.min_rect();
    let right_edge = if used.width() > 0.0 {
        used.left() - GAP
    } else {
        band.right()
    };
    let text = Rect::from_min_max(
        band.min,
        pos2(right_edge.max(band.left() + 80.0), band.bottom()),
    );
    let mut left = ui.new_child(
        UiBuilder::new()
            .id_salt(("setting-label", label))
            .max_rect(text)
            .layout(Layout::top_down(Align::Min)),
    );
    left.spacing_mut().item_spacing.y = 4.0;
    left.add_space((inner - text_height) / 2.0);
    let top = left.cursor().top();
    left.label(RichText::new(label).size(text::BODY).color(pal().ink));
    if let Some(hint) = hint {
        hint.show(&mut left);
        // Not rounded: that would turn an error of the sum into a point, back and forth.
        let height = (left.min_rect().bottom() - top).max(least);
        if (height - text_height).abs() > 1.0 {
            ui.data_mut(|data| data.insert_temp(key, height));
            ui.ctx().request_discard("the height of a setting changed");
        }
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0_f32, pal().soft_line),
    );
}

/// A small chevron pointing down.
pub(crate) fn paint_chevron(ui: &Ui, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    ui.painter()
        .line_segment([center + vec2(-3.5, -1.5), center + vec2(0.0, 2.0)], stroke);
    ui.painter()
        .line_segment([center + vec2(0.0, 2.0), center + vec2(3.5, -1.5)], stroke);
}

/// What to know about the settings above, as wide as they are.
pub(crate) fn note(ui: &mut Ui, text: &str) {
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(COLUMN));
        Message::info(text).show(ui);
    });
}

/// A value that is only shown, such as the path of the project.
pub(crate) fn inset_block(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(COLUMN));
        Card::new().dense().show(ui, add);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    #[test]
    fn a_hint_that_wraps_makes_its_row_higher_and_the_row_stays_still() {
        let ctx = egui::Context::default();
        let hint = "A hint that is much longer than the room it has. ".repeat(4);
        for start in [0.0, 0.3, 7.1, 100.7] {
            let mut heights = Vec::new();
            for _ in 0..6 {
                let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                    ui.set_max_width(300.0);
                    ui.add_space(start);
                    let before = ui.cursor().top();
                    setting_row(ui, &format!("Row {start}"), Some(&hint), 20.0, |_| {});
                    heights.push(ui.min_rect().bottom() - before);
                });
            }
            let settled = &heights[heights.len() - 4..];
            assert!(settled[0] > 60.0 + 25.0, "{heights:?}");
            assert!(
                settled
                    .iter()
                    .all(|height| (height - settled[0]).abs() < 0.01),
                "{heights:?}"
            );
        }
    }
}
