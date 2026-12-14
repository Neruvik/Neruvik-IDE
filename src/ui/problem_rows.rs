//! The rows of the Problems tab: a summary line, then for each problem its icon, its
//! message, where it is, and the buttons of what can be done about it.

use crate::{RichText, Ui, pal};
use egui::{Color32, FontId, Pos2, Sense, Stroke, vec2};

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
                ui.label(RichText::new("   ·   ").size(12.5).color(pal().muted));
            }
            let text = RichText::new(part).size(12.5);
            ui.label(if at == 0 {
                text.strong().color(pal().ink)
            } else {
                text.color(pal().muted)
            });
        }
        if let Some((label, enabled)) = button {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(16.0);
                let button = egui::Button::new(RichText::new(label).size(12.5))
                    .corner_radius(6)
                    .min_size(vec2(0.0, 26.0));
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
    let mut fix = None;
    let mut title = None;
    ui.horizontal(|ui| {
        ui.set_min_height(50.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(16.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            for (at, label) in fixes.iter().enumerate().rev() {
                let button = egui::Button::new(RichText::new(shortened(label)).size(12.5))
                    .corner_radius(6)
                    .min_size(vec2(0.0, 28.0));
                if ui.add(button).on_hover_text(*label).clicked() {
                    fix = Some(at);
                }
            }
            // What is left of the buttons: the icon, the message and the place, cut short.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_height(50.0);
                ui.add_space(16.0);
                ui.spacing_mut().item_spacing.x = 12.0;
                let (icon, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                paint_icon(ui, icon.center() - vec2(0.0, 1.0), severity);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add_space(8.0);
                    let name = egui::Label::new(
                        RichText::new(message).size(13.0).strong().color(pal().ink),
                    )
                    .truncate()
                    .sense(Sense::click());
                    let name = ui.add(name);
                    let place = egui::Label::new(
                        RichText::new(detail)
                            .font(FontId::monospace(11.0))
                            .color(pal().muted),
                    )
                    .truncate()
                    .sense(Sense::click());
                    let place = ui.add(place);
                    title = Some(name.union(place));
                });
            });
        });
    });
    let bottom = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        bottom,
        Stroke::new(1.0, pal().soft_line),
    );
    RowClick {
        title: title.unwrap_or_else(|| ui.label("")),
        fix,
    }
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
