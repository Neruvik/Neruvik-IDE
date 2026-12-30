//! The rows of the Problems tab: a summary line, then for each problem its icon, its
//! message, where it is, and the buttons of what can be done about it.

use crate::button::ActionButton;
use crate::list_row::ListRow;
use crate::theme::{row, text};
use crate::{RichText, Ui, chrome, pal};
use egui::{
    Align, Color32, FontId, Layout, Pos2, Rect, Role, Sense, Stroke, UiBuilder, WidgetInfo, pos2,
    vec2,
};

/// What the person did to a row.
pub(super) struct RowClick {
    /// The message or the place was clicked or opened a menu.
    pub title: egui::Response,
    /// The button that was clicked, by its position.
    pub fix: Option<usize>,
}

/// The color of a severity: red for an error, amber for a warning, the accent otherwise.
fn color(severity: u64) -> Color32 {
    match severity {
        1 => pal().error,
        2 => pal().amber,
        _ => pal().accent,
    }
}

/// `3 problems · 2 warnings · 1 error · environment dev`, the first part in bold. Whether the
/// button at the end of the line, if there is one, was clicked.
pub(super) fn summary(
    ui: &mut Ui,
    total: usize,
    warnings: usize,
    errors: usize,
    context: &[String],
    button: Option<(std::borrow::Cow<'_, str>, bool)>,
) -> bool {
    let mut parts = vec![crate::i18n::plural("dock.problems.total", total)];
    if warnings > 0 {
        parts.push(crate::i18n::plural("dock.problems.warnings", warnings));
    }
    if errors > 0 {
        parts.push(crate::i18n::plural("dock.problems.errors", errors));
    }
    parts.extend(context.iter().cloned());
    let mut clicked = false;
    let row = ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.spacing_mut().item_spacing.x = 0.0;
        for (at, part) in parts.iter().enumerate() {
            if at > 0 {
                ui.label(
                    RichText::new("   ·   ")
                        .size(text::SMALL)
                        .color(pal().muted),
                );
            }
            let text = RichText::new(part).size(text::SMALL);
            ui.label(if at == 0 {
                text.strong().color(pal().ink)
            } else {
                text.color(pal().muted)
            });
        }
        if let Some((label, enabled)) = button {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(16.0);
                let button = ActionButton::secondary(label).toolbar();
                clicked = ui.add_enabled(enabled, button).clicked();
            });
        }
    });
    let rect = row.response.rect;
    ui.add_space(9.0);
    ui.painter().hline(
        ui.max_rect().x_range(),
        rect.bottom() + 9.0,
        Stroke::new(1.0, pal().soft_line),
    );
    clicked
}

/// One problem: the icon, the message with its detail under it, the buttons on the right.
pub(super) fn row(
    ui: &mut Ui,
    severity: u64,
    message: &str,
    detail: &str,
    fixes: &[&str],
) -> RowClick {
    let (rect, title) = ListRow::new().height(row::TALL).show(ui, message);
    let mut fix = None;
    let mut buttons = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(row::PADDING, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    buttons.spacing_mut().item_spacing.x = 8.0;
    let mut right = rect.right() - row::PADDING;
    for (at, label) in fixes.iter().enumerate().rev() {
        let button = ActionButton::secondary(shortened(label)).row();
        let button = buttons.add(button).on_hover_text(*label);
        right = button.rect.left() - 8.0;
        if button.clicked() {
            fix = Some(at);
        }
    }
    // What is left of the buttons: the icon, the message and the place, cut short.
    paint_icon(ui, pos2(rect.left() + 18.0, rect.center().y), severity);
    let left = rect.left() + 34.0;
    let line = |top: f32| {
        let size = vec2(rect.width(), 18.0);
        Rect::from_min_size(rect.min + vec2(0.0, top), size)
    };
    let font = FontId::proportional(text::BODY);
    let room = (left, right - left);
    let cut = chrome::text_cell(ui, line(5.0), room, (message, font, pal().ink));
    let font = FontId::monospace(text::CAPTION);
    chrome::text_cell(ui, line(23.0), room, (detail, font, pal().muted));
    // The place has a node of its own, which does not take the clicks of the row.
    let place = Rect::from_min_max(pos2(left, line(23.0).top()), pos2(right, rect.bottom()));
    let place = ui.interact(place, title.id.with("place"), Sense::hover());
    place.widget_info(|| WidgetInfo::labeled(Role::Label, true, detail));
    let title = if cut {
        title.on_hover_text(message)
    } else {
        title
    };
    RowClick { title, fix }
}

/// A triangle with a mark for a warning, a circle with a cross for an error.
fn paint_icon(ui: &Ui, center: Pos2, severity: u64) {
    let stroke = Stroke::new(1.4, color(severity));
    let painter = ui.painter();
    if severity == 1 {
        painter.circle_stroke(center, 6.5, stroke);
        let arm = 2.6;
        painter.line_segment([center + vec2(-arm, -arm), center + vec2(arm, arm)], stroke);
        painter.line_segment([center + vec2(-arm, arm), center + vec2(arm, -arm)], stroke);
    } else if severity == 2 {
        let top = center + vec2(0.0, -6.5);
        let left = center + vec2(-7.0, 5.5);
        let right = center + vec2(7.0, 5.5);
        painter.add(egui::Shape::closed_line(vec![top, right, left], stroke));
        painter.line_segment([center + vec2(0.0, -2.5), center + vec2(0.0, 1.5)], stroke);
        painter.circle_filled(center + vec2(0.0, 3.6), 0.9, color(severity));
    } else {
        painter.circle_stroke(center, 6.5, stroke);
        painter.line_segment([center + vec2(0.0, -0.5), center + vec2(0.0, 3.0)], stroke);
        painter.circle_filled(center + vec2(0.0, -3.0), 0.9, color(severity));
    }
}

/// A button label of at most 28 characters; the whole label is in its tooltip.
fn shortened(label: &str) -> String {
    const LIMIT: usize = 28;
    if label.chars().count() <= LIMIT {
        return label.to_owned();
    }
    let head: String = label.chars().take(LIMIT - 1).collect();
    format!("{head}…")
}
