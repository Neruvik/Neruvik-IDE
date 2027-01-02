//! The marks of the results, drawn as lines. Each state has its own shape, so that the color is
//! not all there is.

use crate::button::{ActionButton, IconButton};
use crate::testing::Status;
use crate::ui::menu_icons::MenuIcon;
use crate::{Color32, Stroke, Ui, pal};
use egui::{Pos2, Response, Role, Sense, Shape, Vec2, WidgetInfo, vec2};
use std::f32::consts::TAU;

const STROKE: f32 = 1.5;

fn line(ui: &Ui, center: Pos2, points: &[(f32, f32)], color: Color32) {
    let points = points.iter().map(|(x, y)| center + vec2(*x, *y));
    let shape = Shape::line(points.collect(), Stroke::new(STROKE, color));
    ui.painter().add(shape);
}

/// A part of a circle, from and to in turns.
fn arc(ui: &Ui, center: Pos2, radius: f32, (from, to): (f32, f32), color: Color32) {
    let points = (0..=12).map(|step| {
        let turn = from + (to - from) * step as f32 / 12.0;
        center + Vec2::angled(turn * TAU) * radius
    });
    let shape = Shape::line(points.collect(), Stroke::new(STROKE, color));
    ui.painter().add(shape);
}

pub(super) fn color(status: Status) -> Color32 {
    match status {
        Status::Passed => pal().green,
        Status::Warned | Status::Risky => pal().amber,
        Status::Failed | Status::Errored => pal().error,
        Status::Running => pal().accent,
        Status::Skipped | Status::Incomplete | Status::Unknown => pal().muted,
    }
}

/// Paints the mark of a state, about 13 points wide at a scale of 1.
pub(super) fn paint(ui: &Ui, center: Pos2, scale: f32, status: Status, color: Color32) {
    let scaled = |points: &[(f32, f32)]| -> Vec<(f32, f32)> {
        points.iter().map(|(x, y)| (x * scale, y * scale)).collect()
    };
    let radius = 6.0 * scale;
    let ring = || {
        let stroke = Stroke::new(STROKE, color);
        ui.painter().circle_stroke(center, radius, stroke);
    };
    match status {
        Status::Passed => {
            let tick = scaled(&[(-5.0, 0.2), (-1.7, 3.6), (5.0, -3.6)]);
            line(ui, center, &tick, color);
        }
        Status::Failed => {
            line(ui, center, &scaled(&[(-4.0, -4.0), (4.0, 4.0)]), color);
            line(ui, center, &scaled(&[(4.0, -4.0), (-4.0, 4.0)]), color);
        }
        Status::Errored | Status::Warned | Status::Risky => {
            ring();
            line(ui, center, &scaled(&[(0.0, -3.2), (0.0, 0.8)]), color);
            ui.painter()
                .circle_filled(center + vec2(0.0, 3.0 * scale), 0.9 * scale, color);
        }
        Status::Skipped => {
            ring();
            line(ui, center, &scaled(&[(-2.2, 2.2), (2.2, -2.2)]), color);
        }
        Status::Incomplete => {
            ring();
            for x in [-2.6, 0.0, 2.6] {
                ui.painter()
                    .circle_filled(center + vec2(x, 0.0) * scale, 0.8 * scale, color);
            }
        }
        Status::Running => {
            let time = ui.input(|input| input.time);
            #[expect(clippy::cast_possible_truncation, reason = "a part of one turn")]
            let turn = time.rem_euclid(1.0) as f32;
            arc(ui, center, radius - 0.6, (turn, turn + 0.75), color);
            let soon = std::time::Duration::from_millis(50);
            ui.ctx().request_repaint_after(soon);
        }
        Status::Unknown => {
            for part in 0..8 {
                let start = part as f32 / 8.0;
                arc(ui, center, radius, (start, start + 0.07), color);
            }
        }
    }
}

/// The mark of a state, with its name for screen readers.
pub(super) fn show(ui: &mut Ui, status: Status) {
    let (rect, response) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
    paint(ui, rect.center(), 1.0, status, color(status));
    let name = status.name();
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &*name));
    response.on_hover_text(&*name);
}

/// A button with an icon and a text, or only the icon where there is little room. `name` is for
/// screen readers.
pub(super) fn button(
    ui: &mut Ui,
    (icon, text, name): (MenuIcon, &str, &str),
    enabled: bool,
    roomy: bool,
) -> Response {
    if roomy {
        let button = ActionButton::secondary(text).toolbar().icon(icon);
        ui.add(button.name(name).enabled(enabled))
    } else {
        ui.add(IconButton::new(icon, name).enabled(enabled))
    }
}
